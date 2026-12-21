"""Hull-White's mean reversion and volatility fitted together, in six steps.

What it is
    Hull-White has two numbers: a volatility, sigma, and a mean reversion, a,
    the speed at which the short rate is pulled back. A desk usually chooses a
    and fits sigma. Given swaptions that differ in expiry and in the length of
    the swap behind them, both can be fitted at once, because a decides how a
    short-rate move spreads along the curve: the stronger it is, the less a
    long swap's rate moves beside a short one's. This example fits one strip of
    swaption quotes both ways and compares.

Convention
    Hull-White: dr = (theta(t) - a r) dt + sigma dW, with theta fitted to the
    discount curve. Quotes are at-the-money normal (basis point) vols, one per
    `(expiry, end)` point, each pinned on the market as a flat vol under the
    point's label. Each point's swap pays annually from expiry to end. Both
    fits minimise the sum of squared price errors per unit notional, not vol
    errors; the misfit is reported in vol, as price error over Bachelier vega.

What it shows
    1. the market and the strip: five quotes, differing in expiry and in tail;
    2. mean reversion held fixed: one sigma fitted, and how far it leaves each;
    3. mean reversion and sigma together: both fitted to the same quotes;
    4. the comparison: the joint fit is closer, and holds the fixed fit inside;
    5. what each quote does to sigma and to mean reversion, against a refit;
    6. the fit pinned on the market, pricing a swaption on the strip.

Limitations
    One flat sigma: the joint fit has no piecewise shape. Two parameters for
    five quotes is still a least-squares fit, not an exact one. A strip that
    cannot tell the two apart (a single point) is refused.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    strip and its vols are made-up data for illustration, not a market record.

Run (from examples/python)
    python -m calibration.hull_white_joint
    cargo run -p helixio-examples --example calibration-hull_white_joint
"""

import datetime as dt
import math

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

calibration = hlx.calibration
FIXED_MEAN_REVERSION = 0.03
NOTIONAL = 10e6
# Made-up data for illustration, not a market record: (expiry, end, ATM normal
# vol). Short and long tails at two expiries, so the strip is not one diagonal.
STRIP = [
    (dt.date(2027, 11, 2), dt.date(2029, 11, 2), 0.0108),
    (dt.date(2027, 11, 2), dt.date(2036, 11, 2), 0.0092),
    (dt.date(2029, 11, 2), dt.date(2034, 11, 2), 0.0096),
    (dt.date(2031, 11, 3), dt.date(2033, 11, 3), 0.0099),
    (dt.date(2031, 11, 3), dt.date(2036, 11, 3), 0.0091),
]
points = [(expiry, end) for expiry, end, _ in STRIP]


def report(fit):
    """Print each point's misfit; return the root mean square vol and price misfits."""
    rows = fit.fits()
    for (expiry, end, quote), price, model, misfit in zip(STRIP, rows["market"], rows["model"], rows["vol_misfit"]):
        print(f"  {expiry} into {end}: vol misfit {misfit * 1e4:+.2f}bp")
        assert abs(misfit - (model / price - 1.0) * quote) < 1e-12, "at the money, price is linear in vol"
    n = len(STRIP)
    vol_rms = math.sqrt(sum(m * m for m in rows["vol_misfit"]) / n)
    price_rms = math.sqrt(sum((a - b) ** 2 for a, b in zip(rows["model"], rows["market"])) / n)
    return vol_rms, price_rms


# --- 1. The market and the strip ---------------------------------------------------
# The curve comes from the close. Each quote is the normal vol of an
# at-the-money swaption: the right, on the expiry date, to enter a swap running
# to the end date. Tails of two and nine years quoted at one expiry are what
# lets the fit see mean reversion; the short tail is quoted at the higher vol.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
for expiry, end, vol in STRIP:
    market = market.with_flat_swaption_vol("USD", expiry, end, vol)
    print(f"  {expiry} into {end}: normal vol {vol * 1e4:.0f}bp")
assert STRIP[0][0] == STRIP[1][0] and STRIP[0][2] > STRIP[1][2]

# --- 2. Mean reversion held fixed ----------------------------------------------------
# With a chosen at 3%, one sigma is fitted to five quotes. It cannot reach them
# all: at this a the model moves the two-year and nine-year rates too much
# alike, so it leaves the short tail well under its quote.
fixed = calibration.hull_white_strip(market, "USD", points, FIXED_MEAN_REVERSION)
print(f"fixed: mean reversion {fixed.mean_reversion():.5f}, sigma {fixed.sigma():.6f}, {fixed.evaluations()} evaluations")
fixed_vol_rms, fixed_price_rms = report(fixed)
assert fixed.mean_reversion() == FIXED_MEAN_REVERSION and fixed.shape() == hlx.calibration.SigmaShape.Flat
assert fixed.surface_points() == [], "every point had its own pinned quote"

