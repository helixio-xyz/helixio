"""From a schedule to two legs, with every fixed coupon checked by hand.

What it is
    The two legs of a EUR swap built from their terms rather than from a
    template: a schedule of accrual periods, the dates each period pays, a
    strip of coupons over them, and the side the desk is on. The fixed coupons
    are then built one at a time and discounted by hand, to show that a leg is
    nothing more than its coupons.

Convention
    EUR fixed against EURIBOR 3M on the TARGET calendar. Periods are measured
    back from the termination date, so an odd first period is the short one (a
    short front stub); dates roll Modified Following. The fixed leg pays
    annually on 30E/360, the floating leg quarterly on ACT/360, each two TARGET
    business days after its period ends. EURIBOR fixes two TARGET days before
    each period starts and spans three months from its value date.

What it shows
    1. one statement from the EUR close to a market that discounts on €STR and
       projects EURIBOR 3M;
    2. a schedule with a short front stub, read period by period;
    3. a payment lag moves each payment two business days past its period end;
    4. a fixed and a floating strip over those dates, each on its side;
    5. the fixed coupons built one at a time are the same leg, and their
       amounts discounted by hand are the strip's value;
    6. the floating leg's value is the sum of its cashflow rows;
    7. how the stub reads EURIBOR changes the stub's rate and no other.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
    `market` module. The trade terms below are made up for illustration.

Run (from examples/python)
    python -m cashflows.legs_and_coupons
    cargo run -p helixio-examples --example cashflows-legs_and_coupons
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

# Made-up trade terms for illustration: 15 million, receive 2.45% fixed, pay
# EURIBOR 3M, from 14 December 2026 to 15 October 2029.
NOTIONAL, FIXED_RATE = 15_000_000.0, 0.0245
EFFECTIVE, TERMINATION = dt.date(2026, 12, 14), dt.date(2029, 10, 15)

# --- 1. Mark the EUR market ----------------------------------------------------
# The EUR recipe reads two strips off the sheet: €STR OIS, which builds the
# curve every EUR cash flow collateralised in EUR is discounted on, and
# EURIBOR 3M swaps, which build the curve EURIBOR 3M is projected off. Two
# curves, because since the move to overnight discounting the rate a coupon
# pays and the rate its payment is discounted at are no longer the same rate.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE)
for role, key in market.contents():
    print(f"{role:<11} {key}")

# --- 2. A schedule with a short front stub ------------------------------------
# A schedule is the accrual periods and nothing else: no rate, no notional, no
# side. Generated backwards from the termination date, every period but the
# first is a whole frequency long; the first takes what is left over. A date
# that lands on a weekend or a TARGET holiday rolls to the next good day,
# unless that crosses a month end (Modified Following). Both legs share an end
# date but not a frequency, so each gets its own schedule.
target = hlx.Calendar("EUTA")
annual = hlx.dates.schedule(EFFECTIVE, TERMINATION, hlx.dates.Frequency.Annual, target)
quarterly = hlx.dates.schedule(EFFECTIVE, TERMINATION, hlx.dates.Frequency.Quarterly, target)
print("annual periods:")
for start, end in annual.periods():
    print(f"  {start}  {end}")
first_start, first_end = quarterly.periods()[0]
print(f"first quarterly period {first_start} to {first_end}, {(first_end - first_start).days} days")
assert annual.periods()[0][0] == EFFECTIVE and quarterly.periods()[-1][1] == TERMINATION
assert (first_end - first_start).days < 80, "the leftover first period is the short one"

# --- 3. When each period pays ---------------------------------------------------
# A schedule carries no payment lag: when a period pays belongs to the leg,
# and two legs on one schedule may pay on different lags. Here both pay two
# TARGET business days after the period ends, the usual lag on a cleared
# trade, which gives operations time to confirm the floating amounts.
fixed_pays = annual.payment_dates(2, target)
floating_pays = quarterly.payment_dates(2, target)
for (_, end), pay in zip(annual.periods(), fixed_pays):
    print(f"  period ends {end}, pays {pay}")
    assert pay == target.add_business_days(end, 2)

# --- 4. Two strips, each on its side -------------------------------------------
# A strip is one coupon per period. The fixed coupon is notional x rate x the
# period's 30E/360 fraction; the floating coupon is the same with EURIBOR in
# place of the rate, fixed two days before the period starts. A leg wraps the
# coupons with the side the desk is on and the collateral key it discounts
# on: the desk receives fixed and pays floating.
fixed = hlx.legs.fixed_rate_leg(
    annual, fixed_pays, "EUR", notional=NOTIONAL, fixed_rate=FIXED_RATE, day_count=hlx.dates.DayCountFraction.ThirtyE360,
    direction=hlx.legs.Direction.Receive, discount="EUR",
)
floating = hlx.legs.ibor_leg(
    quarterly, floating_pays, "EUR", notional=NOTIONAL, index="EUR-EURIBOR-3M", day_count=hlx.dates.DayCountFraction.Act360,
    direction=hlx.legs.Direction.Pay, discount="EUR",
)
print(f"fixed     {len(fixed.coupons())} coupons, {fixed.direction()}")
print(f"floating  {len(floating.coupons())} coupons, {floating.direction()}")
assert len(fixed.coupons()) == len(annual.periods()) and len(floating.coupons()) == len(quarterly.periods())

# --- 5. The fixed leg, coupon by coupon ----------------------------------------
# Building each coupon on its own from its accrual dates and its payment date
# gives the same leg the strip gave. A fixed coupon's amount is known today,
# so its value is that amount times the discount factor to its payment date,
# and the leg's value is the sum: the strip's npv is that sum (to round-off
# in the order it is added), not an approximation of it.
by_hand = [
    hlx.legs.fixed_rate_coupon(
        "EUR", start, end, pay, notional=NOTIONAL, fixed_rate=FIXED_RATE, day_count=hlx.dates.DayCountFraction.ThirtyE360
    )
    for (start, end), pay in zip(annual.periods(), fixed_pays)
]
discount = market.curve("discount(EUR)")
for coupon in by_hand:
    print(
        f"  {coupon.payment_date()}  tau {coupon.year_fraction():.6f}  amount {coupon.amount():12.2f}"
        f"  df {discount.discount(coupon.payment_date()):.6f}"
    )
    assert abs(coupon.amount() - NOTIONAL * FIXED_RATE * coupon.year_fraction()) < 1e-6
by_hand_npv = sum(c.amount() * discount.discount(c.payment_date()) for c in by_hand)
fixed_npv = fixed.npv(market)
print(f"fixed leg by hand  {by_hand_npv:,.2f}")
print(f"fixed leg strip    {fixed_npv:,.2f}")
assert hlx.Leg(by_hand, hlx.legs.Direction.Receive, "EUR") == fixed
assert abs(by_hand_npv - fixed_npv) < 1e-6
assert by_hand[0].year_fraction() < 1.0, "the stub accrues less than a year"

# --- 6. The floating leg and its rows ------------------------------------------
# A floating amount is not known until EURIBOR fixes, so the leg projects each
# rate off the EURIBOR 3M curve and discounts on €STR. Its cashflow table
# shows each projected rate, amount and present value, and the present values
# add up to the leg's value. The floating leg is paid, so it is worth less
# than nothing; the swap is the two legs together.
table = floating.cashflow_records(market).to_dict()
for pay, rate, pv in zip(table["payment_date"], table["rate"], table["pv"]):
    print(f"  {pay}  {rate:.6f}  {pv:14,.2f}")
floating_npv = floating.npv(market)
print(f"floating leg  {floating_npv:,.2f}")
print(f"swap          {fixed_npv + floating_npv:,.2f}")
assert abs(sum(table["pv"]) - floating_npv) < 1e-6
assert fixed_npv > 0.0 > floating_npv

# --- 7. How the stub reads EURIBOR ---------------------------------------------
# The first quarterly period is about a month long, but EURIBOR 3M is a
# three-month rate. The confirmation elects how the stub reads it: projected
# over the stub's own dates (the default), or at the index's full three-month
# tenor from the stub's start. Only the stub's rate moves; every regular
# coupon reads the same window either way.


def floating_rates(stub):
    leg = hlx.legs.ibor_leg(
        quarterly, floating_pays, "EUR", notional=NOTIONAL, index="EUR-EURIBOR-3M", day_count=hlx.dates.DayCountFraction.Act360,
        stub_rate=stub, direction=hlx.legs.Direction.Pay, discount="EUR",
    )
    return leg.cashflow_records(market).to_dict()["rate"]


own, tenor = floating_rates(hlx.legs.StubRule.OwnAccrual), floating_rates(hlx.legs.StubRule.IndexTenor)
print(f"stub rate over its own accrual  {own[0]:.6%}")
print(f"stub rate at the index tenor    {tenor[0]:.6%}")
assert own[0] != tenor[0] and own[1:] == tenor[1:]
