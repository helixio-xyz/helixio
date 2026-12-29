### Added

- `Instrument.exercise_probabilities` reports when a Bermudan swaption, or a
  callable swap's cancellation right, is first exercised on the Hull–White
  lattice: first-exercise, conditional, surviving and never-exercised
  probabilities under the risk-neutral measure, the deciding side, and the
  value of one unit paid on first exercise. `Instrument.exercise_boundaries`
  reports the critical short rates and whether a date exercises at all, no or
  disconnected rates. Prices and risk are unchanged.
