"""Parameters whose class already existed take the member or its spelling.

A repo's margin basis, an inflation index's interpolation, a calendar's
weekend days and every tenor were strings alone. Each now reads the class
member too, and the two build the same thing.
"""

import datetime

import pytest

import helixio as hlx
from helixio.bonds import PriceBasis
from helixio.dates import DayOfWeek, Period
from helixio.products import IndexInterpolation

from test_repo import market as repo_market, reverse

D = datetime.date
VALUATION = D(2026, 7, 1)


def test_a_repos_margin_basis():
    m = repo_market()
    spelled = reverse(margin_basis="clean")
    typed = reverse(margin_basis=PriceBasis.Clean)
    assert typed.npv(m) == spelled.npv(m)
    assert reverse(margin_basis=PriceBasis.Dirty).npv(m) == reverse(margin_basis="DIRTY").npv(m)
    with pytest.raises(ValueError, match="PriceBasis"):
        reverse(margin_basis=1)


def test_an_inflation_indexs_interpolation():
    def index(interpolation):
        return hlx.Index.inflation("X", "EU", "EUR", "monthly", 3, interpolation)

    assert index(IndexInterpolation.Interpolated).interpolation() == index("interpolated").interpolation()
    assert index(IndexInterpolation.Month).interpolation() == index("month").interpolation()
    assert index(IndexInterpolation.Month).interpolation() != index("interpolated").interpolation()
    with pytest.raises(ValueError, match="IndexInterpolation"):
        index(3)


def test_a_calendars_weekend_days():
    friday, saturday = D(2026, 5, 29), D(2026, 5, 30)
    spelled = hlx.Calendar.from_holidays("XSPELT", [], weekend=["Friday", "Saturday"])
    typed = hlx.Calendar.from_holidays("XTYPED", [], weekend=[DayOfWeek.Friday, DayOfWeek.Saturday])
    mixed = hlx.Calendar.from_holidays("XMIXED", [], weekend=[DayOfWeek.Friday, "saturday"])
    for calendar in (spelled, typed, mixed):
        assert not calendar.is_business_day(friday)
        assert not calendar.is_business_day(saturday)
        assert calendar.is_business_day(D(2026, 5, 31))
    with pytest.raises(ValueError, match="DayOfWeek"):
        hlx.Calendar.from_holidays("XWRONG", [], weekend=[5])


def test_a_template_takes_a_tenor_as_a_period():
    zcs = hlx.templates.get("EUR-EURIBOR-3M-ZCS")
    terms = dict(notional=1_000_000.0, fixed_rate=0.029, side="payer")
    assert repr(zcs.zero_coupon_swap(VALUATION, Period("5Y"), **terms)) == repr(zcs.zero_coupon_swap(VALUATION, "5Y", **terms))
    swap = hlx.templates.get("USD-SOFR-OIS")
    typed = swap.vanilla_swap(VALUATION, Period("5Y"), fixed_rate=0.04, notional=1e6, side="payer")
    spelled = swap.vanilla_swap(VALUATION, "5Y", fixed_rate=0.04, notional=1e6, side="payer")
    assert repr(typed) == repr(spelled)
    # A forward start is a spelling's alone: a Period is a term from spot.
    assert repr(swap.vanilla_swap(VALUATION, "5Y5Y", fixed_rate=0.04, notional=1e6, side="payer")) != repr(spelled)


def test_a_curve_helper_and_an_index_take_a_tenor_as_a_period():
    helpers = hlx.calibration.helpers
    typed = helpers.fra("EUR-EURIBOR-3M-FRA", VALUATION, Period("3M"), 0.021)
    spelled = helpers.fra("EUR-EURIBOR-3M-FRA", VALUATION, "3M", 0.021)
    assert repr(typed) == repr(spelled)
    ibor = lambda tenor: hlx.Index.ibor("X-IBOR", "EUR", tenor, "ACT/360", hlx.Calendar("EUTA"), 2)
    assert ibor(Period("6M")).tenor() == ibor("6M").tenor()


def test_a_repo_ends_after_a_period():
    assert repr(reverse()) != ""
    repo = hlx.templates.get("USD-GC-REPO")
    terms = dict(side="reverse", collateral=reverse.__globals__["bond"](), price=99.5, rate=0.02, face=1e7)
    assert repr(repo.repo(D(2026, 7, 2), Period("3M"), **terms)) == repr(repo.repo(D(2026, 7, 2), "3M", **terms))


def test_a_tenor_of_the_wrong_type_names_the_class_and_the_string():
    with pytest.raises(TypeError, match="a tenor is a Period or its spelling"):
        hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(VALUATION, 5, notional=1e6, fixed_rate=0.03, side="payer")
