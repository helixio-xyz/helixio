"""The IBOR strip builder elects ISDA 2006 §8.3 Linear
Interpolation for its stubs.

A six-month EURIBOR strip from 6 January 2026 to 6 May 2031 opens with a
four-month stub. Electing interpolation between 3M and 6M EURIBOR, the stub
reads both tenors, each off its own curve, and a swap booked on the strip
declares and needs the 3M curve beside the 6M one. A two-month stub on the
same leg interpolates 1M and 3M, both unlike the leg's own index, and the
swap declares all three projections.
"""

import datetime
import math

import pytest

import helixio as hlx

VALUATION = datetime.date(2026, 1, 2)
EFFECTIVE = datetime.date(2026, 1, 6)
TERMINATION = datetime.date(2031, 5, 6)
ONE, THREE, SIX = "EUR-EURIBOR-1M", "EUR-EURIBOR-3M", "EUR-EURIBOR-6M"
NOTIONAL = 10_000_000.0


def _curve(zero: float) -> hlx.curves.DiscountCurve:
    pillars = [datetime.date(2027, 1, 2), datetime.date(2033, 1, 2)]
    return hlx.curves.DiscountCurve(
        VALUATION,
        [(d, math.exp(-zero * (d - VALUATION).days / 365.0)) for d in pillars],
    )


def _market(with_three: bool = True) -> hlx.MarketContext:
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", _curve(0.020))
        .with_projection(SIX, _curve(0.026))
    )
    return m.with_projection(THREE, _curve(0.021)) if with_three else m


def _strip(termination=TERMINATION, **stub):
    calendar = hlx.Calendar("EUTA")
    sch = hlx.dates.schedule(EFFECTIVE, termination, "6M", calendar)
    return hlx.legs.ibor_coupons(
        sch, sch.payment_dates(0, calendar), "EUR", notional=NOTIONAL, index=SIX, day_count="ACT/360", **stub,
    )


def _swap(stub, termination=TERMINATION):
    calendar = hlx.Calendar("EUTA")
    sch = hlx.dates.schedule(EFFECTIVE, termination, "6M", calendar)
    pays = sch.payment_dates(0, calendar)
    fixed = hlx.Leg(
        hlx.legs.fixed_rate_coupons(sch, pays, "EUR", notional=NOTIONAL, fixed_rate=0.025, day_count="30E/360"),
        "pay",
        "EUR",
    )
    floating = hlx.Leg(
        hlx.legs.ibor_coupons(
            sch, pays, "EUR", notional=NOTIONAL, index=SIX, day_count="ACT/360",
            **({} if stub is None else {"stub_rate": stub}),
        ),
        "receive",
        "EUR",
    )
    return hlx.products.swap_from_legs(fixed, floating)


def test_the_swap_needs_the_shorter_tenors_curve():
    with pytest.raises(hlx.HelixError, match=THREE):
        _swap((THREE, SIX)).npv(_market(with_three=False))
    # The strip without an election needs no 3M curve at all.
    assert math.isfinite(_swap("own_accrual").npv(_market(with_three=False)))


def test_a_stub_the_tenors_do_not_bracket_is_refused():
    calendar = hlx.Calendar("EUTA")
    sch = hlx.dates.schedule(EFFECTIVE, datetime.date(2031, 3, 6), "6M", calendar)
    with pytest.raises(ValueError, match="does not extrapolate|extrapolate"):
        hlx.legs.ibor_coupons(
            sch, sch.payment_dates(0, calendar), "EUR", notional=NOTIONAL, index=SIX, day_count="ACT/360",
            stub_rate=(THREE, SIX),
        )


def test_an_unregistered_tenor_is_refused_by_name():
    calendar = hlx.Calendar("EUTA")
    sch = hlx.dates.schedule(EFFECTIVE, TERMINATION, "6M", calendar)
    with pytest.raises(ValueError, match="EUR-NOPE-4M"):
        hlx.legs.ibor_coupons(
            sch, sch.payment_dates(0, calendar), "EUR", notional=NOTIONAL, index=SIX, day_count="ACT/360",
            stub_rate=("EUR-NOPE-4M", SIX),
        )


