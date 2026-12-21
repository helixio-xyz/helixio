"""Eight contracts on one explicit EUR payment schedule at the 2 November 2026 close, in seven steps.

What it is
    Most swaps are booked from a template: a start, a tenor, and the market's
    conventions fill in the dates. A scheduled contract is the other kind. Its
    term sheet lists every date, and its rate, notional or reset pattern may
    change from one period to the next. This example books nine of them on
    one list of dates: a swap whose fixed rate steps up, the right to enter it or cancel it,
    the same swap with two EURIBOR resets per payment, a swap of
    inflation-indexed coupons against EURIBOR, two notes paying the five-year
    swap rate, one repaid at maturity and one in instalments, a swap of
    EURIBOR 3M against EURIBOR 6M, and a bond whose face is drawn in stages.

Convention
    Every leg accrues on Act/360 between the listed dates and pays on each
    period's end date. EURIBOR 3M fixes two TARGET days before each period and
    is discounted on €STR. The EUR-EURIBOR-3M-IRS template supplies the index
    and the exercise calendar; the legs supply everything else. Grouped resets
    compound within a payment: (1 + L1 t1)(1 + L2 t2) - 1. An indexed coupon
    pays its real rate scaled by I(t - 3 months) / I(base), and the indexed
    principal the same ratio of the notional. The exercise right is valued on
    a one-factor Hull-White lattice and the swap-rate (CMS) coupons by
    replication off the swaption vols. The float-float swap and the drawdown
    bond use every second date: EURIBOR 6M fixes two TARGET days before each
    half-year period, and the bond shows each later drawing as a negative
    principal row on the date it is paid out.

What it shows
    1. a EUR market marked from the close, with the model, vols and price
       index the first six contracts read;
    2. a swap whose fixed rate steps up: the fixed side rebuilt from each step;
    3. the right to enter it on either of two dates: worth more than the right
       on one date alone;
    4. two resets per payment: each grouped coupon rebuilt from its two
       quarterly rates;
    5. inflation-indexed coupons against EURIBOR: exchanging full principal or
       only its growth is worth the same;
    6. a bullet and an amortising swap-rate note: each repays its face, and
       each is worth its rows;
    7. a float-float swap and a drawdown bond: the swap is its two legs, on a
       EURIBOR 6M curve solved for it, and the bond is its rows discounted by
       hand.

Market
    `EUR_CLOSE` (made-up €STR OIS and EURIBOR 3M swap closes) and `EUR_HICPXT`
    (made-up index prints) from the shared `market` module. The swaption vols,
    the Hull-White parameters, the forward index levels, the EURIBOR 6M swap
    closes and every trade term below are made-up data for illustration, not a
    market record. The shared market holds no EURIBOR 6M curve, so step 7
    solves one from those closes.

Run (from examples/python)
    python -m rates.scheduled_products
    cargo run -p helixio-examples --example rates-scheduled_products
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, EUR_HICPXT, MARKET_DATE

# The term sheet's dates: eight quarterly periods from Thursday 4 February
# 2027, each date a TARGET business day.
DATES = [
    dt.date(2027, 2, 4),
    dt.date(2027, 5, 4),
    dt.date(2027, 8, 4),
    dt.date(2027, 11, 4),
    dt.date(2028, 2, 4),
    dt.date(2028, 5, 4),
    dt.date(2028, 8, 4),
    dt.date(2028, 11, 6),
    dt.date(2029, 2, 5),
]
PAYMENTS = DATES[1:]
NOTIONAL = 20e6
# Made-up terms: a fixed rate stepping up 15bp every half year; a 0.60% real
# coupon on the September 2026 index level; a note repaid in eight equal parts.
STEPS = [0.0240, 0.0240, 0.0255, 0.0255, 0.0270, 0.0270, 0.0285, 0.0285]
REAL_COUPON, LAG_MONTHS = 0.006, 3
FACES = [NOTIONAL * (8 - i) / 8 for i in range(8)]
# Made-up data for illustration, not a market record: normal swaption vols by
# expiry (rows, years) and swap tenor (columns, years); Hull-White mean
# reversion 3% and a short-rate vol of 85bp a year; and HICPxT levels the index
# curve passes through after the last print, about 2% a year.
EXPIRIES, TENORS = [0.5, 1.0, 2.0, 5.0], [2.0, 10.0, 30.0]
VOLS = [
    [0.0072, 0.0069, 0.0064],
    [0.0075, 0.0071, 0.0066],
    [0.0078, 0.0073, 0.0068],
    [0.0080, 0.0075, 0.0070],
]
MEAN_REVERSION, SIGMA = 0.03, 0.0085
FORWARD_LEVELS = [
    (dt.date(2027, 7, 1), 106.10),
    (dt.date(2028, 7, 1), 108.20),
    (dt.date(2029, 7, 1), 110.35),
]
CODE, INDEX, PRICE_INDEX = "EUR-EURIBOR-3M-IRS", "EUR-EURIBOR-3M", "EUR-HICPXT"
# Made-up data for illustration, not a market record: EURIBOR 6M swap closes,
# some 8bp to 11bp above the 3M swaps on the shared sheet (the same closes as
# rates/float_float_swaption).
EURIBOR_6M_CLOSE = {
    "1Y": 0.02642,
    "2Y": 0.02625,
    "3Y": 0.02648,
    "5Y": 0.02731,
    "7Y": 0.02823,
    "10Y": 0.02957,
}
# Made-up terms: EURIBOR 6M paid less 8bp; a 3.50% bond whose face is drawn in
# four equal parts, one at the start of each half-year period.
BASIS_SPREAD, BOND_COUPON = -0.0008, 0.035
DRAWN = [NOTIONAL * (i + 1) / 4 for i in range(4)]

# --- 1. Mark the EUR market ----------------------------------------------------
# The recipe builds the €STR discount curve and the EURIBOR 3M projection from
# the close. The rest is joined by hand, each piece for one contract: the
# Hull-White parameters for the exercise right, the swaption vols for the
# swap-rate coupons, and the price index curve, which starts at the last
# published level (September 2026), for the indexed coupons.
last_month, last_level = EUR_HICPXT[-1]
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_hull_white("EUR", MEAN_REVERSION, SIGMA)
    .with_swaption_vols("EUR", hlx.vols.RateVolSurface(EXPIRIES, TENORS, VOLS, vol_convention=hlx.vols.VolConvention.Normal))
    .with_inflation_curve(
        PRICE_INDEX, hlx.curves.InflationCurve(MARKET_DATE, [(last_month, last_level), *FORWARD_LEVELS])
    )
)
print("market holds:", market.contents())
schedule = hlx.dates.Schedule.from_dates(DATES)
template = hlx.templates.get(CODE)
terms = dict(notional=NOTIONAL, day_count="ACT/360")
assert len(schedule.dates()) == len(STEPS) + 1, "one period per step"

# --- 2. A swap whose fixed rate steps up ---------------------------------------
# The fixed leg takes one rate per period; the floating leg is plain EURIBOR
# 3M on the same dates. Each fixed coupon is notional x its own rate x its
# year fraction, so the fixed side is rebuilt step by step from the discount
# factors, and the swap is its two legs.
fixed = hlx.legs.fixed_rate_leg(
    schedule, PAYMENTS, "EUR", fixed_rate=STEPS, **terms,
    direction=hlx.legs.Direction.Pay, discount="EUR",
)
floating = hlx.legs.ibor_leg(
    schedule, PAYMENTS, "EUR", index=INDEX, **terms,
    direction=hlx.legs.Direction.Receive, discount="EUR",
)
stepped = template.nonstandard_swap(fixed, floating)
fixed_rows = fixed.cashflow_records(market).to_dict()
by_hand = -sum(
    NOTIONAL * rate * tau * market.discount_factor("EUR", paid)
    for rate, tau, paid in zip(STEPS, fixed_rows["year_fraction"], PAYMENTS)
)
value = stepped.npv(market)
print(f"stepped swap {value:,.2f}: fixed {fixed.npv(market):,.2f}, EURIBOR {floating.npv(market):,.2f}")
assert abs(fixed.npv(market) - by_hand) < 1e-6, "the fixed side is its steps, discounted"
assert abs(value - (fixed.npv(market) + floating.npv(market))) < 1e-6, "the swap is its two legs"

# --- 3. The right to enter it --------------------------------------------------
# The holder may enter the swap at its start, or a year later into the four
# periods that remain. The lattice exercises on whichever date is worth more
# as rates turn out, so two dates are worth more than either alone, and a
# right is never worth less than nothing.
start, a_year_on = DATES[0], DATES[4]
right = template.nonstandard_swaption(stepped, [start, a_year_on])
either = right.npv(market)
cancellable = hlx.products.scheduled_callable_swap(right).npv(market)
assert cancellable >= value
print(f"holder can cancel {cancellable:,.2f}")
first_only = template.nonstandard_swaption(stepped, [start]).npv(market)
second_only = template.nonstandard_swaption(stepped, [a_year_on]).npv(market)
print(f"exercise on either date {either:,.2f}; first only {first_only:,.2f}; second only {second_only:,.2f}")
assert either >= max(first_only, second_only) > 0.0, "a second date cannot hurt"
assert either > value, "the right is worth more than the obligation"

# --- 4. Two resets per payment -------------------------------------------------
# Group the eight quarterly EURIBOR periods in pairs: the same eight fixings,
# but four payments, each compounding its two resets. The grouped amount is
# N x ((1 + L1 t1)(1 + L2 t2) - 1), rebuilt here from the quarterly rows. The
# first reset of each pair is paid a quarter later than before, with interest
# at EURIBOR rather than €STR, so the swap is worth slightly more.
paired = floating.group_resets(2)
grouped = template.multiple_reset_swap(fixed, paired)
quarterly = floating.cashflow_records(market).to_dict()
paired_rows = paired.cashflow_records(market).to_dict()
for i, amount in enumerate(paired_rows["amount"]):
    growth = 1.0
    for rate, tau in zip(quarterly["rate"][2 * i : 2 * i + 2], quarterly["year_fraction"][2 * i : 2 * i + 2]):
        growth *= 1.0 + rate * tau
    assert abs(amount - NOTIONAL * (growth - 1.0)) < 1e-6, "a grouped coupon compounds its two resets"
print(f"{len(paired_rows['amount'])} grouped payments: {[f'{a:,.2f}' for a in paired_rows['amount']]}")
print(f"grouped swap {grouped.npv(market):,.2f}; quarterly swap {value:,.2f}")
assert len(paired_rows["amount"]) * 2 == len(quarterly["amount"])
assert grouped.npv(market) > value, "compounding at EURIBOR beats discounting at €STR"

# --- 5. Indexed coupons against EURIBOR ----------------------------------------
# The indexed leg pays a 0.60% real coupon scaled by the index, and at
# maturity the notional's growth with the index. Settling the growth only, or
# exchanging the full indexed principal against the full nominal one, is the
# same cash: the two notionals cancel on the last date.
real = hlx.legs.cpi_leg(
    schedule, PAYMENTS, "EUR", index=PRICE_INDEX, fixed_rate=REAL_COUPON, base_index=last_level,
    lag_months=LAG_MONTHS, **terms,
    direction=hlx.legs.Direction.Pay, discount="EUR",
)
indexed = template.periodic_cpi_swap(real, floating)
exchanged = template.periodic_cpi_swap(real, floating, growth_only=False)
rows = indexed.cashflow_records(market).to_dict()
uplift = rows["amount"][rows["kind"].index("CpiRedemption")]
print(f"indexed swap {indexed.npv(market):,.2f}; index growth paid at maturity {uplift:,.2f}")
assert abs(indexed.npv(market) - exchanged.npv(market)) < 1e-6, "the notionals cancel"
assert 0.0 < uplift < NOTIONAL, "growth only: the uplift, not the principal"

# --- 6. A bullet and an amortising swap-rate note ------------------------------
# Both notes pay the five-year swap rate each quarter. The bullet repays its
# face on the last date; the amortising note repays an eighth on every payment
# date and pays its coupon on what is left. Either way the principal rows add
# up to the face, and the note is worth its rows.


def swap_rate_leg(face):
    """Quarterly coupons on the five-year EUR swap rate, on `face`."""
    return hlx.legs.cms_leg(
        schedule, PAYMENTS, CODE, "5Y", notional=face, day_count=hlx.dates.DayCountFraction.Act360, direction=hlx.legs.Direction.Receive, discount="EUR"
    )


bullet = template.cms_rate_bond(swap_rate_leg(NOTIONAL))
amortising = template.amortising_cms_rate_bond(swap_rate_leg(FACES))
for name, note in (("bullet", bullet), ("amortising", amortising)):
    table = note.cashflow_records(market).to_dict()
    repaid = [a for kind, a in zip(table["kind"], table["amount"]) if kind == "Redemption"]
    coupons = sum(a for kind, a in zip(table["kind"], table["amount"]) if kind == "Cms")
    print(f"{name}: {len(repaid)} repayments, coupons {coupons:,.2f}, value {note.npv(market):,.2f}")
    assert abs(sum(repaid) - NOTIONAL) < 1e-6, "the principal rows repay the face"
    assert abs(sum(table["pv"]) - note.npv(market)) < 1e-6, "the note is worth its rows"
assert amortising.npv(market) < bullet.npv(market), "the swap rate is above the €STR curve, so principal left out longer earns more"

# --- 7. A float-float swap and a drawdown bond ---------------------------------
# Both contracts use every second date: four half-year periods. The swap
# receives the EURIBOR 3M leg of step 2 and pays EURIBOR 6M less 8bp. The
# recipe builds no 6M curve, so one is solved from the made-up 6M swap closes
# on the recipe's €STR curve and joined to the market. The swap is its two
# legs, and the 8bp is worth spread x notional x the sum of each period's year
# fraction x discount factor. The bond pays 3.50% on the face drawn so far: a
# quarter is out from the start, the holder pays out another quarter on each
# of the next three dates (a negative principal row), and the full face comes
# back on the last. The bond is those rows, discounted on €STR.
half, half_payments = hlx.dates.Schedule.from_dates(DATES[::2]), DATES[2::2]
calibration_instruments = hlx.calibration.par_calibration_instruments("EUR-EURIBOR-6M-IRS", MARKET_DATE, EURIBOR_6M_CLOSE)
six_month = hlx.calibration.curve(MARKET_DATE, calibration_instruments, discount=market.curve("discount(EUR)")).curve()
market = market.with_projection("EUR-EURIBOR-6M", six_month)


def six_month_leg(spread):
    """Semiannual EURIBOR 6M plus `spread`, paid."""
    return hlx.legs.ibor_leg(
        half, half_payments, "EUR", index="EUR-EURIBOR-6M", spread=spread, **terms, direction=hlx.legs.Direction.Pay, discount="EUR"
    )


other = six_month_leg(BASIS_SPREAD)
basis = hlx.templates.get("EUR-EURIBOR-6M-3M-BASIS").float_float_swap(floating, other)
taus = other.cashflow_records(market).to_dict()["year_fraction"]
annuity = sum(NOTIONAL * tau * market.discount_factor("EUR", paid) for tau, paid in zip(taus, half_payments))
spread_value = other.npv(market) - six_month_leg(0.0).npv(market)
print(
    f"float-float swap {basis.npv(market):,.2f}: EURIBOR quarterly {floating.npv(market):,.2f}, "
    f"semiannual less spread {other.npv(market):,.2f}; the spread is worth {spread_value:,.2f}"
)
assert abs(basis.npv(market) - (floating.npv(market) + other.npv(market))) < 1e-6, "the swap is its two legs"
assert abs(spread_value + BASIS_SPREAD * annuity) < 1e-6, "paying a spread costs spread x annuity"

drawn = hlx.legs.fixed_rate_leg(
    half, half_payments, "EUR", notional=DRAWN, fixed_rate=BOND_COUPON, day_count=hlx.dates.DayCountFraction.Act360,
    direction=hlx.legs.Direction.Receive, discount="EUR",
)
bond = template.generic_bond(drawn)
table = bond.cashflow_records(market).to_dict()
principal = [a for kind, a in zip(table["kind"], table["amount"]) if kind == "Redemption"]
by_hand = sum(a * market.discount_factor("EUR", paid) for a, paid in zip(table["amount"], table["payment_date"]))
print(f"drawdown bond: {len(principal) - 1} later drawings, {principal[-1]:,.2f} repaid, value {bond.npv(market):,.2f}")
assert principal[-1] == NOTIONAL, "the full face comes back on the last date"
assert abs(sum(principal) - DRAWN[0]) < 1e-6, "less the later drawings, the principal rows return the first drawing"
assert abs(by_hand - bond.npv(market)) < 1e-6, "the bond is its rows, discounted"
