//! # WBTC Lending Pallet
//!
//! Overcollateralized loans for a Substrate testnet: users post bridged WBTC
//! (arriving via the Hyperbridge Token Gateway as a `fungibles` asset) as
//! collateral and borrow from a pooled borrow asset (e.g. bridged USDC)
//! supplied by lenders.
//!
//! Design notes:
//! - Single market (one collateral asset, one borrow asset), pooled Aave-style
//!   lending with a utilization-based interest rate (base + slope * util).
//! - Debt is tracked in shares against a cumulative `BorrowIndex`, so interest
//!   accrues lazily on every state-changing call — no per-block iteration.
//! - Prices are posted by `OracleOrigin` (root/committee on testnet). The
//!   price is denominated in borrow-asset smallest units per one collateral
//!   smallest unit. Example with WBTC (8 dp) and USDC (6 dp) at BTC = $60,000:
//!   60_000 * 10^6 / 10^8 = 600, i.e. `FixedU128::from(600)`.
//!   Swap this for the validator-median oracle before any real deployment.
//! - Balances are fixed to u128 (standard on Substrate chains) to keep the
//!   fixed-point interest math simple and exact.
//!
//! TESTNET SCAFFOLD: weights are placeholders, there is no reserve factor,
//! and the oracle is trusted. Do not deploy to a value-bearing network as-is.

#![cfg_attr(not(feature = "std"), no_std)]

use polkadot_sdk::*;

pub use pallet::*;

#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

#[frame_support::pallet]
pub mod pallet {
	use super::*;
	use frame_support::{
		pallet_prelude::*,
		traits::{
			fungibles::{Inspect, Mutate},
			tokens::Preservation,
			EnsureOrigin,
		},
		PalletId,
	};
	use frame_system::pallet_prelude::*;
	use sp_runtime::{
		traits::{AccountIdConversion, One, Saturating, Zero},
		FixedPointNumber, FixedU128, Permill, SaturatedConversion,
	};

	/// Asset id type of the configured fungibles registry.
	pub type AssetIdOf<T> =
		<<T as Config>::Fungibles as Inspect<<T as frame_system::Config>::AccountId>>::AssetId;

	const YEAR_MILLIS: u128 = 31_536_000_000; // 365 days

	#[pallet::pallet]
	pub struct Pallet<T>(_);

	#[pallet::config]
	pub trait Config: frame_system::Config + pallet_timestamp::Config {
		type RuntimeEvent: From<Event<Self>> + IsType<<Self as frame_system::Config>::RuntimeEvent>;

		/// Multi-asset registry (pallet-assets on the testnet; the same
		/// instance the Hyperbridge Token Gateway mints bridged assets into).
		/// Balance is fixed to u128.
		type Fungibles: Inspect<Self::AccountId, Balance = u128> + Mutate<Self::AccountId>;

		/// Pallet account derivation.
		#[pallet::constant]
		type PalletId: Get<PalletId>;

		/// Asset id of bridged WBTC as registered by the Token Gateway.
		type CollateralAsset: Get<AssetIdOf<Self>>;

		/// Asset id of the borrowable asset (e.g. bridged USDC).
		type BorrowAsset: Get<AssetIdOf<Self>>;

		/// Origin allowed to post collateral prices (testnet: root).
		type OracleOrigin: EnsureOrigin<Self::RuntimeOrigin>;

		/// Max loan-to-value at borrow time (e.g. 60%).
		#[pallet::constant]
		type MaxLtv: Get<Permill>;

		/// Debt/collateral-value ratio above which a position is liquidatable
		/// (e.g. 75%). Must be > MaxLtv.
		#[pallet::constant]
		type LiquidationThreshold: Get<Permill>;

		/// Bonus collateral seized by the liquidator (e.g. 8%).
		#[pallet::constant]
		type LiquidationPenalty: Get<Permill>;

		/// Max fraction of debt repayable in one liquidation (e.g. 50%).
		#[pallet::constant]
		type CloseFactor: Get<Permill>;

		/// Borrow interest at 0% utilization, per year (e.g. 2%).
		#[pallet::constant]
		type BaseRatePerYear: Get<Permill>;

		/// Additional borrow interest at 100% utilization, per year (e.g. 20%).
		#[pallet::constant]
		type SlopePerYear: Get<Permill>;
	}

	/// WBTC collateral per account, in collateral smallest units.
	#[pallet::storage]
	pub type Collateral<T: Config> =
		StorageMap<_, Blake2_128Concat, T::AccountId, u128, ValueQuery>;

