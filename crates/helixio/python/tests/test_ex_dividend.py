"""A bond trading ex-dividend, read from Python: the ex-dividend dates, the
coupon a late buyer forgoes, the negative accrued, and a repr that rebuilds
the rule."""

import datetime

import helixio as hlx
from helixio.dates import DayType
from helixio.dates import DayCountFraction, Frequency
from helixio.products import fixed_rate_bond

D = datetime.date


def _gilt():
    return fixed_rate_bond(
        "GBP", D(2024, 3, 7), D(2034, 3, 7), coupon=0.04, frequency="SemiAnnual", day_count="ACT/ACT.ICMA"
    ).with_ex_div(7)


def test_the_ex_dividend_window_and_the_forgone_coupon():
    gilt = _gilt()
    coupon = D(2026, 9, 7)
    ex = gilt.ex_div_date(coupon)
    assert ex is not None and ex < coupon
    # On the ex-dividend date the buyer is still cum; the day after, ex.
    assert not gilt.is_ex_div(ex)
    assert gilt.forgone_coupon_date(ex + datetime.timedelta(days=1)) == coupon
    assert gilt.accrued(ex + datetime.timedelta(days=1)) < 0.0
    assert gilt.accrued(ex) > 0.0
    # Calendar days step back exactly.
    calendar = gilt.with_ex_div(10, DayType.Calendar)
    assert calendar.ex_div_date(coupon) == coupon - datetime.timedelta(days=10)
    # No rule, no window.
    plain = fixed_rate_bond("GBP", D(2024, 3, 7), D(2034, 3, 7), coupon=0.04, frequency="SemiAnnual", day_count="ACT/ACT.ICMA")
    assert plain.ex_div_date(coupon) is None and not plain.is_ex_div(ex + datetime.timedelta(days=1))


def test_the_repr_rebuilds_the_rule():
    gilt = _gilt()
    text = repr(gilt)
    assert text.endswith(".with_ex_div(7, DayType.Business)"), text
    again = eval(text, {
        "fixed_rate_bond": fixed_rate_bond, "Frequency": Frequency, "DayCountFraction": DayCountFraction,
        "DayType": DayType, "datetime": datetime,
    })
    settle = D(2026, 9, 2)
    assert again.accrued(settle) == gilt.accrued(settle)
    assert hlx.dates.DayType.Business.code() == "business"
