"""SABR: a smile from four parameters, and the parameters from a smile.

What it is
    How a swaption desk carries a volatility smile. SABR models a forward
    rate whose volatility is itself random and correlated with the rate; read
    through Hagan's expansion it gives a closed-form vol at every strike from
    four numbers. A desk states beta (the backbone: how vol moves with the
    rate level), takes alpha from the at-the-money vol it sees, and fits rho
    (the skew) and nu (the vol of vol, the curvature) to the wings. One fitted
    slice then prices any strike, and its parameters are what risk is read on.

Convention
    Normal (basis point) vols, Hagan's normal expansion, no shift. Strikes are
    quoted as spreads to the at-the-money forward, which for a swaption is the
    forward swap rate. The slice here: a 2Y expiry on a 5Y swap (2Yx5Y), beta
    held at 0.5. The fit holds the ATM vol exactly and fits rho and nu to the
    whole smile by least squares.

What it shows
    1. alpha from the ATM vol, and the smile it implies;
    2. rho tilts the smile: lower rho, dearer low strikes against high ones;
    3. nu bends it: more vol of vol, higher wings, the ATM point held;
    4. a fit to a smile SABR made gives back the rho and nu that made it;
    5. a fit to a quoted smile: held at the money, close everywhere else.

Market
    No shared-market data: SABR works on one forward and one smile. The
    forward, the parameters and the quoted smile are made-up data for
    illustration, not a market record (the forward sits near the 2Yx5Y
    forward of the shared USD SOFR close).

Run (from examples/python)
    python -m calibration.sabr
    cargo run -p helixio-examples --example calibration-sabr
"""

import helixio as hlx

vols = hlx.vols
FORMULA = hlx.vols.SabrFormula.HaganNormal
# Made-up data for illustration, not a market record.
FORWARD, ATM, EXPIRY, BETA, RHO, NU = 0.0385, 0.0092, 2.0, 0.5, -0.25, 0.40
SPREADS = [-0.015, -0.01, -0.005, -0.0025, 0.0, 0.0025, 0.005, 0.01, 0.015]
QUOTED = [0.00946, 0.00928, 0.00921, 0.00918, 0.00920, 0.00925, 0.00930, 0.00955, 0.00987]
TENOR = 5.0


def smile(rho, nu):
    """The normal-vol smile across SPREADS, alpha re-implied so the ATM vol is ATM."""
    alpha = vols.alpha_from_atm(FORMULA, FORWARD, ATM, EXPIRY, BETA, rho, nu)
    return [vols.sabr_implied_vol(FORMULA, FORWARD, FORWARD + s, EXPIRY, alpha, BETA, rho, nu) for s in SPREADS]


def fitted(quotes, *, vega_weighted=True):
    """One slice fitted to `quotes`, its diagnostics as {column: value}."""
    cube = vols.RateVolSurface.cube(
        [EXPIRY], [TENOR], SPREADS, [[quotes]], vol_convention=hlx.vols.VolConvention.Normal, strike_axis=hlx.vols.StrikeAxis.SpreadToAtm
    )
    fit = vols.calibrate_sabr(cube, [[FORWARD]], vols.SabrSpec(FORMULA, BETA, 0.0, vega_weighted=vega_weighted))
    return {name: column[0] for name, column in fit.diagnostics().to_dict().items()}


ATM_AT = SPREADS.index(0.0)

# --- 1. A smile from four parameters --------------------------------------------
# alpha is the level of the vol process. Rather than quote it, the desk reads it
# off the ATM vol: alpha_from_atm inverts the expansion at the forward, so the
# smile it implies passes through the ATM vol exactly. Both wings sit above the
# money: the market pays for protection against large moves either way.
alpha = vols.alpha_from_atm(FORMULA, FORWARD, ATM, EXPIRY, BETA, RHO, NU)
base = smile(RHO, NU)
print(f"alpha {alpha:.6f} from an ATM vol of {ATM * 1e4:.0f}bp")
for spread, vol in zip(SPREADS, base):
    print(f"  strike {FORWARD + spread:.4%}  normal vol {vol * 1e4:6.2f}bp")
assert abs(base[ATM_AT] - ATM) < 1e-15, "the implied alpha gives the ATM vol back"
assert base[0] > ATM and base[-1] > ATM, "both wings above the money"

# --- 2. rho tilts the smile ----------------------------------------------------
# rho is the correlation between the rate and its vol. Negative, vol rises as
# rates fall, so low strikes (receivers) get dearer against high strikes
# (payers). Read as the gap between two strikes equally far either side of the
# forward, the tilt grows as rho falls.
def tilt(rho):
    s = smile(rho, NU)
    return s[0] - s[-1]


