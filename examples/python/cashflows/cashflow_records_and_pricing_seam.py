"""Cashflow records and the pricing seam: the rows behind a value, and the prints behind the rows.

What it is
    Every instrument reports its cash flows as one table: one row per coupon,
    the same named columns for every product. The table is not a report run
    beside the valuation; it is the valuation, row by row. Behind each
    floating row sits the seam between what the market has printed and what
    it projects: which overnight prints a valuation reads depends on the
    valuation date alone, and which version of a print it reads depends on
    how the market learnt it.

Convention
    USD SOFR OIS: spot two New York business days after trade, annual
    payments on both legs, fixed Act/360, floating compounding each day's SOFR
    print over its period, payment two business days after each period ends.
    A SOFR print is published the next business morning, so at a close the
    market holds every print except that day's own, which is projected.

What it shows
    1. one market from the close and the prints held at it;
    2. the table's columns, and one row per cash flow;
    3. each row's present value is its amount discounted, signed by its
       side, and the rows add up to the trade's value;
    4. a basis point by flow on the fixed leg adds up to the swap restruck a
       basis point higher;
    5. a reset on the valuation date is projected; a day later it is a print
       the valuation needs;
    6. a market fetched through its own demand prices the trade as the
       same quotes marked by hand do;
    7. a corrected print pinned by hand is read over the fetched one, and a
       higher print costs a trade that pays SOFR.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_LADDER` (made-up closes) and
    `USD_SOFR_PRINTS` (synthetic) from the shared `market`
    module. The trade terms and
    the corrected print below are made up for illustration.

Run (from examples/python)
    python -m cashflows.cashflow_records_and_pricing_seam
    cargo run -p helixio-examples --example cashflows-cashflow_records_and_pricing_seam
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_LADDER, USD_SOFR_PRINTS

# Made-up trade terms for illustration: traded Tuesday 20 October 2026, so it
# accrues from Thursday 22 October; three years, 25 million, receiving 3.80%.
TRADED, NOTIONAL, FIXED_RATE = dt.date(2026, 10, 20), 25_000_000.0, 0.0380


def swap_at(fixed_rate):
    return (
        hlx.templates.get("USD-SOFR-OIS")
        .swap(TRADED)
        .with_maturity("3Y")
        .with_notional(NOTIONAL)
        .with_fixed_rate(fixed_rate)
        .build()
    )


swap = swap_at(FIXED_RATE)

# --- 1. Mark the market --------------------------------------------------------
# The prints the desk holds at the close, and the SOFR curve the recipe builds
# from the par quotes. The swap has accrued since 22 October, so without the
# prints it could not be valued at all.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
npv = swap.npv(market)
print(f"npv {npv:,.2f}")

# --- 2. One table, one row per cash flow ---------------------------------------
# Every product writes the same columns, so a downstream system reads a swap,
# a bond and a cap through one schema. Here a fixed row carries its coupon
# rate, a floating row the rate compounded from prints and projections.
table = swap.cashflow_records(market)
print(", ".join(table.columns))
rows = table.to_dict()
for kind, side, pay, rate, amount, pv in zip(
    rows["kind"], rows["direction"], rows["payment_date"], rows["rate"], rows["amount"], rows["pv"]
):
    print(f"  {kind:<9} {side:<8} {pay}  {rate:.6%}  {amount:14,.2f}  {pv:14,.2f}")
assert len(rows["pv"]) == sum(len(leg.coupons()) for leg in swap.legs()), "one row per coupon"

# --- 3. The rows are the valuation ---------------------------------------------
# A row's present value is its amount times the discount factor to its
# payment date, positive on the side received and negative on the side paid.
# Summed, the rows are the trade's value: there is no second calculation for
# the table to disagree with.
for side, amount, factor, pv in zip(rows["direction"], rows["amount"], rows["discount_factor"], rows["pv"]):
    sign = 1.0 if side == "receive" else -1.0
    assert abs(pv - sign * amount * factor) < 1e-6
print(f"sum of pv {sum(rows['pv']):,.2f}  npv {npv:,.2f}")
assert abs(sum(rows["pv"]) - npv) < 1e-6
# A trade settled in its own currency leaves the settlement columns empty.
assert set(rows["settlement_currency"]) == {""} and set(rows["fx_fixing_date"]) == {None}

# --- 4. A basis point by flow ---------------------------------------------------
# One basis point on each fixed row is notional x accrual x discount factor x
# 1e-4. The fixed leg is linear in its rate, so the flows add up to exactly
# what restriking the swap a basis point higher is worth.
bps = swap.legs()[0].bps_by_flow(market)
one_bp = swap_at(FIXED_RATE + 0.0001).npv(market) - npv
print("bps by flow " + "  ".join(f"{b:,.2f}" for b in bps) + f"  sum {sum(bps):,.2f}  restruck {one_bp:,.2f}")
assert abs(sum(bps) - one_bp) < 1e-6

# --- 5. Which prints the valuation reads ----------------------------------------
# At the 2 November close the 2 November reset is projected: its print comes
# out tomorrow morning. Valued on 3 November the same day is a print the
# valuation demands, and nothing else changes.
on_close = swap.fixings_needed(MARKET_DATE)
next_day = swap.fixings_needed(dt.date(2026, 11, 3))
print(f"needs on {MARKET_DATE}: {on_close[0][1]} .. {on_close[-1][1]} ({len(on_close)} prints)")
print(f"needs on 2026-11-03: also {next_day[-1][1]}")
assert MARKET_DATE not in [day for _, day in on_close]
assert next_day == on_close + [("USD-SOFR", MARKET_DATE)]

# --- 6. Fetch what the book demands -----------------------------------------------
# A market can say what a book needs before anything is loaded: the quote
# strips its curves are built from and the prints its trades have accrued.
# The USD recipe asks for every segment it builds from (deposit, policy
# meeting, futures, swaps), so the feed answers from the full ladder close,
# and the fetched market prices the swap as the same ladder marked by hand
# does.
book = hlx.Book().add("SOFR-3Y-RCV", swap, 1.0)
offline = hlx.MarketContext(MARKET_DATE)
demand = offline.demand(book)
asked = demand.strips.to_dict()["template"]
print("the book asks for strips", asked)
answer = hlx.MarketData(
    strips=[(template, MARKET_DATE, list(USD_SOFR_LADDER[template].items())) for template in asked],
    fixings=list(USD_SOFR_PRINTS),
)
fetched = offline.with_market_data(demand, answer)
by_hand = hlx.MarketContext(MARKET_DATE).with_fixings(USD_SOFR_PRINTS).with_recipe_quotes("USD", USD_SOFR_LADDER)
print(f"npv fetched {swap.npv(fetched):,.2f}  marked by hand from the ladder {swap.npv(by_hand):,.2f}")
assert set(asked) == set(USD_SOFR_LADDER)
assert abs(swap.npv(fetched) - swap.npv(by_hand)) < 1e-6

# --- 7. A correction pinned by hand -------------------------------------------
# The New York Fed revises a print now and then. A correction pinned by hand
# is read over the fetched version, and the history keeps both, so the desk
# can show which version each valuation used. The swap pays SOFR, so a higher
# print for 27 October costs it.
CORRECTED_DAY, CORRECTED_PRINT = dt.date(2026, 10, 27), 0.0405
corrected = fetched.with_fixings([("USD-SOFR", CORRECTED_DAY, CORRECTED_PRINT)])
history = corrected.fixing_history().to_dict()
for day, source, value in zip(history["date"], history["source"], history["value"]):
    if day == CORRECTED_DAY:
        print(f"  {day}  {source:<7}  {value:.4%}")
assert corrected.fixing("USD-SOFR", CORRECTED_DAY) == CORRECTED_PRINT
print(f"npv on the correction {swap.npv(corrected):,.2f}")
assert swap.npv(corrected) < swap.npv(fetched)
