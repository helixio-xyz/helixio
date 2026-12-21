"""What a notebook shows first: a class's module, a container's repr, a
report cell's table.

Every class names its home module; the first-met
containers print their content; a fixed bond prints as the call that built
it; a `Records` renders as an HTML table.
"""

import datetime
import inspect
import types

import pytest

import helixio as hlx

from support import on
from helixio.dates import DayCountFraction, Frequency
from helixio.products import FixedRateBond, fixed_rate_bond

D = datetime.date


def homes() -> dict[type, str]:
    """Each exported class and the package module that exports it."""
    found: dict[type, str] = {}
    for name in hlx.__all__:
        obj = getattr(hlx, name)
        if isinstance(obj, types.ModuleType):
            for member in obj.__all__:
                inner = getattr(obj, member)
                if inspect.isclass(inner):
                    found[inner] = f"helixio.{name}"
        elif inspect.isclass(obj) and not issubclass(obj, BaseException):
            found[obj] = "helixio"
    return found


def test_every_class_names_its_home_module():
    mapping = homes()
    assert len(mapping) >= 70, "the sweep is not reaching the package"
    wrong = {cls.__name__: (cls.__module__, home) for cls, home in mapping.items() if cls.__module__ != home}
    assert not wrong, f"classes whose __module__ is not where the package exports them: {wrong}"


def _market():
    v = D(2026, 1, 1)
    curve = hlx.curves.DiscountCurve(
        v, [(D(2027, 1, 1), 0.97), (D(2029, 1, 1), 0.90), (D(2031, 1, 1), 0.84), (D(2036, 1, 1), 0.70)]
    )
    return v, curve, hlx.MarketContext(v).with_discount("USD", curve).with_projection("USD-SOFR", curve)


def test_the_first_met_containers_print_their_content():
    v, curve, m = _market()
    swap = hlx.products.vanilla_swap("USD", v, D(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver")
    book = hlx.Book().add("RATES-001", swap, 1.0)
    frame = on(book, m).risk()
    for text in (repr(curve), repr(swap), repr(book), repr(frame)):
        assert "builtins" not in text and " object at 0x" not in text, text
    assert repr(curve) == "DiscountCurve(2026-01-01, 4 pillars 2027-01-01 → 2036-01-01, loglinear)"
    # The span opens on the stated effective date, unadjusted, as a FRA's does.
    assert repr(swap).startswith("Instrument(OvernightIndexedSwap, discount(USD), 2026-01-01 → ")
    assert repr(swap).endswith(f"{swap.final_payment_date()})")
    assert repr(book) == "Book(1 trade: RATES-001)"
    assert repr(hlx.Book()) == "Book(no trades)"
    assert repr(frame).startswith("RiskFrame(npv=") and "as of 2026-01-01" in repr(frame)
    assert repr(hlx.MarketContext(v)) == "MarketContext(2026-01-01)"


def test_a_fixed_bond_prints_as_the_call_that_built_it():
    bond = fixed_rate_bond("USD", D(2025, 5, 15), D(2033, 8, 15), coupon=0.04, frequency=Frequency.SemiAnnual, day_count=DayCountFraction.ActActIcma)
    text = repr(bond)
    assert text == (
        'fixed_rate_bond("USD", datetime.date(2025, 5, 15), datetime.date(2033, 8, 15), coupon=0.04, '
        "frequency=Frequency.SemiAnnual, day_count=DayCountFraction.ActActIcma)"
    )
    again = eval(
        text, {"fixed_rate_bond": fixed_rate_bond, "Frequency": Frequency, "DayCountFraction": DayCountFraction, "datetime": datetime}
    )
    assert isinstance(again, FixedRateBond), "the function returns the type"
    with pytest.raises(TypeError):
        FixedRateBond("USD", D(2025, 5, 15), D(2033, 8, 15), coupon=0.04, frequency="SemiAnnual", day_count="30/360")
    settle = D(2026, 7, 1)
    assert again.accrued(settle) == bond.accrued(settle)
    assert again.price(0.042, settle, "clean") == bond.price(0.042, settle, "clean")
    big = fixed_rate_bond("EUR", D(2026, 1, 1), D(2031, 1, 1), coupon=0.05, frequency="Annual", day_count="30/360", face=1000.0)
    assert repr(big).endswith("frequency=Frequency.Annual, day_count=DayCountFraction.Thirty360, face=1000.0)")


def test_a_records_renders_as_an_html_table():
    v, curve, m = _market()
    book = hlx.Book().add("RATES-001", hlx.products.vanilla_swap("USD", v, D(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver"), 1.0)
    records = on(book, m).report(["npv", "delta:rate"])
    html = records._repr_html_()
    assert html.startswith("<table") and html.endswith("</table>")
    assert "<caption>2 rows</caption>" in html
    for name in records.columns:
        assert f">{name}</th>" in html
    # Both spellings name presets' points, so the rows carry the names.
    for cell in ("NPV", "DV01"):
        assert f"<td>{cell}</td>" in html
    printed = str(records)
    value_cells = [line.split("│")[2].strip() for line in printed.splitlines()[2:]]
    assert len(value_cells) == 2
    for cell in value_cells:
        assert f'<td style="text-align:right">{cell}</td>' in html, (cell, html)
    assert repr(records) == "Records(2 rows: measure, label, value, scale, curve, date)"
    assert "&lt;" not in html  # nothing to escape here, and nothing escaped wrongly


def test_every_class_prints_what_it_is():
    """No exported class falls back to `<helixio.X object at 0x…>`: each has a
    repr of its own, so a notebook cell that returns one shows its content."""
    import helixio._core as core

    default = [
        name
        for name, obj in vars(core).items()
        if inspect.isclass(obj)
        and not issubclass(obj, BaseException)
        and not name.startswith("_")
        and "__repr__" not in vars(obj)
    ]
    assert not default, f"classes printing as a default object: {sorted(default)}"


def test_the_results_a_notebook_meets_first_print_their_content():
    v = D(2026, 1, 1)
    tolerance = hlx.calibration.Tolerance()
    assert repr(tolerance).startswith("Tolerance(residual=")
    spread = hlx.curves.SpreadCurve.flat(v, 0.01)
    assert repr(spread).startswith("SpreadCurve(2026-01-01")
    survival = hlx.curves.SurvivalCurve.flat_hazard(v, 0.02)
    assert repr(survival) == "SurvivalCurve(2026-01-01, flat hazard)"
    scenario = hlx.Scenario("up").shift("rate", 0.0001)
    assert repr(scenario) == 'Scenario("up", 1 legs)'
    assert "Currency" in repr(hlx.Lens.currency("USD"))
