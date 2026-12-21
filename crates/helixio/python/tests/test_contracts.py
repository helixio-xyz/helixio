"""The Python-facing contracts, proven through the imported package.

These twin the Rust binding tests' claims from the other side of the wheel:
what a Python user actually imports behaves as documented. Cross-language
bit identity stays a Rust-side test — only Rust can see the core directly —
so this suite proves the package, not the arithmetic.
"""

import datetime
import math
import types

import pytest

import helixio as hlx

from support import IDX, PILLARS, REFERENCE, on, risk_pair


# --- pricing round trip -------------------------------------------------------


def test_the_book_prices_and_reports_risk(book, market):
    npv = on(book, market).npv()
    assert math.isfinite(npv)

    risk_npv, rows = risk_pair(book, market)
    assert len(rows), "a swap reported no risk at all"
    for key, sensitivity in rows.to_rows():
        assert isinstance(key, str) and key, "an unnamed risk row"
        assert math.isfinite(sensitivity), f"{key} reported a non-finite sensitivity"
    # One library, two entry points: the value alongside risk IS the value.
    assert risk_npv == npv


def test_the_curve_answers_between_pillars(curve):
    df = curve.discount(datetime.date(2029, 6, 1))
    assert 0.0 < df < 1.0
    assert curve.parameter_count() == len(PILLARS)


def test_a_booked_instrument_declares_its_needs():
    swap = hlx.products.vanilla_swap(
        "USD", REFERENCE, datetime.date(2031, 1, 1), fixed_rate=0.0320, index=IDX, notional=10_000_000.0, side="receiver"
    )
    needs = dict(swap.market_data_needs())
    assert needs["projection"] == IDX
    for value in needs.values():
        with pytest.raises(ValueError):
            float(value)  # identifiers, never numbers


# --- the exception taxonomy ---------------------------------------------------


def test_a_missing_projection_is_a_pricing_error(book, curve):
    bare = hlx.MarketContext(REFERENCE).with_discount("USD", curve)
    with pytest.raises(hlx.PricingError):
        on(book, bare).npv()
    with pytest.raises(hlx.HelixError):  # and the base class catches it too
        on(book, bare).npv()


def test_a_malformed_curve_is_the_callers_value_error():
    """Bad pillars are the caller's input, so they are Python's ValueError,
    as an unknown currency code is; the core's message is kept."""
    with pytest.raises(ValueError):
        hlx.curves.DiscountCurve(datetime.date(2030, 1, 1), PILLARS)  # pillars precede it
    with pytest.raises(ValueError):
        hlx.curves.DiscountCurve(REFERENCE, [(datetime.date(2027, 1, 1), -1.0)])


def test_a_bad_currency_is_a_value_error_not_a_helix_error(curve):
    with pytest.raises(ValueError) as caught:
        hlx.MarketContext(REFERENCE).with_discount("NOTACCY", curve)
    assert not isinstance(caught.value, hlx.HelixError)
    assert "NOTACCY" in str(caught.value)


def test_the_unknown_index_message_names_the_known_set():
    with pytest.raises(ValueError) as caught:
        hlx.products.vanilla_swap(
            "USD", REFERENCE, datetime.date(2031, 1, 1), fixed_rate=0.03, index="XXX-NOPE", notional=1.0, side="receiver"
        )
    message = str(caught.value)
    assert "XXX-NOPE" in message
    assert IDX in message  # the registered set is enumerated for the caller


def test_exceptions_present_themselves_as_helixios():
    for exc in (
        hlx.HelixError,
        hlx.CurveError,
        hlx.PricingError,
        hlx.RiskError,
        hlx.CalibrationError,
        hlx.MarketDataError,
    ):
        assert exc.__module__ == "helixio", f"{exc.__name__} reprs as {exc.__module__}"
        if exc is not hlx.HelixError:
            assert issubclass(exc, hlx.HelixError)


# --- dates --------------------------------------------------------------------


def test_dates_cross_as_datetime_date(curve):
    assert isinstance(curve.discount(datetime.date(2029, 6, 1)), float)
    with pytest.raises(TypeError):
        curve.discount((2029, 6, 1))  # a tuple is not a date
    with pytest.raises(TypeError):
        hlx.curves.DiscountCurve((2026, 1, 1), PILLARS)


# --- package hygiene ----------------------------------------------------------


PYTHON_SIDE = {
    name for name in hlx.__all__ if isinstance(getattr(hlx, name), types.ModuleType)
}


def test_top_level_exports_are_native_objects():
    import helixio._core as core

    native = {id(obj) for obj in vars(core).values()}
    for name in set(hlx.__all__) - PYTHON_SIDE:
        assert id(getattr(hlx, name)) in native, name


def test_the_wrapper_defines_nothing():
    import ast
    import inspect

    tree = ast.parse(inspect.getsource(hlx))
    defined = [
        n for n in ast.walk(tree) if isinstance(n, (ast.FunctionDef, ast.ClassDef))
    ]
    assert not defined, "the wrapper package must marshal nothing and define nothing"


def test_version_is_present():
    assert isinstance(hlx.__version__, str) and hlx.__version__


@pytest.mark.parametrize(
    "mistake",
    [
        lambda: hlx.products.vanilla_swap("USD", REFERENCE, datetime.date(2031, 1, 1), fixed_rate=0.03, index="XXX-NOPE", notional=1.0, side="receiver"),
        lambda: hlx.products.vanilla_swap("USD", datetime.date(2031, 1, 1), REFERENCE, fixed_rate=0.03, index=IDX, notional=1.0, side="receiver"),
        lambda: hlx.curves.DiscountCurve(REFERENCE, []),
        lambda: hlx.curves.DiscountCurve.flat(REFERENCE, float("nan")),
        lambda: hlx.templates.get("NOPE"),
        lambda: hlx.MarketContext(REFERENCE).with_discount("usd", hlx.curves.DiscountCurve.flat(REFERENCE, 0.04)),
    ],
    ids=["unknown index", "backwards contract", "no pillars", "non-finite rate", "unknown template", "bad currency"],
)
def test_every_input_mistake_is_one_value_error(mistake):
    """An unknown code and a malformed contract are one kind of mistake, and
    raise one class whatever layer catches it: Python's ValueError, with the
    core's own message and no helixio subclass involved."""
    with pytest.raises(ValueError) as caught:
        mistake()
    assert not isinstance(caught.value, hlx.HelixError), type(caught.value)
    assert str(caught.value)
