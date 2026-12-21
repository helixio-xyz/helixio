"""The short-rate model, its closed forms and its lattice, through the package.

The model is a value, the closed forms take it, and the lattice can be seen to
reprice the curve it was built on.
"""

import datetime
import math

import pytest

import helixio as hlx

REF = datetime.date(2026, 1, 1)
RATE = 0.04


def _d(y: int, m: int = 1, day: int = 1) -> datetime.date:
    return datetime.date(y, m, day)


@pytest.fixture(scope="module")
def curve() -> hlx.curves.DiscountCurve:
    nodes = [(_d(2026 + i), math.exp(-RATE * (_d(2026 + i) - REF).days / 365.0)) for i in range(1, 21)]
    return hlx.curves.DiscountCurve(REF, nodes)


@pytest.fixture(scope="module")
def model() -> hlx.models.HullWhite:
    return hlx.models.HullWhite(0.03, 0.01)


def test_the_model_refuses_what_the_core_refuses():
    with pytest.raises(ValueError):
        hlx.models.HullWhite(0.0, 0.01)
    with pytest.raises(ValueError):
        hlx.models.HullWhite(0.03, -0.01)
    m = hlx.models.HullWhite(0.03, 0.01)
    assert (m.mean_reversion, m.sigma) == (0.03, 0.01)
    assert m.b(0.0, 0.0) == 0.0
    assert m.b(0.0, 10.0) == pytest.approx((1 - math.exp(-0.3)) / 0.03)
    assert m.bond_option_vol(0.0, 5.0) == 0.0
    assert m.bond_option_vol(2.0, 2.0) == 0.0
    assert m.bond_option_vol(2.0, 5.0) > 0.0
    assert "HullWhite" in repr(m)


def test_the_zero_bond_option_at_zero_strike_is_the_discount_factor(model, curve):
    expiry, maturity = _d(2028), _d(2033)
    call = hlx.models.zero_bond_option(model, curve, expiry, maturity, 0.0, "call")
    assert call == pytest.approx(curve.discount(maturity), rel=1e-12)


def test_call_put_parity_holds(model, curve):
    expiry, maturity, strike = _d(2028), _d(2033), 0.85
    call = hlx.models.zero_bond_option(model, curve, expiry, maturity, strike, "call")
    put = hlx.models.zero_bond_option(model, curve, expiry, maturity, strike, "put")
    assert call > 0.0 and put > 0.0
    forward = curve.discount(maturity) - strike * curve.discount(expiry)
    assert call - put == pytest.approx(forward, abs=1e-12)
    with pytest.raises(ValueError):
        hlx.models.zero_bond_option(model, curve, expiry, maturity, strike, "straddle")


def test_the_affine_bond_is_the_curve_ratio_at_zero_volatility(curve):
    flat = hlx.models.HullWhite(0.03, 0.0)
    t, maturity = _d(2028), _d(2033)
    a, b = hlx.models.discount_bond_affine(flat, curve, t, maturity)
    assert a > 0.0 and b > 0.0
    f0t = hlx.models.instantaneous_forward(curve, t)
    assert f0t == pytest.approx(RATE, abs=1e-6)
    assert a * math.exp(-b * f0t) == pytest.approx(
        curve.discount(maturity) / curve.discount(t), rel=1e-10
    )


def test_the_jamshidian_option_equals_the_swaption_kernel(model, curve):
    expiry = _d(2027)
    pay_dates = [_d(2028 + i) for i in range(5)]
    accruals = [(b - a).days / 365.0 for a, b in zip([expiry] + pay_dates[:-1], pay_dates)]
    fixed = 0.045
    coupons = [fixed * tau for tau in accruals]
    coupons[-1] += 1.0
    put = hlx.models.coupon_bond_option(model, curve, expiry, pay_dates, coupons, 1.0, "put")
    payer = hlx.models.payer_swaption(0.03, 0.01, curve, expiry, pay_dates, accruals, fixed)
    assert put == payer
    assert put > 0.0
    with pytest.raises(ValueError):
        hlx.models.coupon_bond_option(model, curve, expiry, pay_dates, coupons[:-1], 1.0, "put")


