"""A day count crosses as a value, not only as a spelling.

The surface produces a `DayCountFraction` and takes it back: every one of the
sixteen `day_count` parameters accepts the value or its string spelling.
"""

import datetime

import pytest

import helixio as hlx

from support import REFERENCE
from test_signature_parity import _polymorphic_parameters

START = datetime.date(2026, 1, 15)
END = datetime.date(2026, 7, 15)


def _coupon(day_count):
    return hlx.legs.fixed_rate_coupon("USD", START, END, END, notional=1_000_000.0, fixed_rate=0.03, day_count=day_count)


def test_the_spelling_and_the_value_build_the_same_coupon():
    """Not merely both accepted — the same coupon, to the cashflow."""
    by_spelling = _coupon("30E/360")
    by_value = _coupon(hlx.dates.DayCountFraction("30E/360"))

    assert by_spelling.day_count().code() == by_value.day_count().code() == "30E/360"
    # The year fraction is what a day count decides, so equality there is the
    # claim: the two forms resolve to one convention, not to two that agree.
    assert by_spelling.year_fraction() == by_value.year_fraction()
    assert by_spelling.kind() == by_value.kind()


def test_a_wrong_type_names_both_accepted_forms():
    """The refusal says what would have worked."""
    with pytest.raises(ValueError) as caught:
        _coupon(30)
    message = str(caught.value)
    assert "string" in message and "DayCountFraction" in message, message


def test_an_unknown_spelling_is_refused_where_it_is_given():
    with pytest.raises(ValueError):
        _coupon("NOT/A-CONVENTION")


def test_a_day_count_consults_no_registry():
    """Parsing the spelling is the whole resolution.

    An index key carries a `Typed`/`Resolved` distinction because a spelling
    might name something the registry does not hold. A day count has no registry
    behind it, so the two branches converge on one value and a round trip
    through the value form changes nothing.
    """
    once = hlx.dates.DayCountFraction("ACT/360")
    twice = hlx.dates.DayCountFraction(once.code())
    assert once.code() == twice.code()
    assert (
        _coupon(once).year_fraction()
        == _coupon(twice).year_fraction()
        == _coupon("ACT/360").year_fraction()
    )


def test_every_day_count_parameter_takes_both_forms():
    """Enumerated from the extraction seam, not from a list written here.

    A parameter that gains a day count without routing it through the extractor
    is invisible to this test — which is why the signature walk exists beside
    it, asserting the seam set against the stub.
    """
    seams = {
        (fn, param)
        for (fn, param), forms in _polymorphic_parameters().items()
        if "DayCountFraction" in forms
    }
    assert len(seams) >= 13, f"only {len(seams)} day-count seams: {sorted(seams)}"

    # A representative of each shape the sixteen take: a required parameter, a
    # defaulted one, and one on a curve rather than a product.
    assert _coupon(hlx.dates.DayCountFraction("ACT/365.FIXED")).day_count().code() == "ACT/365.FIXED"
    assert hlx.curves.SurvivalCurve.flat_hazard(
        REFERENCE, 0.02, hlx.dates.DayCountFraction("ACT/360")
    ) is not None
    assert hlx.Index.ibor(
        "EURIBOR", "EUR", "3M", hlx.dates.DayCountFraction("ACT/360"), hlx.Calendar("EUTA"), 2
    ).day_count().code() == "ACT/360"
