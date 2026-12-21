"""30U/360 — SIFMA's 30/360 US, whose February rules apply to an end-of-month
schedule the period context states."""

import datetime

import helixio as hlx

D = datetime.date
US = hlx.dates.DayCountFraction.Thirty360Us


def test_the_member_is_the_code():
    assert US.code() == "30U/360"
    assert hlx.dates.DayCountFraction("30U/360") == US
    assert repr(US) == "DayCountFraction.Thirty360Us"


def test_the_february_rules_follow_the_context_flag():
    start, end = D(2027, 2, 28), D(2027, 8, 31)

    def measured(eom: bool) -> float:
        return US.year_fraction_with_context(start, end, end, "6M", end, end_of_month=eom)

    assert measured(True) == 180 / 360
    assert measured(False) == 183 / 360
    # No context states no end-of-month: the bond basis.
    assert US.year_fraction(start, end) == hlx.dates.DayCountFraction.Thirty360.year_fraction(start, end)


def test_a_bond_on_a_february_month_end_grid():
    def bond(eom: bool):
        return hlx.products.fixed_rate_bond(
            "USD", D(2026, 8, 31), D(2031, 2, 28), coupon=0.05, frequency="6M", day_count="30U/360"
        ).with_end_of_month(eom)

    assert bond(True).accrued(D(2027, 3, 15)) == 100.0 * 0.05 * (15 / 360)
    assert bond(False).accrued(D(2027, 3, 15)) == 100.0 * 0.05 * (17 / 360)
