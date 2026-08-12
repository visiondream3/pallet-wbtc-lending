/**
 * End-to-end demo against a local/testnet node with sudo (Alice).
 *
 * Flow: set price -> Bob supplies USDC -> Alice deposits WBTC and borrows
 * -> print positions. Assumes both assets already exist (bridged via the
 * Hyperbridge Token Gateway on the real testnet; force-created locally).
 */

import { Keyring } from "@polkadot/api";
import { cryptoWaitReady } from "@polkadot/util-crypto";
import { LendingClient } from "./lending.js";

const SATS = 10n ** 8n;
const USD = 10n ** 6n;

async function main() {
  await cryptoWaitReady();
  const keyring = new Keyring({ type: "sr25519" });
  const alice = keyring.addFromUri("//Alice");
  const bob = keyring.addFromUri("//Bob");

  const client = await LendingClient.connect(
    process.env.NODE_WS ?? "ws://127.0.0.1:9944",
  );

  console.log("Setting BTC price to $60,000 (600 USDC-units/sat)...");
  await client.setPriceSudo(alice, 600);

  console.log("Bob supplies 100,000 USDC...");
  await client.supply(bob, 100_000n * USD);

  console.log("Alice deposits 1 WBTC and borrows 30,000 USDC...");
  await client.depositCollateral(alice, 1n * SATS);
  await client.borrow(alice, 30_000n * USD);

  console.log("Alice position:", await client.position(alice.address));
  console.log("Pool stats:", await client.poolStats());

  process.exit(0);
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
