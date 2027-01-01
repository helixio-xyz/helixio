# Changelog

## Unreleased

Entries wait in [changelog.d](changelog.d), one file per pull request.
`python tools/changelog/changelog.py show` prints them as they will read here.

## 0.3.0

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
  take both.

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

- `Instrument.exercise_probabilities` reports when a Bermudan swaption, or a
  callable swap's cancellation right, is first exercised on the Hull–White
  lattice: first-exercise, conditional, surviving and never-exercised
  probabilities under the risk-neutral measure, the deciding side, and the
  value of one unit paid on first exercise. `Instrument.exercise_boundaries`
  reports the critical short rates and whether a date exercises at all, no or
  disconnected rates. Prices and risk are unchanged.

- `Instrument.grid_prices` prices European, American, Bermudan, barrier
  and exchange options across grids, with stability warnings and optional
  errors and observed convergence orders against a reference premium.

- `risk.account_margin` margins a `Subaccount` by the manager and rules in force
  for it on a date, standard or portfolio as that manager says. The result has
  the funds left, one set of contributions for both methods, the breach boundary,
  a partial closeout and `stress`, which shows spot, volatility, collateral, feed
  confidence and liquidity one at a time and together.
  `risk.resolve_subaccount_manager` gives the manager alone.

- `risk.compare_margins` explains why two accounts' margins differ, and
  `risk.compare_to_snapshot` why one differs from figures stated at the same time.
  The rows sum to the whole difference.

- `risk.impact_prices` averages the fill of a notional across an `risk.OrderBook` built from `risk.BookLevel`s. The notional is `risk.ImpactNotional.quote(amount, multiplier=...)`, where each contract is `multiplier` units of the underlying, or `risk.ImpactNotional.contracts(size)`. A side that cannot fill the whole notional is refused, naming the side, what it holds and what was asked.

- `risk.reconstruct_mark` rebuilds a perpetual's mark as spot plus the time-weighted premium of perp less spot over a window, held within a band around spot. `risk.MarkProfile` names the perp price the observations hold; the library does not choose one. Uneven intervals are weighted by how long each observation held. A window with no observation in force at its start is refused. With `max_gap` set, an observation that stood longer than that before the next one, or before the mark time, is refused too, and the error names both ends of the gap.

- `risk.reconcile_marks` compares rebuilt marks with a timestamped reference series, one row per reference time. A time with no rebuildable mark carries its reason.

- `risk.PositionActivity` takes an `InversePerpetual` or a `QuantoPerpetual` as its contract, and `risk.explain_intraday_pnl` explains its P&L in the contract's settlement asset. An inverse perpetual's value is minus its notional, so its P&L is the fall in that notional.

- `risk.accrue_funding` and `risk.periodic_funding` accept an inverse or quanto perpetual: an inverse is charged on the reciprocal price, and a quanto pays in its settlement asset at its fixed conversion rate.

- `SettlementWindow` prices cash BTC and ETH options during spot averaging, reports forward Greeks and reconciles the reconstructed TWAP to the official settlement index.

- `risk.liquidation_boundary` finds where maintenance margin is breached as
  spot, volatility and collateral move, under standard or portfolio margin. It
  gives a single threshold only where one factor alone moves the margin and the
  breach is crossed once. Otherwise it says why not and gives a surface of the
  spot moves at which coverage changes.

- `risk.partial_closeout` closes part of the options and perpetuals named, net of
  slippage and fees, margins what is left and says whether coverage is restored.
  `risk.shock_margin_account` moves an account's prices first.

- `risk.swap_credit_adjustments` reports the clean NPV, CVA, DVA and adjusted
  NPV of one standalone, uncollateralised fixed-for-floating swap, with a row
  per default interval. Exposure at each fixed-leg boundary is a payer or
  receiver swaption on the coupons left, struck at the contractual rate. The
  result states its curves, recoveries, default convention and limitations.
  Margined and netted requests are refused, and the clean NPV of a book does
  not change.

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

- `products.OptionPackage` and the strategies built on it refuse an inverse or quanto perpetual leg with `ValueError`, since a package values a leg as size times price.

- Calibrating a curve to overnight swaps and reading a par ladder on a book of
  them are faster. Every price, curve and risk number is the same to the last
  bit.

