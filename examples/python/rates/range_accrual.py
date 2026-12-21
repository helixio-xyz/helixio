"""A range accrual on EURIBOR 3M, coupon and leg, in 6 steps.

What it is
    A coupon that pays a fixed rate only for the days a reference rate spends
    inside a range. Each calendar day of the period looks at that day's
    EURIBOR 3M fixing: in range, the day earns the coupon rate; out of range,
    it earns nothing. The investor is paid an above-market rate for betting
    that rates stay where they are, and gives the coupon up day by day when
    they do not.

Convention
    Every calendar day from the accrual start up to, not including, the
    accrual end observes the fixing of the latest TARGET business day on or
    before it, so a Friday fixing counts three times. A day is in range when
    its fixing lies in [lower, upper], bounds included. The coupon pays
    notional x fixed rate x ACT/360 fraction x days in range / days. A day
    still to fix is in range with the probability two digital calls give, one
    at each bound, each replicated as a call spread one basis point wide
    under the normal (Bachelier) model on the EUR cap vol grid.

What it shows
    1. one market from the EUR close and a cap vol grid;
    2. one coupon, the fixings it observes and the inputs it declares;
    3. its rate by hand: the coupon rate times the expected fraction of days
       in range, each day's probability read off a pair of digital calls;
    4. the limits: a range around every rate pays the whole coupon, a range
       out of reach pays nothing, and two ranges side by side add up;
    5. a two-year leg against EURIBOR 3M, and the coupon rate that makes the
       exchange fair;
    6. shifting the range away from the forwards, either way, loses value.

Limitations
    The leg is valued coupon by coupon. `products.swap_from_legs` refuses a
    range accrual, so the trade here is two legs and not a booked swap.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
    `market` module. The cap vol grid and the trade terms below are made up
    for illustration, not a market record.

Run (from examples/python)
    python -m rates.range_accrual
    cargo run -p helixio-examples --example rates-range_accrual
"""

from datetime import date, timedelta

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

# Made-up data for illustration, not a market record: normal caplet vols for
# EURIBOR 3M, by expiry in years, one column for the index's 0.25Y tenor.
CAP_EXPIRIES, CAP_TENORS = [0.5, 1.0, 2.0, 3.0, 5.0], [0.25]
CAP_VOLS = [[0.0068], [0.0074], [0.0079], [0.0081], [0.0083]]
# Made-up trade terms: 10 million earning 3.40% on the days EURIBOR 3M fixes
# between 2.00% and 3.00%, quarterly for two years.
INDEX, NOTIONAL, COUPON_RATE = "EUR-EURIBOR-3M", 10_000_000.0, 0.0340
LOWER, UPPER = 0.0200, 0.0300
EFFECTIVE, TERMINATION = date(2026, 12, 7), date(2028, 12, 7)
# The single coupon studied in steps 2 to 4: the leg's second period.
START, END, PAID = date(2027, 3, 8), date(2027, 6, 7), date(2027, 6, 9)

# --- 1. Mark the EUR market with its cap vols ----------------------------------
# The recipe builds the €STR discount curve and the EURIBOR 3M projection from
# the sheet. A range accrual is a strip of options on daily fixings, so it
# also needs vols: the cap vol grid is joined under the currency it prices.
surface = hlx.vols.RateVolSurface(CAP_EXPIRIES, CAP_TENORS, CAP_VOLS, vol_convention=hlx.vols.VolConvention.Normal)
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE).with_cap_vols("EUR", surface)
print(market.contents())


def coupon(lower, upper):
    """The studied coupon with the range [lower, upper]."""
    return hlx.legs.range_accrual_coupon(
        "EUR", START, END, PAID, notional=NOTIONAL, fixed_rate=COUPON_RATE, day_count=hlx.dates.DayCountFraction.Act360,
        index=INDEX, lower=lower, upper=upper,
    )


def rate(one):
    """The rate a coupon is expected to pay, read off its own cashflow row."""
    return hlx.Leg([one], hlx.legs.Direction.Receive, "EUR").cashflow_records(market).to_dict()["rate"][0]


# --- 2. One coupon and the fixings it observes ---------------------------------
# The period has 91 calendar days but only 63 fixings: a weekend or a holiday
# reads the fixing of the business day before it. Each fixing is listed with
# the number of days that read it. Beyond a discount curve the coupon needs
# the EURIBOR projection, for each day's forward, and the cap vols, for the
# chance that day's fixing lands in range.
target = hlx.Calendar("EUTA")
studied = coupon(LOWER, UPPER)
assert target.is_business_day(START), "the first day reads its own fixing"
fixings = []  # [fixing date, calendar days reading it]
for offset in range((END - START).days):
    day = START + timedelta(offset)
    if target.is_business_day(day):
        fixings.append([day, 1])
    else:
        fixings[-1][1] += 1
days = sum(count for _, count in fixings)
needs = hlx.Leg([studied], hlx.legs.Direction.Receive, "EUR").market_data_needs()
print(f"{studied.kind()} from {studied.accrual_start()} to {studied.accrual_end()}, paid {studied.payment_date()}")
print(f"{days} days read {len(fixings)} fixings, first {fixings[0][0]}, last {fixings[-1][0]}")
print(f"three-day fixings {sum(1 for _, count in fixings if count == 3)}, accrual fraction {studied.year_fraction():.8f}")
print("needs", needs)
assert days == (END - START).days == 91
assert abs(studied.year_fraction() - days / 360) < 1e-15
assert ("projection", INDEX) in needs and ("cap_vol", "EUR") in needs