	/// Borrow debt in shares; current debt = shares * BorrowIndex.
	#[pallet::storage]
	pub type DebtShares<T: Config> =
		StorageMap<_, Blake2_128Concat, T::AccountId, u128, ValueQuery>;

	#[pallet::storage]
	pub type TotalDebtShares<T> = StorageValue<_, u128, ValueQuery>;

	/// Lender pool shares.
	#[pallet::storage]
	pub type SupplyShares<T: Config> =
		StorageMap<_, Blake2_128Concat, T::AccountId, u128, ValueQuery>;

	#[pallet::storage]
	pub type TotalSupplyShares<T> = StorageValue<_, u128, ValueQuery>;

	#[pallet::type_value]
	pub fn DefaultIndex() -> FixedU128 {
		FixedU128::one()
	}

	/// Cumulative borrow interest index; starts at 1.0.
	#[pallet::storage]
	pub type BorrowIndex<T> = StorageValue<_, FixedU128, ValueQuery, DefaultIndex>;

	/// Timestamp (ms) of the last interest accrual.
	#[pallet::storage]
	pub type LastAccrual<T> = StorageValue<_, u64, ValueQuery>;

	/// Oracle price: borrow-asset smallest units per collateral smallest unit.
	#[pallet::storage]
	pub type CollateralPrice<T> = StorageValue<_, FixedU128, OptionQuery>;

	#[pallet::event]
	#[pallet::generate_deposit(pub(super) fn deposit_event)]
	pub enum Event<T: Config> {
		PriceSet { price: FixedU128 },
		Supplied { who: T::AccountId, amount: u128, shares: u128 },
		Withdrawn { who: T::AccountId, amount: u128, shares: u128 },
		CollateralDeposited { who: T::AccountId, amount: u128 },
		CollateralWithdrawn { who: T::AccountId, amount: u128 },
		Borrowed { who: T::AccountId, amount: u128 },
		Repaid { who: T::AccountId, amount: u128 },
		Liquidated {
			borrower: T::AccountId,
			liquidator: T::AccountId,
			repaid: u128,
			seized: u128,
		},
	}

	#[pallet::error]
	pub enum Error<T> {
		/// No oracle price has been posted.
		NoPrice,
		/// Amount must be greater than zero.
		ZeroAmount,
		/// Borrow or collateral withdrawal would exceed the max LTV.
		ExceedsMaxLtv,
		/// Pool does not hold enough un-borrowed liquidity.
		InsufficientLiquidity,
		/// Caller holds fewer pool shares than requested.
		InsufficientShares,
		/// Caller has no outstanding debt.
		NoDebt,
		/// Position is above water; not eligible for liquidation.
		NotLiquidatable,
		/// Liquidation repay amount exceeds the close factor.
		ExceedsCloseFactor,
		/// Arithmetic overflow.
		Overflow,
		/// Not enough free collateral deposited.
		InsufficientCollateral,
	}

	#[pallet::call]
	impl<T: Config> Pallet<T> {
		/// Post the collateral price (testnet oracle).
		#[pallet::call_index(0)]
		#[pallet::weight(Weight::from_parts(20_000_000, 0).saturating_add(T::DbWeight::get().reads_writes(1, 1)))]
		pub fn set_price(origin: OriginFor<T>, price: FixedU128) -> DispatchResult {
			T::OracleOrigin::ensure_origin(origin)?;
			ensure!(!price.is_zero(), Error::<T>::ZeroAmount);
			CollateralPrice::<T>::put(price);
			Self::deposit_event(Event::PriceSet { price });
			Ok(())
		}

		/// Supply the borrow asset to the lending pool; receive pool shares.
		#[pallet::call_index(1)]
		#[pallet::weight(Weight::from_parts(60_000_000, 0).saturating_add(T::DbWeight::get().reads_writes(6, 4)))]
		pub fn supply(origin: OriginFor<T>, amount: u128) -> DispatchResult {
			let who = ensure_signed(origin)?;
			ensure!(!amount.is_zero(), Error::<T>::ZeroAmount);
			Self::accrue();

			let total_shares = TotalSupplyShares::<T>::get();
			let pool_value = Self::pool_value();
			let shares = if total_shares.is_zero() || pool_value.is_zero() {
				amount
			} else {
				amount
					.checked_mul(total_shares)
					.ok_or(Error::<T>::Overflow)?
					.checked_div(pool_value)
					.ok_or(Error::<T>::Overflow)?
			};
			ensure!(!shares.is_zero(), Error::<T>::ZeroAmount);

			T::Fungibles::transfer(
				T::BorrowAsset::get(),
				&who,
				&Self::account_id(),
				amount,
				Preservation::Expendable,
			)?;

			SupplyShares::<T>::mutate(&who, |s| *s = s.saturating_add(shares));
			TotalSupplyShares::<T>::mutate(|s| *s = s.saturating_add(shares));
			Self::deposit_event(Event::Supplied { who, amount, shares });
			Ok(())
		}

