### Added

- `IntradayFixings.at` selects the latest observation published by a UTC
  cutoff for a requested sample. It preserves corrections and provenance,
  with optional age limits and gaps on a continuous calendar.
- `products.PerpetualDefinition` holds what a venue stated about a perpetual, by
  risk universe and effective time, and `products.PerpetualDefinitions` finds the
  version in force. A time with no version, a term left out and a term the
  sources disagree on are refused, with each reading kept as
  `products.TermEvidence`.

- `risk.value_perpetual` reads a `risk.PerpetualLedger` at index, spot, last, mid,
  impact, mark, settlement and theoretical prices, each its own input. It gives
  the mark and fair basis, mark-to-market P&L and funding sensitivity.

- `risk.PerpetualLedger` gives its funding history, cumulative funding and a
  projection that is in no balance, and takes borrowing interest and collateral
  movements as events.

- `risk.attribute_perpetual` splits what a trade earned between two of its ledgers
  into trading, funding, fees and borrowing. `risk.reconcile_subaccount` compares
  the trades of a subaccount with its venue's statement and keeps the trades.

- `products.InversePerpetual` pays in its underlying and `products.QuantoPerpetual`
  in a third asset at a fixed rate. `risk.PerpetualLedger` and the readings of it
  take both. `risk.explain_intraday_pnl`, `risk.accrue_funding` and
  `risk.periodic_funding` still read linear perpetuals only.

- `products.OptionPackage` builds straddles, strangles, verticals, calendars,
  butterflies, condors, risk reversals, covered calls, protective puts and
  synthetic futures from `products.PackageLeg`s, each a listed option, spot pair
  or linear perpetual with a signed quantity. A package is worth the sum of its
  legs, and may hold options on several underlyings.

- `risk.replay_delta_hedge` replays a package and one perpetual hedge per
  underlying from inception through expiry, from the caller's marks, trades and
  rates. It splits the P&L into delta, gamma, theta, volatility, financing,
  funding, execution and a residual, reports the margin before and after each
  hedge trade, and refuses a hedge that is not closed once at expiry. Margin is
  the caller's rate on the hedge's notional, with no offset against the options.

- `products.ListedOption.delta` gives the slope of `model_price` in the forward.

- `risk.portfolio_margin` gives the initial and maintenance margin of options,
  perpetuals and collateral held together, under rules the caller states. It
  shocks spot and volatility jointly, by expiry, and names the worst loss
  among the scenarios, a skew loss and a forward loss. Positions on one
  underlying offset one another, and the report has the offset, each
  position's part in the worst loss and how concentrated the risk is. Low
  confidence in a price feed and a cash asset below its peg add to initial
  margin only. Up and down volatility shocks each have a floor of their own.
  Open orders and liquidation are not covered.

- `risk.stress_margin_account` and `risk.closeout_cost` stress the same account
  under the caller's own joint moves and trading costs. They are not part of
  the margin.

- `risk.standard_margin` gives the initial and maintenance margin of an account
  whose positions are each charged on their own, with offsets only between
  options of one expiry. The account's `risk.MarginManager`, found in its
  `risk.RiskUniverse`, settles the markets it may hold and the collateral that
  counts. The report explains every contribution, and has the reserve for open
  orders, the funds, leverage and perpetual sizes left. Charges for low
  confidence in a feed and for a cash asset below its peg have rows of their own
  and add to initial margin only. The caller states the rules. Settled expiries,
  orders for collateral and liquidation are not covered.

- Volatility surfaces for options that expire at a UTC time.
  `vols.calibrate_listed_vols` fits raw SVI to each expiry and SSVI to all of
  them from volatilities or premiums, and reports both fits, each quote's error
  and the quotes it set aside. `vols.ListedVolSurface` keeps each expiry's
  forward, discount factor, time and quote convention. It reads volatility by
  strike or delta, risk reversals, butterflies and the at-the-money term
  structure, between and beyond listed expiries, and reports butterfly, wing
  and calendar arbitrage.

- `ListedVolSurface.with_spot_shock` moves spot with the smile held by strike or
  by delta. `ListedVolSurface.greeks` gives a `products.ListedOption`'s value,
  delta, gamma, vega and theta at any time up to expiry under either, and
  `option_market` gives the `risk.OptionMarket` that `risk.explain_intraday_pnl`
  takes. Inverse and coin-settled options, and settlement on an average price,
  are not covered.

- In Rust, `OvernightCoupon` has a public `whole` field, the first start and
  last end of an unbroken run of observations. Code that writes the struct out
  must set it. `Product` has `model_nodes`, with a default.

- `BasketOption` and `products.basket_option` price signed baskets, best-of,
  worst-of, spreads, exchanges and two-asset correlation calls and puts.
  All prices fix together in the payout currency. Spot and discount risk
  use the market. Flat yields, volatilities and correlations are inputs
  to the constructor. General baskets and spreads use fixed-seed simulation.

- `products.CryptoOption` and `risk.CryptoOptionLedger` book BTC and ETH
  options on USD indices. Premium, fees and expiry cash have separate rows.
  Repeating an event with the same id and terms leaves balances unchanged.

### Changed

- Risk on a book of callable bonds, Bermudans, callable swaps or loans, lattice
  convertibles or finite-pool tranches is shared out by how much each trade
  costs, not by the count of trades. It uses more cores and far less memory:
  recordings held at once stay near 1 GiB unless one trade alone needs more.
  **The last digits of the risk of such a book can change**; values do not.

- `Book.npv` uses threads from 2,048 swaps, or fewer trades where they are
  costlier. `npv_by_trade`, `carry_roll` and `carry_roll_by_trade` use threads
  too. Results are the same to the bit on any number of threads.

- Credit bump risk reprices only the trades that read the bumped curve, joint
  calibration takes each trade's risk from one pass, and several bonds read
  from one market share it.

- Building overnight swaps, calibrating overnight curves, by-trade reports and
  bond yields take less time.

- `MarketContext.under`, `with_bond_quote`, pickling, `Records.to_csv` and bond
  readings let other Python threads run.

- **Saved state is format 27.** State saved by an earlier build is refused, as
  the message says; rebuild it from the inputs.

- **A missing print the index published is refused, not priced off the
  curve.** An index level a product reads (year-on-year and zero-coupon
  inflation, linkers, and the street and ANBIMA quotes) is refused with
  `MissingMarketInputError` (`kind` `fixing`, `key` `INDEX@MONTH`) naming the
  index and month when the fixing store lacks a first-of-month print that the
  index published, before the store's latest print or before the curve's first
  node. Pricing calls on an incomplete store
  that returned a number now raise.

- In Rust, `PerpetualLedger::contract` returns a `PerpetualContract`.

- `risk.PerpetualLedger.replay` refuses a stated funding amount while no size is
  held, so none is paid after a close.
