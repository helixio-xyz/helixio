"""Several curves solved together.

`calibration.joint_curves` solves `(roles, calibration_instruments)` pairs at
once — the sequential answer where the ladders can be ordered, and an answer
where they cannot: a discount curve quoted only through basis swaps against a
projection curve quoted only by IRS.
"""

import datetime

import pytest

import helixio as hlx

D = datetime.date
VALUATION = D(2026, 1, 2)
SPOT = D(2026, 1, 6)
ESTR = {"1Y": 0.0230, "2Y": 0.0245, "5Y": 0.0262}
EURIBOR_3M = {"1Y": 0.0255, "2Y": 0.0272, "5Y": 0.0291}
BASIS = {1: 0.0022, 2: 0.0024, 5: 0.0027}
ESTR_ROLES = ["discount(EUR)", "projection(EUR-ESTR)"]


def basis_calibration_instruments():
    calibration_instruments = []
    for years, spread in BASIS.items():
        swap = hlx.templates.get("EUR-ESTR-EURIBOR-BASIS").tenor_basis_swap(
            SPOT,
            D(2026 + years, 1, 6),
            notional=10_000_000.0,
            spread=spread,
        )
        calibration_instruments.append(hlx.calibration.CalibrationInstrument.spread(swap.final_payment_date(), swap, spread))
    return calibration_instruments


def test_an_ordered_set_is_the_sequential_solve():
    estr = hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", VALUATION, ESTR)
    e3m = hlx.calibration.par_calibration_instruments("EUR-EURIBOR-3M-IRS", VALUATION, EURIBOR_3M)
    joint = hlx.calibration.joint_curves(
        VALUATION, [(ESTR_ROLES, estr), ("projection(EUR-EURIBOR-3M)", e3m)]
    )
    disc = hlx.calibration.curve(VALUATION, estr).curve()
    proj = hlx.calibration.curve(VALUATION, e3m, discount=disc).curve()
    assert [role for role, _ in joint.curves()] == ["discount(EUR)", "projection(EUR-EURIBOR-3M)"]
    for date in (D(2027, 1, 6), D(2029, 3, 1), D(2031, 1, 6)):
        assert abs(joint.curve("discount(EUR)").discount(date) - disc.discount(date)) < 1e-12
        assert abs(joint.curve("projection(EUR-EURIBOR-3M)").discount(date) - proj.discount(date)) < 1e-12


def test_a_basis_coupled_set_reprices_every_calibration_instrument():
    e3m = hlx.calibration.par_calibration_instruments("EUR-EURIBOR-3M-IRS", VALUATION, EURIBOR_3M)
    basis = basis_calibration_instruments()
    joint = hlx.calibration.joint_curves(
        VALUATION, [(ESTR_ROLES, basis), ("projection(EUR-EURIBOR-3M)", e3m)]
    )
    # The calibration instruments carry a ten-million notional, whose f64 money has a last
    # representable digit around 1e-9: the joint solve runs to that floor
    # (the default residual tolerance asks for less), so the bound is the
    # floor with headroom, not the tolerance.
    assert joint.residual() <= 1e-7
    assert joint.iterations() >= 1
    disc = joint.curve("discount(EUR)")
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", disc)
        .with_projection("EUR-ESTR", disc)
        .with_projection("EUR-EURIBOR-3M", joint.curve("projection(EUR-EURIBOR-3M)"))
    )
    for calibration_instrument in basis + e3m:
        assert abs(calibration_instrument.instrument().npv(m)) < 1e-6


def test_a_role_no_curve_carries_is_a_value_error():
    estr = hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", VALUATION, ESTR)
    joint = hlx.calibration.joint_curves(VALUATION, [(ESTR_ROLES, estr)])
    with pytest.raises(ValueError, match="no curve was solved under"):
        joint.curve("projection(EUR-EURIBOR-6M)")
    with pytest.raises(ValueError):
        hlx.calibration.joint_curves(VALUATION, [("not a role", estr)])
