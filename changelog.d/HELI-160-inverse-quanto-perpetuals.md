### Added

- `risk.PositionActivity` takes an `InversePerpetual` or a `QuantoPerpetual` as its contract, and `risk.explain_intraday_pnl` explains its P&L in the contract's settlement asset. An inverse perpetual's value is minus its notional, so its P&L is the fall in that notional.
- `risk.accrue_funding` and `risk.periodic_funding` accept an inverse or quanto perpetual: an inverse is charged on the reciprocal price, and a quanto pays in its settlement asset at its fixed conversion rate.

### Changed

- `products.OptionPackage` and the strategies built on it refuse an inverse or quanto perpetual leg with `ValueError`, since a package values a leg as size times price.
