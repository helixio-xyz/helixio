"""Check par swap repricing, pillar order and calibration errors for one or two curves."""

import pytest

import datetime

import helixio as hlx

from support import NOTIONAL
from test_products_rates import ESTR, EURIBOR_3M, VALUATION, ladder


def test_a_self_discounting_ladder_reprices_its_calibration_instruments():
    calibration_instruments = ladder("EUR", "EUR-ESTR", ESTR)
    calibration = hlx.calibration.curve(VALUATION, calibration_instruments)
    curve = calibration.curve()
    assert curve.parameter_count() == len(calibration_instruments)
    # The diagnostics: one solve per calibration instrument in order, each converged.
    solves = calibration.solves()
    assert solves["pillar"] == [float(i) for i in range(len(calibration_instruments))]
    assert all(i >= 1 for i in solves["iterations"])
    assert all(abs(r) < 1e-8 for r in solves["residual"])
    assert calibration.sweeps() >= 0
    market = hlx.MarketContext(datetime.date(2026, 1, 2)).with_discount("EUR", curve).with_projection("EUR-ESTR", curve)
    for pillar, swap, _quoted in calibration_instruments:
        assert pillar == swap.final_payment_date()
        assert abs(swap.npv(market)) < 1e-6 * NOTIONAL


def test_a_dual_curve_ladder_reprices_its_calibration_instruments():
    disc = hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-ESTR", ESTR)).curve()
    calibration_instruments = ladder("EUR", "EUR-EURIBOR-3M", EURIBOR_3M)
    e3m = hlx.calibration.curve(VALUATION, calibration_instruments, discount=disc).curve()
    market = hlx.MarketContext(datetime.date(2026, 1, 2)).with_discount("EUR", disc).with_projection("EUR-EURIBOR-3M", e3m)
    for quote, (_, swap, _quoted) in zip(EURIBOR_3M, calibration_instruments):
        assert abs(swap.npv(market)) < 1e-6 * NOTIONAL
        assert abs(swap.par_rate(market) - quote) < 1e-12
    # Discounting the same calibration instruments on their own curve is a different curve.
    own = hlx.calibration.curve(VALUATION, calibration_instruments).curve()
    assert own.discount(calibration_instruments[-1][0]) != e3m.discount(calibration_instruments[-1][0])


def test_an_empty_ladder_is_a_calibration_error():
    disc = hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-ESTR", ESTR)).curve()
    with pytest.raises(hlx.CalibrationError):
        hlx.calibration.curve(VALUATION, [], discount=disc)


def test_a_product_without_a_final_payment_has_no_pillar():
    from support import TRADE

    cds = hlx.products.credit_default_swap(TRADE, "ACME", "USD", "5Y", notional=NOTIONAL, coupon=0.01)
    assert cds.final_payment_date() is None


def test_calibration_instruments_and_triples_mix():
    calibration_instruments = ladder("EUR", "EUR-ESTR", ESTR)
    mixed = [hlx.calibration.CalibrationInstrument.par(*calibration_instruments[0])] + list(calibration_instruments[1:])
    a = hlx.calibration.curve(VALUATION, calibration_instruments).curve()
    b = hlx.calibration.curve(VALUATION, mixed).curve()
    assert a.parameter_count() == b.parameter_count()
    assert hlx.calibration.CalibrationInstrument.spread(*calibration_instruments[1]).kind() == hlx.calibration.QuoteKind.Spread


def test_a_curve_value_pins_a_node_from_python():
    """A curve solved so one named node takes a stated discount factor and
    another a stated zero rate: the reading is the quote, exactly."""
    reference = datetime.date(2026, 3, 2)
    node, later = datetime.date(2026, 11, 16), datetime.date(2027, 3, 2)
    calibration_instruments = [
        hlx.calibration.CalibrationInstrument.priced(node, hlx.products.curve_pin("USD", node), 0.968, 1.0),
        hlx.calibration.CalibrationInstrument.priced(later, hlx.products.curve_pin("USD", later, "zero_rate"), 0.048, 1.0),
    ]
    # The default residual stops at 1e-8; a reading pins exactly when asked.
    solved = hlx.calibration.curve(reference, calibration_instruments, tolerance=hlx.calibration.Tolerance(residual=1e-14))
    curve = solved.curve()
    assert curve.discount(node) == pytest.approx(0.968, abs=1e-12)
    assert hlx.curves.yield_at(curve, later, "continuous") == pytest.approx(0.048, abs=1e-12)
    assert calibration_instruments[0].instrument().product().code() == "CurvePin"
    with pytest.raises(ValueError):
        hlx.products.curve_pin("USD", node, "forward")


def test_a_curves_nodes_are_its_point_readers_over_its_pillars():
    """`nodes()` is the table of what `discount` and `zero_rate` read at each
    pillar, one row per calibration instrument; a step curve carries its tags; a curve with no
    pillars refuses rather than returning an empty table."""
    calibration_instruments = ladder("EUR", "EUR-ESTR", ESTR)
    curve = hlx.calibration.curve(VALUATION, calibration_instruments).curve()
    nodes = curve.nodes()
    assert nodes.columns == ["date", "discount_factor", "zero_rate"]
    assert len(nodes) == len(calibration_instruments)
    for date, df, zero in zip(nodes["date"], nodes["discount_factor"], nodes["zero_rate"]):
        assert df == curve.discount(date)
        assert zero == curve.zero_rate(date)
    assert nodes["date"] == sorted(nodes["date"])

    reference = datetime.date(2026, 1, 1)
    knots = [(datetime.date(2026, 3, 19), "meeting:FED"), (datetime.date(2026, 12, 31), "turn")]
    step = hlx.curves.DiscountCurve.step_forward(reference, knots, [0.999, 0.995])
    assert step.nodes()["tag"] == step.knot_tags()
    assert step.nodes()["date"] == [d for d, _ in knots]

    with pytest.raises(ValueError, match="flat"):
        hlx.curves.DiscountCurve.flat(reference, 0.03).nodes()


def test_calibration_instrument_vocabulary_and_pillar_order():
    inputs = ladder("EUR", "EUR-ESTR", ESTR)
    first = hlx.calibration.CalibrationInstrument.par(*inputs[0])
    result = hlx.calibration.curve(
        VALUATION, calibration_instruments=[first, *inputs[1:]]
    )
    rows = result.calibration_instruments()
    assert rows["pillar"] == [date for date, _, _ in inputs]
    assert rows["quote"] == [quote for _, _, quote in inputs]
    for old in ("Rung", "bond_rung", "par_rungs", "cross_currency_rungs"):
        assert not hasattr(hlx.calibration, old)
    assert not hasattr(result, "rungs")
    with pytest.raises(TypeError):
        hlx.calibration.curve(VALUATION, rungs=inputs)