# --- 3. Mean reversion and sigma together ---------------------------------------------
# The joint fit moves both. It settles on a stronger mean reversion, which
# lowers the long tails' vols beside the short ones', and on a larger sigma to
# make up the level: the two trade off, as the fixed fit already hinted.
joint = calibration.hull_white_joint(market, "USD", points)
print(f"joint: mean reversion {joint.mean_reversion():.5f}, sigma {joint.sigma():.6f}, {joint.evaluations()} evaluations")
joint_vol_rms, joint_price_rms = report(joint)
assert joint.mean_reversion() > FIXED_MEAN_REVERSION and joint.sigma() > fixed.sigma()
assert joint.shape() == hlx.calibration.SigmaShape.Flat and joint.surface_points() == []

# --- 4. The comparison ------------------------------------------------------------------
# The joint fit searches every (a, sigma); the fixed fit only those with a at
# 3%. So its squared price error cannot be larger. And holding a at the value
# the joint fit found gives back the joint sigma: the fixed fit is the joint
# fit's inner step.
print(f"root mean square vol misfit: fixed {fixed_vol_rms * 1e4:.2f}bp, joint {joint_vol_rms * 1e4:.2f}bp")
refit = calibration.hull_white_strip(market, "USD", points, joint.mean_reversion())
print(f"sigma with mean reversion held at {joint.mean_reversion():.5f}: {refit.sigma():.6f}")
assert joint_price_rms <= fixed_price_rms and joint_vol_rms < fixed_vol_rms
assert abs(refit.sigma() - joint.sigma()) < 1e-9

# --- 5. What each quote does --------------------------------------------------------------
# A hedger needs to know how the model moves when a quote does. The fit reports
# it without refitting, from the condition that the fit is at its minimum. With
# a fixed, a higher quote anywhere raises sigma. In the joint fit a higher
# long-tail quote says "less mean reversion", so it lowers a, and sigma with it.
fixed_rows, joint_rows = fixed.quote_sensitivities(), joint.quote_sensitivities()
d_sigma, d_reversion = joint_rows["d_sigma_d_vol"], joint_rows["d_mean_reversion_d_vol"]
for (expiry, end, _), s, a in zip(STRIP, d_sigma, d_reversion):
    print(f"  {expiry} into {end}: d sigma {s:+.4f}, d mean reversion {a:+.3f}")
assert "d_mean_reversion_d_vol" not in fixed_rows.columns, "a fixed fit has no such column"
assert all(s > 0.0 for s in fixed_rows["d_sigma_d_vol"])
assert d_sigma[1] < 0.0 and d_reversion[1] < 0.0, "the 9-year tail at the first expiry"
bump = 1e-6
expiry, end, vol = STRIP[1]
up = calibration.hull_white_joint(market.with_flat_swaption_vol("USD", expiry, end, vol + bump), "USD", points)
down = calibration.hull_white_joint(market.with_flat_swaption_vol("USD", expiry, end, vol - bump), "USD", points)
by_refit = (up.sigma() - down.sigma()) / (2 * bump), (up.mean_reversion() - down.mean_reversion()) / (2 * bump)
print(f"  by bump and refit: d sigma {by_refit[0]:+.4f}, d mean reversion {by_refit[1]:+.3f}")
assert abs(by_refit[0] - d_sigma[1]) < 1e-5 * abs(d_sigma[1])
assert abs(by_refit[1] - d_reversion[1]) < 1e-5 * abs(d_reversion[1])

# --- 6. Pin the fit and price a swaption ----------------------------------------------------
# The fit is two numbers; pinned on the market they are the model. A real
# at-the-money payer swaption on the strip's second point, into the SOFR swap
# with its own schedule and day count, priced under the pinned model, lands
# within half a percent of the price the fit gave that point's simpler swap.
pinned = market.with_hull_white("USD", joint.mean_reversion(), joint.sigma())
assert pinned.pinned_input("HW-USD-SIGMA") == joint.sigma()


def swap(rate):
    return (
        hlx.templates.get("USD-SOFR-OIS").swap(expiry).with_maturity(end)
        .with_notional(NOTIONAL).with_fixed_rate(rate).with_side(hlx.products.Side.Payer).build()
    )


forward = swap(0.0).par_rate(pinned)
payer = hlx.products.european_swaption(swap(forward), expiry, strike=forward, side=hlx.products.Side.Payer, engine=hlx.products.SwaptionEngine.HullWhite)
value, fitted = payer.npv(pinned), NOTIONAL * joint.fits()["model"][1]
print(f"forward {forward:.5%}; payer under the pinned model {value:,.2f}, the fit's price {fitted:,.2f}")
assert abs(value - fitted) < 0.005 * fitted
