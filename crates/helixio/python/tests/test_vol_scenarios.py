"""Vol scenarios from Python.

``"fx_vol(EUR/USD)"`` scales one surface's node vols by
``1 + Δ`` and ``"fx_vol"`` every FX surface; an option gains vega.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve, on

D = datetime.date
VALUATION = D(2026, 1, 1)


def market():
    dates = [D(2028, 1, 1), D(2033, 1, 1)]
    surface = hlx.vols.FxVolSurface(
        "EUR", "USD", VALUATION, [(D(2026, 7, 1), 0.10, 0.0, 0.0), (D(2027, 1, 1), 0.11, 0.0, 0.0)]
    )
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, 0.045, dates))
        .with_discount("EUR", flat_curve(VALUATION, 0.025, dates))
        .with_fx_rates([("EUR", "USD", 1.10)])
        .with_fx_vols(surface)
    )


def test_an_fx_option_gains_when_its_vols_rise():
    m = market()
    option = hlx.products.fx_option("EUR", "USD", base_amount=1_000_000.0, kind="call", expiry=D(2026, 7, 1), value_date=D(2026, 7, 6), strike=1.11)
    book = hlx.Book().add("OPT", option, 1.0)
    base = on(book, m).npv()
    one = on(book, m).under(hlx.Scenario("vols +10%").shift("fx_vol(EUR/USD)", 0.10)).npv()
    axis = on(book, m).under(hlx.Scenario("vols +10%").shift("fx_vol", 0.10)).npv()
    assert one > base
    assert axis == pytest.approx(one, rel=1e-12)
