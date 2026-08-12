/**
 * TypeScript client for the WBTC lending pallet.
 *
 * Assumes the pallet is registered in the runtime as `WbtcLending`
 * (section name `wbtcLending` in the metadata). Adjust SECTION if you
 * register it under a different name in construct_runtime!.
 *
 * Units:
 * - WBTC amounts are in sats (8 decimals).
 * - Borrow-asset (USDC) amounts are in 6-decimal smallest units.
 * - Prices/indices are FixedU128: value * 10^18.
 */

import { ApiPromise, WsProvider } from "@polkadot/api";
import type { KeyringPair } from "@polkadot/keyring/types";
import { BN } from "@polkadot/util";

const SECTION = "wbtcLending";
const FIXED_ONE = 10n ** 18n;

export interface Position {
  /** Collateral in sats. */
  collateral: bigint;
  /** Current debt in borrow-asset units (shares * borrowIndex). */
  debt: bigint;
  /** Collateral value in borrow-asset units at the oracle price. */
  collateralValue: bigint;
  /** threshold*value/debt as a float; < 1 means liquidatable. null if no debt. */
  healthFactor: number | null;
}

export interface PoolStats {
  /** Un-borrowed liquidity in the pool. */
  cash: bigint;
  /** Outstanding debt across all borrowers. */
  totalDebt: bigint;
  /** cash + totalDebt: value backing lender shares. */
  poolValue: bigint;
  totalSupplyShares: bigint;
  borrowIndex: bigint;
  /** Oracle price (FixedU128 inner) or null if unset. */
  price: bigint | null;
}

export class LendingClient {
  constructor(
    private api: ApiPromise,
    /** Liquidation threshold as configured in the runtime, e.g. 0.75. */
    private liquidationThreshold = 0.75,
  ) {}

  static async connect(endpoint = "ws://127.0.0.1:9944"): Promise<LendingClient> {
    const api = await ApiPromise.create({ provider: new WsProvider(endpoint) });
    return new LendingClient(api);
  }

  // ---- transactions -------------------------------------------------------

  /** Lender: supply the borrow asset to the pool. */
  supply(signer: KeyringPair, amount: bigint) {
    return this.signAndSend(signer, this.tx().supply(new BN(amount.toString())));
  }

  /** Lender: redeem pool shares. */
  withdraw(signer: KeyringPair, shares: bigint) {
    return this.signAndSend(signer, this.tx().withdraw(new BN(shares.toString())));
  }

  /** Borrower: deposit WBTC collateral (sats). */
  depositCollateral(signer: KeyringPair, sats: bigint) {
    return this.signAndSend(signer, this.tx().depositCollateral(new BN(sats.toString())));
  }

  /** Borrower: withdraw free WBTC collateral (sats). */
  withdrawCollateral(signer: KeyringPair, sats: bigint) {
    return this.signAndSend(signer, this.tx().withdrawCollateral(new BN(sats.toString())));
  }

  /** Borrower: borrow against collateral. */
  borrow(signer: KeyringPair, amount: bigint) {
    return this.signAndSend(signer, this.tx().borrow(new BN(amount.toString())));
  }

  /** Borrower: repay debt (over-repay is capped on-chain). */
  repay(signer: KeyringPair, amount: bigint) {
    return this.signAndSend(signer, this.tx().repay(new BN(amount.toString())));
  }

  /** Keeper: liquidate an underwater position. */
  liquidate(signer: KeyringPair, borrower: string, repayAmount: bigint) {
    return this.signAndSend(
      signer,
      this.tx().liquidate(borrower, new BN(repayAmount.toString())),
    );
  }

  /** Testnet oracle: set price via sudo. `usdPerSat` in borrow units per sat. */
  setPriceSudo(sudoSigner: KeyringPair, usdPerSat: number) {
    const inner = BigInt(Math.round(usdPerSat * 1e6)) * (FIXED_ONE / 10n ** 6n);
    const call = this.tx().setPrice(new BN(inner.toString()));
    return this.signAndSend(sudoSigner, this.api.tx.sudo.sudo(call));
  }

  // ---- queries ------------------------------------------------------------

  async poolStats(): Promise<PoolStats> {
    const q = this.api.query[SECTION];
    const [totalDebtShares, totalSupplyShares, borrowIndexRaw, priceRaw] = await Promise.all([
      q.totalDebtShares(),
      q.totalSupplyShares(),
      q.borrowIndex(),
      q.collateralPrice(),
    ]);
    const borrowIndex = BigInt(borrowIndexRaw.toString());
    const totalDebt =
      (BigInt(totalDebtShares.toString()) * borrowIndex) / FIXED_ONE;
    const cash = await this.palletCash();
    const price = (priceRaw as any).isSome
      ? BigInt((priceRaw as any).unwrap().toString())
      : null;
    return {
      cash,
      totalDebt,
      poolValue: cash + totalDebt,
      totalSupplyShares: BigInt(totalSupplyShares.toString()),
      borrowIndex,
      price,
    };
  }

  async position(account: string): Promise<Position> {
    const q = this.api.query[SECTION];
    const [collateralRaw, debtSharesRaw, borrowIndexRaw, priceRaw] = await Promise.all([
      q.collateral(account),
      q.debtShares(account),
      q.borrowIndex(),
      q.collateralPrice(),
    ]);
    const collateral = BigInt(collateralRaw.toString());
    const borrowIndex = BigInt(borrowIndexRaw.toString());
    const debt = (BigInt(debtSharesRaw.toString()) * borrowIndex) / FIXED_ONE;
    const price = (priceRaw as any).isSome
      ? BigInt((priceRaw as any).unwrap().toString())
      : 0n;
    const collateralValue = (collateral * price) / FIXED_ONE;
    const healthFactor =
      debt === 0n
        ? null
        : (Number(collateralValue) * this.liquidationThreshold) / Number(debt);
    return { collateral, debt, collateralValue, healthFactor };
  }

  // ---- internals ----------------------------------------------------------

  private tx() {
    const section = this.api.tx[SECTION];
    if (!section) {
      throw new Error(
        `Runtime has no '${SECTION}' pallet — check construct_runtime! naming`,
      );
    }
    return section;
  }

  private async palletCash(): Promise<bigint> {
    // The pool account is PalletId("btc/lend").into_account_truncating().
    // Query its borrow-asset balance via pallet-assets. Asset id must match
    // the runtime's BorrowAsset config; override via env if different.
    const assetId = process.env.BORROW_ASSET_ID ?? "2";
    const poolAccount = process.env.LENDING_POOL_ACCOUNT;
    if (!poolAccount) return 0n; // set LENDING_POOL_ACCOUNT to enable
    const acc: any = await this.api.query.assets.account(assetId, poolAccount);
    return acc.isSome ? BigInt(acc.unwrap().balance.toString()) : 0n;
  }

  private signAndSend(signer: KeyringPair, tx: any): Promise<void> {
    return new Promise((resolve, reject) => {
      tx.signAndSend(signer, ({ status, dispatchError }: any) => {
        if (dispatchError) {
          if (dispatchError.isModule) {
            const decoded = this.api.registry.findMetaError(dispatchError.asModule);
            reject(new Error(`${decoded.section}.${decoded.name}: ${decoded.docs.join(" ")}`));
          } else {
            reject(new Error(dispatchError.toString()));
          }
        } else if (status.isInBlock) {
          resolve();
        }
      }).catch(reject);
    });
  }
}
