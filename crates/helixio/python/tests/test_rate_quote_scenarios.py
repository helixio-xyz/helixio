"""`rate_quotes(CURVE)`: a scenario leg that moves the par quotes a rate curve
was calibrated from and bootstraps it again, in the form it was solved in —
the same selector spelling and semantics as Rust's `Selector::rate_quotes`.
"""

import datetime

import pytest

import helixio as hlx

from support import on

D = datetime.date
VALUATION = D(2026, 1, 2)
ESTR = {"1Y": 0.0230, "2Y": 0.0245, "5Y": 0.0262, "10Y": 0.0280}
EURIBOR_3M = {"1Y": 0.0255, "2Y": 0.0272, "5Y": 0.0291, "10Y": 0.0311}


def moved(quotes, by):
    return {tenor: by(tenor, q) for tenor, q in quotes.items()}


def market(estr=ESTR, e3m=EURIBOR_3M):
    disc = hlx.calibration.curve(VALUATION, hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", VALUATION, estr)).curve()
    proj = hlx.calibration.curve(
        VALUATION, hlx.calibration.par_calibration_instruments("EUR-EURIBOR-3M-IRS", VALUATION, e3m), discount=disc
    ).curve()
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", disc)
        .with_projection("EUR-ESTR", disc)
        .with_projection("EUR-EURIBOR-3M", proj)
    )


def swap(code, tenor, rate):
    return hlx.templates.get(code).vanilla_swap(VALUATION, tenor, fixed_rate=rate, notional=1e7, side="receiver")


BOOK = (
    hlx.Book()
    .add("ois-7y", swap("EUR-ESTR-OIS", "7Y", 0.027), 1.0)
    .add("irs-3y", swap("EUR-EURIBOR-3M-IRS", "3Y", 0.028), -1.0)
)


def test_a_quote_shift_is_the_calibration_from_moved_quotes():
    base = market()
    shocked = base.under(hlx.Scenario("up").shift("rate_quotes(discount(EUR))", 0.001))
    up = moved(ESTR, lambda _, q: q + 0.001)
    disc = hlx.calibration.curve(VALUATION, hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", VALUATION, up)).curve()
    # The projection solved over the old discount is not solved again.
    by_hand = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", disc)
        .with_projection("EUR-ESTR", disc)
        .with_projection("EUR-EURIBOR-3M", base.curve("projection(EUR-EURIBOR-3M)"))
    )
    assert on(BOOK, shocked).npv() == on(BOOK, by_hand).npv()
    # The self-discounting curve moved under both roles; the projection kept.
    assert shocked.curve("projection(EUR-ESTR)").discount(D(2030, 1, 2)) == by_hand.curve(
        "discount(EUR)"
    ).discount(D(2030, 1, 2))
    assert shocked.curve("projection(EUR-EURIBOR-3M)").discount(D(2030, 1, 2)) == base.curve(
        "projection(EUR-EURIBOR-3M)"
    ).discount(D(2030, 1, 2))


def test_relative_and_bucket_legs():
    base = market()
    relative = base.under(
        hlx.Scenario("x1.1").shift("rate_quotes(projection(EUR-EURIBOR-3M))", 0.1, shift_type="relative")
    )
    assert on(BOOK, relative).npv() == on(BOOK, market(e3m=moved(EURIBOR_3M, lambda _, q: q * 1.1))).npv()
    five = hlx.calibration.par_calibration_instruments("EUR-EURIBOR-3M-IRS", VALUATION, EURIBOR_3M)[2].pillar()
    bucket = base.under(
        hlx.Scenario("5y").bucket("rate_quotes(projection(EUR-EURIBOR-3M))", five, five, 0.0005)
    )
    by_hand = market(e3m=moved(EURIBOR_3M, lambda t, q: q + (0.0005 if t == "5Y" else 0.0)))
    assert on(BOOK, bucket).npv() == on(BOOK, by_hand).npv()


def test_a_small_shift_is_the_par_total():
    # One self-discounting curve under both roles, so the rate axis's par
    # total is the one ladder's.
    calibration_instruments = hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", VALUATION, ESTR)
    curve = hlx.calibration.curve(VALUATION, calibration_instruments).curve()
    base = hlx.MarketContext(VALUATION).with_discount("EUR", curve).with_projection("EUR-ESTR", curve)
    book = hlx.Book().add("ois-7y", swap("EUR-ESTR-OIS", "7Y", 0.027), 1.0)
    total = on(book, base).risk().read("rate", "par", "total")["value"][0]
    h = 1e-5
    at = lambda s: on(book, base.under(hlx.Scenario("s").shift("rate_quotes(discount(EUR))", s))).npv()
    assert (at(h) - at(-h)) / (2 * h) == pytest.approx(total, rel=1e-6)


def test_a_bare_curve_and_a_broken_ladder_are_refused():
    curve = market().curve("discount(EUR)")
    bare = hlx.MarketContext(VALUATION).with_discount(
        "EUR", hlx.curves.DiscountCurve(VALUATION, [(D(2030, 1, 2), curve.discount(D(2030, 1, 2)))])
    )
    with pytest.raises(ValueError, match=r"rate_quotes\(discount\(EUR\)\).*no ladder"):
        bare.under(hlx.Scenario("up").shift("rate_quotes(discount(EUR))", 0.001))
    one = hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", VALUATION, ESTR)[0].pillar()
    with pytest.raises(hlx.CalibrationError, match=r"rate_quotes\(discount\(EUR\)\)"):
        market().under(hlx.Scenario("broken").bucket("rate_quotes(discount(EUR))", one, one, -20.0))
    with pytest.raises(ValueError, match=r"rate_quotes\(CURVE\)"):
        hlx.Scenario("bad").shift("rate_quotes(credit(ACME/SeniorUnSec/XR14/USD))", 0.001)


def test_a_jointly_solved_curve_has_no_quotes_to_move():
    calibration_instruments = hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", VALUATION, ESTR)
    joint = hlx.calibration.joint_curves(VALUATION, [(["discount(EUR)", "projection(EUR-ESTR)"], calibration_instruments)])
    m = hlx.MarketContext(VALUATION).with_discount("EUR", joint.curve("discount(EUR)"))
    with pytest.raises(ValueError, match="no ladder"):
        m.under(hlx.Scenario("up").shift("rate_quotes(discount(EUR))", 0.001))
