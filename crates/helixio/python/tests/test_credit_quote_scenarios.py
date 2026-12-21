"""`credit_quotes(ENTITY)`: a scenario leg that moves the CDS quotes a
survival curve was calibrated from and solves it again, in its family —
the same selector spelling and semantics as Rust's `Selector::credit_quotes`.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve, on

D = datetime.date
TRADE = D(2026, 5, 21)
TENORS = (1, 3, 5, 7)


def cds(tenor, coupon):
    return hlx.products.credit_default_swap(TRADE, "ACME", "USD", f"{tenor}Y", notional=1e7, coupon=coupon)


def discount():
    return flat_curve(TRADE, 0.03, [D(2032, 6, 20), D(2037, 6, 20)])


def fair():
    flat = hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.015)
    quoted = hlx.MarketContext(TRADE).with_discount("USD", discount()).with_credit_curve("ACME/SeniorUnSec/XR14/USD", flat, 0.4)
    return [cds(t, 0.01).par_rate(quoted) for t in TENORS]


def calibrated(solve, quotes):
    calibration_instruments = [(dict(cds(t, q).contract_dates())["maturity"], cds(t, q), q) for t, q in zip(TENORS, quotes)]
    curve = solve(TRADE, calibration_instruments, discount=discount(), recovery=0.4).curve()
    return hlx.MarketContext(TRADE).with_discount("USD", discount()).with_credit_curve("ACME/SeniorUnSec/XR14/USD", curve, 0.4)


BOOK = hlx.Book().add("cds-4y", cds(4, 0.01), 1.0)
SOLVERS = [hlx.calibration.survival, hlx.calibration.survival_density]


@pytest.mark.parametrize("solve", SOLVERS)
def test_a_quote_shift_is_the_calibration_from_moved_quotes(solve):
    quotes = fair()
    base = calibrated(solve, quotes)
    shocked = base.under(hlx.Scenario("wide").shift("credit_quotes(ACME/SeniorUnSec/XR14/USD)", 0.001))
    by_hand = calibrated(solve, [q + 0.001 for q in quotes])
    assert on(BOOK, shocked).npv() == on(BOOK, by_hand).npv()
    assert on(BOOK, shocked).npv() > on(BOOK, base).npv()


@pytest.mark.parametrize("solve", SOLVERS)
def test_relative_and_bucket_legs(solve):
    quotes = fair()
    base = calibrated(solve, quotes)
    relative = base.under(hlx.Scenario("x1.5").shift("credit_quotes(ACME/SeniorUnSec/XR14/USD)", 0.5, shift_type="relative"))
    assert on(BOOK, relative).npv() == on(BOOK, calibrated(solve, [q * 1.5 for q in quotes])).npv()
    five = dict(cds(5, 0.01).contract_dates())["maturity"]
    bucket = base.under(hlx.Scenario("5y").bucket("credit_quotes(ACME/SeniorUnSec/XR14/USD)", five, five, 0.0005))
    moved = [q + (0.0005 if t == 5 else 0.0) for t, q in zip(TENORS, quotes)]
    assert on(BOOK, bucket).npv() == on(BOOK, calibrated(solve, moved)).npv()


def test_a_small_shift_is_the_par_total():
    base = calibrated(hlx.calibration.survival, fair())
    total = on(BOOK, base).risk().read("credit", "par", "total")["value"][0]
    h = 1e-5
    at = lambda s: on(BOOK, base.under(hlx.Scenario("s").shift("credit_quotes(ACME/SeniorUnSec/XR14/USD)", s))).npv()
    assert (at(h) - at(-h)) / (2 * h) == pytest.approx(total, rel=1e-6)


def test_a_bare_curve_and_a_broken_ladder_are_refused():
    flat = hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.015)
    bare = hlx.MarketContext(TRADE).with_discount("USD", discount()).with_credit_curve("ACME/SeniorUnSec/XR14/USD", flat, 0.4)
    with pytest.raises(ValueError, match=r"credit_quotes\(ACME/SeniorUnSec/XR14/USD\).*no ladder"):
        bare.under(hlx.Scenario("wide").shift("credit_quotes(ACME/SeniorUnSec/XR14/USD)", 0.001))
    base = calibrated(hlx.calibration.survival, fair())
    three = dict(cds(3, 0.01).contract_dates())["maturity"]
    with pytest.raises(hlx.CalibrationError, match=r"credit_quotes\(ACME/SeniorUnSec/XR14/USD\)"):
        base.under(hlx.Scenario("inverted").bucket("credit_quotes(ACME/SeniorUnSec/XR14/USD)", three, three, -0.01))
