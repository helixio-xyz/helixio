# Cash option settlement events

The default `SettlementWindow` follows the [Derive crypto settlement rules](https://docs.derive.xyz/settlement).
It checks the contract's UTC expiry hour (08 by default) and averages the preceding
30 minutes. Both parameters can be changed for a different whole-hour profile.
Prices are USD points per BTC or ETH. The ledger applies the contract multiplier
and position size, with one cash unit per USD point per coin.

1. Book signed fills, premiums and fees through the trading cutoff. The cutoff
   can differ from the start of averaging.
2. Before 07:30 UTC, the reference is the expiry forward. At 07:30 the observed
   weight is still zero and no spot is required. Pass a listed volatility surface
   before expiry. Its observation time cannot be later than valuation.
3. During averaging, pass a history for the contract's spot index. Each visible
   price applies from its effective instant up to the next change, excluding
   the right endpoint. Weight by actual duration and divide by elapsed time.
   A 07:35 first tick needs a sufficiently fresh earlier observation covering
   07:30. There is no backfill from 07:35. The caller sets the maximum age,
   checked through the last nanosecond of every interval. Missing or stale
   coverage raises an error identifying a sample in the gap.
4. At 08:00 the reconstructed TWAP stops accumulating. Both model values are
   intrinsic on that TWAP and all four Greeks are zero. No surface is needed.
   An out-of-the-money option is worth zero. A missing fixing is an error.
5. When the venue publishes, supply a separate official history effective
   exactly at expiry. Both histories use the valuation instant as publication
   cutoff, including visible revisions. A later replay can reflect corrections.
   The caller chooses the series and source for each history. The result reports
   the contract index, reconstructed average, official level and official minus
   reconstructed difference. Omitting the official history leaves the last two
   absent. Passing one without a visible expiry fixing raises an error.
6. Close the ledger with the opposite quantity and **official** as final index.
   The ledger rejects a missing index. Replay the same payment id and inputs
   to avoid double payment. A revised valuation does not rewrite booked cash.

## Two valuations

Write W for the window length, T for time to expiry (ACT/365 in years),
L = min(T, W), w = L/W and A for the observed average. The known contribution
is B = (1 − w) A, initially zero. The venue reference is B + w F.
We apply the listed Black-76 model to this blended reference with the full
remaining maturity and the original strike's volatility. The venue rule
specifies the reference. This premium assumes the supplied smile and discount.

For independent fair value, assume a flat forward F and approximate the
remaining arithmetic average by a lognormal variable with mean F. A shock
before averaging has full exposure. During the remaining interval the
exposure falls linearly from one to zero. Its squared integral is L/3.
Thus the first-order lognormal approximation uses variance
σ² (T − L + L/3). Price Black on w F with strike K − B and that variance.
If B ≥ K, the put is worthless and the call is the discounted B + w F − K.
This approximation ignores higher-order averaging effects, jumps and changes
in carry. Error can grow with volatility and window length.

Delta and gamma differentiate the expiry forward at fixed strike volatility.
Vega is per unit annual volatility. Theta is per day at constant forward,
volatility and zero rate, rolling newly observed time at F. At the window
start theta uses the right derivative. At expiry the cash amount is fixed.

See the [Python example](../examples/python/workflows/price_settlement_window.py)
and [Rust example](../examples/rust/examples/workflows/price_settlement_window.rs).
