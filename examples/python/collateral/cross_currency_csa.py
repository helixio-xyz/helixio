"""A cross-currency swap under a USD and a EUR CSA, in four steps.

What it is
    The collateral a cross-currency swap posts decides which curve discounts
    each of its legs. A TRY/USD swap under a USD CSA reads TRY-under-USD and
    USD; under a EUR CSA it reads TRY-under-EUR and USD-under-EUR, two curves
    the market does not quote and derives instead.

Convention
    A discount key is `{currency}` for the currency's own collateral and
    `{currency}-CSA-{collateral}` otherwise. An FX quote settles on its pair's
    spot date, so the rate pinned is today's rate carried to spot through the
    two curves. A cross-currency basis is quoted as a spread on the EUR leg of
    a mark-to-market resetting EUR/USD swap.

What it shows
    1. flat curves in each currency and an FX quote that settles on spot, read
       back at today's rate;
    2. EUR-under-USD calibrated from a basis ladder, each calibration instrument repricing at its
       quote, the basis showing as about the same gap in zero rates;
    3. USD-under-EUR, the collateral switch itself, and TRY-under-EUR, which the
       market composes through USD as its hub;
    4. the one swap priced under each CSA: struck at par under USD, what the EUR
       CSA is worth is the whole of its NPV.

Market
    `MARKET_DATE` and the EUR/USD spot from `FX_SPOTS` (made-up) in the shared
    `market` module. The flat zero rates, the USDTRY rate and the -20bp basis
    are made up for illustration, not a market record; the curves are flat so
    the inputs are stated, not fetched.

Run (from examples/python)
    python -m collateral.cross_currency_csa
    cargo run -p helixio-examples --example collateral-cross_currency_csa
"""

import datetime as dt
import math

import helixio as hlx
from market import FX_SPOTS, MARKET_DATE

D = dt.date
VAL = MARKET_DATE
# Made-up data for illustration, not a market record.
ZERO = {"USD": 0.0375, "EUR": 0.0245, "TRY": 0.28}  # TRY is quoted under USD collateral
BASIS = -0.0020  # EUR/USD par basis on the EUR leg, 1Y..10Y
USDTRY = 42.15  # today's rate
TRY_NOTIONAL = 10_000_000.0
EURUSD = next(rate for base, quote, rate in FX_SPOTS if (base, quote) == ("EUR", "USD"))
START, END = D(2026, 11, 3), D(2031, 11, 3)  # USD/TRY settles one day after trade
PILLARS = [D(2027 + n, 11, 2) for n in range(11)]


def pinned(df):
    return hlx.curves.DiscountCurve(VAL, [(d, df(d)) for d in PILLARS])


def flat(zero):
    return pinned(lambda d: math.exp(-zero * (d - VAL).days / 365))


# --- 1. Flat curves and a quote that settles on spot ------------------------------
# A quote is pinned at the pair's spot date. The desk states today's USDTRY,
# so the quote carried to spot through the two curves is what it pins, and
# the market reads today's rate back. The USD notional is the TRY notional
# at the forward to the start date, so the initial exchange is fair.
usd, eur, try_u = flat(ZERO["USD"]), flat(ZERO["EUR"]), flat(ZERO["TRY"])
settle = hlx.MarketContext(VAL).with_fx_rates([("TRY", "USD", 1 / USDTRY)]).fx_settlement("TRY", "USD")
quote = (1 / USDTRY) * try_u.discount(settle) / usd.discount(settle)
market = (
    hlx.MarketContext(VAL)
    .with_discount("USD", usd)
    .with_discount("EUR", eur)
    .with_discount("TRY", try_u, collateral="USD")
    .with_projection("USD-SOFR", usd)
    .with_projection("EUR-ESTR", eur)
    .with_fx_rates([("EUR", "USD", EURUSD), ("TRY", "USD", quote)])
)
today = market.fx_rate_today("TRY", "USD", collateral="USD")
assert abs(today * USDTRY - 1) < 1e-12, "the quote converts today at the stated rate"
forward = USDTRY * usd.discount(START) / try_u.discount(START)
usd_notional = TRY_NOTIONAL / forward
print(f"USDTRY today {USDTRY}, settles {settle} at {1 / quote:.6f}, forward to {START} {forward:.6f}")

