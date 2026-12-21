"""The illustrative market at the close of Monday 2 November 2026.

This module holds data and nothing else. It imports no part of helixio, so
each example builds its own market from these values and the reader sees every
step. Its Rust twin is `examples/rust/src/lib.rs`; the examples gate holds the
two to the same names and the same values.

All quotes, overnight fixings and price index levels are synthetic. A
published fixing is one available at the simulated close. The examples
use real index names so the engine can resolve their conventions.

Shapes follow what `MarketContext` takes as it stands:

- a sheet is `{template: {locator: rate}}`, for `with_recipe_quotes`;
- prints are `[(index, date, rate)]`, for `with_fixings`;
- FX spots are `[(base, quote, rate)]`, for `with_fx_rates`;
- index levels are `[(month, level)]`, the first of the month they measure.
"""

from datetime import date

#: The close: Monday 2 November 2026, a business day in New York, the euro
#: area (TARGET) and London.
MARKET_DATE = date(2026, 11, 2)

#: The two parties a booked trade may name. Both are fictional.
PARTIES = ("Helixio Demo Bank", "Example Counterparty Bank")

# --- Simulated fixings --------------------------------------------------------
# An overnight rate is published the next business morning, so at the 2
# November close a desk holds the prints up to Friday 30 October, not 2
# November's own. Rates are decimals: 3.95% is 0.0395.

#: Illustrative SOFR fixings, rising by one basis point per observation.
USD_SOFR_PRINTS = [
    ("USD-SOFR", date(2026, 10, 19), 0.0386),
    ("USD-SOFR", date(2026, 10, 20), 0.0387),
    ("USD-SOFR", date(2026, 10, 21), 0.0388),
    ("USD-SOFR", date(2026, 10, 22), 0.0389),
    ("USD-SOFR", date(2026, 10, 23), 0.039),
    ("USD-SOFR", date(2026, 10, 26), 0.0391),
    ("USD-SOFR", date(2026, 10, 27), 0.0392),
    ("USD-SOFR", date(2026, 10, 28), 0.0393),
    ("USD-SOFR", date(2026, 10, 29), 0.0394),
    ("USD-SOFR", date(2026, 10, 30), 0.0395),
]

#: Illustrative €STR fixings, falling by one basis point per observation.
EUR_ESTR_PRINTS = [
    ("EUR-ESTR", date(2026, 10, 19), 0.0255),
    ("EUR-ESTR", date(2026, 10, 20), 0.0254),
    ("EUR-ESTR", date(2026, 10, 21), 0.0253),
    ("EUR-ESTR", date(2026, 10, 22), 0.0252),
    ("EUR-ESTR", date(2026, 10, 23), 0.0251),
    ("EUR-ESTR", date(2026, 10, 26), 0.025),
    ("EUR-ESTR", date(2026, 10, 27), 0.0249),
    ("EUR-ESTR", date(2026, 10, 28), 0.0248),
    ("EUR-ESTR", date(2026, 10, 29), 0.0247),
    ("EUR-ESTR", date(2026, 10, 30), 0.0246),
]

#: Illustrative SONIA fixings, alternating between two levels.
GBP_SONIA_PRINTS = [
    ("GBP-SONIA", date(2026, 10, 19), 0.037),
    ("GBP-SONIA", date(2026, 10, 20), 0.0371),
    ("GBP-SONIA", date(2026, 10, 21), 0.037),
    ("GBP-SONIA", date(2026, 10, 22), 0.0371),
    ("GBP-SONIA", date(2026, 10, 23), 0.037),
    ("GBP-SONIA", date(2026, 10, 26), 0.0371),
    ("GBP-SONIA", date(2026, 10, 27), 0.037),
    ("GBP-SONIA", date(2026, 10, 28), 0.0371),
    ("GBP-SONIA", date(2026, 10, 29), 0.037),
    ("GBP-SONIA", date(2026, 10, 30), 0.0371),
]

