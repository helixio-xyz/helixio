### Added

- `risk.impact_prices` averages the fill of a notional, given as `risk.ImpactNotional.quote` or `risk.ImpactNotional.contracts`, across an `risk.OrderBook` built from `risk.BookLevel`s. A side that cannot fill the whole notional is refused, naming the side, what it holds and what was asked.
- `risk.reconstruct_mark` rebuilds a perpetual's mark as spot plus the time-weighted premium of perp less spot over a window, held within a band around spot. `risk.MarkProfile` names the perp price the observations hold; the library does not choose one. Uneven intervals are weighted by how long each observation held, and a window with no observation in force at its start is refused.
- `risk.reconcile_marks` compares rebuilt marks with a timestamped reference series, one row per reference time. A time with no rebuildable mark carries its reason.
