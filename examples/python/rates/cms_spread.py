"""CMS spread coupons, a bet on the slope of the swap curve, in 6 steps.

What it is
    A CMS spread coupon pays the difference of two constant-maturity swap
    rates, here the 10Y rate less the 2Y rate, observed at the coupon's fixing
    and paid at the end of its accrual period. It is a steepener: it pays more
    when the curve is steep. Structured notes usually floor the coupon at
    zero, which makes the holder long an option on the spread, and that option
    is where the correlation between the two rates is priced.

Convention
    Both rates are read on the EUR swap index of the sheet (annual 30/360
    fixed against quarterly EURIBOR 3M) and fix two TARGET days before the
    accrual starts. Each rate is taken at its convexity-adjusted mean under
    the linear terminal swap rate (TSR) model, with the at-the-money normal
    swaption vol of its own tenor at the fixing; the two are joined by one
    correlation, so on a normal surface the spread is normal (Bachelier). The
    correlation is a contract number, or `"Market"`: the market's mark for the
    pair of swap indices, read at the fixing.

What it shows
    1. one market from the EUR close, a swaption vol grid and a spread
       correlation by expiry;
    2. the spread coupon pays the difference of two CMS rates, not of two
       forward swap rates;
    3. a spread caplet is worth less the higher the correlation, between two
       limits set by the vols alone;
    4. a spread call less a spread put is the spread less the strike;
    5. a leg of spread coupons on a schedule, read coupon by coupon and worth
       its amounts discounted;
    6. gearing scales the spread, and a floor at zero adds a put on it to
       every coupon.

Limitations
    The spread option reads at-the-money vols only (no smile on either rate)
    and one correlation per fixing; the lognormal case is not shown.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
    `market` module. The swaption vol grid, the correlation term structure
    and the coupon terms below are made up for illustration, not a market
    record.

Run (from examples/python)
    python -m rates.cms_spread
    cargo run -p helixio-examples --example rates-cms_spread
"""

import datetime as dt
import math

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
# Made-up correlation between the 10Y and 2Y swap rates, by option expiry in
# years: 0.90 at one year, falling to 0.75 at five.
CORRELATION = [(1.0, 0.90), (5.0, 0.75)]
# Made-up terms: 10 million on the 10Y rate less the 2Y rate. The single
# coupon fixes Thursday 4 November 2027 and pays Tuesday 8 February 2028; the
# leg pays annually for four years from Monday 8 November 2027.
INDEX, NOTIONAL = "EUR-EURIBOR-3M-IRS", 10_000_000.0
TEN, TWO = f"{INDEX}-10Y", f"{INDEX}-2Y"
FIXING, PAYMENT = dt.date(2027, 11, 4), dt.date(2028, 2, 8)
LEG_START, LEG_END = dt.date(2027, 11, 8), dt.date(2031, 11, 8)
REVERSION, STRIKE = 0.015, 0.0050

# --- 1. Mark the market with swaption vols and a spread correlation -------------
# Curves from the sheet give the two forward swap rates. The swaption grid
# says how far each rate may move before the fixing. Neither says how the two
# move together: that is a third mark, a correlation pinned on the pair of
# swap indices and read, between its pillars, at each coupon's fixing.
surface = hlx.vols.RateVolSurface(EXPIRIES, TENORS, VOLS, vol_convention=hlx.vols.VolConvention.Normal)
curve = hlx.curves.CmsSpreadCorrelationCurve(CORRELATION)
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_swaption_vols("EUR", surface)
    .with_cms_spread_correlation(TEN, TWO, curve)
)
expiry = (FIXING - MARKET_DATE).days / 365
rho_market = market.cms_spread_correlation(TWO, TEN).correlation(expiry)
print(f"fixing in {expiry:.4f} years; the market's correlation there is {rho_market:.4f}")
assert abs(rho_market - (0.90 + (expiry - 1.0) / 4.0 * (0.75 - 0.90))) < 1e-12

