"""The SABR rate smile through the package: a caplet smile fitted at the
caplet stripper's own forwards, pinned beside a grid, priced, and risked onto
the grid quotes that built it."""

import datetime
import math

import pytest

import helixio as hlx

from support import on

D = datetime.date
VALUATION = D(2026, 1, 1)
EFFECTIVE, TERMINATION = D(2026, 1, 15), D(2029, 1, 15)
INDEX = "EUR-EURIBOR-3M"
STRIKES = [0.010, 0.015, 0.020, 0.025, 0.030, 0.040]


def curve() -> hlx.curves.DiscountCurve:
    zeros = [(D(2026, 7, 1), 0.020), (D(2027, 1, 1), 0.023), (D(2028, 1, 1), 0.027), (D(2031, 1, 1), 0.030)]
    return hlx.curves.DiscountCurve(
        VALUATION, [(date, math.exp(-z * (date - VALUATION).days / 365.0)) for date, z in zeros]
    )


def market() -> hlx.MarketContext:
    return hlx.MarketContext(VALUATION).with_discount("EUR", curve()).with_projection(INDEX, curve())


def caplet_smile() -> tuple[hlx.vols.RateVolSurface, list[list[float]]]:
    """A lognormal smile at absolute strikes, one row per caplet the stripper
    would strip, read off a known SABR smile at each caplet's forward."""
    expiries, forwards = hlx.vols.caplet_forwards(INDEX, EFFECTIVE, TERMINATION, market=market())
    rows = []
    for t, (f,) in zip(expiries, forwards):
        alpha = hlx.vols.alpha_from_atm("hagan_lognormal", f, 0.30, t, 0.5, -0.2, 0.5)
        rows.append([
            hlx.vols.sabr_implied_vol("hagan_lognormal", f, k, t, alpha, 0.5, -0.2, 0.5) for k in STRIKES
        ])
    grid = hlx.vols.RateVolSurface.smile(expiries, 0.25, STRIKES, rows, vol_convention="lognormal")
    return grid, forwards


def test_the_forwards_line_up_with_the_stripper():
    expiries, forwards = hlx.vols.caplet_forwards(INDEX, EFFECTIVE, TERMINATION, market=market())
    assert len(expiries) == len(forwards) and all(len(row) == 1 for row in forwards)
    assert expiries == sorted(expiries) and expiries[0] > 0.0
    with pytest.raises(ValueError, match="term index"):
        hlx.vols.caplet_forwards("EUR-ESTR", EFFECTIVE, TERMINATION, market=market())


def test_a_fit_recovers_the_smile_and_reports_each_slice():
    grid, forwards = caplet_smile()
    spec = hlx.vols.SabrSpec(hlx.vols.SabrFormula.HaganLognormal, 0.5, 0.0)
    fit = hlx.vols.calibrate_sabr(grid, forwards, spec)
    rows = fit.diagnostics().to_dict()
    assert set(rows["accepted"]) == {"true"} and set(rows["butterfly"]) == {"true"}
    assert set(rows["atm"]) == {"fitted"}, "no quoted strike sits on a forward"
    assert all(abs(r + 0.2) < 1e-7 for r in rows["rho"])
    assert all(abs(n - 0.5) < 1e-7 for n in rows["nu"])
    assert fit.surface.is_fitted() and fit.surface.formula().code() == "hagan_lognormal"


def test_beta_and_the_shift_are_stated():
    with pytest.raises(TypeError):
        hlx.vols.SabrSpec("hagan_lognormal")  # type: ignore[call-arg]
    with pytest.raises(ValueError, match="beta"):
        hlx.vols.SabrSpec("hagan_lognormal", 1.5, 0.0)