tilts = [tilt(rho) for rho in (0.0, -0.25, -0.5)]
print("low-minus-high wing at rho 0, -0.25, -0.5:", [f"{t * 1e4:+.2f}bp" for t in tilts])
assert tilts[0] < tilts[1] < tilts[2], "lower rho, dearer low strikes"

# --- 3. nu bends it -------------------------------------------------------------
# nu is the vol of vol. More of it fattens both tails of the rate distribution,
# so both wings rise; alpha is re-implied each time, so the ATM point stays put.
calm, wild = smile(RHO, 0.20), smile(RHO, 0.60)
print(f"wings at nu 0.2: {calm[0] * 1e4:.2f}/{calm[-1] * 1e4:.2f}bp; at nu 0.6: {wild[0] * 1e4:.2f}/{wild[-1] * 1e4:.2f}bp")
assert wild[0] > calm[0] and wild[-1] > calm[-1], "more vol of vol, higher wings"
assert abs(wild[ATM_AT] - calm[ATM_AT]) < 1e-15, "the ATM vol is held"

# --- 4. The parameters from a smile ----------------------------------------------
# Quote the smile SABR just produced as a one-node cube (one expiry, one tenor,
# strikes as spreads to the forward) and fit it under the same formula and
# beta: rho and nu come back, and nothing is left over.
recovered = fitted(base)
print(f"recovered rho {recovered['rho']:.10f}, nu {recovered['nu']:.10f}, rms error {recovered['rms_error']:.1e}")
assert abs(recovered["rho"] - RHO) < 1e-8 and abs(recovered["nu"] - NU) < 1e-8
assert recovered["rms_error"] < 1e-10

# --- 5. A fit to a quoted smile ----------------------------------------------------
# A quoted smile is not SABR's own: its points carry bid-offer and rounding. The
# fit holds the ATM quote exactly and leaves a small residual elsewhere; the
# diagnostics say how small, and whether the slice is free of butterfly
# arbitrage (a smile no density could produce).
market = fitted(QUOTED)
print(
    f"quoted smile: rho {market['rho']:.4f}, nu {market['nu']:.4f}, alpha {market['alpha']:.6f}, "
    f"rms {market['rms_error'] * 1e4:.2f}bp, max {market['max_error'] * 1e4:.2f}bp, atm {market['atm']}"
)
model = [
    vols.sabr_implied_vol(FORMULA, FORWARD, FORWARD + s, EXPIRY, market["alpha"], BETA, market["rho"], market["nu"])
    for s in SPREADS
]
for spread, quote, vol in zip(SPREADS, QUOTED, model):
    print(f"  spread {spread * 1e4:+5.0f}bp  quoted {quote * 1e4:6.2f}bp  SABR {vol * 1e4:6.2f}bp")
assert abs(model[ATM_AT] - QUOTED[ATM_AT]) < 1e-12, "the ATM quote is held"
assert market["rms_error"] > 0.0, "a quoted smile is not SABR's own"
assert all(abs(vol - quote) <= market["max_error"] + 1e-12 for vol, quote in zip(model, QUOTED))

# --- 6. Choose expiry interpolation and strike weights independently ---
grid = vols.RateVolSurface([1., 3.], [TENOR], [[0.008], [0.012]])
linear = grid.with_linear_volatility(True)
assert abs(linear.vol(2., TENOR) - 0.010) < 1e-14
equal = fitted(QUOTED, vega_weighted=False)
assert abs(equal["rho"] - market["rho"]) > 1e-6
print(f"midpoint vols {grid.vol(2., TENOR):.6f} {linear.vol(2., TENOR):.6f}, equal-weight rho {equal['rho']:.6f}")

# --- 7. Interpolate node alphas at fixed reference forwards ---
surface = vols.SabrVolSurface([1., 3.], [TENOR], FORMULA, BETA, 0.,
                              [[.008], [.012]], [[RHO], [RHO]], [[NU], [NU]])
strike = FORWARD + .005
by_atm = surface.vol(EXPIRY, TENOR, FORWARD, strike)
by_alpha = surface.with_alpha_interpolation([[.034], [.043]]).vol(EXPIRY, TENOR, FORWARD, strike)
assert abs(by_atm - by_alpha) > 1e-7
print(f"off-grid vol by ATM {by_atm:.8f}, by alpha {by_alpha:.8f}")