# --- 2. Two CMS rates and their spread -----------------------------------------
# Each swap rate paid once, on a date that is not its own annuity's, is worth
# more than its forward: the convexity adjustment, larger for the 10Y rate
# than for the 2Y. A spread coupon with no option on it is linear in the two
# rates, so it pays the difference of the two adjusted rates, a little above
# the difference of the forwards, whatever the correlation.
forward_10y, cms_10y = hlx.rates.cms_rate(INDEX, "10Y", FIXING, PAYMENT, market=market, mean_reversion=REVERSION)
forward_2y, cms_2y = hlx.rates.cms_rate(INDEX, "2Y", FIXING, PAYMENT, market=market, mean_reversion=REVERSION)
spread = hlx.rates.cms_spread_coupon_rate(
    INDEX, "10Y", "2Y", FIXING, PAYMENT, market=market, correlation=0.5, mean_reversion=REVERSION
)
print(f"10Y: forward {forward_10y:.6%}  CMS {cms_10y:.6%}")
print(f"2Y:  forward {forward_2y:.6%}  CMS {cms_2y:.6%}")
print(f"spread coupon rate {spread:.6%}; forward spread {forward_10y - forward_2y:.6%}")
assert abs(spread - (cms_10y - cms_2y)) < 1e-15
assert spread > forward_10y - forward_2y, "the 10Y rate carries the larger adjustment"

# --- 3. A spread caplet against correlation -------------------------------------
# A caplet struck at the spread itself pays only if the curve steepens. The
# spread's variance is s1^2 + s2^2 - 2 rho s1 s2: it falls in a straight line
# as rho rises, and an at-the-money Bachelier option is worth its standard
# deviation over sqrt(2 pi). At rho = -1 the rates move apart and the vols
# add; at rho = +1 they move together and only the difference of the vols is
# left, so the caplet is nearly, not exactly, worthless.
RHOS = (-1.0, 0.0, 0.5, 0.9, 1.0)
caplets = [
    hlx.rates.cms_spread_option(
        INDEX, "10Y", "2Y", FIXING, PAYMENT, market=market, correlation=rho, strike=spread,
        kind=hlx.products.OptionKind.Call, mean_reversion=REVERSION,
    )
    for rho in RHOS
]
for rho, caplet in zip(RHOS, caplets):
    print(f"rho {rho:+.1f}: at-the-money spread caplet {caplet * 1e4:.4f}bp")
assert all(a > b for a, b in zip(caplets, caplets[1:])), "more correlation, less spread vol"
low, high = caplets[0] ** 2, caplets[-1] ** 2
for rho, caplet in zip(RHOS, caplets):
    assert abs(caplet**2 - ((1.0 - rho) * low + (1.0 + rho) * high) / 2.0) < 1e-15, "variance linear in rho"
scale = math.sqrt(2.0 * math.pi / expiry)
vol_sum, vol_gap = caplets[0] * scale, caplets[-1] * scale
print(f"implied vols: {(vol_sum + vol_gap) / 2 * 1e4:.2f}bp and {(vol_sum - vol_gap) / 2 * 1e4:.2f}bp")
assert abs((vol_sum + vol_gap) / 2 - surface.vol(expiry, 2.0)) < 1e-6, "the 2Y rate's vol"
assert abs((vol_sum - vol_gap) / 2 - surface.vol(expiry, 10.0)) < 1e-6, "the 10Y rate's vol"

# --- 4. Call less put is the spread less the strike -----------------------------
# A call pays max(S - K, 0) and a put max(K - S, 0) on the spread S, so their
# difference is S - K however the curve moves: parity, at any correlation.
# Here the correlation is the market's mark, which prices exactly as the
# number read off the curve in step 1.
call, put = (
    hlx.rates.cms_spread_option(
        INDEX, "10Y", "2Y", FIXING, PAYMENT, market=market, correlation="Market", strike=STRIKE, kind=kind,
        mean_reversion=REVERSION,
    )
    for kind in (hlx.products.OptionKind.Call, hlx.products.OptionKind.Put)
)
print(f"K {STRIKE:.2%}: call {call:.6%}  put {put:.6%}  call - put {call - put:.6%}  spread - K {spread - STRIKE:.6%}")
assert call > 0.0 and put > 0.0
assert abs((call - put) - (spread - STRIKE)) < 1e-15
by_number = hlx.rates.cms_spread_option(
    INDEX, "10Y", "2Y", FIXING, PAYMENT, market=market, correlation=rho_market, strike=STRIKE,
    kind=hlx.products.OptionKind.Call, mean_reversion=REVERSION,
)
assert abs(call - by_number) < 1e-15, "the market's mark is the curve read at the fixing"

