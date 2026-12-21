"""CMS coupons: a coupon that pays a swap rate.

What it is
    A constant-maturity-swap (CMS) coupon pays the par rate of a swap of a
    fixed tenor, say ten years, observed at the coupon's fixing and paid at
    the end of a short accrual period. Insurers and pension funds use CMS legs
    to receive the long end of the curve without holding long swaps; a CMS
    spread coupon pays the difference of two swap rates, a bet on the curve's
    slope.

Convention
    The EUR swap index here is the EURIBOR 3M swap of the sheet: annual
    30/360 fixed against quarterly EURIBOR 3M. A CMS coupon fixes two TARGET
    days before it starts accruing and pays once. Because a swap rate is the
    natural forward only under the annuity of that swap, paying it once on
    another date shifts its expectation: the convexity adjustment, here read
    off the swaption smile under the linear terminal swap rate (TSR) model,
    whose one parameter is a mean reversion.

What it shows
    1. one market from the EUR close and a swaption vol grid;
    2. the CMS rate exceeds the forward swap rate: the adjustment is positive;
    3. a CMS call less a CMS put is the CMS rate less the strike;
    4. a CMS spread coupon with no option pays the difference of two CMS
       rates, whatever the correlation;
    5. as a coupon in a leg it fixes two days early, pays the rate above, and
       is worth its amount discounted;
    6. more vol, more convexity.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
    `market` module. The swaption vol grid and the coupon terms below are
    made up for illustration, not a market record.

Run (from examples/python)
    python -m cashflows.cms_coupons
    cargo run -p helixio-examples --example cashflows-cms_coupons
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

# Made-up data for illustration, not a market record: normal swaption vols by
# expiry (rows, years) and underlying swap tenor (columns, years).
EXPIRIES, TENORS = [0.5, 1.0, 2.0, 5.0], [2.0, 10.0, 30.0]
VOLS = [
    [0.0072, 0.0069, 0.0064],
    [0.0075, 0.0071, 0.0066],
    [0.0078, 0.0073, 0.0068],
    [0.0080, 0.0075, 0.0070],
]
# Made-up coupon terms: 9 million on the 10Y EUR swap rate, accruing from
# Monday 8 November 2027 to Tuesday 8 February 2028; it fixes Thursday 4
# November. The TSR mean reversion is 1.5%.
INDEX, NOTIONAL = "EUR-EURIBOR-3M-IRS", 9_000_000.0
ACCRUAL_START, FIXING, PAYMENT = dt.date(2027, 11, 8), dt.date(2027, 11, 4), dt.date(2028, 2, 8)
REVERSION, STRIKE = 0.015, 0.0290

# --- 1. Mark the market with its swaption vols ---------------------------------
# Curves from the sheet; the swaption smile, which no recipe builds from swap
# quotes, joined under the currency it prices. A CMS rate needs both: the
# curves give the forward swap rate and its annuity, the smile prices the
# swaptions whose strip replicates the convexity.


def marked(scale=1.0):
    surface = hlx.vols.RateVolSurface(
        EXPIRIES, TENORS, [[v * scale for v in row] for row in VOLS], vol_convention=hlx.vols.VolConvention.Normal
    )
    return hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE).with_swaption_vols("EUR", surface)


market = marked()

# --- 2. The CMS rate and its convexity adjustment ------------------------------
# The forward swap rate is what a swap starting on the fixing date is struck
# at today. A CMS coupon pays that rate once, three months later, not as a
# stream of annuity payments, so a receiver is long convexity: when rates
# rise the coupon pays more and is discounted less steeply than the swap
# itself would be. The adjusted rate is above the forward.
forward, cms = hlx.rates.cms_rate(INDEX, "10Y", FIXING, PAYMENT, market=market, mean_reversion=REVERSION)
print(f"10Y forward swap rate  {forward:.6%}")
print(f"10Y CMS rate           {cms:.6%}  (adjustment {(cms - forward) * 1e4:.2f}bp)")
assert cms > forward, "the convexity adjustment is positive"

# --- 3. CMS caplet and floorlet ------------------------------------------------
# A CMS call pays max(S - K, 0), a put max(K - S, 0), both on the paid-once
# swap rate S. Their difference is S - K whatever S turns out to be, so call
# less put is the CMS rate less the strike: put-call parity, which holds
# because both are replicated off the same smile.
call = hlx.rates.cms_option(INDEX, "10Y", FIXING, PAYMENT, market=market, mean_reversion=REVERSION, strike=STRIKE, kind=hlx.products.OptionKind.Call)
put = hlx.rates.cms_option(INDEX, "10Y", FIXING, PAYMENT, market=market, mean_reversion=REVERSION, strike=STRIKE, kind=hlx.products.OptionKind.Put)
print(f"call {call:.6%}  put {put:.6%}  call - put {call - put:.6%}  CMS - K {cms - STRIKE:.6%}")
assert call > 0.0 and put > 0.0
assert abs((call - put) - (cms - STRIKE)) < 1e-12

# --- 4. A CMS spread coupon -----------------------------------------------------
# A 10Y-less-2Y spread coupon is a steepener. With no cap or floor on it, its
# value is linear in the two rates, so the correlation between them does not
# enter: it pays the difference of the two adjusted rates. The correlation
# only matters once an option sits on the spread.
_, cms_2y = hlx.rates.cms_rate(INDEX, "2Y", FIXING, PAYMENT, market=market, mean_reversion=REVERSION)
spreads = [
    hlx.rates.cms_spread_coupon_rate(INDEX, "10Y", "2Y", FIXING, PAYMENT, market=market, mean_reversion=REVERSION, correlation=rho)
    for rho in (0.5, 0.9)
]
print(f"2Y CMS rate {cms_2y:.6%}; 10Y less 2Y {spreads[0]:.6%} at rho 0.5, {spreads[1]:.6%} at rho 0.9")
assert all(abs(s - (cms - cms_2y)) < 1e-12 for s in spreads)

# --- 5. The coupon in a leg ----------------------------------------------------
# Built as a coupon on the same mean reversion, the CMS rate takes its fixing
# from the index: two TARGET business days before the accrual starts. Its
# cashflow row carries the fixing date, the adjusted rate from step 2 and the
# amount notional x rate x ACT/360 fraction; with one payment, the leg is
# worth that amount discounted on €STR.
coupon = hlx.legs.cms_coupon(
    INDEX, "10Y", ACCRUAL_START, PAYMENT, PAYMENT, notional=NOTIONAL, day_count=hlx.dates.DayCountFraction.Act360,
    mean_reversion=REVERSION,
)
leg = hlx.Leg([coupon], hlx.legs.Direction.Receive, "EUR")
row = leg.cashflow_records(market).to_dict()
npv = leg.npv(market)
print(f"fixes {row['fixing_date'][0]}  rate {row['rate'][0]:.6%}  amount {row['amount'][0]:,.2f}  npv {npv:,.2f}")
assert row["fixing_date"][0] == FIXING
assert abs(row["rate"][0] - cms) < 1e-12
assert abs(row["amount"][0] - NOTIONAL * cms * (PAYMENT - ACCRUAL_START).days / 360) < 1e-6
assert abs(npv - row["amount"][0] * market.curve("discount(EUR)").discount(PAYMENT)) < 1e-6

# --- 6. More vol, more convexity -----------------------------------------------
# The adjustment is the value of the convexity the receiver is long, so it
# grows with the smile's level. The forward swap rate is read off the curves
# alone and does not move.
forward_up, cms_up = hlx.rates.cms_rate(INDEX, "10Y", FIXING, PAYMENT, market=marked(scale=1.5), mean_reversion=REVERSION)
print(f"vols x1.5: adjustment {(cms_up - forward_up) * 1e4:.2f}bp against {(cms - forward) * 1e4:.2f}bp")
assert forward_up == forward
assert cms_up - forward_up > cms - forward
