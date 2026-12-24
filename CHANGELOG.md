# Changelog

## Unreleased

### Added

- `risk.explain_intraday_pnl` explains the P&L of linear perpetuals and spot
  holdings between two UTC times when positions change in between. It takes
  marks, fills, transfers and funding from the caller and splits the total into
  the opening position's move, each fill's edge and move since, transfers,
  funding, fees and a residual, with realised and unrealised P&L at average
  cost beside them. A transfer adds no P&L when it happens, and a fee can be
  paid in the asset bought or charged apart from any fill. `products.LinearPerpetual` and `products.SpotPair`
  hold the contracts, for any underlying. Options, inverse and quanto
  contracts, and interest on borrowed assets are not covered. The date-based `explain_pnl`
  is unchanged.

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
