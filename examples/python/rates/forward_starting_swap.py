"""A USD SOFR 2Y2Y forward-starting swap on the 2 November 2026 close, in six steps.

What it is
    A forward-starting overnight-indexed swap: a two-year SOFR swap whose first
    accrual day is two years after spot. A desk trades it to take a view on, or
    hedge, the rate the market expects two to four years out without carrying
    the next two years' rate risk. Here the desk pays fixed on it, so it gains
    if that forward rate rises.

Convention
    USD SOFR OIS: spot is two New York business days after the trade date. A
    forward tenor "2Y2Y" starts two years after spot and runs two years from
    there, each end rolled to a New York business day. Both legs pay annually,
    two business days after each period ends; the fixed leg accrues Act/360
    and the floating leg compounds daily SOFR over the period.

What it shows
    1. one ladder of quotes (cash, the policy meeting, futures, swaps) marks
       one curve, and every quote reprices on it;
    2. the forward start rolls off spot to business days, and the draft knows;
    3. the value is the par spread on the annuity, and the cashflows add up;
    4. the forward rate is what two spot swaps imply between their ends;
    5. risk lives in the quotes at the swap's two ends and nowhere past them;
    6. a misread front quote reprices just as well, moves the front forwards,
       and barely touches a forward two years out.

Market
    `USD_SOFR_LADDER` (made-up closes for every segment the USD recipe builds
    from) from the shared `market` module. The trade terms are made up.

Run (from examples/python)
    python -m rates.forward_starting_swap
    cargo run -p helixio-examples --example rates-forward_starting_swap
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_LADDER

NOTIONAL = 50e6
FIXED = 0.0370  # made-up trade term: the desk pays 3.70% against SOFR
SPOT = dt.date(2026, 11, 4)  # two New York business days after Monday 2 November

# --- 1. Mark the curve from the ladder -----------------------------------------
# A USD desk's front end is quoted in several instruments, each the most liquid
# for its horizon: a one-week deposit, the policy-meeting swap that covers the
# window after the 9 December FOMC decision, three SOFR futures quoted as a
# price (100 minus the rate), then par OIS from two years out. The USD recipe
# names which template builds each segment; the sheet says where. Each quote
# binds to a calibration instrument, a real instrument with its quote declared, and an OIS both
# discounts and projects on the one curve they solve. A future is solved as a
# rate with no convexity adjustment: a modelling choice, stated rather than
# hidden.
base = hlx.MarketContext(MARKET_DATE)
print("the USD recipe:", base.recipe("USD"))
market = base.with_recipe_quotes("USD", USD_SOFR_LADDER)
calibration_instruments = base.recipe_calibration_instruments("USD", USD_SOFR_LADDER)
assert len(calibration_instruments) == sum(len(quotes) for quotes in USD_SOFR_LADDER.values()), "one calibration instrument per quote"
assert sorted(market.contents()) == [("discount", "USD"), ("projection", "USD-SOFR")]
for calibration_instrument in calibration_instruments:
    value = calibration_instrument.instrument().npv(market)
    print(f"  {calibration_instrument.label():>16}  reprices to {value:+.1e}")
    assert abs(value) < 1e-9, f"{calibration_instrument.label()} must reprice on the curve it solved"

# --- 2. Strike the 2Y2Y -----------------------------------------------------------
# The desk says "2Y2Y"; the template turns that into dates. Spot is Wednesday 4
# November 2026; two years on is Saturday 4 November 2028, which rolls to the
# following Monday, and the swap runs two years from there. The fixed rate is
# a term of the trade: struck off-market here, so the swap has a value.
sofr = hlx.templates.get("USD-SOFR-OIS")
swap = (
    sofr.swap(MARKET_DATE)
    .with_maturity("2Y2Y")
    .with_notional(NOTIONAL)
    .with_side(hlx.products.Side.Payer)
    .with_fixed_rate(FIXED)
    .build()
)
dates = dict(swap.contract_dates())
print(f"\n2Y2Y payer: {dates['effective']} to {dates['termination']}")
assert dates["effective"] >= SPOT.replace(year=SPOT.year + 2), "starts two years after spot"
assert dates["effective"].weekday() < 5 and dates["termination"].weekday() < 5, "business days"
assert (dates["effective"] - SPOT.replace(year=SPOT.year + 2)).days <= 3, "rolled, not moved"

# --- 3. The value is the par spread on the annuity -------------------------------
# A swap's annuity is what one unit of fixed rate is worth: the sum of each
# fixed period's year fraction times its discount factor. The par rate is the
# fixed rate that makes the swap worth nothing, so an off-market payer is worth
# (par - fixed) x annuity x notional. The cashflow table is the valuation: each
# fixed coupon is notional x rate x year fraction, and the row PVs sum to the
# NPV. Each period pays two business days after it ends, so the discount
# factor is read on the payment date, not the accrual end.
npv = swap.npv(market)
par = swap.par_rate(market)
table = swap.cashflow_records(market)
print(table)
flows = table.to_dict()
fixed_rows = [i for i, kind in enumerate(flows["kind"]) if kind == "Fixed"]
for i in fixed_rows:
    assert abs(flows["amount"][i] - NOTIONAL * FIXED * flows["year_fraction"][i]) < 1e-6
    assert flows["payment_date"][i] > flows["accrual_end"][i], "paid after the period ends"
assert abs(sum(flows["pv"]) - npv) < 1e-6, "the rows are the valuation"
annuity = -sum(flows["pv"][i] for i in fixed_rows) / FIXED  # the payer pays fixed: negative PVs
print(f"NPV {npv:,.2f}  par {par:.5%}  annuity {annuity:,.0f} per unit rate")
assert abs(npv - (par - FIXED) * annuity) < 1e-3, "the value is the par spread on the annuity"
assert (npv > 0) == (par > FIXED), "a payer below par is in the money"

# --- 4. The forward from two spot swaps ------------------------------------------
# A 4Y swap is a 2Y swap followed by a 2Y2Y: the same days, in two pieces. So
# the 4Y par rate times its annuity is the 2Y's plus the forward's, and the
# forward par rate is the annuity-weighted difference of two spot rates:
#   S(2Y2Y) = (S(4Y) A(4Y) - S(2Y) A(2Y)) / (A(4Y) - A(2Y)).
# This is how a desk reads a forward off a screen of spot swaps. It holds to a
# fraction of a basis point here, not exactly, because the forward rolls its
# periods off its own start (the Monday) while the spot swaps roll off spot (the
# 4th): a couple of days of accrual shift between periods.
def spot_swap(tenor):
    return sofr.swap(MARKET_DATE).with_maturity(tenor).with_notional(1.0).at_par(market)


def annuity_of(trade):
    rows = trade.cashflow_records(market).to_dict()
    fixed = [pv for kind, pv in zip(rows["kind"], rows["pv"]) if kind == "Fixed"]
    return abs(sum(fixed)) / trade.par_rate(market)


two, four = spot_swap("2Y"), spot_swap("4Y")
s2, s4, a2, a4 = two.par_rate(market), four.par_rate(market), annuity_of(two), annuity_of(four)
implied = (s4 * a4 - s2 * a2) / (a4 - a2)
print(f"\n2Y {s2:.5%}, 4Y {s4:.5%}: implied 2Y2Y {implied:.5%} against the swap's par {par:.5%}")
assert abs(implied - par) < 1e-5, "the forward is the spot swaps' difference, to the roll"
assert (par > s4) == (s4 > s2), "a rising spot curve has the forward above the long spot"

# --- 5. Risk by the quotes the desk trades -------------------------------------
# The par ladder bumps each quote on the sheet and re-solves the curve. A payer
# forward is short the quote at its start and long the quotes around its end:
# raise the 2Y quote with the longer ones held, and the curve must lower the
# forward from two years on to keep those swaps at par, so the payer loses.
# Raise the 3Y or 5Y quote, bracketing the 4Y end, and the forward rises with
# them. The hedge is the classic one: receive 2Y, pay 3Y and 5Y. Nothing past
# 5Y carries risk, because nothing the swap reads lies past it, and the front
# quotes carry next to none, because the 2Y swap pins the start.
book = hlx.Book().add("SOFR-2Y2Y-PAY", swap, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.NPV, hlx.risk.rates.DV01, hlx.risk.rates.PAR_LADDER])
print(report)
rows = report.to_dict()
ladder = {rows["label"][i]: rows["value"][i] for i, m in enumerate(rows["measure"]) if m == "PAR_LADDER"}
assert ladder["2Y"] < 0 < ladder["3Y"] and ladder["5Y"] > 0, "short the start, long the end"
assert ladder["10Y"] == 0.0 and ladder["30Y"] == 0.0, "no risk past the 5Y quote"
front = [v for label, v in ladder.items() if label not in USD_SOFR_LADDER["USD-SOFR-OIS"]]
assert all(abs(v) < 1e-3 * abs(ladder["2Y"]) for v in front), "the front barely matters"

# --- 6. Where the front of the sheet matters --------------------------------------
# The policy quote covers the window from the day after the 9 December decision
# to the next meeting. Write the same rate down as a swap from spot instead, a
# common keying slip, and every calibration instrument still reprices: a residual check cannot
# tell the two sheets apart. The front forwards can, and they move by basis
# points. The 2Y2Y barely moves, because the 2Y, 3Y and 5Y swaps pin its ends
# whatever the front looks like. The lesson cuts both ways: the sheet must be
# keyed right for front-end trades, and a forward is hedged where it lives.
meeting = base.recipe_calibration_instruments("USD", {"USD-SOFR-MeetingOIS": USD_SOFR_LADDER["USD-SOFR-MeetingOIS"]})[0]
window_end = meeting.pillar()
misread = {**USD_SOFR_LADDER, "USD-SOFR-MeetingOIS": {(SPOT, window_end): USD_SOFR_LADDER["USD-SOFR-MeetingOIS"]["2026-12-09"]}}
wrong = base.with_recipe_quotes("USD", misread)
for calibration_instrument in base.recipe_calibration_instruments("USD", misread):
    assert abs(calibration_instrument.instrument().npv(wrong)) < 1e-9, f"{calibration_instrument.label()} reprices on the misread sheet too"
december = dt.date(2026, 12, 10)
front_right = market.curve("discount(USD)").forward_rate(SPOT, december)
front_wrong = wrong.curve("discount(USD)").forward_rate(SPOT, december)
front_move, forward_move = front_wrong - front_right, swap.par_rate(wrong) - par
print(f"\nmisread policy quote: spot-to-December forward moves {front_move * 1e4:+.2f}bp,"
      f" the 2Y2Y par {forward_move * 1e4:+.4f}bp")
assert abs(front_move) > 10 * abs(forward_move), "the front moves, the forward barely"