def test_a_stub_between_two_foreign_tenors_declares_both():
    two_month = datetime.date(2031, 3, 6)
    swap = _swap((ONE, THREE), two_month)
    floating = swap.legs()[1]
    for product in (swap, floating):
        needs = product.market_data_needs()
        assert ("projection", SIX) in needs
        assert ("second_projection", ONE) in needs
        assert ("projection_basket", THREE) in needs
    full = _market().with_projection(ONE, _curve(0.019))
    assert math.isfinite(swap.npv(full))
    # The stub's rate is §8.3's blend of the 1M and 3M forecasts: 28/60 of
    # the way from the 1M rate (31 days) to the 3M (91 days) over 59 days.
    stub_rate = floating.cashflow_records(full).to_dict()["rate"][0]
    r1 = hlx.Index(ONE).forecast(_curve(0.019), EFFECTIVE)
    r3 = hlx.Index(THREE).forecast(_curve(0.021), EFFECTIVE)
    assert stub_rate == pytest.approx(r1 + (r3 - r1) * 28.0 / 60.0, abs=1e-15)
    # Both tenors move the value.
    assert swap.npv(full.with_projection(ONE, _curve(0.023))) != swap.npv(full)
    assert swap.npv(full.with_projection(THREE, _curve(0.023))) != swap.npv(full)
    for missing in (ONE, THREE):
        m = _market(with_three=missing != THREE)
        if missing != ONE:
            m = m.with_projection(ONE, _curve(0.019))
        with pytest.raises(hlx.HelixError, match=missing):
            swap.npv(m)


def test_the_new_keyword_gives_the_old_numbers():
    assert _swap((THREE, SIX)).npv(_market()) == pytest.approx(47117.421602897346, rel=1e-12)
    assert _swap(None).npv(_market()) == pytest.approx(58248.427587250015, rel=1e-12)
    two_month = _swap((ONE, THREE), datetime.date(2031, 3, 6))
    full = _market().with_projection(ONE, _curve(0.019))
    assert two_month.npv(full) == pytest.approx(46576.96668385109, rel=1e-12)


def test_the_default_is_own_accrual():
    assert _strip() == _strip(stub_rate="own_accrual")
    assert _swap(None).npv(_market()) == _swap("own_accrual").npv(_market())


def _rates(strip):
    return hlx.Leg(strip, "receive", "EUR").cashflow_records(_market()).to_dict()["rate"]


def test_an_index_tenor_stub_reads_the_full_six_month_window():
    own, tenor = _rates(_strip()), _rates(_strip(stub_rate="index_tenor"))
    # The stub from 6 January reads 6M EURIBOR to 6 July off the 6M curve.
    six = _curve(0.026)
    start, end = EFFECTIVE, datetime.date(2026, 7, 6)
    forecast = (six.discount(start) / six.discount(end) - 1.0) * 360.0 / (end - start).days
    assert tenor[0] == pytest.approx(forecast, abs=1e-14)
    assert abs(tenor[0] - own[0]) > 1e-6
    # Every regular period is the default strip's.
    assert tenor[1:] == own[1:]


def test_an_index_tenor_stub_needs_only_the_legs_own_curve():
    assert math.isfinite(_swap("index_tenor").npv(_market(with_three=False)))


def test_a_misspelt_rule_is_refused():
    # A separator is not a misspelling: `index-tenor` is `index_tenor`.
    with pytest.raises(ValueError, match="index_tenor.*two tenors"):
        _swap("index-tenner")


@pytest.mark.parametrize("stub", [(THREE, SIX), "index_tenor"])
def test_a_rule_on_an_unregistered_leg_index_is_refused_not_dropped(stub):
    calendar = hlx.Calendar("EUTA")
    sch = hlx.dates.schedule(EFFECTIVE, TERMINATION, "6M", calendar)
    with pytest.raises(ValueError, match="EUR-NOPE-6M"):
        hlx.legs.ibor_coupons(
            sch, sch.payment_dates(0, calendar), "EUR", notional=NOTIONAL, index="EUR-NOPE-6M", day_count="ACT/360",
            stub_rate=stub,
        )
