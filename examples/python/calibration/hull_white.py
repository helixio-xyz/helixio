"""Hull-White calibrated to the swaptions a callable bond implies, and pinned.

What it is
    A callable bond is a bullet bond less a Bermudan call the issuer holds:
    on each call date the issuer may redeem at par, and does when rates have
    fallen. That option is priced on a short-rate model, Hull-White, whose
    volatility must reproduce the European swaptions the call could be
    exercised into: one per call date, each on a swap running from the call
    date to the bond's maturity (a co-terminal strip). The library reads the
    strip off the bond, fits the volatility to the quoted vols, and hands back
    a market with the model pinned, ready to price the bond.

Convention
    Hull-White: dr = (theta(t) - a r) dt + sigma dW. theta is fitted to the
    discount curve, so the model reprices every zero-coupon bond; a, the mean
    reversion, is chosen by the desk (it sets how correlated short and long
    rates are), and sigma is fitted to swaption vols quoted as at-the-money
    normal (basis point) vols. The pinned market holds them under
    `HW-USD-MEAN-REVERSION`, `HW-USD-SIGMA` (flat) or one
    `HW-USD-SIGMA-<date>` per piece. The bond here: US-style semiannual
    coupon on 30/360, called at par.

What it shows
    1. the callable: a bullet bond with a schedule of par calls;
    2. the co-terminal strip the bond implies, quoted on the market;
    3. a flat sigma fitted and pinned, and the same market pinned by hand;
    4. a piecewise sigma, one piece per call date, in place of the flat one;
    5. the call is worth something: callable below bullet, cheaper as vol rises;
    6. a stronger mean reversion needs a larger sigma to match the same vols.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    bond's terms and the swaption vols are made-up data for illustration, not
    a market record.

Run (from examples/python)
    python -m calibration.hull_white
    cargo run -p helixio-examples --example calibration-hull_white
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

calibration = hlx.calibration
MEAN_REVERSION = 0.03
# Made-up data for illustration, not a market record: an at-the-money normal
# vol for each swaption in the strip, shortest expiry first.
STRIP_VOLS = [0.0098, 0.0095, 0.0093, 0.0090]

# --- 1. The callable -----------------------------------------------------------
# A 4.10% semiannual bond issued in May 2026, maturing May 2033, callable at par
# on four May anniversaries from 2028. Made-up terms for illustration.
bullet = hlx.products.fixed_rate_bond(
    "USD", dt.date(2026, 5, 15), dt.date(2033, 5, 15), coupon=0.0410, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.Thirty360
)
calls = [{"date": dt.date(year, 5, 15), "price": 100.0, "kind": "call"} for year in (2028, 2029, 2030, 2031)]
callable_bond = hlx.products.callable_bond(bullet, calls)
print(f"{callable_bond.product()} with {len(calls)} calls")

# --- 2. The strip it implies ------------------------------------------------------
# One European swaption per call date, each on a swap that runs to the bond's
# maturity: exercising the call on a date is, to the issuer, entering that swap.
# The curve comes from the close; each vol is pinned on the market under the
# (expiry, end) pair the fit will read it at.
strip = hlx.models.strip_from_callable(callable_bond, MARKET_DATE)
assert len(strip) == len(calls), "one swaption per call date"
assert all(end == dt.date(2033, 5, 15) for _, end in strip), "co-terminal: every swap ends at maturity"
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
for (expiry, end), vol in zip(strip, STRIP_VOLS):
    market = market.with_flat_swaption_vol("USD", expiry, end, vol)
    print(f"  {expiry} into {end}: normal vol {vol * 1e4:.0f}bp")

# --- 3. A flat sigma, fitted and pinned -------------------------------------------
# One sigma for four quotes is a least-squares fit, not an exact one: the fit
# reports how far it leaves each swaption. The market it hands back carries the
# mean reversion chosen and the sigma fitted; a market pinned by hand with the
# same two numbers prices the callable identically, because they are all the
# model is.
pinned, fit = calibration.hull_white_pinned(market, callable_bond, MEAN_REVERSION)
print(f"flat fit: mean reversion {fit.mean_reversion():.6f}, {fit.evaluations()} evaluations")
fits = fit.fits()
for expiry, end, misfit in zip(fits["expiry"], fits["end"], fits["vol_misfit"]):
    print(f"  {expiry} into {end}: vol misfit {misfit * 1e4:+.2f}bp")
sigma = pinned.pinned_input("HW-USD-SIGMA")
assert pinned.pinned_input("HW-USD-MEAN-REVERSION") == MEAN_REVERSION
assert sigma > 0.0
value = callable_bond.npv(pinned)
by_hand = market.with_hull_white("USD", MEAN_REVERSION, sigma)
print(f"flat sigma {sigma:.6f}: callable {value:.6f}, pinned by hand {callable_bond.npv(by_hand):.6f}")
assert callable_bond.npv(by_hand) == value

# --- 4. A piecewise sigma -----------------------------------------------------------
# One piece per call date gives as many unknowns as quotes, so each swaption can
# be matched: the first piece runs to the first expiry, the next to the second,
# and so on. Pinning the pieces replaces the flat sigma: the two spellings never
# sit side by side on one market.
piecewise, pieces_fit = calibration.hull_white_pinned(market, callable_bond, MEAN_REVERSION, shape="piecewise")
print(
    f"piecewise fit: {len(pieces_fit.sigma())} pieces, "
    f"mean reversion {pieces_fit.mean_reversion():.6f}, {pieces_fit.evaluations()} evaluations"
)
pieces = [piecewise.pinned_input(f"HW-USD-SIGMA-{expiry}") for expiry, _ in strip]
for (expiry, _), piece in zip(strip, pieces):
    print(f"  sigma to {expiry}: {piece:.6f}")
assert all(piece > 0.0 for piece in pieces)
assert piecewise.try_pinned_input("HW-USD-SIGMA") is None, "the pieces replace the flat sigma"
piecewise_value = callable_bond.npv(piecewise)
print(f"callable on the piecewise sigma {piecewise_value:.6f}")
assert abs(piecewise_value - value) < 0.05 * (bullet.npv(market) - value), "a closer fit, a nearby price"

# --- 5. What the call is worth --------------------------------------------------------
# The holder of a callable is short the call, so the callable is worth less than
# the same bond with no calls, by the value of the issuer's option. An option is
# worth more as volatility rises, so with half as much sigma again the callable
# is cheaper still.
straight = bullet.npv(market)
richer = callable_bond.npv(market.with_hull_white("USD", MEAN_REVERSION, 1.5 * sigma))
print(f"bullet {straight:.6f}, callable {value:.6f}: the call is worth {straight - value:.6f} per 100")
print(f"with sigma x 1.5 the callable is {richer:.6f}")
assert value < straight, "the holder is short the issuer's call"
assert richer < value, "the call is worth more as volatility rises"

# --- 6. Mean reversion and sigma ---------------------------------------------------------
# Mean reversion pulls the short rate back, damping how far rates can wander by
# the time each swap's rate is set. To reproduce the same swaption vols, a model
# with stronger mean reversion needs a larger sigma: the two are chosen
# together, which is why a desk fixes a and fits sigma.
stronger, _ = calibration.hull_white_pinned(market, callable_bond, 0.08)
stronger_sigma = stronger.pinned_input("HW-USD-SIGMA")
print(f"mean reversion 0.03: sigma {sigma:.6f}; mean reversion 0.08: sigma {stronger_sigma:.6f}")
assert stronger_sigma > sigma