# --- 2. EUR under USD from the basis ladder ---------------------------------------
# One MtM-resetting basis swap per year at the quoted spread; the solved curve
# reprices each at its quote, and a -20bp basis on the EUR leg is a EUR zero
# about 20bp below the EUR curve's own.
basis = hlx.templates.get("EUR-USD-ESTR-SOFR-BASIS")
calibration_instruments = []
for years in range(1, 11):
    calibration_instrument = basis.cross_currency_swap(D(2026, 11, 4), D(2026 + years, 11, 4), notional=1e7, fx_rate=EURUSD, spread=BASIS)
    calibration_instruments.append((calibration_instrument.final_payment_date(), calibration_instrument, BASIS))
eur_u = hlx.calibration.cross_currency(VAL, calibration_instruments, pay_discount=usd, pay_projection=usd, recv_projection=eur, market=market).curve()
market = market.with_discount("EUR", eur_u, collateral="USD")
for _, calibration_instrument, _ in calibration_instruments:
    assert abs(calibration_instrument.par_spread(market) - BASIS) < 1e-10, "each calibration instrument reprices at its quote"
for d in PILLARS[:10]:
    t = (d - VAL).days / 365
    assert abs(math.log(eur_u.discount(d) / eur.discount(d)) / t + BASIS) < 0.0001, "about 20bp of zero"
five = -math.log(eur_u.discount(PILLARS[4])) / ((PILLARS[4] - VAL).days / 365)
print(f"EUR under USD: 5Y zero {five * 100:.4f}% vs EUR {ZERO['EUR'] * 100:.2f}%")

# --- 3. USD and TRY under EUR, through the collateral switch ----------------------
# USD under EUR is EUR's own curve times USD's over EUR-under-USD: the one
# curve that makes EUR/USD worth the same under either CSA. It is the switch
# itself, so it is pinned by hand. TRY under EUR goes through USD as its hub,
# and the market composes it from the three keys it already holds, so it
# reads the same as the ratio written out.
usd_e = pinned(lambda d: eur.discount(d) * usd.discount(d) / eur_u.discount(d))
market = market.with_discount("USD", usd_e, collateral="EUR").with_discount_via("TRY", "USD", collateral="EUR")
print(f"\n{'date':<12} {'EUR|USD':>12} {'USD|EUR':>12} {'TRY|USD':>12} {'TRY|EUR':>12}")
for d in PILLARS[:5]:
    try_e = market.discount_factor("TRY", d, collateral="EUR")
    by_hand = try_u.discount(d) * usd_e.discount(d) / usd.discount(d)
    assert abs(try_e - by_hand) < 1e-12, "the composed curve is the ratio"
    assert eur_u.discount(d) > eur.discount(d) and usd_e.discount(d) < usd.discount(d), "the basis moves the two sides apart"
    print(f"{d} {eur_u.discount(d):>12.8f} {usd_e.discount(d):>12.8f} {try_u.discount(d):>12.8f} {try_e:>12.8f}")

# --- 4. The swap under each CSA ----------------------------------------------------
# The template under a CSA named by its currency; the swap is struck at par
# under the USD CSA, so what the EUR CSA is worth is the whole of its NPV, in
# TRY, the quoted leg's currency. Receiving the TRY coupon, a lower par under
# EUR is a positive value and the other way round.
ccs = hlx.templates.get("TRY-USD-CCS")
fx_rate = usd_notional / TRY_NOTIONAL
coupon = ccs.with_csa("USD").cross_currency_swap(START, END, notional=TRY_NOTIONAL, fx_rate=fx_rate, fixed_rate=0.0).par_rate(market)
npv, par = {}, {}
for csa in ["USD", "EUR"]:
    swap = ccs.with_csa(csa).cross_currency_swap(START, END, notional=TRY_NOTIONAL, fx_rate=fx_rate, fixed_rate=coupon)
    npv[csa], par[csa] = swap.npv(market), swap.par_rate(market)
    print(f"\n{csa} CSA: npv {npv[csa]:>16,.2f} TRY, par {par[csa] * 100:.4f}%")
assert abs(npv["USD"]) < 1e-6 * TRY_NOTIONAL, "struck at par under the USD CSA"
assert par["EUR"] != par["USD"] and npv["EUR"] != 0.0, "the CSA moves the price"
assert (npv["EUR"] > 0) == (par["EUR"] < par["USD"]), "a lower par is worth more to the coupon's receiver"
print(f"moving the CSA to EUR: {npv['EUR'] - npv['USD']:,.2f} TRY, {(par['EUR'] - par['USD']) * 1e4:.4f}bp of par")