### Fixed

- `InversePerpetual` and `FundingIndex` docstrings now state the currency exposure of an open inverse position and the units of a funding index, matching the Rust documentation. No behaviour changes.

## 0.2.3

### Added

- Funding of linear perpetuals, under rules the caller states.
  `risk.FundingPolicy` turns a premium into an hourly rate, with a bounded
  interest part and caps, and `risk.funding_premium` reads the premium from
  impact prices. `risk.accrue_funding` accrues a position's funding while its
  size and the rate change, from rates or a cumulative index, and carries what
  is unpaid from one window to the next. `risk.periodic_funding` pays on the
  size held at each payment time instead. Both give payments that
  `risk.explain_intraday_pnl` takes.
- `risk.PerpetualLedger` replays a perpetual's trades, transfers, settlements,
  liquidations, cash movements and fees into its cash, accrued funding and
  size. It keeps the average entry apart from the price last settled at, and
  ignores an event delivered twice. `risk.LedgerEvent` makes the events.
- `risk.FundingPayment` has `time` and `amount`.

## 0.2.2

The same code as 0.2.1. PyPI has wheels only for both versions. The 0.2.2 source
archive is attached to its GitHub release.

## 0.2.1

### Added

- `risk.explain_intraday_pnl` explains the P&L of linear perpetuals, spot
  holdings and cash-settled options between two UTC times when positions change in between. It takes
  marks, fills, transfers, funding and settlements from the caller and splits the total into
  the opening position's move, each fill's edge and move since, transfers,
  funding, fees and a residual, with realised and unrealised P&L at average
  cost beside them. A transfer adds no P&L when it happens, and a fee can be
  paid in the asset bought or charged apart from any fill. `products.LinearPerpetual`, `products.SpotPair`
  and `products.ListedOption` hold the contracts, for any underlying. Inverse and
  quanto contracts, and interest on borrowed assets are not covered. The date-based
  `explain_pnl` is unchanged.
- `products.ListedOption` expires at a UTC time and not on a date, so it keeps
  its value through its last day and then settles once, by a
  `risk.OptionSettlement`. Given a `risk.OptionMarket` at both ends,
  `IntradayPnl.option_records` splits the opening size's move into theta, delta,
  gamma, vega, volga, cross effects, discounting and higher orders of a European
  Black-76 value, with the change in mark less model beside them. Early exercise
  and physical delivery are not covered.
- A Windows ARM64 wheel.

### Fixed

- `explain_pnl` across days and `carry_roll` left out cash from every product
  without a cashflow table: callable, ex-dividend and credit-tagged bonds,
  capped floaters, credit-linked notes, asset swaps, caps, FX forwards and
  swaps, and options reaching expiry. A coupon or settlement inside the window
  showed as a loss of the same size. **Totals from 0.2.0 for these products can
  be wrong whenever a payment, settlement or expiry fell inside the window;
  rerun them.** Values and risk were not affected.
- Where a product settles inside the window for an amount the markets do not
  determine, both now refuse and name the trade instead of counting nothing:
  an equity total return swap over a reset, a repack note over a payment, a
  Bermudan swaption's last exercise date, and the expiry of a CDS option, a
  float-float swaption, an average-rate FX option or a barrier option. An
  explain past an option's expiry asks the data source for that day's fixing.
- `carry_roll` refused a book reading an FX spot, credit curve, FX vol surface,
  equity spot, future price or bond spread pinned by hand, as a gap its source
  left. They are now held at today's values, as documented, and `held()` also
  lists FX spots and bond spreads. One pinned over a fetched value is the one
  held. An input nothing provides is still refused.
- `carry_roll` read a held FX spot at the horizon as settling on today's spot
  date. It now settles its spot lag after the horizon, which moves the carry
  and roll of a book converting or trading currencies by a few days' rate
  difference.
- A credit curve pinned without a recovery raised a plain `PricingError` saying
  the product does not support `npv`. It now raises `MissingMarketInputError`
  with `kind` `"recovery"`, the curve as `key` and the trade; in Rust,
  `PricingError::MissingRecovery`. It is still a `PricingError` in Python.

## 0.2.0

First public release of Helixio for Rust and Python. See the [release notes](.github/release-notes.md) for installation and saved-state compatibility.
