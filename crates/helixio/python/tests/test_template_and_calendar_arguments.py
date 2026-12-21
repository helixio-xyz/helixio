"""A template is taken as a `Template` or its code, a calendar as a `Calendar`
or its expression, wherever either is a parameter.

A function that reads the registered conventions by code refuses a `Template`
that has been customised, rather than reading the registered one it came from.
"""

import ast
import datetime as dt

import pytest

import helixio as hlx
from source_seam import stub_text

CODE = "EUR-EURIBOR-6M-IRS"
CALENDAR = hlx.Calendar("EUTA")
SCHEDULE = hlx.dates.schedule(dt.date(2027, 1, 6), dt.date(2029, 1, 8), "6M", CALENDAR)
PAYS = SCHEDULE.payment_dates(0, CALENDAR)
TERMS = dict(notional=1e6, day_count="ACT/360")


def _annotations():
    """`{(function, parameter): annotation}` for the two parameter names."""
    found = {}

    def record(node, name):
        for arg in node.args.args + node.args.kwonlyargs:
            if arg.arg == "template" or (name.startswith("Template.with_") and arg.arg == "calendar"):
                found[(name, arg.arg)] = ast.unparse(arg.annotation)

    for node in ast.parse(stub_text(200_000)).body:
        if isinstance(node, ast.FunctionDef):
            record(node, node.name)
        elif isinstance(node, ast.ClassDef):
            for member in node.body:
                if isinstance(member, ast.FunctionDef):
                    record(member, f"{node.name}.{member.name}")
    return found


def test_every_template_parameter_takes_a_template_or_its_code():
    found = {key: text for key, text in _annotations().items() if key[1] == "template"}
    assert len(found) >= 25
    narrow = {key: text for key, text in found.items() if not {"str", "Template"} <= set(text.split(" | "))}
    assert not narrow, f"these take only one form: {narrow}"


def test_every_template_calendar_setter_takes_a_calendar_or_its_expression():
    found = {key[0]: text for key, text in _annotations().items() if key[1] == "calendar"}
    assert set(found) == {
        "Template.with_calendar",
        "Template.with_float_payment_calendar",
        "Template.with_leg_conventions",
    }
    for name, text in found.items():
        assert {"Calendar", "str"} <= set(text.split(" | ")), (name, text)


def _swap_of(template):
    """A swap on `template`, so that what a setter changed shows in its dates."""
    return template.vanilla_swap(dt.date(2026, 11, 4), "2Y", fixed_rate=0.03, notional=1e6, side="receiver")


def _pays(template):
    return _swap_of(template).cashflow_records(_market()).to_dict()["payment_date"]


def _market():
    as_of = dt.date(2026, 11, 4)
    curve = hlx.curves.DiscountCurve.flat(as_of, 0.03)
    return hlx.MarketContext(as_of).with_discount("EUR", curve).with_projection("EUR-EURIBOR-6M", curve)


def _cross_currency():
    """A template whose legs carry their own schedules, so one can be re-centred."""
    return hlx.templates.cross_currency(
        "EUR-USD-EURIBOR-FIXED", "EUR-EURIBOR-3M", "USD", collateral="EUR-EONIA", quoted_leg="USD"
    )


#: `{setter: (a template it applies to, the call)}`.
SETTERS = {
    "with_calendar": (CODE, lambda t, calendar: t.with_calendar(calendar)),
    "with_float_payment_calendar": (CODE, lambda t, calendar: t.with_float_payment_calendar(calendar)),
    "with_leg_conventions": (None, lambda t, calendar: t.with_leg_conventions("USD", calendar=calendar)),
}


@pytest.mark.parametrize("setter", sorted(SETTERS))
def test_a_calendar_setter_reads_both_forms_alike(setter):
    code, set_calendar = SETTERS[setter]
    template = hlx.templates.get(code) if code else _cross_currency()
    by_object = set_calendar(template, hlx.Calendar("GBLO"))
    by_expression = set_calendar(template, "GBLO")
    table = lambda t: sorted(zip(*t.conventions().to_dict().values()))  # noqa: E731
    assert table(by_object) == table(by_expression)
    if code == CODE:
        assert _pays(by_object) == _pays(by_expression)
    with pytest.raises(ValueError, match="NOPE"):
        set_calendar(template, "NOPE")
    with pytest.raises(TypeError, match="Calendar or its expression"):
        set_calendar(template, 7)


def test_a_coupon_builder_takes_the_template_itself():
    registered = hlx.templates.get(CODE)
    by_code = hlx.legs.cms_coupons(SCHEDULE, PAYS, CODE, "10Y", **TERMS)
    assert hlx.legs.cms_coupons(SCHEDULE, PAYS, registered, "10Y", **TERMS) == by_code
    assert hlx.legs.cms_leg(SCHEDULE, PAYS, registered, "10Y", **TERMS) == hlx.Leg(by_code, "receive", "EUR")
    one = hlx.legs.cms_coupon(CODE, "10Y", dt.date(2027, 1, 6), dt.date(2027, 7, 6), dt.date(2027, 7, 6), **TERMS)
    assert one == hlx.legs.cms_coupon(
        registered, "10Y", dt.date(2027, 1, 6), dt.date(2027, 7, 6), dt.date(2027, 7, 6), **TERMS
    )


def test_a_function_that_reads_by_code_refuses_a_customised_template():
    # Every override marks the template, including one its conventions table
    # does not print.
    hidden = hlx.templates.get(CODE).with_float_payment_calendar("GBLO")
    with pytest.raises(ValueError, match="carries conventions the registry does not"):
        hlx.legs.cms_coupons(SCHEDULE, PAYS, hidden, "10Y", **TERMS)
    customised = hlx.templates.get(CODE).with_calendar("GBLO")
    with pytest.raises(ValueError, match="carries conventions the registry does not") as refused:
        hlx.legs.cms_coupons(SCHEDULE, PAYS, customised, "10Y", **TERMS)
    assert CODE in str(refused.value)
    with pytest.raises(TypeError, match="a Template or the code"):
        hlx.legs.cms_coupons(SCHEDULE, PAYS, 7, "10Y", **TERMS)


def test_a_product_function_takes_the_template_and_keeps_its_overrides():
    coupons = hlx.legs.fixed_rate_leg(
        SCHEDULE, PAYS, "EUR", notional=1e6, fixed_rate=0.03, day_count="30E/360", discount="EUR"
    )
    registered = hlx.templates.get(CODE)
    market = _market()
    by_code = hlx.products.generic_bond(CODE, coupons).npv(market)
    assert hlx.products.generic_bond(registered, coupons).npv(market) == by_code
    assert registered.generic_bond(coupons).npv(market) == by_code
    # A customised template is taken as it is, not read back from the registry.
    moved = registered.with_calendar("GBLO")
    assert hlx.products.generic_bond(moved, coupons).npv(market) == moved.generic_bond(coupons).npv(market)
    with pytest.raises(ValueError, match="NOPE"):
        hlx.products.generic_bond("NOPE", coupons)