#: Illustrative US CPI-U levels. The series skips October 2025 to exercise a gap.
US_CPI_U = [
    (date(2025, 7, 1), 324.0),
    (date(2025, 8, 1), 324.75),
    (date(2025, 9, 1), 325.5),
    (date(2025, 11, 1), 327.0),
    (date(2025, 12, 1), 327.75),
    (date(2026, 1, 1), 328.5),
    (date(2026, 2, 1), 329.25),
    (date(2026, 3, 1), 330.0),
    (date(2026, 4, 1), 330.75),
    (date(2026, 5, 1), 331.5),
    (date(2026, 6, 1), 332.25),
    (date(2026, 7, 1), 333.0),
    (date(2026, 8, 1), 333.75),
    (date(2026, 9, 1), 334.5),
]

#: Illustrative euro-area HICP excluding tobacco, rising by 0.4 points a month.
EUR_HICPXT = [
    (date(2026, 1, 1), 100.0),
    (date(2026, 2, 1), 100.4),
    (date(2026, 3, 1), 100.8),
    (date(2026, 4, 1), 101.2),
    (date(2026, 5, 1), 101.6),
    (date(2026, 6, 1), 102.0),
    (date(2026, 7, 1), 102.4),
    (date(2026, 8, 1), 102.8),
    (date(2026, 9, 1), 103.2),
]

# --- Illustrative quotes -----------------------

#: USD SOFR OIS par rates by tenor: the swaps that both discount USD cash
#: collateralised in USD and project SOFR. Inverted to two years (the market
#: expects cuts), then rising.
USD_SOFR_CLOSE = {
    "USD-SOFR-OIS": {
        "1M": 0.03948,
        "3M": 0.03921,
        "6M": 0.03874,
        "1Y": 0.03812,
        "2Y": 0.03745,
        "3Y": 0.03731,
        "5Y": 0.03768,
        "7Y": 0.03842,
        "10Y": 0.03951,
        "15Y": 0.04083,
        "20Y": 0.04137,
        "30Y": 0.04052,
    },
}

#: The same USD close read off every segment the USD recipe builds from, short
#: end first: an overnight deposit at the last SOFR print, the 9 December policy
#: meeting, three quarterly SOFR futures (quoted as prices, 100 minus the rate),
#: then swaps. The segments meet without overlapping: the meeting's window runs
#: to the next decision on 28 January, and the first future, MAR27, starts after
#: it, so every quote is a pillar of the curve.
USD_SOFR_LADDER = {
    "USD-SOFR-DEPO": {"1D": 0.0395},
    "USD-SOFR-MeetingOIS": {"2026-12-09": 0.03816},
    "USD-SOFR-3M-FUT": {"MAR27": 96.225, "JUN27": 96.310, "SEP27": 96.360},
    "USD-SOFR-OIS": {"2Y": 0.03745, "3Y": 0.03731, "5Y": 0.03768, "10Y": 0.03951, "30Y": 0.04052},
}

#: EUR close: €STR OIS, which discounts EUR and projects €STR, and EURIBOR 3M
#: swaps, from which the EUR recipe builds the EURIBOR 3M projection curve.
EUR_CLOSE = {
    "EUR-ESTR-OIS": {
        "1Y": 0.02412,
        "2Y": 0.02385,
        "3Y": 0.02403,
        "5Y": 0.02476,
        "7Y": 0.02561,
        "10Y": 0.02688,
        "15Y": 0.02803,
        "20Y": 0.02842,
        "30Y": 0.02776,
    },
    "EUR-EURIBOR-3M-IRS": {
        "1Y": 0.02561,
        "2Y": 0.02538,
        "3Y": 0.02557,
        "5Y": 0.02634,
        "7Y": 0.02722,
        "10Y": 0.02851,
        "15Y": 0.02969,
        "20Y": 0.03004,
        "30Y": 0.02931,
    },
}

#: GBP close: SONIA OIS, which discounts GBP and projects SONIA.
GBP_CLOSE = {
    "GBP-SONIA-OIS": {
        "1Y": 0.03552,
        "2Y": 0.03418,
        "3Y": 0.03397,
        "5Y": 0.03451,
        "7Y": 0.03538,
        "10Y": 0.03684,
        "15Y": 0.03852,
        "20Y": 0.03907,
        "30Y": 0.03791,
    },
}

#: Spot FX at the close, as `(base, quote, rate)`: `rate` units of `quote` per
#: one `base`.
FX_SPOTS = [
    ("EUR", "USD", 1.1437),
    ("GBP", "USD", 1.3126),
]