def test_the_lattice_reprices_its_curve(model, curve):
    horizon = _d(2031)
    lattice = hlx.models.HullWhiteLattice(model, curve, horizon)
    n = lattice.n_steps()
    dates, times = lattice.dates(), lattice.times()
    assert n > 0 and len(dates) == n + 1 == len(times)
    assert dates[0] == REF and dates[-1] == horizon and times[0] == 0.0
    assert all(lattice.step_of(d) == k for k, d in enumerate(dates))
    assert lattice.step_of(_d(2050)) is None
    assert lattice.levels(0) == [0]
    assert math.isfinite(lattice.node_rate(0, 0))
    assert len(lattice.levels(n)) > 1
    for step in (n // 2, n):
        d = dates[step]
        assert lattice.discount_bond(d) == pytest.approx(curve.discount(d), rel=1e-9)
    assert lattice.discount_bond(horizon, 0.01) < lattice.discount_bond(horizon)
    assert "HullWhiteLattice" in repr(lattice)


def test_a_mandatory_date_lands_on_a_slice(model, curve):
    call = _d(2029, 3, 17)
    lattice = hlx.models.HullWhiteLattice(model, curve, _d(2031), 12, [call])
    step = lattice.step_of(call)
    assert step is not None and lattice.dates()[step] == call
    assert lattice.discount_bond(call) == pytest.approx(curve.discount(call), rel=1e-9)


def test_out_of_range_nodes_are_refused(model, curve):
    lattice = hlx.models.HullWhiteLattice(model, curve, _d(2028))
    n = lattice.n_steps()
    with pytest.raises(ValueError):
        lattice.levels(n + 1)
    with pytest.raises(ValueError):
        lattice.node_rate(0, 1)
    with pytest.raises(ValueError):
        lattice.discount_bond(_d(2050))


def test_the_compounded_oas_is_presentation():
    assert hlx.models.compounded_oas(0.0, "SemiAnnual") == 0.0
    semi = hlx.models.compounded_oas(0.01, "SemiAnnual")
    assert semi == pytest.approx(2.0 * (math.exp(0.005) - 1.0), rel=1e-14)
    annual = hlx.models.compounded_oas(0.01, "Annual")
    assert annual == pytest.approx(math.exp(0.01) - 1.0, rel=1e-14)
    assert annual > semi > 0.01
    with pytest.raises(ValueError):
        hlx.models.compounded_oas(0.01, "never")


def test_a_term_model_reads_its_integrals():
    """A σ term crosses, and its integrals are the core's."""
    a = 0.03
    term = hlx.models.HullWhite(a, [(1.0, 0.008), (5.0, 0.012)])
    assert term.sigma == [(1.0, 0.008), (5.0, 0.012)]
    # V(0, 3) by hand: 0.008² on (0, 1], 0.012² on (1, 3].
    expected = 0.008**2 * (math.exp(-2 * a * 2.0) - math.exp(-2 * a * 3.0)) / (2 * a) + 0.012**2 * (
        1 - math.exp(-2 * a * 2.0)
    ) / (2 * a)
    assert term.variance(0.0, 3.0) == pytest.approx(expected, rel=1e-13)
    assert term.drift_convexity(3.0) > 0.0
    assert term.integrated_variance(1.0, 2.0) > 0.0
    flat = hlx.models.HullWhite(a, 0.01)
    for t in (0.5, 4.0, 12.0):
        assert flat.variance(0.0, t) == pytest.approx(0.01**2 * (1 - math.exp(-2 * a * t)) / (2 * a), rel=1e-14)
    assert flat.sigma == 0.01
    assert "2 pieces" in repr(term)


def test_a_malformed_term_is_refused():
    with pytest.raises(ValueError):
        hlx.models.HullWhite(0.03, [(5.0, 0.01), (1.0, 0.01)])
    with pytest.raises(ValueError):
        hlx.models.HullWhite(0.03, [(1.0, -0.01)])
    with pytest.raises(ValueError):
        hlx.models.HullWhite(0.03, [])


def test_a_term_lattice_reprices_its_curve(curve):
    term = hlx.models.HullWhite(0.03, [(1.5, 0.008), (4.2, 0.013), (7.0, 0.010)])
    lattice = hlx.models.HullWhiteLattice(term, curve, _d(2034))
    dates = lattice.dates()
    for date in (dates[20], dates[len(dates) // 2], dates[-1]):
        assert lattice.discount_bond(date) == pytest.approx(curve.discount(date), abs=1e-8)


def test_the_convexity_exponents_are_the_models(model):
    # Flat σ: the closed forms, and the compounded one adds the in-period variance.
    a, s = 0.03, 0.01
    t, T = 1.0, 1.25
    b = (1 - math.exp(-a * (T - t))) / a
    expected = s**2 * b**2 * (1 - math.exp(-2 * a * t)) / (2 * a) + s**2 * b * ((1 - math.exp(-a * t)) / a) ** 2 / 2
    assert model.convexity_exponent(t, T) == pytest.approx(expected, rel=1e-12)
    assert model.compounded_convexity_exponent(t, T) == pytest.approx(
        model.convexity_exponent(t, T) + model.integrated_variance(t, T), rel=1e-10
    )


def test_sigma_from_price_inverts_the_zero_bond_option(model, curve):
    expiry, maturity, strike = _d(2028), _d(2033), 0.85
    price = hlx.models.zero_bond_option(model, curve, expiry, maturity, strike, "call")
    sigma, d_sigma_d_price, solved_at = hlx.models.sigma_from_price(model, curve, expiry, maturity, strike, "call", price)
    assert sigma == pytest.approx(0.01, abs=1e-10)
    assert math.isfinite(d_sigma_d_price) and d_sigma_d_price > 0 and solved_at == price
    assert hlx.models.sigma_from_price(model, curve, expiry, maturity, strike, "call", 10.0) is None
