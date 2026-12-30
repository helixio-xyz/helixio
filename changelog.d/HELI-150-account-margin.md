### Added

- `risk.account_margin` margins a `Subaccount` by the manager and rules in force
  for it on a date, standard or portfolio as that manager says. The result has
  the funds left, one set of contributions for both methods, the breach boundary,
  a partial closeout and `stress`, which shows spot, volatility, collateral, feed
  confidence and liquidity one at a time and together.
  `risk.resolve_subaccount_manager` gives the manager alone.
- `risk.compare_margins` explains why two accounts' margins differ, and
  `risk.compare_to_snapshot` why one differs from figures stated at the same time.
  The rows sum to the whole difference.
