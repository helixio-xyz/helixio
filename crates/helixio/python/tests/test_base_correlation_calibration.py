"""A base-correlation curve calibrates from tranche instruments.

`calibrate_base_correlation` takes a contiguous
capital structure of `cdo_tranche(...)` instruments, each carrying its own
quote, and returns a `CalibratedBaseCorrelation` whose curve reprices them.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import pytest

import helixio as hlx

from test_products_credit import NOTIONAL, TRADE, credit_market, discount

INDEX = "CDX.NA.IG.46v1"
FIXTURE_SKEW = [(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)]


def survival() -> hlx.curves.SurvivalCurve:
    return hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.012)


def market(skew: hlx.curves.BaseCorrelation) -> hlx.MarketContext:
    return credit_market(INDEX, 0.012).with_base_correlation(INDEX, skew)


def tranche(attach: float, detach: float, spread: float) -> hlx.Instrument:
    return hlx.products.cdo_tranche("CDX.NA.IG", TRADE, 46, "5Y", pool_notional=NOTIONAL, attach=attach, detach=detach, coupon=spread)


def structure() -> list[hlx.Instrument]:
    known = market(hlx.curves.BaseCorrelation(FIXTURE_SKEW))
    tranches, attach = [], 0.0
    for detach, _ in FIXTURE_SKEW:
        fair = tranche(attach, detach, 0.01).par_rate(known)
        tranches.append(tranche(attach, detach, fair))
        attach = detach
    return tranches


def test_the_capital_structure_reprices_from_python():
    tranches = structure()
    calibrated = hlx.calibration.base_correlation(discount(), survival(), tranches, recovery=0.40)
    curve = calibrated.curve()
    for detach, rho in FIXTURE_SKEW:
        assert abs(curve.correlation(detach) - rho) < 1e-8
    solved = market(curve)
    for t in tranches:
        assert abs(t.npv(solved)) < 1e-8
    solves = calibrated.solves()
    assert solves["pillar"] == [0.0, 1.0, 2.0]
    assert all(i >= 1 for i in solves["iterations"])


def test_a_non_tranche_instrument_is_refused():
    cds = hlx.products.credit_default_swap(TRADE, INDEX, "USD", "5Y", notional=NOTIONAL, coupon=0.01, side="buyer")
    with pytest.raises(ValueError, match="CreditDefaultSwap"):
        hlx.calibration.base_correlation(discount(), survival(), [cds], recovery=0.40)


def test_parallel_risk_at_interpolated_correlations():
    t = tranche(0.05, 0.11, 0.01)
    curve = hlx.curves.BaseCorrelation(FIXTURE_SKEW)
    m = market(curve)
    delta, gamma = hlx.credit.tranche_correlation_risk(t, m)
    h = 0.0001
    up, down = (t.npv(market(hlx.curves.BaseCorrelation([(k, r + shift) for k, r in FIXTURE_SKEW])))
                for shift in (h, -h))
    assert delta == pytest.approx((up - down) / (2 * h), rel=1e-5)
    assert gamma == pytest.approx((up - 2 * t.npv(m) + down) / h**2, rel=1e-5)
