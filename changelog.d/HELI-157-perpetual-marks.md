### Added

- `risk.impact_prices` averages the fill of a notional across an `risk.OrderBook` built from `risk.BookLevel`s. The notional is `risk.ImpactNotional.quote(amount, multiplier=...)`, where each contract is `multiplier` units of the underlying, or `risk.ImpactNotional.contracts(size)`. A side that cannot fill the whole notional is refused, naming the side, what it holds and what was asked.
- `risk.reconstruct_mark` rebuilds a perpetual's mark as spot plus the time-weighted premium of perp less spot over a window, held within a band around spot. `risk.MarkProfile` names the perp price the observations hold; the library does not choose one. Uneven intervals are weighted by how long each observation held. A window with no observation in force at its start is refused. With `max_gap` set, an observation that stood longer than that before the next one, or before the mark time, is refused too, and the error names both ends of the gap.
- `risk.reconcile_marks` compares rebuilt marks with a timestamped reference series, one row per reference time. A time with no rebuildable mark carries its reason.

### Changed

- Nothing before this release changes: the perpetual valuation and funding functions are unchanged.
