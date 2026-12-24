"""Explaining the P&L of a spot holding that moves between accounts, in three steps.

What it is
    One account buys ETH, sells part of it and sends part to another account.
    The total is the closing value less the opening value plus net cash, and a
    transfer counts at the price it moved at, so it adds nothing when it happens.

Convention
    Sizes are signed, positive for bought or received. A fee taken in ETH
    reduces the holding and is charged at the fill's price. Fees are negative in
    the report.

What it shows
    1. a purchase with its fee in ETH, a sale and a transfer;
    2. each account's P&L, the transferred part never realised;
    3. the same total as one account that never made the transfer.

Limitations
    A holding may be negative. Interest on a borrowed asset is not calculated:
    give it as a fee. The caller supplies marks.

Market
    Made-up data for illustration.

Run (from examples/python)
    python -m workflows.explain_intraday_spot_pnl
    cargo run -p helixio-examples --example workflows-explain_intraday_spot_pnl
"""

import datetime as dt

from helixio import products, risk

# --- 1. Two accounts -------------------------------------------------------------
eth = products.SpotPair("ETH", "USDC")
start = dt.datetime(2026, 12, 23, 9, tzinfo=dt.timezone.utc)
end = dt.datetime(2026, 12, 23, 17, tzinfo=dt.timezone.utc)
close = risk.MarkPrice(end, 2_200.0)


def after(hours: int) -> dt.datetime:
    return start + dt.timedelta(hours=hours)


trades = [
    risk.PositionFill(after(1), 2.0, 2_000.0, base_fee=0.002),
    risk.PositionFill(after(2), -0.5, 2_100.0, fee=1.05),
]
trading = risk.PositionActivity(
    "trading",
    eth,
    closing_quantity=0.498,
    closing_mark=close,
    fills=trades,
    transfers=[risk.PositionTransfer(after(4), -1.0, 2_150.0)],
)
custody = risk.PositionActivity(
    "custody",
    eth,
    closing_quantity=1.0,
    closing_mark=close,
    transfers=[risk.PositionTransfer(after(4), 1.0, 2_150.0, average_entry=2_000.0)],
)

# --- 2. The explain --------------------------------------------------------------
fresh = dt.timedelta(minutes=1)
report = risk.explain_intraday_pnl([trading, custody], start, end, max_mark_age=fresh)
rows = report.records().to_dict()
print(f"{len(report.records())} accounts, total {report.total():.2f} {report.settlement}")
for i, label in enumerate(rows["label"]):
    print(
        f"{label}: total {rows['total'][i]:.2f} = realised {rows['realised'][i]:.2f}"
        f" + unrealised change {rows['unrealised_change'][i]:.2f}"
        f" + transferred {rows['unrealised_transferred'][i]:.2f} + fees {rows['fees'][i]:.2f}"
    )

# --- 3. Without the transfer -----------------------------------------------------
whole = risk.PositionActivity("one account", eth, closing_quantity=1.498, closing_mark=close, fills=trades)
one = risk.explain_intraday_pnl([whole], start, end, max_mark_age=fresh)
print(f"in one account: {one.total():.2f}")
assert abs(one.total() - report.total()) < 1e-6
