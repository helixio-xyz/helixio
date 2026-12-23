"""Explaining the P&L of perpetual futures between two UTC times, in four steps.

What it is
    A book of linear perpetuals that trades during the window. The total is the
    closing value less the opening value plus net cash, and the lines say where
    it came from: the opening position's move, each fill's edge and move since,
    funding and fees.

Convention
    Sizes are signed, positive for long. Fees are given as amounts paid and
    reported as P&L, so a fee is negative in the report. Funding is positive
    when received. An event at the start is in the window; one at the end is not.

What it shows
    1. contracts on a coin and on a share, from terms alone;
    2. the window: marks, fills and funding;
    3. the explain by position and by fill;
    4. a stale mark refused with a reason.

Limitations
    Linear perpetuals only. The caller supplies marks and funding cash: nothing
    here calculates a funding rate.

Market
    Made-up data for illustration.

Run (from examples/python)
    python -m workflows.explain_intraday_perpetual_pnl
    cargo run -p helixio-examples --example workflows-explain_intraday_perpetual_pnl
"""

import datetime as dt

from helixio import products, risk

# --- 1. Contracts ----------------------------------------------------------------
btc = products.LinearPerpetual("BTC", quote="USDC", settlement="USDC", quantity_increment=0.001)
aapl = products.LinearPerpetual("AAPL", quote="USDC", settlement="USDC", quantity_increment=0.01)

# --- 2. The window ---------------------------------------------------------------
# Long 2 BTC, half a coin sold on the way; AAPL bought and sold inside the window,
# so it needs no mark at either end.
start = dt.datetime(2026, 12, 23, 9, tzinfo=dt.timezone.utc)
end = dt.datetime(2026, 12, 23, 17, tzinfo=dt.timezone.utc)


def after(hours: int) -> dt.datetime:
    return start + dt.timedelta(hours=hours)


positions = [
    risk.PerpetualActivity(
        "BTC",
        btc,
        opening_quantity=2.0,
        closing_quantity=1.5,
        opening_mark=risk.MarkPrice(start, 100_000.0),
        closing_mark=risk.MarkPrice(end, 101_000.0),
        opening_average_entry=98_000.0,
        fills=[risk.PerpetualFill(after(3), -0.5, 100_620.0, fee=20.0, reference_price=100_600.0)],
        funding=[risk.FundingPayment(after(7), -15.0)],
    ),
    risk.PerpetualActivity(
        "AAPL",
        aapl,
        fills=[
            risk.PerpetualFill(after(1), 100.0, 250.0, fee=5.0, reference_price=250.05),
            risk.PerpetualFill(after(5), -100.0, 252.0, fee=5.0, reference_price=251.98),
        ],
    ),
]

# --- 3. The explain --------------------------------------------------------------
fresh = dt.timedelta(minutes=1)
report = risk.explain_intraday_pnl(positions, start, end, max_mark_age=fresh)
print(f"total {report.total():.2f} {report.settlement}, residual {abs(report.residual()):.2f}")
rows = report.records().to_dict()
print(f"{len(report.records())} positions, {len(report.fill_records())} fills")
for i, label in enumerate(rows["label"]):
    print(
        f"{label}: total {rows['total'][i]:.2f} = opening {rows['opening_move'][i]:.2f}"
        f" + edge {rows['fill_edge'][i]:.2f} + move since {rows['fill_move'][i]:.2f}"
        f" + funding {rows['funding'][i]:.2f} + fees {rows['fees'][i]:.2f}"
    )
    print(f"{label}: realised {rows['realised'][i]:.2f}, unrealised change {rows['unrealised_change'][i]:.2f}")
assert abs(report.total() - 1_965.0) < 1e-6

# --- 4. A stale mark -------------------------------------------------------------
try:
    risk.explain_intraday_pnl(positions, start, end + dt.timedelta(hours=1), max_mark_age=fresh)
except ValueError as refusal:
    print(f"refused: {refusal}")