# --- 5. The spread leg on a schedule --------------------------------------------
# Four annual coupons on ACT/360, each fixing two TARGET days before its
# period starts and paying at its end. Every row carries the rate step 2
# computes for its own fixing and payment dates; the leg is worth its amounts
# discounted on €STR.
schedule = hlx.dates.schedule(
    LEG_START, LEG_END, hlx.dates.Frequency.Annual, hlx.Calendar("EUTA"), hlx.dates.BusinessDayConvention.ModifiedFollowing
)
ends = schedule.dates()[1:]
leg = hlx.legs.cms_spread_leg(
    schedule, ends, INDEX, "10Y", "2Y", notional=NOTIONAL, day_count=hlx.dates.DayCountFraction.Act360,
    correlation="Market", mean_reversion=REVERSION, direction=hlx.legs.Direction.Receive, discount="EUR",
)
rows = leg.cashflow_records(market).to_dict()
discount = market.curve("discount(EUR)")
for fixes, pays, rate, amount in zip(rows["fixing_date"], rows["payment_date"], rows["rate"], rows["amount"]):
    print(f"fixes {fixes}  pays {pays}  rate {rate:.6%}  amount {amount:,.2f}")
    alone = hlx.rates.cms_spread_coupon_rate(
        INDEX, "10Y", "2Y", fixes, pays, market=market, correlation="Market", mean_reversion=REVERSION
    )
    assert abs(rate - alone) < 1e-15
npv = leg.npv(market)
print(f"{len(ends)} coupons, leg npv {npv:,.2f}")
assert rows["fixing_date"][0] == FIXING
assert abs(npv - sum(a * discount.discount(d) for a, d in zip(rows["amount"], rows["payment_date"]))) < 1e-6

# --- 6. Gearing and a floor at zero ---------------------------------------------
# Gearing multiplies the spread before a margin is added: twice the spread
# plus 10bp. A floor at zero is what a note holder usually gets: the coupon
# cannot go negative if the curve inverts, so each coupon is the plain spread
# plus a put on it struck at zero, dearer the later the fixing. That put is
# short correlation: mark the pair at a flat 0.95 and the floor is worth less.
geared = hlx.legs.cms_spread_coupon(
    INDEX, "10Y", "2Y", LEG_START, ends[0], ends[0], notional=NOTIONAL, day_count=hlx.dates.DayCountFraction.Act360,
    correlation="Market", gearing=2.0, spread=0.0010, mean_reversion=REVERSION,
)
geared_rate = hlx.Leg([geared], hlx.legs.Direction.Receive, "EUR").cashflow_records(market).to_dict()["rate"][0]
print(f"2 x spread + 10bp: {geared_rate:.6%}")
assert abs(geared_rate - (2.0 * rows["rate"][0] + 0.0010)) < 1e-15
floored = leg.with_collar(floor=0.0)
floored_rates = floored.cashflow_records(market).to_dict()["rate"]
for fixes, pays, plain, rate in zip(rows["fixing_date"], rows["payment_date"], rows["rate"], floored_rates):
    floorlet = hlx.rates.cms_spread_option(
        INDEX, "10Y", "2Y", fixes, pays, market=market, correlation="Market", strike=0.0,
        kind=hlx.products.OptionKind.Put, mean_reversion=REVERSION,
    )
    print(f"fixes {fixes}  floored rate {rate:.6%}  floorlet {floorlet * 1e4:.4f}bp")
    assert abs(rate - (plain + floorlet)) < 1e-15
floor_value = floored.npv(market) - npv
tighter = market.with_cms_spread_correlation(TEN, TWO, 0.95)
floor_tighter = floored.npv(tighter) - leg.npv(tighter)
print(f"the floor is worth {floor_value:,.2f}; at correlation 0.95, {floor_tighter:,.2f}")
assert floor_value > floor_tighter > 0.0
assert abs(leg.npv(tighter) - npv) < 1e-6, "the plain leg does not read the correlation"
