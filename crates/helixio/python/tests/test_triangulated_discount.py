"""A cross-collateral key read through a hub
currency, `D(collateral) · D(currency under via) / D(collateral under via)`,
composed at pricing from three keys the market holds."""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

D = datetime.date
VAL = D(2026, 10, 19)
DATES = [D(2027, 10, 19), D(2031, 10, 18), D(2036, 10, 16)]
USDTRY = 49.49


def market():
    return (
        hlx.MarketContext(VAL)
        .with_discount("EUR", flat_curve(VAL, 0.04, DATES))
        .with_discount("USD", flat_curve(VAL, 0.03, DATES))
        .with_discount("TRY", flat_curve(VAL, 0.30, DATES), collateral="USD")
        .with_discount("EUR", flat_curve(VAL, 0.038, DATES), collateral="USD")
        .with_discount("USD", flat_curve(VAL, 0.032, DATES), collateral="EUR")
        .with_projection("USD-SOFR", flat_curve(VAL, 0.03, DATES))
        .with_fx_rates([("TRY", "USD", 1 / USDTRY)])
        .with_discount_via("TRY", "USD", collateral="EUR")
    )


def test_the_derived_key_reads_as_the_ratio_of_its_sources():
    m = market()
    for date in DATES:
        expected = m.discount_factor("EUR", date, collateral="EUR") * m.discount_factor("TRY", date, collateral="USD") / m.discount_factor("EUR", date, collateral="USD")
        assert m.discount_factor("TRY", date, collateral="EUR") == pytest.approx(expected, abs=1e-14)


def test_the_hub_reads_back_and_the_curve_reader_names_discount_under():
    m = market()
    assert m.discount_via("TRY", collateral="EUR") == "USD"
    assert m.discount_via("EUR", collateral="USD") is None
    assert ("discount", "TRY-CSA-EUR") in m.contents()
    with pytest.raises(hlx.PricingError, match="discount_factor"):
        m.curve("discount(TRY-CSA-EUR)")


def test_a_hub_that_is_the_collateral_currency_is_a_value_error():
    with pytest.raises(ValueError, match="TRY-CSA-EUR.*must not be the collateral"):
        market().with_discount_via("TRY", "EUR", collateral="EUR")


def test_a_hub_that_is_the_cash_flow_currency_is_the_collateral_switch():
    """USD under EUR via USD reads EUR, USD and EUR under USD."""
    usd, eur, eur_u = (flat_curve(VAL, z, DATES) for z in (0.038, 0.024, 0.0225))
    m = (
        hlx.MarketContext(VAL)
        .with_discount("USD", usd)
        .with_discount("EUR", eur)
        .with_discount("EUR", eur_u, collateral="USD")
        .with_discount_via("USD", "USD", collateral="EUR")
    )
    assert m.discount_via("USD", collateral="EUR") == "USD"
    for day in (D(2026, 12, 4), D(2030, 4, 2), D(2045, 1, 15)):
        switch = eur.discount(day) * usd.discount(day) / eur_u.discount(day)
        assert abs(m.discount_factor("USD", day, collateral="EUR") - switch) < 1e-14


def test_a_eur_collateralised_try_swap_prices_on_the_derived_key():
    swap = (
        hlx.templates.get("TRY-USD-CCS")
        .with_csa("EUR-ESTR")
        .cross_currency_swap(D(2026, 10, 21), D(2031, 10, 21), notional=1e7, fx_rate=1 / USDTRY, fixed_rate=0.35)
    )
    assert dict(swap.market_data_needs())["foreign_discount"] == "TRY-CSA-EUR"
    m = market()
    value = swap.npv(m)
    # The same factors pinned as a curve, on every day the swap can read.
    days = [VAL + datetime.timedelta(days=n) for n in range(1, (D(2032, 1, 1) - VAL).days)]
    pinned = market().with_discount("TRY", hlx.curves.DiscountCurve(VAL, [(d, m.discount_factor("TRY", d, collateral="EUR")) for d in days]), collateral="EUR")
    assert value == pytest.approx(swap.npv(pinned), rel=1e-8)
