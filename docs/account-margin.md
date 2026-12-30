# Account margin

`risk.account_margin` margins one subaccount at one time. It finds the manager in
force, margins the account the way that manager does, and reports standard and
portfolio margin in the same rows. The caller supplies every rule and snapshot.

## Which manager and rules apply

A `ManagerAssignment` gives a subaccount its manager and a `MarginRulebook` holds
the universes and rules. Each applies from its `effective` time, that instant
included, until a later one does. Two that take effect at the same time are
refused.

| The manager has | It margins by |
|---|---|
| `StandardMarginRules` in its `MarginManager` | `standard_margin` |
| `PortfolioManagerRules` with its id, and no standard rules | `portfolio_margin` |

One with both or neither is refused.

## What is read differently

| Holding | Standard | Portfolio |
|---|---|---|
| Open orders | Reserved for, in `available_funds()` | Refused: leave them out |
| Collateral the manager does not list | Worth nothing | Worth nothing |
| Collateral that `tracks` an underlying | Takes its haircut | Takes its haircut and the underlying's shocks, and offsets its positions |
| Two lines of one perpetual | Net | Each charged on its size: give one line to net them |

## Rows

Rows of kind `value` sum to the account's value, and all rows sum to the margin.

| Item | Kind | Method | What it is |
|---|---|---|---|
| `cash`, `collateral_value`, `option_value`, `perpetual_pnl` | value | both | What is held, in full |
| `collateral_haircut` | requirement | both | The part of collateral not credited |
| `perpetual`, `short_option` | requirement | both | The charge on size |
| `long_option_not_credited` | requirement | standard | The value of long options, which earns nothing |
| `expiry_offset` | requirement | standard | What an expiry's charges exceed its largest loss by, given back |
| `worst_loss` | requirement | portfolio | Each position's P&L in its bucket's worst shock, times the loss factor |
| `low_confidence`, `depeg` | requirement | both | Initial margin only |

## Comparisons

`compare_margins(base, other)` matches rows by market, item and position label.
`compare_to_snapshot(margin, snapshot)` is as fine as the snapshot's figures, and
puts the rest in `not_itemised`. Differences are the other less the base, or the
model less the snapshot. A snapshot has to be of the same subaccount, time and
cash asset. Its figures are addends to margin, so a charge is negative.

## Stresses

`AccountMargin.stress` margins the account again after each move alone and after
all of them. `interaction` is what they do only together. `liquidity` is the cost
of closing every option and perpetual, which neither method requires.
`liquidation_boundary` gives the moves at which maintenance margin is breached,
and `partial_closeout` what closing part of the account does.
