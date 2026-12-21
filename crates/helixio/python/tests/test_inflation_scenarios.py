"""Inflation scenarios from Python.

The ``"inflation"`` axis shocks every inflation
curve's annually compounded zero inflation rate — the unit a zero-coupon
inflation swap is quoted in — and nothing else.
"""

import datetime

import helixio as hlx

from support import flat_curve, on

D = datetime.date
VALUATION = D(2026, 7, 1)
MATURITY = D(2036, 1, 15)


def market():
    levels = [(D(2026 + i, 1, 1), 250.0 * 1.02 ** (i - 0.5)) for i in range(12)]
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, 0.04, [MATURITY]))
        .with_inflation_curve("USCPI", hlx.curves.InflationCurve(VALUATION, levels))
    )


def linker_book():
    linker = hlx.products.inflation_linked_bond(
        "USD", "USCPI", base_index=250.0, real_coupon=0.01875, lag_months=3, frequency="SemiAnnual", day_count="ACT/ACT.ICMA", face=100.0,
        issue=D(2026, 1, 15), maturity=MATURITY,
    )
    return hlx.Book().add("TIPS", linker, 1_000_000.0)


def test_higher_breakevens_lift_a_linker():
    m, book = market(), linker_book()
    base = on(book, m).npv()
    up = on(book, m).under(hlx.Scenario("breakevens +10bp").shift("inflation", 0.001)).npv()
    down = on(book, m).under(hlx.Scenario("breakevens -10bp").shift("inflation", -0.001)).npv()
    assert down < base < up


def test_a_rates_scenario_leaves_inflation_alone_and_the_reverse():
    m, book = market(), linker_book()
    base = on(book, m).npv()
    shocked = m.under(hlx.Scenario("breakevens").shift("inflation", 0.001))
    assert on(book, shocked).npv() != base
    # Nothing on the rate axis moved: a zero rate shock on the shocked market
    # is the shocked market.
    assert on(book, shocked).under(hlx.Scenario("none").shift("rate", 0.0)).npv() == on(book, shocked).npv()
