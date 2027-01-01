### Added

- `vols.local_vol` reads Dupire local volatility at a strike and expiry off a `ListedVolSurface`, a decimal per year. It raises `ValueError` where the surface admits none.
- `vols.local_vol_regions` lists, on a log-moneyness grid, where local volatility cannot be read: calendar falls in total variance, and butterfly failures where the Dupire denominator is not positive. Each row carries the amount that fails.
