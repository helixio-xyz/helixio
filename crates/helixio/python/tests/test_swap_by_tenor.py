"""The template swap builder's tenor form, and the grammar it reads.

``Template.vanilla_swap`` takes a termination **date** or a **tenor**. Under
a tenor the first argument is the valuation date: the swap starts at the
template's spot advanced by the forward start and runs the tenor, its
termination dated unadjusted and rolled by the schedule. ``"2Y2Y"`` is the
spelling a forward swap is quoted in, parsed once for every builder.
"""

import datetime

import pytest

import helixio as hlx

import support

VALUATION = datetime.date(2026, 9, 25)  # a Friday; spot is Tuesday the 29th


def sofr():
    return hlx.templates.get("USD-SOFR-OIS")


def market():
    spot = sofr().spot_date(VALUATION)
    curve = support.flat_curve(
        VALUATION, 0.04, [hlx.dates.add_period(spot, t) for t in ("1Y", "5Y", "10Y")]
    )
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
    )


def accruals(swap, mkt):
    rows = swap.cashflow_records(mkt).to_rows()
    fixed = [r for r in rows if r[0] == "Fixed"]
    return [(r[3], r[4], r[5]) for r in fixed]


def test_a_bare_tenor_is_the_dated_form_from_spot():
    spot = sofr().spot_date(VALUATION)
    assert spot == datetime.date(2026, 9, 29)
    by_tenor = sofr().vanilla_swap(VALUATION, "5Y", fixed_rate=0.04, notional=10_000_000, side="receiver")
    by_dates = sofr().vanilla_swap(effective=spot, termination=datetime.date(2031, 9, 29), fixed_rate=0.04, notional=10_000_000, side="receiver")
    mkt = market()
    assert accruals(by_tenor, mkt) == accruals(by_dates, mkt)
    assert by_tenor.npv(mkt) == by_dates.npv(mkt)
    assert accruals(by_tenor, mkt)[0][0] == spot


def test_a_forward_tenor_starts_after_spot_and_rolls_its_end():
    swap = sofr().vanilla_swap(VALUATION, "2Y2Y", fixed_rate=0.048, notional=100_000_000, side="receiver")
    periods = accruals(swap, market())
    assert periods[0][0] == datetime.date(2028, 9, 29)
    # Sunday 29 September 2030 rolls to the Monday under Modified Following.
    assert periods[-1][1] == datetime.date(2030, 9, 30)
    assert len(periods) == 2


def test_an_unadjusted_termination_rolls_back_at_a_weekend_month_end():
    """Saturday 29 September 2029: Following would cross into October, so
    Modified Following takes the Friday, and the payment lag counts from it."""
    periods = accruals(sofr().vanilla_swap(VALUATION, "3Y", fixed_rate=0.04, notional=1.0, side="receiver"), market())
    assert len(periods) == 3, "no stub"
    _, end, pay = periods[-1]
    assert end == datetime.date(2029, 9, 28)
    assert pay == datetime.date(2029, 10, 2)


def test_the_tenor_form_refuses_a_non_swap_template():
    with pytest.raises(ValueError, match="USD-SOFR-DEPO.*template, not a swap"):
        hlx.templates.get("USD-SOFR-DEPO").vanilla_swap(VALUATION, "5Y", fixed_rate=0.04, notional=1.0, side="receiver")


def test_a_malformed_tenor_is_refused_naming_the_form():
    with pytest.raises(ValueError, match="2Y2Y"):
        sofr().vanilla_swap(VALUATION, "1Y2Y3Y", fixed_rate=0.04, notional=1.0, side="receiver")


Period = hlx.dates.Period


def test_forward_tenor_splits_a_pair_and_leaves_a_single_segment_whole():
    assert hlx.dates.parse_forward_tenor("2y2y") == (Period("2Y"), Period("2Y"))
    assert hlx.dates.parse_forward_tenor("6M5Y") == (Period("6M"), Period("5Y"))
    assert hlx.dates.parse_forward_tenor("10Y") == (None, Period("10Y"))
    with pytest.raises(ValueError, match="2Y2Y"):
        hlx.dates.parse_forward_tenor("1Y2Y3Y")
    with pytest.raises(ValueError):
        Period.parse("2Y2Y")


def test_each_form_names_its_own_dates_and_a_mixed_call_is_refused():
    sofr = hlx.templates.get("USD-SOFR-OIS")
    valuation = datetime.date(2026, 9, 25)
    quoted = sofr.vanilla_swap(valuation, "5Y", fixed_rate=0.04, notional=1e6, side="receiver")
    dates = dict(quoted.contract_dates())
    stated = sofr.vanilla_swap(
        effective=dates["effective"], termination=dates["termination"], fixed_rate=0.04, notional=1e6, side="receiver"
    )
    assert dict(stated.contract_dates()) == dates
    with pytest.raises(ValueError, match="not both"):
        sofr.vanilla_swap(valuation, "5Y", effective=valuation, termination=valuation, fixed_rate=0.04, notional=1e6, side="receiver")
    with pytest.raises(ValueError, match="missing termination"):
        sofr.vanilla_swap(effective=valuation, fixed_rate=0.04, notional=1e6, side="receiver")
    with pytest.raises(ValueError, match="valuation date and a tenor"):
        sofr.vanilla_swap(valuation, fixed_rate=0.04, notional=1e6, side="receiver")