		/// Redeem pool shares for the borrow asset (principal + accrued interest).
		#[pallet::call_index(2)]
		#[pallet::weight(Weight::from_parts(60_000_000, 0).saturating_add(T::DbWeight::get().reads_writes(6, 4)))]
		pub fn withdraw(origin: OriginFor<T>, shares: u128) -> DispatchResult {
			let who = ensure_signed(origin)?;
			ensure!(!shares.is_zero(), Error::<T>::ZeroAmount);
			Self::accrue();

			let held = SupplyShares::<T>::get(&who);
			ensure!(held >= shares, Error::<T>::InsufficientShares);

			let total_shares = TotalSupplyShares::<T>::get();
			let amount = shares
				.checked_mul(Self::pool_value())
				.ok_or(Error::<T>::Overflow)?
				.checked_div(total_shares)
				.ok_or(Error::<T>::Overflow)?;
			ensure!(Self::cash() >= amount, Error::<T>::InsufficientLiquidity);

			SupplyShares::<T>::mutate(&who, |s| *s = s.saturating_sub(shares));
			TotalSupplyShares::<T>::mutate(|s| *s = s.saturating_sub(shares));

			T::Fungibles::transfer(
				T::BorrowAsset::get(),
				&Self::account_id(),
				&who,
				amount,
				Preservation::Expendable,
			)?;
			Self::deposit_event(Event::Withdrawn { who, amount, shares });
			Ok(())
		}

		/// Deposit WBTC as collateral.
		#[pallet::call_index(3)]
		#[pallet::weight(Weight::from_parts(50_000_000, 0).saturating_add(T::DbWeight::get().reads_writes(4, 3)))]
		pub fn deposit_collateral(origin: OriginFor<T>, amount: u128) -> DispatchResult {
			let who = ensure_signed(origin)?;
			ensure!(!amount.is_zero(), Error::<T>::ZeroAmount);

			T::Fungibles::transfer(
				T::CollateralAsset::get(),
				&who,
				&Self::account_id(),
				amount,
				Preservation::Expendable,
			)?;
			Collateral::<T>::mutate(&who, |c| *c = c.saturating_add(amount));
			Self::deposit_event(Event::CollateralDeposited { who, amount });
			Ok(())
		}

		/// Withdraw free collateral. Fails if it would push the position past
		/// the max LTV against the current oracle price.
		#[pallet::call_index(4)]
		#[pallet::weight(Weight::from_parts(60_000_000, 0).saturating_add(T::DbWeight::get().reads_writes(6, 3)))]
		pub fn withdraw_collateral(origin: OriginFor<T>, amount: u128) -> DispatchResult {
			let who = ensure_signed(origin)?;
			ensure!(!amount.is_zero(), Error::<T>::ZeroAmount);
			Self::accrue();

			let collateral = Collateral::<T>::get(&who);
			ensure!(collateral >= amount, Error::<T>::InsufficientCollateral);
			let remaining = collateral.saturating_sub(amount);

			let debt = Self::debt_of(&who);
			if !debt.is_zero() {
				let value = Self::collateral_value(remaining)?;
				ensure!(debt <= T::MaxLtv::get().mul_floor(value), Error::<T>::ExceedsMaxLtv);
			}

			Collateral::<T>::mutate(&who, |c| *c = c.saturating_sub(amount));
			T::Fungibles::transfer(
				T::CollateralAsset::get(),
				&Self::account_id(),
				&who,
				amount,
				Preservation::Expendable,
			)?;
			Self::deposit_event(Event::CollateralWithdrawn { who, amount });
			Ok(())
		}

