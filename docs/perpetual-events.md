# Perpetual events

A perpetual trade is one `PerpetualLedger`: a position with its increases,
reductions, settlements and close. This page lists the events that apply to it,
what each one changes, and which figure reports it. Amounts are in the
settlement asset.

## Contracts

| Contract | Settles in | `multiplier` is | P&L of `q` contracts from `a` to `b` |
|---|---|---|---|
| `LinearPerpetual` | the quote asset | units of the underlying | `q × multiplier × (b − a)` |
| `InversePerpetual` | the underlying | units of the quote asset | `q × multiplier × (1/a − 1/b)` |
| `QuantoPerpetual` | a third asset | units of the underlying | `q × multiplier × (b − a) × conversion_rate` |

The events are the same for all three. An inverse contract averages its entry and
settlement price harmonically. `explain_intraday_pnl`, `accrue_funding` and
`periodic_funding` read linear contracts only.

## Events that apply

| Event | `LedgerEvent` | Size | Cash | P&L line | Notes |
|---|---|---|---|---|---|
| Booking, increase, partial reduction, reversal | `trade` | changes | P&L of the size closed, less the fee | trading, fees | An increase averages into both the average entry and the settlement price |
| Liquidation | `liquidation` | reduces | P&L of the size closed, less fee and penalty | trading, fees | Refused if it does not reduce the size, or reverses it |
| Close | `close` | to zero | P&L of the whole size, less the fee | trading, fees | Nothing accrues after it |
| Transfer | `transfer` | changes | none | none | Unsettled P&L leaves with a size sent. A size received needs its average entry and settlement price |
| Settlement | `settlement` | none | accrued funding and P&L up to the settlement price | trading, funding | Moves the settlement price and not the average entry |
| Funding payment, stated by the venue | `funding` | none | the amount | funding | Not beside accrued funding. Refused while flat, so date funding owed at a close before it |
| Fee apart from a trade | `fee` | none | less the amount | fees | |
| Interest on borrowing | `borrowing` | none | less the amount | borrowing | Positive when paid |
| Cash paid in or withdrawn | `cash` | none | the amount | none | Shown as `cash_moved` |
| Other collateral moved | `collateral` | none | none | none | Shown as `collateral_moved`, at its value when moved |

Any event but `settlement` may carry a `settlement_price`. Accrued funding and
the P&L of the whole size held then settle at that price before the event
applies, as on a venue that settles whenever a size changes.

## Funding

| Rule | How to give it |
|---|---|
| Accrues continuously | Rates or an index, to `replay` |
| Paid at set times on the size held then | `periodic_funding`, and each payment as a `funding` event |

| Figure | Where |
|---|---|
| Settled history | `funding_history()` |
| Pending | `pending_funding` |
| Cumulative | `cumulative_funding()`, settled and pending together |
| Projection | `project_funding()`, in no balance |

Rates are decimals an hour, positive when a long position pays. Convergence,
the interest bound (the clamp some venues call dampening) and the caps are in
`FundingPolicy`.

## Events that do not apply

A perpetual has no expiry, exercise, coupon or fixing, and so no events for
them. A contract that a venue retires is closed with `close` at the venue's
final price. Margin calls are not worked out: record the cash or collateral
that moves.

## Reprocessing

Each event has an identifier. One delivered again is ignored, in the same replay
or a later one, and no balance changes. The same identifier with different
details is refused.

## From a venue's contract terms

`PerpetualDefinition` holds the terms by venue, risk universe, instrument and
effective time.

| Contract term | Argument |
|---|---|
| Underlying, quote and settlement asset | `underlying`, `quote`, `settlement` |
| Contract size and step | `multiplier`, `quantity_increment` |
| A quanto's fixed rate | `conversion_rate` |
| Price sources | `index_source`, `mark_source` |
| Collateral accepted, trading hours | `collateral`, `trading_calendar` |
| Funding payment times | `funding_interval_hours`, zero for continuous |
| Funding rate rule | `convergence_hours`, `interest_rate`, `interest_bound`, `min_rate`, `max_rate` |
| Terms the sources disagree on | `unresolved`, with each reading in `evidence` |

See [reconcile_perpetual_subaccount](../examples/python/workflows/reconcile_perpetual_subaccount.py)
and its [Rust twin](../examples/rust/examples/workflows/reconcile_perpetual_subaccount.rs).
