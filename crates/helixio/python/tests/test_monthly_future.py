"""A one-month SOFR future settles on the average of its month's prints.

CME SR1 averages SOFR over every calendar day of the month, a weekend or
holiday taking the print of the business day before it; the three-month
contract compounds, which is the term forward. Which of the two a future reads
is the template's, so both builders must honour it: a stated-dates builder
that read the term rate would misprice the month opening on a holiday by
1.8e-6 while its derived twin priced it right.

The curve is a 2021-10-25 SOFR bootstrap (log-linear), its nodes through
June 2022; the prices are fixed figures recorded for its contracts, read back
off it.
"""

import datetime

import helixio as hlx

D = datetime.date
TODAY = D(2021, 10, 25)
NODES = [
    (D(2021, 12, 1), 0.9999321690872935),
    (D(2022, 1, 1), 0.999865009379855),
    (D(2022, 2, 1), 0.9997908153761091),
    (D(2022, 3, 1), 0.9997278306855472),
    (D(2022, 6, 15), 0.9993629427459421),
]


def _market():
    curve = hlx.curves.DiscountCurve(TODAY, NODES, interpolation="loglinear")
    return hlx.MarketContext(TODAY).with_discount("USD", curve).with_projection("USD-SOFR", curve)


def _rate(price):
    return (100.0 - price) / 100.0


def test_both_builders_average_a_monthly_contract():
    m = _market()
    derived = hlx.templates.get("USD-SOFR-1M-FUT").rate_future(D(2022, 2, 1), contracts=1.0, traded_price=99.919)
    stated = hlx.templates.get("USD-SOFR-1M-FUT").rate_future(accrual_start=D(2022, 2, 1), accrual_end=D(2022, 3, 1), contracts=1.0, traded_price=99.919
    )
    assert derived.par_rate(m) == stated.par_rate(m)
    assert abs(stated.par_rate(m) - _rate(99.91899999998839)) < 1e-12


def test_a_month_opening_on_a_holiday_reads_the_previous_print():
    m = _market()
    averaged = hlx.templates.get("USD-SOFR-1M-FUT").rate_future(accrual_start=D(2022, 1, 1), accrual_end=D(2022, 2, 1), contracts=1.0, traded_price=99.914
    )
    term = hlx.templates.get("USD-SOFR-3M-FUT").rate_future(accrual_start=D(2022, 1, 1), accrual_end=D(2022, 2, 1), contracts=1.0, traded_price=99.914
    )
    assert abs(averaged.par_rate(m) - _rate(99.9139999998631)) < 1e-12
    # The term rate reads 1-3 January on January's forward, not on
    # 31 December's print: the whole of its miss.
    assert 1.5e-6 < term.par_rate(m) - averaged.par_rate(m) < 2e-6
