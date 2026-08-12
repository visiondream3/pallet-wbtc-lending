# WBTC Lending Pallet

Overcollateralized BTC-backed loans for a Substrate testnet: bridged **WBTC**
(via the [Hyperbridge](https://hyperbridge.network) Token Gateway) as
collateral, a pooled borrow asset (e.g. bridged USDC) supplied by lenders.

> **TESTNET SCAFFOLD.** Placeholder weights, root-posted oracle price, no
> reserve factor, not audited. Do not deploy on a value-bearing network.

## Layout

- `pallets/wbtc-lending` — FRAME pallet: supply/withdraw (lenders),
  deposit/withdraw collateral, borrow/repay, keeper liquidations,
  utilization-based interest accrued lazily against a borrow index.
- `interface/` — TypeScript client (`@polkadot/api`) plus an end-to-end demo
  script.

## Design summary

| Parameter | Meaning | Suggested testnet value |
|---|---|---|
| `MaxLtv` | max debt/collateral-value at borrow time | 60% |
| `LiquidationThreshold` | debt/value ratio above which liquidation opens | 75% |
| `LiquidationPenalty` | liquidator bonus on seized collateral | 8% |
| `CloseFactor` | max share of debt repaid per liquidation | 50% |
| `BaseRatePerYear` | borrow rate at 0% utilization | 2% |
| `SlopePerYear` | extra rate at 100% utilization | 20% |

Interest: `rate = base + slope * utilization`, accrued lazily on every
state-changing call via a cumulative `BorrowIndex` (debt tracked as shares).
Lender shares appreciate against `cash + total_debt`, so borrower interest
flows to suppliers.

Price oracle: `set_price` gated by `OracleOrigin` (root on testnet). The price
is **borrow-asset smallest units per collateral smallest unit** as a
`FixedU128` — e.g. WBTC(8dp)/USDC(6dp) at BTC=$60k → `FixedU128::from(600)`.
Replace with the validator-median oracle before any real deployment.

## Runtime integration

1. Add the pallet to the runtime `Cargo.toml` (re-pin `polkadot-sdk` in the
   workspace `Cargo.toml` to the exact release your runtime/Hyperbridge
   integration uses — that is the only version knob).
2. Wire the config:

```rust
parameter_types! {
    pub const LendingPalletId: PalletId = PalletId(*b"btc/lend");
    pub const MaxLtv: Permill = Permill::from_percent(60);
    pub const LiquidationThreshold: Permill = Permill::from_percent(75);
    pub const LiquidationPenalty: Permill = Permill::from_percent(8);
    pub const CloseFactor: Permill = Permill::from_percent(50);
    pub const BaseRatePerYear: Permill = Permill::from_percent(2);
    pub const SlopePerYear: Permill = Permill::from_percent(20);
    // Asset ids as registered by the Token Gateway on your testnet. If your
    // gateway instance uses H256 ids, these become `Get<H256>` — the pallet
    // is generic over the asset id type.
    pub const WbtcAssetId: u32 = /* bridged WBTC id */;
    pub const UsdcAssetId: u32 = /* bridged USDC id */;
}

impl pallet_wbtc_lending::Config for Runtime {
    type RuntimeEvent = RuntimeEvent;
    type Fungibles = Assets;            // same instance Token Gateway mints into
    type PalletId = LendingPalletId;
    type CollateralAsset = WbtcAssetId;
    type BorrowAsset = UsdcAssetId;
    type OracleOrigin = EnsureRoot<AccountId>;
    type MaxLtv = MaxLtv;
    type LiquidationThreshold = LiquidationThreshold;
    type LiquidationPenalty = LiquidationPenalty;
    type CloseFactor = CloseFactor;
    type BaseRatePerYear = BaseRatePerYear;
    type SlopePerYear = SlopePerYear;
}
```

3. `construct_runtime!`: add `WbtcLending: pallet_wbtc_lending,` (the TS
   client assumes the section name `wbtcLending`).

Requires `pallet_timestamp` in the runtime (it will be there already) and
u128 balances on the assets instance.

## Tests

```bash
cargo test -p pallet-wbtc-lending
```

Covers: supply/withdraw roundtrip, LTV enforcement on borrow and collateral
withdrawal, interest accrual at known utilization, full repay clearing the
position, close-factor caps, and liquidation seizure math with penalty.

## Interface

```bash
cd interface && npm install
NODE_WS=ws://127.0.0.1:9944 npm run demo
```

`LendingClient` wraps all extrinsics plus `position(account)` (collateral,
debt, health factor) and `poolStats()`. For pool cash queries set
`LENDING_POOL_ACCOUNT` to the SS58 of the pallet account
(`PalletId(*b"btc/lend")` derived).

## Roadmap to production (not in this scaffold)

- Validator-median oracle replacing `set_price`
- Benchmarked weights, reserve factor for the insurance fund
- Liquidation routing into the chain's order book
- Direct Hyperbridge hook: bridge-in WBTC straight into collateral
  (`OnAssetReceived` from the Token Gateway)
- Audit before any value-bearing deployment
