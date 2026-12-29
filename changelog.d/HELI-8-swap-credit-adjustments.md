### Added

- `risk.swap_credit_adjustments` reports the clean NPV, CVA, DVA and adjusted
  NPV of one standalone, uncollateralised fixed-for-floating swap, with a row
  per default interval. Exposure at each fixed-leg boundary is a payer or
  receiver swaption on the coupons left, struck at the contractual rate. The
  result states its curves, recoveries, default convention and limitations.
  Margined and netted requests are refused, and the clean NPV of a book does
  not change.
