"""Reading price probabilities from an option chain, in five steps.

What it is
    A desk has one expiry's bids and asks on a share, and no forward. It cleans
    the quotes, infers the forward, fits a smile and asks how likely the share is
    to end below or above a price.

Convention
    Quotes are premiums per share. Expiries are UTC times and a year is 365 days.
    Probabilities are those option prices imply, under the forward measure. They
    carry a risk premium and are not a forecast.

What it shows
    1. raw quotes to a chain, with the forward from calls and puts at one strike;
    2. a smile with no negative density;
    3. the chance of ending below, above and between prices, and quantiles;
    4. the moments of the price;
    5. the data of a smile chart and a probability chart.

Limitations
    The early-exercise premium of an American option is not removed.

Market
    Made-up data for illustration.

Run (from examples/python)
    python -m workflows.read_price_probabilities
    cargo run -p helixio-examples --example workflows-read_price_probabilities
"""

import datetime as dt

from helixio import vols

# --- 1. The chain ----------------------------------------------------------------
now = dt.datetime(2026, 12, 28, 21, tzinfo=dt.timezone.utc)
expiry = now + dt.timedelta(days=81)

# Strike, call bid and ask, put bid and ask. The 260 call is crossed.
quotes = [
    (200, 53.40, 53.80, 1.16, 1.20), (210, 44.20, 44.60, 1.80, 1.86), (220, 35.45, 35.75, 2.88, 2.94),
    (230, 27.35, 27.55, 4.62, 4.70), (240, 20.15, 20.30, 7.30, 7.40), (250, 14.10, 14.20, 11.15, 11.25),
    (260, 9.50, 9.30, 16.35, 16.50), (270, 5.82, 5.90, 22.65, 22.90), (280, 3.48, 3.54, 30.15, 30.50),
    (290, 2.00, 2.06, 38.55, 38.95), (300, 1.12, 1.16, 47.55, 48.05),
]
ready = vols.prepare_option_chain(
    expiry,
    now,
    strikes=[float(strike) for strike, *_ in quotes for _ in ("call", "put")],
    kinds=[kind for _ in quotes for kind in ("call", "put")],
    bids=[bid for _, call_bid, _, put_bid, _ in quotes for bid in (call_bid, put_bid)],
    asks=[ask for _, _, call_ask, _, put_ask in quotes for ask in (call_ask, put_ask)],
    discount=0.991,
    weighting=vols.QuoteWeighting.Spread,
)
found = ready.implied_forward
print(f"forward {found.forward:.2f} from {found.strikes} strikes, between {found.low:.2f} and {found.high:.2f}")
rejected = ready.rejected_records().to_dict()
print(f"rejected {rejected['strike'][0]:.0f} {rejected['kind'][0]}: {rejected['reason'][0]}")

# --- 2. The smile ----------------------------------------------------------------
fit = vols.calibrate_listed_vols("SYN", [ready.chain], quote="USD", butterfly_free=True)
price = fit.svi.distribution(expiry)
print(f"RMS error {fit.parameters().to_dict()['rms_error'][0] * 100:.2f} vol points")
print(f"negative probability {price.negative_probability():.4f}")

# --- 3. Probabilities ------------------------------------------------------------
for level in (200.0, 230.0, 250.0, 280.0):
    below, above = price.probability_below(level), price.probability_above(level)
    print(f"{level:.0f}: {below:.1%} below, {above:.1%} above")
print(f"between 230 and 280: {price.probability_between(230.0, 280.0):.1%}")
low, middle, high = (price.quantile(q) for q in (0.05, 0.5, 0.95))
print(f"5% {low:.1f}, median {middle:.1f}, 95% {high:.1f}")

# --- 4. Moments ------------------------------------------------------------------
moments = price.moments()
print(f"mean {moments.mean:.2f}, standard deviation {moments.variance ** 0.5:.1f}, skewness {moments.skewness:.2f}")

# --- 5. Chart data ---------------------------------------------------------------
# Each table reads into a frame with to_polars() or to_pandas().
smile, chances = fit.svi.vol_records(), price.records()
print(f"smile: {len(smile)} rows of {', '.join(smile.columns)}")
print(f"probabilities: {len(chances)} rows of {', '.join(chances.columns)}")
assert abs(price.probability_below(middle) - 0.5) < 1e-12
