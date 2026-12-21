"""Fitting a parametric discount curve, through the package.

A smoother, not a repricer: the rows beside the curve are what say how far it
misses.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import on

REFERENCE = datetime.date(2026, 1, 2)


def _universe() -> list[hlx.products.FixedRateBond]:
    return [
        hlx.products.fixed_rate_bond(
            "USD", REFERENCE, datetime.date(2026 + y, 1, 2),
            coupon=0.030 + 0.0006 * y, frequency="6M", day_count="30/360", face=100.0,
        )
        for y in (2, 3, 5, 7, 10, 15, 20, 30)
    ]


@pytest.fixture(scope="module")
def bonds():
    return _universe()


def test_a_fit_returns_a_curve_and_one_row_per_bond(bonds):
    quotes = [(b, 98.0 + 0.1 * i) for i, b in enumerate(bonds)]
    curve, rows = hlx.curves.fit_bond_curve(REFERENCE, quotes)
    assert len(rows) == len(bonds)
    # The curve is usable for discounting.
    df = curve.discount(datetime.date(2036, 1, 2))
    assert 0.0 < df < 1.0
    # Every row is populated and finite.
    for row, (bond, clean) in zip(rows, quotes):
        assert row.maturity == bond.maturity()
        assert row.market_clean == clean
        assert math.isfinite(row.model_clean)
        assert math.isfinite(row.yield_misfit)


def test_the_fit_is_a_smoother_not_a_repricer(bonds):
    """Four parameters over eight bonds will not reproduce eight prices, and
    the rows say by how much."""
    quotes = [(b, 98.0 + (1.5 if i % 2 else -1.5)) for i, b in enumerate(bonds)]
    _, rows = hlx.curves.fit_bond_curve(REFERENCE, quotes, "nelson_siegel")
    assert any(abs(r.yield_misfit) > 1e-5 for r in rows), (
        "a noisy universe cannot be repriced exactly"
    )


def test_every_form_is_reachable(bonds):
    quotes = [(b, 98.0 + 0.1 * i) for i, b in enumerate(bonds)]
    for form in ("nelson_siegel", "ns", "svensson", "nss"):
        curve, rows = hlx.curves.fit_bond_curve(REFERENCE, quotes, form)
        assert len(rows) == len(bonds), form
        assert 0.0 < curve.discount(datetime.date(2036, 1, 2)) < 1.0, form
    # The splines form reads `basis`.
    curve, rows = hlx.curves.fit_bond_curve(REFERENCE, quotes, "splines", "equal", 3)
    assert len(rows) == len(bonds)


def test_the_weighting_is_reachable_and_changes_the_answer(bonds):
    quotes = [(b, 98.0 + (0.8 if i % 3 == 0 else -0.4)) for i, b in enumerate(bonds)]
    a, _ = hlx.curves.fit_bond_curve(REFERENCE, quotes, "ns", "inverse_duration")
    b, _ = hlx.curves.fit_bond_curve(REFERENCE, quotes, "ns", "equal")
    at = datetime.date(2046, 1, 2)
    assert a.discount(at) != b.discount(at), "the weighting should change the fit"


def test_an_unknown_form_names_the_accepted_spellings(bonds):
    quotes = [(b, 98.0) for b in bonds]
    with pytest.raises(ValueError) as excinfo:
        hlx.curves.fit_bond_curve(REFERENCE, quotes, "no-such-form")
    message = str(excinfo.value)
    assert "no-such-form" in message
    for spelling in ("nelson_siegel", "svensson", "splines"):
        assert spelling in message


def test_an_unknown_weighting_names_the_accepted_spellings(bonds):
    quotes = [(b, 98.0) for b in bonds]
    with pytest.raises(ValueError) as excinfo:
        hlx.curves.fit_bond_curve(REFERENCE, quotes, "ns", "by-vibes")
    assert "by-vibes" in str(excinfo.value)
    assert "inverse_duration" in str(excinfo.value)


def test_an_underdetermined_universe_raises(bonds):
    """Fewer bonds than parameters is refused, not fitted arbitrarily."""
    quotes = [(b, 98.0) for b in bonds[:3]]
    with pytest.raises(hlx.CalibrationError):
        hlx.curves.fit_bond_curve(REFERENCE, quotes, "ns")


def test_the_fitted_parameters_read_back_in_natural_form(bonds):
    """`natural()` returns what the fit solved, without re-deriving it from
    the zero rates: 4 values for Nelson-Siegel, 6 for Svensson, decays on
    their natural (positive) scale, and the short-end limit of the curve is
    `β0 + β1` in both forms."""
    quotes = [(b, 98.0 + 0.1 * i) for i, b in enumerate(bonds)]
    ns, _ = hlx.curves.fit_bond_curve(REFERENCE, quotes, "nelson_siegel")
    b0, b1, b2, lam = ns.natural()
    assert lam > 0.0
    short = ns.zero_rate(REFERENCE + datetime.timedelta(days=1))
    assert abs(short - (b0 + b1)) < 1e-4

    nss, _ = hlx.curves.fit_bond_curve(REFERENCE, quotes, "svensson")
    s0, s1, _s2, _s3, lam1, lam2 = nss.natural()
    assert lam1 > 0.0 and lam2 > 0.0
    short = nss.zero_rate(REFERENCE + datetime.timedelta(days=1))
    assert abs(short - (s0 + s1)) < 1e-4

    # Everything that is not a fitted Nelson-Siegel or Svensson form refuses
    # by name: a piecewise curve has pillars, a splines fit basis weights.
    piecewise = hlx.curves.DiscountCurve.flat(REFERENCE, 0.03)
    with pytest.raises(ValueError, match="natural"):
        piecewise.natural()
    splines, _ = hlx.curves.fit_bond_curve(REFERENCE, quotes, "splines", "equal", 3)
    with pytest.raises(ValueError, match="natural"):
        splines.natural()


def test_a_parametric_curves_ladder_rows_are_labelled_apart(bonds):
    """A Nelson–Siegel parameter has no pillar date: each ladder row is
    labelled by its input, so the four read apart."""
    quotes = [(b, 98.0 + 0.1 * i) for i, b in enumerate(bonds)]
    curve, _ = hlx.curves.fit_bond_curve(REFERENCE, quotes, "nelson_siegel")
    market = hlx.MarketContext(REFERENCE).with_discount("USD", curve).with_projection("USD-SOFR", curve)
    swap = hlx.products.vanilla_swap(
        "USD", REFERENCE, datetime.date(2033, 1, 4), fixed_rate=0.035, index="USD-SOFR", notional=1e7, side="receiver"
    )
    book = hlx.Book().add("S-001", swap, 1.0)
    rows = on(book, market).report(["delta:rate:zero:ladder"]).to_dict()
    labels = rows["label"]
    assert len(labels) >= 4
    assert all(label for label in labels), labels
    assert len(set(labels)) == len(labels), labels
    assert all("level" in label for label in labels), labels


def test_a_fit_prices_each_bond_where_it_settles(bonds):
    """A bond with a settlement lag is priced, its
    accrual and yield read, at its settlement date; a zero-day lag settles at
    the reference and fits bit-identically to no lag."""
    target = hlx.Calendar("TARGET")
    prices = [98.0 + 0.1 * i for i in range(len(bonds))]
    plain = hlx.curves.fit_bond_curve(REFERENCE, list(zip(bonds, prices)))[1]
    zero = hlx.curves.fit_bond_curve(
        REFERENCE, [(b.with_settlement_lag(0, target), p) for b, p in zip(bonds, prices)])[1]
    assert [r.model_clean for r in zero] == [r.model_clean for r in plain]
    lagged = hlx.curves.fit_bond_curve(
        REFERENCE, [(b.with_settlement_lag(3, target), p) for b, p in zip(bonds, prices)])[1]
    assert all(a.model_clean != b.model_clean for a, b in zip(lagged, plain))


KNOTS = [-30.0, -20.0, 0.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 40.0, 50.0]


def test_a_cubic_b_spline_fit_reads_its_knots():
    """A bond a year to thirty years at par on a 4% coupon. The knots
    leave three basis functions over the first five years, so the short end
    misses by most; past ten years the fit is within twenty basis points."""
    quotes = [
        (
            hlx.products.fixed_rate_bond(
                "USD", REFERENCE, datetime.date(2026 + y, 1, 2),
                coupon=0.04, frequency="6M", day_count="30/360", face=100.0,
            ),
            100.0,
        )
        for y in range(1, 31)
    ]
    curve, rows = hlx.curves.fit_bond_curve(
        REFERENCE, quotes, "cubic_b_splines", knots=KNOTS
    )
    assert curve.discount(REFERENCE) == pytest.approx(1.0, abs=1e-14)
    assert 0.0 < curve.discount(datetime.date(2036, 1, 2)) < 1.0
    assert all(abs(r.yield_misfit) < 1e-2 for r in rows)
    assert all(abs(r.yield_misfit) < 2e-3 for r in rows[10:])
    with pytest.raises(ValueError, match="knots"):
        hlx.curves.fit_bond_curve(REFERENCE, quotes, "b_splines")
    with pytest.raises(ValueError, match="cubic_b_splines form alone"):
        hlx.curves.fit_bond_curve(REFERENCE, quotes, "ns", knots=KNOTS)