def test_a_cap_prices_off_the_fitted_smile_and_its_par_vega_lands_on_the_quotes():
    grid, forwards = caplet_smile()
    fit = hlx.vols.calibrate_sabr(grid, forwards, hlx.vols.SabrSpec("hagan_lognormal", 0.5, 0.0))
    on_grid = market().with_cap_vols("EUR", grid)
    on_sabr = market().with_cap_vols("EUR", fit.surface)
    cap = hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, TERMINATION, notional=1e7, strike=0.025, first_caplet_excluded=False)
    # The fit reproduces the grid's own smile, so the two price the cap alike
    # to the grid's linear interpolation between strikes — the cap is struck
    # on a quoted strike, where the two agree.
    assert abs(cap.npv(on_sabr) - cap.npv(on_grid)) < 1e-6 * cap.npv(on_grid)
    book = hlx.Book().add("CAP", cap, 1.0)
    ladder = on(book, on_sabr).report([hlx.risk.rates.VEGA_PAR_LADDER]).to_dict()
    assert ladder["label"] and all(label.startswith("cap vol EUR") for label in ladder["label"])
    node = on(book, on_sabr).report([hlx.risk.rates.VEGA]).to_dict()["value"][0]
    par = on(book, on_sabr).report([hlx.risk.rates.VEGA_PAR]).to_dict()["value"][0]
    assert par != 0.0 and node != 0.0


def test_a_surface_stated_by_its_parameters_has_no_par_vega():
    bare = hlx.vols.SabrVolSurface(
        [0.5, 2.0], [0.25], "hagan_lognormal", 0.5, 0.0,
        [[0.30], [0.28]], [[-0.2], [-0.2]], [[0.5], [0.4]],
    )
    assert not bare.is_fitted()
    m = market().with_cap_vols("EUR", bare)
    cap = hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, TERMINATION, notional=1e7, strike=0.025, first_caplet_excluded=False)
    assert cap.npv(m) > 0.0
    with pytest.raises(hlx.RiskError, match="without the fit"):
        on(hlx.Book().add("CAP", cap, 1.0), m).report([hlx.risk.rates.VEGA_PAR])


def test_the_grid_getter_names_a_sabr_surface():
    m = market().with_cap_vols("EUR", hlx.vols.SabrVolSurface(
        [1.0], [0.25], "hagan_normal", 0.5, 0.01, [[0.008]], [[0.0]], [[0.3]],
    ))
    with pytest.raises(hlx.PricingError, match="SABR"):
        m.cap_vols("EUR")
    with pytest.raises(ValueError, match="RateVolSurface or a SabrVolSurface"):
        market().with_cap_vols("EUR", 0.2)  # type: ignore[arg-type]


def test_one_smile_point():
    vol = hlx.vols.sabr_implied_vol("hagan_lognormal", 0.039, 0.039, 1.0, 0.3, 0.6, 0.01, 0.02)
    assert abs(hlx.vols.alpha_from_atm("hagan_lognormal", 0.039, vol, 1.0, 0.6, 0.01, 0.02) - 0.3) < 1e-14
    with pytest.raises(ValueError, match="rho"):
        hlx.vols.sabr_implied_vol("hagan_lognormal", 0.039, 0.04, 1.0, 0.3, 0.6, 1.5, 0.02)


def test_expiry_rule_survives_market_snapshot():
    import pickle

    grid = hlx.vols.RateVolSurface([1., 4.], [2., 6.], [[.005, .007], [.011, .013]])
    assert not grid.linear_volatility()
    linear = grid.with_linear_volatility(True)
    saved = pickle.dumps(market().with_swaption_vols("EUR", linear))
    restored = pickle.loads(saved).swaption_vols("EUR")
    assert restored.linear_volatility()
    assert restored.vol(2., 4.) == pytest.approx(.008)
    variance = (2 * .006**2 + 4 * .012**2) / 3
    assert grid.vol(2., 4.) == pytest.approx(math.sqrt(variance / 2))
    assert restored.with_linear_volatility(False).vol(2., 4.) == grid.vol(2., 4.)