		/// Borrow against deposited collateral, up to the max LTV.
		#[pallet::call_index(5)]
		#[pallet::weight(Weight::from_parts(70_000_000, 0).saturating_add(T::DbWeight::get().reads_writes(8, 5)))]
		pub fn borrow(origin: OriginFor<T>, amount: u128) -> DispatchResult {
			let who = ensure_signed(origin)?;
			ensure!(!amount.is_zero(), Error::<T>::ZeroAmount);
			Self::accrue();

			ensure!(Self::cash() >= amount, Error::<T>::InsufficientLiquidity);

			let value = Self::collateral_value(Collateral::<T>::get(&who))?;
			let new_debt = Self::debt_of(&who).saturating_add(amount);
			ensure!(new_debt <= T::MaxLtv::get().mul_floor(value), Error::<T>::ExceedsMaxLtv);

			let shares = Self::to_debt_shares(amount)?;
			DebtShares::<T>::mutate(&who, |s| *s = s.saturating_add(shares));
			TotalDebtShares::<T>::mutate(|s| *s = s.saturating_add(shares));

			T::Fungibles::transfer(
				T::BorrowAsset::get(),
				&Self::account_id(),
				&who,
				amount,
				Preservation::Expendable,
			)?;
			Self::deposit_event(Event::Borrowed { who, amount });
			Ok(())
		}

		/// Repay debt. Amounts above the outstanding debt are capped.
		#[pallet::call_index(6)]
		#[pallet::weight(Weight::from_parts(60_000_000, 0).saturating_add(T::DbWeight::get().reads_writes(6, 4)))]
		pub fn repay(origin: OriginFor<T>, amount: u128) -> DispatchResult {
			let who = ensure_signed(origin)?;
			ensure!(!amount.is_zero(), Error::<T>::ZeroAmount);
			Self::accrue();

			let debt = Self::debt_of(&who);
			ensure!(!debt.is_zero(), Error::<T>::NoDebt);
			let repaying = amount.min(debt);

			T::Fungibles::transfer(
				T::BorrowAsset::get(),
				&who,
				&Self::account_id(),
				repaying,
				Preservation::Expendable,
			)?;

			if repaying == debt {
				// Full repayment: clear the position exactly, no dust shares.
				let shares = DebtShares::<T>::take(&who);
				TotalDebtShares::<T>::mutate(|s| *s = s.saturating_sub(shares));
			} else {
				let shares = Self::to_debt_shares(repaying)?;
				DebtShares::<T>::mutate(&who, |s| *s = s.saturating_sub(shares));
				TotalDebtShares::<T>::mutate(|s| *s = s.saturating_sub(shares));
			}
			Self::deposit_event(Event::Repaid { who, amount: repaying });
			Ok(())
		}

		/// Liquidate an underwater position: repay up to `CloseFactor` of the
		/// borrower's debt and seize collateral worth the repayment plus
		/// `LiquidationPenalty`.
		#[pallet::call_index(7)]
		#[pallet::weight(Weight::from_parts(90_000_000, 0).saturating_add(T::DbWeight::get().reads_writes(10, 6)))]
		pub fn liquidate(
			origin: OriginFor<T>,
			borrower: T::AccountId,
			repay_amount: u128,
		) -> DispatchResult {
			let liquidator = ensure_signed(origin)?;
			ensure!(!repay_amount.is_zero(), Error::<T>::ZeroAmount);
			Self::accrue();

			let debt = Self::debt_of(&borrower);
			ensure!(!debt.is_zero(), Error::<T>::NoDebt);

			let collateral = Collateral::<T>::get(&borrower);
			let value = Self::collateral_value(collateral)?;
			ensure!(
				debt > T::LiquidationThreshold::get().mul_floor(value),
				Error::<T>::NotLiquidatable
			);
			ensure!(
				repay_amount <= T::CloseFactor::get().mul_floor(debt).max(1),
				Error::<T>::ExceedsCloseFactor
			);

			// Collateral seized = repay * (1 + penalty) / price, capped at the
			// borrower's collateral.
			let with_penalty =
				repay_amount.saturating_add(T::LiquidationPenalty::get().mul_floor(repay_amount));
			let inv_price = Self::price()?.reciprocal().ok_or(Error::<T>::NoPrice)?;
			let seized = inv_price.saturating_mul_int(with_penalty).min(collateral);

			T::Fungibles::transfer(
				T::BorrowAsset::get(),
				&liquidator,
				&Self::account_id(),
				repay_amount,
				Preservation::Expendable,
			)?;

			let repaying = repay_amount.min(debt);
			if repaying == debt {
				let shares = DebtShares::<T>::take(&borrower);
				TotalDebtShares::<T>::mutate(|s| *s = s.saturating_sub(shares));
			} else {
				let shares = Self::to_debt_shares(repaying)?;
				DebtShares::<T>::mutate(&borrower, |s| *s = s.saturating_sub(shares));
				TotalDebtShares::<T>::mutate(|s| *s = s.saturating_sub(shares));
			}

			Collateral::<T>::mutate(&borrower, |c| *c = c.saturating_sub(seized));
			T::Fungibles::transfer(
				T::CollateralAsset::get(),
				&Self::account_id(),
				&liquidator,
				seized,
				Preservation::Expendable,
			)?;

			Self::deposit_event(Event::Liquidated {
				borrower,
				liquidator,
				repaid: repaying,
				seized,
			});
			Ok(())
		}
	}

