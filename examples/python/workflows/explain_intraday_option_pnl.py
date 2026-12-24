"""Explaining the P&L of an option through its last day, in three steps.

What it is
    A desk holds 10 calls that expire at 08:00 UTC, and carries them through two
    windows. In the first they are still held; in the second they settle in cash.
    The total is the closing value less the opening value plus net cash.

Convention
    The option expires at an instant and keeps its value until then. The total
    comes from venue marks. A European Black-76 model explains the move of the
    opening size, and the change in mark less model is shown beside it.

What it shows
    1. an option with an exact expiry, and its model value beside the mark;
    2. the hours before expiry, split by theta, delta, gamma, vega and the rest;
    3. the settlement, paid once, and a refusal without it.

Limitations
    Cash-settled options that settle whole at expiry: early exercise and delivery
    are not covered. The caller supplies marks, forwards, volatilities and the
    settlement.

Market
    Made-up data for illustration.

Run (from examples/python)
    python -m workflows.explain_intraday_option_pnl
    cargo run -p helixio-examples --example workflows-explain_intraday_option_pnl
"""

import datetime as dt

from helixio import products, risk

# --- 1. The option ---------------------------------------------------------------
expiry = dt.datetime(2026, 12, 25, 8, tzinfo=dt.timezone.utc)
call = products.ListedOption("BTC", quote="USDC", strike=100_000.0, expiry=expiry, kind=products.OptionKind.Call)
start = expiry - dt.timedelta(hours=8)
middle = expiry - dt.timedelta(hours=2)
end = expiry + dt.timedelta(hours=1)
fresh = dt.timedelta(minutes=1)

at_start = risk.OptionMarket(start, 100_500.0, 0.50)
at_middle = risk.OptionMarket(middle, 101_200.0, 0.55)
at_expiry = risk.OptionMarket(expiry, 101_500.0, 0.55)
model = call.model_price(at_start, start)
print(f"model {model:.2f} against a mark of 920.00, {call.expiry_years(start) * 365 * 24:.0f} hours left")

# --- 2. Before expiry ------------------------------------------------------------
held = risk.PositionActivity(
    "BTC call",
    call,
    opening_quantity=10.0,
    closing_quantity=10.0,
    opening_mark=risk.MarkPrice(start, 920.0),
    closing_mark=risk.MarkPrice(middle, 1_270.0),
    opening_average_entry=800.0,
    opening_market=at_start,
    closing_market=at_middle,
)
before = risk.explain_intraday_pnl([held], start, middle, max_mark_age=fresh)
why = {name: values[0] for name, values in before.option_records().to_dict().items()}
print(f"to 06:00: {len(before.option_records())} option explained, total {before.total():.2f} {before.settlement}")
parts = ("theta", "delta", "gamma", "vega", "volga", "cross", "discounting", "higher_order", "basis_move")
for part in parts:
    print(f"  {part} {why[part]:.2f}")
assert abs(sum(why[part] for part in parts) - why["opening_move"]) < 1e-6

# --- 3. Through expiry -----------------------------------------------------------
last = dict(
    opening_quantity=10.0,
    opening_mark=risk.MarkPrice(middle, 1_270.0),
    opening_average_entry=800.0,
    opening_market=at_middle,
    closing_market=at_expiry,
)
paid = risk.OptionSettlement(expiry, -10.0, 1_500.0)
settled = risk.PositionActivity("BTC call", call, settlement=paid, **last)
after = risk.explain_intraday_pnl([settled], middle, end, max_mark_age=fresh)
row = {name: values[0] for name, values in after.records().to_dict().items()}
print(
    f"through expiry: {len(after.records())} position, total {row['total']:.2f}, cash {row['settlement_cash']:.2f},"
    f" realised {row['realised']:.2f}"
)
unsettled = risk.PositionActivity("BTC call", call, closing_quantity=10.0, **last)
try:
    risk.explain_intraday_pnl([unsettled], middle, end, max_mark_age=fresh)
except ValueError as refusal:
    print(f"refused: {refusal}")
else:
    raise AssertionError("an expired option without a settlement has no value")
