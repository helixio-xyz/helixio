### Added

- `vols.ListedVolSurface.distribution` gives the probabilities option prices imply
  for the underlying at any expiry. `vols.PriceDistribution` answers the density,
  the probability below, above or between prices, quantiles and moments, each from
  a closed form and accurate in the tails. `quantile_records` gives the lines of a
  fan chart. `moments_between` gives the moments within a range of prices, which
  stay finite where a steep call wing makes those of the whole distribution infinite.

- `vols.ListedVolSurface.vol_records` gives volatility by strike and expiry, for a
  smile or a surface chart. Like every table it reads into a frame with `to_polars`
  or `to_pandas`.

- `vols.prepare_option_chain` turns a venue's bids, asks, last prices, volumes and
  times into a chain to fit. It sets aside stale, crossed, wide, thinly traded
  and in-the-money quotes with a reason, and weights the rest by spread or volume.
  `vols.implied_forward` reads the forward from calls and puts at the same strikes,
  and `prepare_option_chain` does so where none is given.

- `vols.calibrate_listed_vols` takes `butterfly_free=True`, which keeps the density
  of each raw SVI smile from going negative. A smile that is free of butterfly
  arbitrage does not change.

- `risk.ListedOptionGreeks.rho` is the change in value per unit of the zero rate
  with the forward held. `vols.OptionChain` reads back its forward and its quotes.

### Changed

- In Rust, `OptionQuote` has a `weight`, `ListedVolSpec` has `butterfly_free` and
  `ListedOptionGreeks` has `rho`. Code that builds one of them names the new field.
