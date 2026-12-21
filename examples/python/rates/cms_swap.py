"""A EUR CMS swap at the 2 November 2026 close, in six steps.

What it is
    A constant-maturity swap (CMS) pays, each period, the swap rate of a fixed
    tenor as it fixes then: here the 10-year EUR swap rate, reset quarterly
    for five years, against a fixed leg. It lets an investor or an insurer
    take a view on (or hedge) the level of long rates while holding a short
    trade, and it is the building block of steepeners and CMS-linked notes.

Convention
    The 10Y CMS index is the EUR-EURIBOR-3M-IRS swap rate (annual 30/360
    fixed against EURIBOR 3M), fixing two TARGET days before each CMS period
    starts and paid at its end, accruing on Act/360. A coupon pays the swap
    rate at fixing, but on its own payment date rather than across the swap's
    annuity, so its expected value is the forward swap rate plus a convexity
    adjustment. The adjustment is computed with the linear terminal swap rate
    model off the swaption vol for the CMS tenor, at a chosen mean reversion.

What it shows
    1. a EUR market marked from the close, carrying a normal swaption grid;
    2. a CMS rate: the forward swap rate plus a positive convexity adjustment,
       larger for a later fixing;
    3. the adjustment is vol: with (almost) no vol the CMS rate is the forward;
    4. receive the 10Y CMS quarterly against 2.75% fixed, and the par spread
       that makes it worth nothing;
    5. the spread is linear in value, and the convexity is worth money;
    6. a cap on the CMS coupons gives value away.

Market
    `EUR_CLOSE` (made-up €STR OIS and EURIBOR 3M swap closes) from the shared
    `market` module. The swaption vol grid below is made-up data for
    illustration, not a market record; so are the trade terms.

Run (from examples/python)
    python -m rates.cms_swap
    cargo run -p helixio-examples --example rates-cms_swap
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

# Made-up data for illustration, not a market record: EUR normal swaption
# vols, one row per option expiry (years), one column per swap tenor (years).
EXPIRIES = [0.25, 1.0, 2.0, 5.0, 10.0]
TENORS = [1.0, 5.0, 10.0, 30.0]
VOLS = [
    [0.0078, 0.0081, 0.0079, 0.0072],
    [0.0082, 0.0084, 0.0081, 0.0074],
    [0.0084, 0.0085, 0.0082, 0.0075],
    [0.0083, 0.0083, 0.0080, 0.0073],
    [0.0079, 0.0079, 0.0076, 0.0070],
]
INDEX, CMS_TENOR = "EUR-EURIBOR-3M-IRS", "10Y"
MEAN_REVERSION = 0.01  # the linear TSR model's, for the convexity adjustment
NOTIONAL, FIXED = 20e6, 0.0275


def grid(rows):
    return hlx.vols.RateVolSurface(EXPIRIES, TENORS, rows, hlx.vols.VolConvention.Normal)


# --- 1. Mark the market and pin the swaption vols ------------------------------
# The EUR recipe builds €STR discounting and the EURIBOR 3M projection, which
# together give every forward 10Y swap rate. The swaption grid gives how much
# each of those rates may move by its fixing: the input to the convexity
# adjustment. A second market with (almost) no vol isolates that adjustment.
curves = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE)
market = curves.with_swaption_vols("EUR", grid(VOLS))
still = curves.with_swaption_vols("EUR", grid([[1e-6] * len(TENORS) for _ in EXPIRIES]))
print(f"2Y x 10Y swaption vol {market.swaption_vols('EUR').vol(2.0, 10.0) * 1e4:.1f}bp")

# --- 2. A CMS rate ---------------------------------------------------------------
# A coupon fixing in two years and paid a quarter later. Its forward is the
# par rate of the 10Y swap starting then; the CMS rate is above it, because a
# swap rate paid once, on a fixed date, is a convex payoff in the rate when
# measured against the swap's own annuity. The later the fixing, the more the
# rate can move before it, and the larger the adjustment.
near = hlx.rates.cms_rate(INDEX, CMS_TENOR, dt.date(2028, 11, 2), dt.date(2029, 2, 6), market=market, mean_reversion=MEAN_REVERSION)
far = hlx.rates.cms_rate(INDEX, CMS_TENOR, dt.date(2031, 11, 3), dt.date(2032, 2, 4), market=market, mean_reversion=MEAN_REVERSION)
for label, (forward, rate) in (("2Y fixing", near), ("5Y fixing", far)):
    print(f"{label}: forward {forward:.5%}  CMS {rate:.5%}  adjustment {1e4 * (rate - forward):.2f}bp")
assert near[1] > near[0] and far[1] > far[0], "the adjustment is positive"
assert far[1] - far[0] > near[1] - near[0], "and grows with time to fixing"

# --- 3. The adjustment is vol ----------------------------------------------------
# The linear TSR adjustment is proportional to the swap rate's variance up to
# fixing. With the vol taken (almost) to nothing the CMS rate is the forward.
forward, rate = hlx.rates.cms_rate(INDEX, CMS_TENOR, dt.date(2028, 11, 2), dt.date(2029, 2, 6), market=still, mean_reversion=MEAN_REVERSION)
print(f"no vol: forward {forward:.5%}  CMS {rate:.5%}")
assert abs(forward - near[0]) < 1e-12, "the vol does not move the forward"
assert abs(rate - forward) < 1e-8, "no vol, no adjustment"

# --- 4. A CMS swap -----------------------------------------------------------------
# Receive the 10Y CMS rate quarterly for five years (Act/360, plus a spread),
# pay 2.75% fixed annually on 30/360. The fixed leg is the template swap's
# own, turned to pay; the CMS leg runs on a quarterly TARGET schedule over the
# same dates. The par spread is the margin on the CMS leg that makes the
# swap worth nothing: negative here, since the CMS rates sit above 2.75%.
vanilla = (
    hlx.templates.get(INDEX).swap(MARKET_DATE).with_maturity("5Y")
    .with_notional(NOTIONAL).with_fixed_rate(FIXED).build()
)
dates = dict(vanilla.contract_dates())
schedule = hlx.dates.schedule(dates["effective"], dates["termination"], hlx.dates.Frequency.Quarterly, hlx.Calendar("EUTA"), hlx.dates.BusinessDayConvention.ModifiedFollowing)
fixed_paid = hlx.Leg(vanilla.legs()[0].coupons(), hlx.legs.Direction.Pay, "EUR")


def cms(spread=0.0, cap=None):
    return hlx.products.cms_swap(
        INDEX, CMS_TENOR, schedule, hlx.dates.DayCountFraction.Act360, notional=NOTIONAL, other=fixed_paid,
        spread=spread, mean_reversion=MEAN_REVERSION, cap=cap,
    )


npv = cms().npv(market)
par = cms().par_spread(market)
print(f"receive 10Y CMS vs pay {FIXED:.2%}: {npv:,.2f}; par spread {1e4 * par:.2f}bp")
assert npv > 0.0, "10Y rates above 2.75%, so the CMS receiver is in the money"
assert abs(cms(par).npv(market)) < 1e-6, "at its par spread the swap is worth nothing"

# --- 5. Spread and convexity -----------------------------------------------------
# A spread adds the same amount to every CMS coupon, so value moves linearly
# with it: equal steps, equal amounts (the CMS leg's annuity per unit of
# spread). The convexity adjustment is real money to the CMS receiver: on the
# market with no vol the same swap is worth less.
steps = [cms(s).npv(market) for s in (0.0, 0.0010, 0.0020)]
flat = cms().npv(still)
print(f"+10bp spread adds {steps[1] - steps[0]:,.2f}; the convexity is worth {npv - flat:,.2f}")
assert abs((steps[1] - steps[0]) - (steps[2] - steps[1])) < 1e-6, "linear in the spread"
assert npv > flat, "the receiver owns the convexity"

# --- 6. A cap on the CMS coupons ------------------------------------------------
# Capping every CMS coupon at 3.50% sells the receiver's upside: each coupon
# is the CMS rate less a caplet on it, so the capped swap is worth less. A cap
# no rate could reach gives nothing away.
capped = cms(cap=0.0350).npv(market)
unreachable = cms(cap=0.2000).npv(market)
print(f"coupons capped at 3.50%: {capped:,.2f}; at 20%: {unreachable:,.2f}")
assert capped < npv, "a cap gives value away"
assert abs(unreachable - npv) < 1e-2, "an unreachable cap is worth nothing"
