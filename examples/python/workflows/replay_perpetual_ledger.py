"""Replaying a perpetual position's events into its cash, in three steps.

What it is
    The cash, accrued funding and size of one perpetual position, from the
    trades and settlements that made them.

Convention
    Sizes are signed, positive for a buy. Trading P&L and funding are positive
    when received, and a fee is positive when paid. An event with a settlement
    price settles the size held at that price first, and then applies.

What it shows
    1. a long position settled, reversed to short, partly closed and closed,
       with its average entry and last settlement price kept apart;
    2. where the cash came from;
    3. the same events delivered again, which change nothing.

Limitations
    Linear perpetuals only, one position at a time. The caller supplies the
    settlement prices and funding rates. Margin is not worked out.

Market
    Made-up data for illustration.

Run (from examples/python)
    python -m workflows.replay_perpetual_ledger
    cargo run -p helixio-examples --example workflows-replay_perpetual_ledger
"""

import datetime as dt

from helixio import products, risk

start = dt.datetime(2026, 12, 23, 9, tzinfo=dt.timezone.utc)


def after(hours: int) -> dt.datetime:
    return start + dt.timedelta(hours=hours)


# --- 1. The events ---------------------------------------------------------------
# A long position pays 0.001% of the index an hour.
contract = products.LinearPerpetual("Share index", quote="USD", settlement="USD")
rates = [risk.FundingRate(start, 0.00001, 5_000.0)]
events = [
    risk.LedgerEvent.trade("t1", start, 10.0, 5_000.0, fee=5.0),
    risk.LedgerEvent.settlement("s1", after(8), 5_040.0),
    risk.LedgerEvent.trade("t2", after(12), -15.0, 5_060.0, fee=7.0, settlement_price=5_050.0),
    risk.LedgerEvent.trade("t3", after(16), 2.0, 5_030.0, fee=1.0, settlement_price=5_035.0),
    risk.LedgerEvent.close("t4", after(20), 5_080.0, fee=1.5, settlement_price=5_075.0),
]
opened = risk.PerpetualLedger(contract, start, cash=10_000.0)
ledger = opened.replay(events, after(24), rates=rates, max_rate_age=dt.timedelta(days=1))
rows = ledger.records().to_dict()
for i in range(len(ledger.records())):
    prices = (
        f"entry {rows['average_entry'][i]:.2f}, settled at {rows['settlement_price'][i]:.2f}"
        if rows["quantity"][i] != 0.0
        else "flat"
    )
    print(
        f"{rows['id'][i]} {rows['kind'][i]}: trading {rows['trading'][i]:.2f}, "
        f"funding {rows['funding'][i]:.2f}, held {rows['quantity'][i]:.0f}, {prices}"
    )

# --- 2. Where the cash came from -------------------------------------------------
print(
    f"cash {ledger.cash:.2f} = 10000.00 + trading {ledger.trading_settled:.2f} "
    f"+ funding {ledger.funding_settled:.2f} - fees {ledger.fees:.2f}"
)
print(f"accrued after the close {ledger.pending_funding:.2f}")

# --- 3. Delivered again ----------------------------------------------------------
again = ledger.replay(events, after(25))
print(f"cash after a second delivery {again.cash:.2f}, {len(again.records())} events applied")
