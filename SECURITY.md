# Security Policy

This is testnet software; it still handles pooled funds and will inform the
mainnet design, so we treat vulnerabilities seriously.

- **Do not open public issues or PRs for vulnerabilities.**
- Report privately to: security@ (to be replaced with the foundation's
  security contact before the repo goes public).
- Include reproduction steps and impact. We aim to acknowledge within 72h.
- Coordinated disclosure: we ask for 90 days or until a fix ships, whichever
  is sooner. Good-faith researchers will be credited.

Out of scope for now: economic parameter tuning (LTV/rates), testnet spam.
In scope: fund loss or freezing, share-math manipulation, interest-index
manipulation, liquidation griefing, oracle-decimals mismatches.
