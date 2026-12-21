"""The solver tolerance and the bond calibration instrument from Python.

`Tolerance` on every calibrator, and `bond_calibration_instrument`
turning a clean price, dirty price or yield on a `FixedRateBond` into the
priced calibration instrument the core builds from a security-master static.
"""

import datetime

import pytest

import helixio as hlx

from test_products_rates import ESTR, VALUATION, ladder

D = datetime.date
REFERENCE = D(2026, 1, 2)


def bond(coupon: float, maturity: datetime.date) -> hlx.products.FixedRateBond:
    return hlx.products.fixed_rate_bond("USD", REFERENCE, maturity, coupon=coupon, frequency="12M", day_count="ACT/365.FIXED", face=100.0)


def test_a_bond_ladder_solves_from_python_and_reprices_its_bonds():
    two, five = bond(0.03, D(2028, 1, 2)), bond(0.04, D(2031, 1, 2))
    calibration_instruments = [
        hlx.calibration.bond_calibration_instrument(two, two.price(0.04, REFERENCE, "clean"), "clean_price", REFERENCE),
        hlx.calibration.bond_calibration_instrument(five, five.price(0.04, REFERENCE, "clean"), "clean_price", REFERENCE),
    ]
    assert [r.kind().code() for r in calibration_instruments] == ["priced", "priced"]
    assert calibration_instruments[1].pillar() == D(2031, 1, 2)
    as_yield = hlx.calibration.bond_calibration_instrument(five, 0.04, "yield", REFERENCE)
    assert abs(as_yield.quote() - calibration_instruments[1].quote()) < 1e-12
    as_dirty = hlx.calibration.bond_calibration_instrument(five, calibration_instruments[1].quote(), "dirty_price", REFERENCE)
    assert as_dirty.quote() == calibration_instruments[1].quote()
    calibration = hlx.calibration.curve(REFERENCE, calibration_instruments)
    market = hlx.MarketContext(REFERENCE).with_discount("USD", calibration.curve())
    for calibration_instrument in calibration_instruments:
        value = calibration_instrument.instrument().npv(market)
        assert abs(value - calibration_instrument.quote() * 100.0 / 100.0) < 1e-6, calibration_instrument.pillar()
    with pytest.raises(ValueError, match="benchmark"):
        hlx.calibration.bond_calibration_instrument(five, 0.001, "spread", REFERENCE)
    with pytest.raises(ValueError, match="measure"):
        hlx.calibration.bond_calibration_instrument(five, 0.001, "z_spread", REFERENCE)


def test_a_bond_quoted_for_a_later_settlement_reprices_there():
    # Quoted for Monday 5 January on a curve referenced Friday 2 January: the
    # ladder compares each quote with the bond's value forwarded to Monday.
    settlement = D(2026, 1, 5)
    two, five = bond(0.03, D(2028, 1, 2)), bond(0.04, D(2031, 1, 2))
    calibration_instruments = [hlx.calibration.bond_calibration_instrument(b, 0.04, "yield", settlement) for b in (two, five)]
    curve = hlx.calibration.curve(REFERENCE, calibration_instruments).curve()
    market = hlx.MarketContext(REFERENCE).with_discount("USD", curve)
    for calibration_instrument in calibration_instruments:
        forward = calibration_instrument.instrument().npv(market) / curve.discount(settlement)
        assert abs(forward - calibration_instrument.quote()) < 1e-8, calibration_instrument.pillar()
        # Compared with today's value, it would miss by a day's discounting.
        assert abs(calibration_instrument.instrument().npv(market) - calibration_instrument.quote()) > 1e-4
    # `CalibrationInstrument.priced` states the same settlement by keyword.
    by_hand = hlx.calibration.CalibrationInstrument.priced(
        calibration_instruments[0].pillar(), calibration_instruments[0].instrument(), calibration_instruments[0].quote(), 1.0, settlement=settlement,
    )
    same = hlx.calibration.curve(REFERENCE, [by_hand, calibration_instruments[1]]).curve()
    assert abs(same.discount(D(2028, 1, 2)) - curve.discount(D(2028, 1, 2))) < 1e-14


def test_a_tolerance_is_honoured():
    default = hlx.calibration.Tolerance()
    assert (default.residual(), default.step(), default.max_iterations(), default.max_backtracks(), default.max_sweeps()) == (1e-12, 1e-12, 50, 30, 50)
    loose = hlx.calibration.Tolerance(residual=1e-2, max_iterations=3)
    assert loose.residual() == 1e-2 and loose.max_iterations() == 3 and loose.step() == 1e-12
    calibration_instruments = ladder("EUR", "EUR-ESTR", ESTR)
    hlx.calibration.curve(VALUATION, calibration_instruments)
    with pytest.raises(hlx.CalibrationError):
        hlx.calibration.curve(VALUATION, calibration_instruments, tolerance=hlx.calibration.Tolerance(max_iterations=0, residual=1e-30, step=1e-300))
    solved = hlx.calibration.curve(VALUATION, calibration_instruments, tolerance=hlx.calibration.Tolerance(residual=1e-2))
    assert all(abs(r) <= 1e-2 for r in solved.solves()["residual"])