	impl<T: Config> Pallet<T> {
		/// The pallet's pooled-funds account.
		pub fn account_id() -> T::AccountId {
			T::PalletId::get().into_account_truncating()
		}

		/// Un-borrowed borrow-asset liquidity held by the pool.
		pub fn cash() -> u128 {
			T::Fungibles::balance(T::BorrowAsset::get(), &Self::account_id())
		}

		/// Total outstanding debt (all borrowers, interest included).
		pub fn total_debt() -> u128 {
			BorrowIndex::<T>::get().saturating_mul_int(TotalDebtShares::<T>::get())
		}

		/// Outstanding debt of one account, interest included.
		pub fn debt_of(who: &T::AccountId) -> u128 {
			BorrowIndex::<T>::get().saturating_mul_int(DebtShares::<T>::get(who))
		}

		/// Value backing lender shares: cash + outstanding debt.
		pub fn pool_value() -> u128 {
			Self::cash().saturating_add(Self::total_debt())
		}

		fn price() -> Result<FixedU128, DispatchError> {
			CollateralPrice::<T>::get().ok_or_else(|| Error::<T>::NoPrice.into())
		}

		/// Collateral amount -> value in borrow-asset smallest units.
		fn collateral_value(amount: u128) -> Result<u128, DispatchError> {
			Ok(Self::price()?.saturating_mul_int(amount))
		}

		/// Borrow-asset amount -> debt shares at the current index (floor).
		fn to_debt_shares(amount: u128) -> Result<u128, DispatchError> {
			let inv = BorrowIndex::<T>::get()
				.reciprocal()
				.ok_or(Error::<T>::Overflow)?;
			Ok(inv.saturating_mul_int(amount))
		}

		fn permill_to_fixed(p: Permill) -> FixedU128 {
			FixedU128::from_rational(p.deconstruct() as u128, 1_000_000u128)
		}

		/// Lazily accrue borrow interest since the last state-changing call.
		/// rate_per_year = base + slope * utilization; simple interest within
		/// each accrual window, compounding across windows.
		pub fn accrue() {
			let now: u64 = pallet_timestamp::Pallet::<T>::get().saturated_into::<u64>();
			let last = LastAccrual::<T>::get();
			if last == 0 {
				LastAccrual::<T>::put(now);
				return;
			}
			if now <= last {
				return;
			}
			LastAccrual::<T>::put(now);

			let borrowed = Self::total_debt();
			if borrowed.is_zero() {
				return;
			}
			let util =
				FixedU128::from_rational(borrowed, borrowed.saturating_add(Self::cash()));
			let rate = Self::permill_to_fixed(T::BaseRatePerYear::get())
				.saturating_add(Self::permill_to_fixed(T::SlopePerYear::get()).saturating_mul(util));
			let factor =
				rate.saturating_mul(FixedU128::from_rational((now - last) as u128, YEAR_MILLIS));
			BorrowIndex::<T>::mutate(|idx| {
				*idx = idx.saturating_mul(FixedU128::one().saturating_add(factor));
			});
		}

		/// Health factor scaled by 1e18 (FixedU128 inner). Below 1e18 the
		/// position is liquidatable. Returns None if there is no debt.
		pub fn health_factor(who: &T::AccountId) -> Option<FixedU128> {
			let debt = Self::debt_of(who);
			if debt.is_zero() {
				return None;
			}
			let value = Self::price()
				.ok()?
				.saturating_mul_int(Collateral::<T>::get(who));
			let threshold = T::LiquidationThreshold::get().mul_floor(value);
			Some(FixedU128::from_rational(threshold, debt))
		}
	}
}
