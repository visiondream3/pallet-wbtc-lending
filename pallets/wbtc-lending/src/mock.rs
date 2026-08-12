//! Mock runtime for pallet-wbtc-lending tests.

use crate as pallet_wbtc_lending;
use polkadot_sdk::*;

use frame_support::{
	derive_impl, parameter_types,
	traits::{fungibles::Mutate, AsEnsureOriginWithArg, ConstU128, ConstU32, ConstU64},
	PalletId,
};
use frame_system::{EnsureRoot, EnsureSigned};
use sp_runtime::{BuildStorage, Permill};

pub const ALICE: u64 = 1;
pub const BOB: u64 = 2;
pub const CHARLIE: u64 = 3;

pub const WBTC: u32 = 1; // 8 decimals
pub const USDC: u32 = 2; // 6 decimals

pub const SAT: u128 = 100_000_000; // 1 WBTC
pub const USD: u128 = 1_000_000; // 1 USDC

type Block = frame_system::mocking::MockBlock<Test>;

frame_support::construct_runtime!(
	pub enum Test {
		System: frame_system,
		Balances: pallet_balances,
		Assets: pallet_assets,
		Timestamp: pallet_timestamp,
		Lending: pallet_wbtc_lending,
	}
);

#[derive_impl(frame_system::config_preludes::TestDefaultConfig)]
impl frame_system::Config for Test {
	type Block = Block;
	type AccountData = pallet_balances::AccountData<u128>;
}

#[derive_impl(pallet_balances::config_preludes::TestDefaultConfig)]
impl pallet_balances::Config for Test {
	type Balance = u128;
	type AccountStore = System;
	type ExistentialDeposit = ConstU128<1>;
}

impl pallet_timestamp::Config for Test {
	type Moment = u64;
	type OnTimestampSet = ();
	type MinimumPeriod = ConstU64<1>;
	type WeightInfo = ();
}

impl pallet_assets::Config for Test {
	type RuntimeEvent = RuntimeEvent;
	type Balance = u128;
	type AssetId = u32;
	type AssetIdParameter = codec::Compact<u32>;
	type Currency = Balances;
	type CreateOrigin = AsEnsureOriginWithArg<EnsureSigned<u64>>;
	type ForceOrigin = EnsureRoot<u64>;
	type AssetDeposit = ConstU128<1>;
	type AssetAccountDeposit = ConstU128<1>;
	type MetadataDepositBase = ConstU128<1>;
	type MetadataDepositPerByte = ConstU128<1>;
	type ApprovalDeposit = ConstU128<1>;
	type StringLimit = ConstU32<50>;
	type Freezer = ();
	type Extra = ();
	type CallbackHandle = ();
	type RemoveItemsLimit = ConstU32<100>;
	type WeightInfo = ();
	// NOTE: some newer polkadot-sdk releases add `type Holder = ();` here.
	#[cfg(feature = "runtime-benchmarks")]
	type BenchmarkHelper = ();
}

parameter_types! {
	pub const LendingPalletId: PalletId = PalletId(*b"btc/lend");
	pub const MaxLtv: Permill = Permill::from_percent(60);
	pub const LiquidationThreshold: Permill = Permill::from_percent(75);
	pub const LiquidationPenalty: Permill = Permill::from_percent(8);
	pub const CloseFactor: Permill = Permill::from_percent(50);
	pub const BaseRatePerYear: Permill = Permill::from_percent(2);
	pub const SlopePerYear: Permill = Permill::from_percent(20);
	pub const WbtcId: u32 = WBTC;
	pub const UsdcId: u32 = USDC;
}

impl pallet_wbtc_lending::Config for Test {
	type RuntimeEvent = RuntimeEvent;
	type Fungibles = Assets;
	type PalletId = LendingPalletId;
	type CollateralAsset = WbtcId;
	type BorrowAsset = UsdcId;
	type OracleOrigin = EnsureRoot<u64>;
	type MaxLtv = MaxLtv;
	type LiquidationThreshold = LiquidationThreshold;
	type LiquidationPenalty = LiquidationPenalty;
	type CloseFactor = CloseFactor;
	type BaseRatePerYear = BaseRatePerYear;
	type SlopePerYear = SlopePerYear;
}

pub fn new_test_ext() -> sp_io::TestExternalities {
	let mut storage = frame_system::GenesisConfig::<Test>::default()
		.build_storage()
		.unwrap();
	pallet_balances::GenesisConfig::<Test> {
		balances: vec![(ALICE, 100 * USD), (BOB, 100 * USD), (CHARLIE, 100 * USD)],
		..Default::default()
	}
	.assimilate_storage(&mut storage)
	.unwrap();

	let mut ext = sp_io::TestExternalities::new(storage);
	ext.execute_with(|| {
		System::set_block_number(1);
		Timestamp::set_timestamp(1_000);

		// Create the bridged assets as sufficient so plain accounts can hold
		// them (mirrors Token Gateway registration on the testnet).
		Assets::force_create(RuntimeOrigin::root(), WBTC.into(), ALICE, true, 1).unwrap();
		Assets::force_create(RuntimeOrigin::root(), USDC.into(), ALICE, true, 1).unwrap();

		// Alice: 2 WBTC of collateral money. Bob: 200k USDC to lend.
		// Charlie: 100k USDC as liquidator inventory.
		Assets::mint_into(WBTC, &ALICE, 2 * SAT).unwrap();
		Assets::mint_into(USDC, &BOB, 200_000 * USD).unwrap();
		Assets::mint_into(USDC, &CHARLIE, 100_000 * USD).unwrap();
	});
	ext
}

/// Advance mock time by `ms` milliseconds.
pub fn advance_time(ms: u64) {
	let now = Timestamp::get();
	Timestamp::set_timestamp(now + ms);
}
