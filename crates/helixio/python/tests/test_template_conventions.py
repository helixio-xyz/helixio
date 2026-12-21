"""A template reads back the conventions it resolves, as one table."""

import pytest

import helixio as hlx


def _rows(template):
    c = template.conventions()
    return {(leg, term): value for leg, term, value in zip(c["leg"], c["term"], c["value"])}


@pytest.mark.parametrize("code", sorted(hlx.templates.catalogue()["code"]))
def test_every_templates_conventions_agree_with_its_readers(code):
    """Where a family carries a schedule calendar or a spot lag, the table's row
    is what the reader returns; a family carrying neither has no such row."""
    template = hlx.templates.get(code)
    rows = _rows(template)
    assert template.conventions().columns == ["leg", "term", "value"]
    try:
        calendar = template.calendar().expression()
    except ValueError:
        calendar = None
    try:
        spot_lag = template.spot_lag()
    except ValueError:
        spot_lag = None
    if calendar is not None and ("shared", "calendar") in rows:
        assert rows[("shared", "calendar")] == calendar
    if spot_lag is not None and ("shared", "spot_lag") in rows:
        assert rows[("shared", "spot_lag")] == spot_lag
    assert all(value != "" for value in rows.values())
    assert {term for _, term in rows} <= TERMS
    assert {leg for leg, _ in rows} <= {"fixed", "float", "shared", "spread", "base"}


TERMS = {
    "spread", "spread_compounding", "rounding_precision",
    "day_count", "frequency", "accrual_compounding", "calendar", "business_day_convention",
    "roll_convention", "date_generation", "payment_lag", "spot_lag",
    # Contingent bond templates state a settlement currency.
    "currency",
    # An FX vol template's quoting conventions.
    "delta_convention", "atm", "butterfly", "cut", "max_tenor",
}


def test_a_vanilla_swap_template_states_both_legs():
    rows = _rows(hlx.templates.get("EUR-EURIBOR-6M-IRS"))
    for term in ("day_count", "frequency"):
        assert ("fixed", term) in rows
        assert ("float", term) in rows
    for term in ("calendar", "business_day_convention", "date_generation", "spot_lag"):
        assert ("shared", term) in rows
    assert rows[("shared", "date_generation")] == hlx.dates.DateGenerationRule.parse(rows[("shared", "date_generation")]).code()
    assert hlx.dates.DayCountFraction.parse(rows[("fixed", "day_count")]).code() == rows[("fixed", "day_count")]


def test_an_override_is_reflected():
    template = hlx.templates.get("USD-SOFR-OIS")
    before = _rows(template)[("shared", "date_generation")]
    after = _rows(template.with_date_generation("Forward"))[("shared", "date_generation")]
    assert (before, after) == ("backward", "forward")


def test_a_family_without_a_schedule_has_no_leg_rows():
    rows = _rows(hlx.templates.get("KRW-USD-NDF"))
    assert all(leg == "shared" for leg, _ in rows)
    assert ("shared", "frequency") not in rows
    assert ("shared", "spot_lag") in rows

def test_custom_overnight_conventions_leave_the_registry_unchanged():
    original = hlx.templates.get("USD-SOFR-OIS")
    custom = original.with_spread(-0.003).with_spread_compounding("daily").with_rounding_precision(0)
    rows = _rows(custom)
    assert rows[("float", "spread")] == "-0.003"
    assert rows[("float", "spread_compounding")] == "daily"
    assert rows[("float", "rounding_precision")] == "0"
    assert ("float", "rounding_precision") not in _rows(custom.with_rounding_precision(None))
    assert ("float", "spread") not in _rows(original)