# --- 3. The rate by hand, one digital pair per fixing ---------------------------
# The chance a fixing ends in range is the chance it ends above the lower
# bound less the chance it ends above the upper. Each is a digital call: a
# EURIBOR coupon fixing that day, made to pay 1 above the strike and nothing
# else, shows the probability as its rate. Weighting each fixing by the days
# that read it gives the expected fraction of days in range, and the coupon
# rate times that fraction is the rate the range accrual reports.
def chance_above(strike):
    """P(fixing > strike) for every fixing of the period, off the cap vols."""
    dailies = []
    for fixing, _ in fixings:
        value = target.advance(fixing, "2B")  # EURIBOR fixes for value two days on
        dailies.append(
            hlx.legs.ibor_coupon(
                "EUR", value, value + timedelta(30), value + timedelta(30), notional=1.0, index=INDEX,
                day_count=hlx.dates.DayCountFraction.Act360, fixing_date=fixing, fixing_window=hlx.legs.FixingWindowRule.IndexTenor,
            )
        )
    digital = hlx.Leg(dailies, hlx.legs.Direction.Receive, "EUR").with_digital(call=(strike, 1.0, True), naked=True)
    return digital.cashflow_records(market).to_dict()["rate"]


in_range = [low - high for low, high in zip(chance_above(LOWER), chance_above(UPPER))]
fraction = sum(count * chance for (_, count), chance in zip(fixings, in_range)) / days
reported = rate(studied)
print(f"chance in range: first fixing {in_range[0]:.6%}, last fixing {in_range[-1]:.6%}")
print(f"expected fraction of days in range {fraction:.6%}")
print(f"rate by hand {COUPON_RATE * fraction:.8%}  reported {reported:.8%}")
assert all(0.0 < chance < 1.0 for chance in in_range)
assert in_range[-1] < in_range[0], "a later fixing has more time to wander out"
assert abs(COUPON_RATE * fraction - reported) < 1e-12

# --- 4. The limits ---------------------------------------------------------------
# A range no fixing can leave pays the whole coupon rate: the trade is a fixed
# coupon. A range no fixing can reach pays nothing. And because each day is
# either below, inside or above, two ranges that share an edge are worth what
# the range spanning both is worth.
always, never = rate(coupon(-0.50, 0.50)), rate(coupon(0.40, 0.50))
halves = rate(coupon(0.0100, 0.0250)) + rate(coupon(0.0250, 0.0400))
whole = rate(coupon(0.0100, 0.0400))
print(f"always in range {always:.8%}  never in range {never:.8%}")
print(f"1.00%-2.50% plus 2.50%-4.00% {halves:.8%}  1.00%-4.00% {whole:.8%}")
assert abs(always - COUPON_RATE) < 1e-12 and abs(never) < 1e-12
assert abs(halves - whole) < 1e-12
assert never < reported < whole < always, "a wider range is worth more"

# --- 5. A leg against EURIBOR ------------------------------------------------------
# Eight quarterly coupons, received against paying plain EURIBOR 3M on the
# same schedule. The expected rate falls coupon by coupon: the forwards sit
# mid-range, but the further out a fixing is, the more room it has to leave.
# At 3.40% the range accrual is worth less than the EURIBOR it is swapped for.
# Its value is proportional to the coupon rate, so the fair rate is a ratio.
quarterly = hlx.dates.schedule(EFFECTIVE, TERMINATION, hlx.dates.Frequency.Quarterly, target)
pays = quarterly.payment_dates(2, target)


def range_leg(shift=0.0, fixed_rate=COUPON_RATE):
    """The range accrual leg, received, its range moved by `shift`."""
    return hlx.legs.range_accrual_leg(
        quarterly, pays, "EUR", notional=NOTIONAL, fixed_rate=fixed_rate, day_count=hlx.dates.DayCountFraction.Act360,
        index=INDEX, lower=LOWER + shift, upper=UPPER + shift, direction=hlx.legs.Direction.Receive, discount="EUR",
    )


floating = hlx.legs.ibor_leg(
    quarterly, pays, "EUR", notional=NOTIONAL, index=INDEX, day_count=hlx.dates.DayCountFraction.Act360,
    direction=hlx.legs.Direction.Pay, discount="EUR",
)
table = range_leg().cashflow_records(market).to_dict()
for paid, expected, pv in zip(table["payment_date"], table["rate"], table["pv"]):
    print(f"paid {paid}  expected rate {expected:.6%}  pv {pv:,.2f}")
received, paid_away = range_leg().npv(market), floating.npv(market)
fair = COUPON_RATE * -paid_away / received
print(f"range accrual {received:,.2f}  EURIBOR paid {paid_away:,.2f}  net {received + paid_away:,.2f}")
print(f"fair coupon rate {fair:.6%}")
assert table["rate"][1] == reported, "the leg's second coupon is the one studied"
assert table["rate"] == sorted(table["rate"], reverse=True) and table["rate"][-1] > 0.0
assert abs(sum(table["pv"]) - received) < 1e-6
assert received + paid_away < 0.0 and fair > COUPON_RATE
assert abs(range_leg(fixed_rate=fair).npv(market) + paid_away) < 1e-6

# --- 6. Shifting the range ---------------------------------------------------------
# The range is one percentage point wide wherever it sits. Centred near the
# forwards it catches the most days; moved up or down it catches fewer, and
# the leg loses value both ways. This is the investor's risk: a range accrual
# is short volatility and hurt by a move in either direction.
SHIFTS = (-0.0100, -0.0050, 0.0, 0.0050, 0.0100)
values = [range_leg(shift).npv(market) for shift in SHIFTS]
for shift, value in zip(SHIFTS, values):
    print(f"range {LOWER + shift:.2%} to {UPPER + shift:.2%}  leg {value:,.2f}")
assert values[0] < values[1] < values[2] > values[3] > values[4] > 0.0
assert values[2] == received
