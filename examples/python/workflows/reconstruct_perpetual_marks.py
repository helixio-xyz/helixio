"""Impact prices from an order book, and a perpetual's mark rebuilt from its
observations, in six steps.

What it is
    The impact bid and ask of a synthetic book over a set notional, and the mark
    of a perpetual rebuilt from perp and spot observations: spot plus the
    time-weighted premium of the last 30 minutes, held within 94% to 106% of spot.

Convention
    Each observation holds from its time until the next one. A window includes its
    start and excludes its end. A quote notional states the multiplier, the units
    of the underlying per contract, so a level is worth price × quantity ×
    multiplier of the quote asset. A contract notional needs no multiplier.

What it shows
    1. impact prices over a contract size and a quote amount, and a side too
       shallow to fill the notional refused;
    2. the mark profile, with the perp price the observations hold left unresolved;
    3. a mark averaged over uneven intervals;
    4. the upper and the lower band edge, each hit and flagged;
    5. rebuilt marks compared with a reference series, where a time with no mark
       is reported with its reason;
    6. the impact prices as a perpetual's premium in its valuation.

Limitations
    The books, prices and reference marks are synthetic. Derive's public pages,
    docs.derive.xyz/perpetuals, docs.derive.xyz/perp-funding and
    docs.derive.xyz/supported-products, read on 30 December 2026, give the
    30-minute window, the 94% to 106% band and an impact notional of 4000, but do
    not say which perp price the premium uses, whether the notional is quote or
    contracts, or whether the clamp is against index or spot. The perp price stays
    unresolved here, and step 1 shows both notional units side by side without
    choosing one for Derive's notional.

Run (from examples/python)
    python -m workflows.reconstruct_perpetual_marks
    cargo run -p helixio-examples --example workflows-reconstruct_perpetual_marks
"""

import datetime as dt

from helixio import products, risk

T0 = dt.datetime(2026, 12, 30, tzinfo=dt.timezone.utc)


def at(minutes: int) -> dt.datetime:
    return T0 + dt.timedelta(minutes=minutes)


# --- 1. Impact prices -------------------------------------------------------------
book = risk.OrderBook(
    T0,
    [risk.BookLevel(100.0, 2.0), risk.BookLevel(99.0, 3.0)],
    [risk.BookLevel(101.0, 1.0), risk.BookLevel(102.0, 4.0)],
)
by_contracts = risk.impact_prices(book, risk.ImpactNotional.contracts(3.0))
print(f"3 contracts: impact bid {by_contracts.impact_bid:.4f}, impact ask {by_contracts.impact_ask:.4f}")
by_quote = risk.impact_prices(book, risk.ImpactNotional.quote(300.0, multiplier=1.0))
print(f"300 quote: impact bid {by_quote.impact_bid:.4f}, impact ask {by_quote.impact_ask:.4f}")
try:
    risk.impact_prices(book, risk.ImpactNotional.contracts(10.0))
except ValueError as refusal:
    print(f"refused: {refusal}")

# --- 2. The mark profile ----------------------------------------------------------
profile = risk.MarkProfile(
    perp_price="unresolved",
    window=dt.timedelta(minutes=30),
    lower_ratio=0.94,
    upper_ratio=1.06,
)
print(f"profile: 30 minute window, band 94% to 106% of spot, perp price {profile.perp_price}")

# --- 3. A mark over uneven intervals ----------------------------------------------
series = [
    risk.MarkObservation(at(0), 101.0, 100.0),
    risk.MarkObservation(at(10), 100.5, 100.0),
    risk.MarkObservation(at(25), 103.0, 100.0),
    risk.MarkObservation(at(60), 110.0, 100.0),
    risk.MarkObservation(at(120), 90.0, 100.0),
]
mid = risk.reconstruct_mark(series, at(30), profile)
print(f"at 30 min: premium {mid.premium:.4f}, mark {mid.mark:.4f}, clamp {mid.clamp}")

# --- 4. Both band edges -----------------------------------------------------------
high = risk.reconstruct_mark(series, at(90), profile)
print(f"at 90 min: unclamped {high.unclamped:.4f}, mark {high.mark:.4f}, clamp {high.clamp}")
low = risk.reconstruct_mark(series, at(150), profile)
print(f"at 150 min: unclamped {low.unclamped:.4f}, mark {low.mark:.4f}, clamp {low.clamp}")

# --- 5. Against a reference series ------------------------------------------------
references = [(30, 101.0), (90, 100.0), (5, 100.0)]
rows = risk.reconcile_marks(series, profile, [(at(minute), mark) for minute, mark in references])
for (minute, _), row in zip(references, rows):
    if row.mark is None:
        print(f"{minute} min: no mark, {row.reason}")
    else:
        print(f"{minute} min: difference {row.difference:.4f}")

# --- 6. The impact prices in a valuation -----------------------------------------
ledger = risk.PerpetualLedger(products.LinearPerpetual("BTC", quote="USDC", settlement="USDC"), T0)
reading = risk.PerpetualPrices(
    T0,
    index=99.0,
    spot=99.0,
    impact_bid=by_contracts.impact_bid,
    impact_ask=by_contracts.impact_ask,
)
valued = risk.value_perpetual(ledger, reading, funding_hours=8.0, max_price_age=dt.timedelta(0))
print(f"premium at spot 99: {valued.premium:.6f}")
