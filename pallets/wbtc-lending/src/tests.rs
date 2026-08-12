//! Tests for pallet-wbtc-lending.

use crate::{mock::*, Collateral, DebtShares, Error};
use polkadot_sdk::*;

use frame_support::{
	assert_noop, assert_ok,
	traits::fungibles::Inspect,
};
use sp_runtime::{FixedPointNumber, FixedU128};

/// BTC = $60,000 => 60_000 * 10^6 USDC-units per 10^8 sats = 600 per sat.
fn set_btc_price(usd_per_sat: u128) {
	assert_ok!(Lending::set_price(
		RuntimeOrigin::root(),
		FixedU128::saturating_from_integer(usd_per_sat)
	));
}

const YEAR_MS: u64 = 31_536_000_000;

#[test]
fn supply_and_withdraw_roundtrip() {
	new_test_ext().execute_with(|| {
		assert_ok!(Lending::supply(RuntimeOrigin::signed(BOB), 100_000 * USD));
		assert_eq!(Assets::balance(USDC, &BOB), 100_000 * USD);
		assert_eq!(Lending::cash(), 100_000 * USD);

		assert_ok!(Lending::withdraw(RuntimeOrigin::signed(BOB), 100_000 * USD));
		assert_eq!(Assets::balance(USDC, &BOB), 200_000 * USD);
		assert_eq!(Lending::cash(), 0);
	});
}

#[test]
fn borrow_requires_price() {
	new_test_ext().execute_with(|| {
		assert_ok!(Lending::supply(RuntimeOrigin::signed(BOB), 100_000 * USD));
		assert_ok!(Lending::deposit_collateral(RuntimeOrigin::signed(ALICE), SAT));
		assert_noop!(
			Lending::borrow(RuntimeOrigin::signed(ALICE), 1_000 * USD),
			Error::<Test>::NoPrice
		);
	});
}

#[test]
fn borrow_respects_max_ltv() {
	new_test_ext().execute_with(|| {
		set_btc_price(600);
		assert_ok!(Lending::supply(RuntimeOrigin::signed(BOB), 100_000 * USD));
		assert_ok!(Lending::deposit_collateral(RuntimeOrigin::signed(ALICE), SAT));

		// Collateral value $60k, MaxLtv 60% => max borrow $36k.
		assert_noop!(
			Lending::borrow(RuntimeOrigin::signed(ALICE), 36_000 * USD + 1),
			Error::<Test>::ExceedsMaxLtv
		);
		assert_ok!(Lending::borrow(RuntimeOrigin::signed(ALICE), 36_000 * USD));
		assert_eq!(Assets::balance(USDC, &ALICE), 36_000 * USD);
		assert_eq!(Lending::debt_of(&ALICE), 36_000 * USD);
	});
}

#[test]
fn interest_accrues_with_utilization() {
	new_test_ext().execute_with(|| {
		set_btc_price(600);
		assert_ok!(Lending::supply(RuntimeOrigin::signed(BOB), 100_000 * USD));
		assert_ok!(Lending::deposit_collateral(RuntimeOrigin::signed(ALICE), SAT));
		assert_ok!(Lending::borrow(RuntimeOrigin::signed(ALICE), 36_000 * USD));

		// util = 36k / 100k = 0.36; rate = 2% + 20% * 0.36 = 9.2%/yr.
		advance_time(YEAR_MS);
		Lending::accrue();

		// Simple interest over one window: debt = 36_000 * 1.092 = 39_312.
		assert_eq!(Lending::debt_of(&ALICE), 39_312 * USD);
		// Lender pool value grew by the same interest.
		assert_eq!(Lending::pool_value(), 100_000 * USD + 3_312 * USD);
	});
}

#[test]
fn full_repay_clears_position() {
	new_test_ext().execute_with(|| {
		set_btc_price(600);
		assert_ok!(Lending::supply(RuntimeOrigin::signed(BOB), 100_000 * USD));
		assert_ok!(Lending::deposit_collateral(RuntimeOrigin::signed(ALICE), SAT));
		assert_ok!(Lending::borrow(RuntimeOrigin::signed(ALICE), 36_000 * USD));

		// Over-repay is capped at the outstanding debt.
		assert_ok!(Lending::repay(RuntimeOrigin::signed(ALICE), 50_000 * USD));
		assert_eq!(Lending::debt_of(&ALICE), 0);
		assert_eq!(DebtShares::<Test>::get(ALICE), 0);
		assert_eq!(Assets::balance(USDC, &ALICE), 0);

		// Collateral is free again.
		assert_ok!(Lending::withdraw_collateral(RuntimeOrigin::signed(ALICE), SAT));
		assert_eq!(Assets::balance(WBTC, &ALICE), 2 * SAT);
	});
}

#[test]
fn collateral_withdrawal_guarded_by_ltv() {
	new_test_ext().execute_with(|| {
		set_btc_price(600);
		assert_ok!(Lending::supply(RuntimeOrigin::signed(BOB), 100_000 * USD));
		assert_ok!(Lending::deposit_collateral(RuntimeOrigin::signed(ALICE), SAT));
		assert_ok!(Lending::borrow(RuntimeOrigin::signed(ALICE), 36_000 * USD));

		// At exactly max LTV, withdrawing any collateral must fail.
		assert_noop!(
			Lending::withdraw_collateral(RuntimeOrigin::signed(ALICE), 1),
			Error::<Test>::ExceedsMaxLtv
		);
	});
}

#[test]
fn healthy_position_cannot_be_liquidated() {
	new_test_ext().execute_with(|| {
		set_btc_price(600);
		assert_ok!(Lending::supply(RuntimeOrigin::signed(BOB), 100_000 * USD));
		assert_ok!(Lending::deposit_collateral(RuntimeOrigin::signed(ALICE), SAT));
		assert_ok!(Lending::borrow(RuntimeOrigin::signed(ALICE), 36_000 * USD));

		assert_noop!(
			Lending::liquidate(RuntimeOrigin::signed(CHARLIE), ALICE, 18_000 * USD),
			Error::<Test>::NotLiquidatable
		);
	});
}

#[test]
fn liquidation_seizes_collateral_with_penalty() {
	new_test_ext().execute_with(|| {
		set_btc_price(600);
		assert_ok!(Lending::supply(RuntimeOrigin::signed(BOB), 100_000 * USD));
		assert_ok!(Lending::deposit_collateral(RuntimeOrigin::signed(ALICE), SAT));
		assert_ok!(Lending::borrow(RuntimeOrigin::signed(ALICE), 36_000 * USD));

		// BTC drops to $40k: value $40k, threshold 75% => $30k < $36k debt.
		set_btc_price(400);

		// Close factor 50% caps the repay at $18k.
		assert_noop!(
			Lending::liquidate(RuntimeOrigin::signed(CHARLIE), ALICE, 18_000 * USD + 1),
			Error::<Test>::ExceedsCloseFactor
		);

		assert_ok!(Lending::liquidate(RuntimeOrigin::signed(CHARLIE), ALICE, 18_000 * USD));

		// Seized = 18_000e6 * 1.08 / 400 = 48_600_000 sats (0.486 WBTC).
		assert_eq!(Assets::balance(WBTC, &CHARLIE), 48_600_000);
		assert_eq!(Collateral::<Test>::get(ALICE), SAT - 48_600_000);
		assert_eq!(Lending::debt_of(&ALICE), 18_000 * USD);
		assert_eq!(Assets::balance(USDC, &CHARLIE), 82_000 * USD);
	});
}