def test_expiry_rule_on_smiles_and_cubes():
    rows = [[.010, .012], [.016, .018]]
    smile = hlx.vols.RateVolSurface.smile([1., 3.], 5., [.02, .04], rows)
    cube = hlx.vols.RateVolSurface.cube([1., 3.], [5.], [.02, .04], [[row] for row in rows])
    for grid in (smile, cube):
        assert grid.with_linear_volatility(True).vol(2., 5., .03) == pytest.approx(.014)


def test_equal_weight_diagnostic_is_unweighted_rms():
    formula = "hagan_lognormal"
    strikes = [.014, .019, .026, .030, .038, .043]
    quotes = [.34, .304, .283, .28, .285, .301]
    grid = hlx.vols.RateVolSurface.smile([1.5], 4., strikes, [quotes], "lognormal")
    assert hlx.vols.SabrSpec(formula, .6, 0.).vega_weighted
    spec = hlx.vols.SabrSpec(formula, .6, 0., vega_weighted=False, accept=.1)
    assert not spec.vega_weighted
    fit = hlx.vols.calibrate_sabr(grid, [[.03]], spec)
    row = fit.diagnostics().to_dict()
    residuals = [
        hlx.vols.sabr_implied_vol(formula, .03, k, 1.5, row["alpha"][0], .6,
                                  row["rho"][0], row["nu"][0]) - q
        for k, q in zip(strikes, quotes)
    ]
    assert row["rms_error"][0] == pytest.approx(math.sqrt(sum(r*r for r in residuals) / len(quotes)), abs=1e-12)


@pytest.mark.parametrize("formula", ["hagan_normal", "hagan_lognormal"])
def test_interpolated_alpha_matches_known_node_parameters(formula):
    expiries, tenors = [1., 5.], [2., 8.]
    forwards = [[.016, .021], [.027, .041]]
    alphas = [[.04, .055], [.063, .071]]
    rhos = [[-.15, -.08], [.02, .12]]
    nus = [[.23, .31], [.37, .41]]
    atm = [[hlx.vols.sabr_implied_vol(formula, f, f, expiries[i], alphas[i][j],
                                      .5, rhos[i][j], nus[i][j], .01)
            for j, f in enumerate(row)] for i, row in enumerate(forwards)]
    surface = hlx.vols.SabrVolSurface(expiries, tenors, formula, .5, .01, atm, rhos, nus)
    assert not surface.interpolates_alpha()
    selected = surface.with_alpha_interpolation(forwards)
    assert selected.interpolates_alpha()
    for expiry, tenor, weights in [(2., 6., [.25, .5, 1/12, 1/6]),
                                    (.5, 1., [1., 0., 0., 0.]), (7., 9., [0., 0., 0., 1.])]:
        def blend(matrix):
            return sum(w*x for w, x in zip(weights, matrix[0]+matrix[1]))
        expected = hlx.vols.sabr_implied_vol(formula, .031, .036, expiry, blend(alphas),
                                             .5, blend(rhos), blend(nus), .01)
        assert selected.vol(expiry, tenor, .031, .036) == pytest.approx(expected, abs=1e-12)
    for bad in ([[.02]], [[.02], [.03, .04]], [[.01, .02], [math.nan, .03]],
                [[-.02, .01], [.02, .03]]):
        with pytest.raises(ValueError):
            surface.with_alpha_interpolation(bad)


def test_fit_stores_alpha_reference_forwards_in_market_snapshot():
    import pickle

    grid, forwards = caplet_smile()
    spec = hlx.vols.SabrSpec("hagan_lognormal", .5, 0., interpolate_alpha=True)
    fitted = hlx.vols.calibrate_sabr(grid, forwards, spec).surface
    assert spec.interpolate_alpha and fitted.interpolates_alpha() and fitted.is_fitted()
    m = market().with_cap_vols("EUR", fitted)
    cap = hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, TERMINATION, notional=1e7, strike=.027)
    restored = pickle.loads(pickle.dumps(m))
    assert cap.npv(restored) == pytest.approx(cap.npv(m), abs=1e-9)
