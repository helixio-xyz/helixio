"""Perpetuals that pay in the coin or in a third asset, in three steps.

What it is
    An inverse perpetual on BTC, worth a fixed number of dollars and paid in
    BTC, and a quanto on ETH, quoted in dollars and paid in BTC.

Convention
    Sizes are signed, positive for a buy. Every amount is in the asset the
    contract settles in, here BTC. Rates are decimals an hour, positive when a
    long position pays.

What it shows
    1. an inverse position bought in two parts, part sold and closed, with its
       average entry a harmonic average;
    2. a BTC holding hedged by selling the inverse contract, worth the same in
       dollars at any price;
    3. a quanto position, paid at the rate its contract fixes.

Limitations
    `explain_intraday_pnl`, `accrue_funding` and `periodic_funding` read linear
    perpetuals only. Use the ledger for these.

Market
    Made-up data for illustration.

Run (from examples/python)
    python -m workflows.settle_perpetuals_in_other_assets
    cargo run -p helixio-examples --example workflows-settle_perpetuals_in_other_assets
"""

import datetime as dt

from helixio import products, risk

Event = risk.LedgerEvent
start = dt.datetime(2026, 12, 23, tzinfo=dt.timezone.utc)
day = dt.timedelta(days=1)


def after(hours: int) -> dt.datetime:
    return start + dt.timedelta(hours=hours)


# --- 1. An inverse position ------------------------------------------------------
# 100 USD a contract. The rate is charged on the size over the index.
inverse = products.InversePerpetual("BTC", quote="USD", multiplier=100.0, quantity_increment=1.0)
flat = risk.PerpetualLedger(inverse, start)
held = flat.replay(
    [
        Event.trade("i1", start, 100.0, 40_000.0),
        Event.trade("i2", start, 300.0, 60_000.0),
        Event.trade("i3", after(6), -200.0, 62_500.0),
    ],
    after(8),
    rates=[risk.FundingRate(start, 0.0001, 50_000.0)],
    max_rate_age=day,
)
print(f"average entry {held.average_entry:.2f}")
print(f"cash {held.cash:.6f} BTC, pending funding {held.pending_funding:.6f} BTC")
closed = held.replay(
    [Event.close("i4", after(8), 50_000.0, settlement_price=50_000.0)],
    after(9),
    rates=[risk.FundingRate(start, 0.0001, 50_000.0)],
    max_rate_age=day,
)
row = risk.attribute_perpetual("I", "BTC-INVERSE", flat, closed)
print(f"closed: trading {row.trading():.6f}, funding {row.funding():.6f}, total {row.total():.6f} {row.settlement}")

# --- 2. A holding hedged ---------------------------------------------------------
hedge = flat.replay([Event.trade("h1", start, -500.0, 50_000.0)], after(1))
for price in (25_000.0, 50_000.0, 100_000.0):
    print(f"1 BTC and the hedge at {price:.0f}: {(1.0 + hedge.unrealised(price)) * price:.2f} USD")

# --- 3. A quanto position --------------------------------------------------------
# Each dollar of move in ETH pays 0.000001 BTC a contract, whatever BTC is worth.
quanto = products.QuantoPerpetual("ETH", quote="USD", settlement="BTC", conversion_rate=0.000001)
paid = risk.PerpetualLedger(quanto, start).replay([Event.trade("q1", start, 1_000.0, 3_000.0)], after(1))
print(f"1000 contracts from 3000 to 3150: {paid.unrealised(3_150.0):.6f} BTC")
