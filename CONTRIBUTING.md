# Contributing

Thanks for helping build this lending layer. Ground rules:

## Workflow

- Fork, branch from `main`, open a PR. Small, focused PRs merge fastest.
- Every PR touching `pallets/` must include or update tests. PRs that change
  financial logic (interest, LTV, liquidation, share math) without test
  coverage of the changed math will not be reviewed.
- CI must pass: `cargo fmt --check`, `cargo clippy`, `cargo test`.
- Two maintainer approvals are required for changes to financial logic; one
  for docs/interface/tooling.

## Certify your work

We use the [Developer Certificate of Origin](https://developercertificate.org).
Sign off each commit (`git commit -s`). By signing off you certify the
contribution is your own work (or compatibly licensed) under Apache-2.0.
Do not submit code derived from proprietary or incompatibly-licensed
codebases.

## Security-sensitive code

This repo custodies (testnet) funds. Liquidation, oracle, and share-math
changes get extra scrutiny; expect reviewers to ask for invariant arguments,
not just passing tests. If your change fixes a vulnerability, do NOT open a
public PR — see [SECURITY.md](SECURITY.md).
