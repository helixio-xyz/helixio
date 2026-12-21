"""Default-density survival curves from Python.

A survival curve stated by its default density, and a CDS ladder calibrated
in density reprices, as Rust's `calibrate_survival_density` does.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve, on

D = datetime.date
TRADE = D(2026, 5, 21)


def test_a_density_curve_is_one_less_its_integral():
    nodes = [(TRADE, 0.01), (D(2027, 5, 21), 0.02), (D(2029, 5, 21), 0.02)]
    curve = hlx.curves.SurvivalCurve.default_density(TRADE, nodes)
    t1 = (D(2027, 5, 21) - TRADE).days / 365.0
    assert curve.survival(D(2027, 5, 21)) == pytest.approx(1.0 - 0.015 * t1, abs=1e-15)
    with pytest.raises(ValueError, match="exhaust survival"):
        hlx.curves.SurvivalCurve.default_density(TRADE, [(TRADE, 1.0), (D(2028, 5, 21), 1.0)])


def test_a_ladder_calibrated_in_density_reprices():
    discount = flat_curve(TRADE, 0.03, [D(2032, 6, 20), D(2037, 6, 20)])
    flat = hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.015)
    quoted = hlx.MarketContext(TRADE).with_discount("USD", discount).with_credit_curve("ACME/SeniorUnSec/XR14/USD", flat, 0.4)
    calibration_instruments = []
    for tenor in (1, 3, 5, 7):
        cds = lambda c: hlx.products.credit_default_swap(TRADE, "ACME", "USD", f"{tenor}Y", notional=1e7, coupon=c)
        fair = cds(0.01).par_rate(quoted)
        quoted_cds = cds(fair)
        calibration_instruments.append((dict(quoted_cds.contract_dates())["maturity"], quoted_cds, fair))
    calibrated = hlx.calibration.survival_density(TRADE, calibration_instruments, discount=discount, recovery=0.4)
    assert isinstance(calibrated, hlx.calibration.CalibratedSurvival)
    solved = hlx.MarketContext(TRADE).with_discount("USD", discount).with_credit_curve("ACME/SeniorUnSec/XR14/USD", calibrated.curve(), 0.4)
    for _, cds, _ in calibration_instruments:
        assert abs(cds.npv(solved)) < 1e-6 * 1e7
    assert "default density" in repr(calibrated.curve())


def density_ladder(quotes=None):
    """The ladder above, quotes optionally moved, solved in density."""
    discount = flat_curve(TRADE, 0.03, [D(2032, 6, 20), D(2037, 6, 20)])
    flat = hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.015)
    quoted = hlx.MarketContext(TRADE).with_discount("USD", discount).with_credit_curve("ACME/SeniorUnSec/XR14/USD", flat, 0.4)
    cds = lambda tenor, c: hlx.products.credit_default_swap(TRADE, "ACME", "USD", f"{tenor}Y", notional=1e7, coupon=c)
    fair = [cds(t, 0.01).par_rate(quoted) for t in (1, 3, 5, 7)]
    quotes = fair if quotes is None else quotes
    calibration_instruments = [
        (dict(cds(t, q).contract_dates())["maturity"], cds(t, q), q) for t, q in zip((1, 3, 5, 7), quotes)
    ]
    calibrated = hlx.calibration.survival_density(TRADE, calibration_instruments, discount=discount, recovery=0.4)
    market = hlx.MarketContext(TRADE).with_discount("USD", discount).with_credit_curve("ACME/SeniorUnSec/XR14/USD", calibrated.curve(), 0.4)
    return calibrated, market, fair


def test_a_density_ladder_reads_back_and_risks_by_quote():
    """The density result carries its calibration instruments and a square
    Jacobian into the market, so a par reading on the credit axis is each
    quote's re-calibrated delta."""
    calibrated, market, fair = density_ladder()
    assert calibrated.calibration_instruments()["quote"] == fair
    jacobian = calibrated.jacobian()
    assert len(jacobian) == 4 and all(len(row) == 4 for row in jacobian)
    book = hlx.Book().add("cds-4y", hlx.products.credit_default_swap(TRADE, "ACME", "USD", "4Y", notional=1e7, coupon=0.01), 1.0)
    rows = on(book, market).risk().read("credit", "par", "ladder")["value"]
    assert len(rows) == 4
    h = 1e-6
    for j, figure in enumerate(rows):
        moved = lambda bump: [q + (bump if i == j else 0.0) for i, q in enumerate(fair)]
        up = on(book, density_ladder(moved(h))[1]).npv()
        down = on(book, density_ladder(moved(-h))[1]).npv()
        difference = (up - down) / (2 * h)
        assert figure == pytest.approx(difference, rel=1e-6, abs=1e-6 * max(abs(r) for r in rows))


def test_a_density_curve_holds_its_quotes_under_a_recovery_move():
    calibrated, market, fair = density_ladder()
    on_ladder = hlx.products.credit_default_swap(TRADE, "ACME", "USD", "5Y", notional=1e7, coupon=fair[2])
    book = hlx.Book().add("cds-5y", on_ladder, 1.0)
    ((entity, quote_held),) = on(book, market).credit_bumps("recovery-quote-held").to_rows()
    ((_, curve_held),) = on(book, market).credit_bumps("recovery").to_rows()
    assert entity == "ACME/SeniorUnSec/XR14/USD"
    assert abs(curve_held) > 1_000.0
    assert abs(quote_held) < 1e-4 * abs(curve_held)
