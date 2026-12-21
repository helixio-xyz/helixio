"""`products.straddle`: two options of one strategy booked as one product,
worth their sum and quoted on one flat vol."""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
VAL, EXPIRY, DELIVERY = D(2026, 1, 2), D(2026, 7, 2), D(2026, 7, 6)


def market() -> hlx.MarketContext:
    far = D(2030, 1, 1)
    eur = hlx.curves.DiscountCurve(VAL, [(far, math.exp(-0.02 * (far - VAL).days / 365))])
    usd = hlx.curves.DiscountCurve(VAL, [(far, math.exp(-0.04 * (far - VAL).days / 365))])
    surface = hlx.vols.FxVolSurface("EUR", "USD", VAL, [(EXPIRY, 0.10, 0.0, 0.0)])
    return (
        hlx.MarketContext(VAL)
        .with_discount("EUR", eur).with_discount("USD", usd)
        .with_fx_rates([("EUR", "USD", 1.10)]).with_fx_vols(surface)
    )


def option(kind: str, strike: float = 1.10) -> hlx.Instrument:
    return hlx.products.fx_option(
        "EUR", "USD", base_amount=1e6, kind=kind, expiry=EXPIRY, value_date=DELIVERY, strike=strike
    )


def test_a_straddle_is_its_options_and_quotes_one_vol():
    m = market()
    straddle = hlx.products.straddle(option("call"), option("put"))
    assert straddle.product().code() == "Straddle"
    assert straddle.npv(m) == pytest.approx(option("call").npv(m) + option("put").npv(m), rel=1e-14)
    # On a flat surface the strategy's vol is the surface's.
    assert straddle.implied_vol(m) == pytest.approx(0.10, abs=1e-10)
    # A single option quotes the same way.
    assert option("call").implied_vol(m) == pytest.approx(0.10, abs=1e-10)


def test_options_of_two_strategies_are_refused():
    other = hlx.products.fx_option(
        "GBP", "USD", base_amount=1e6, kind="put", expiry=EXPIRY, value_date=DELIVERY, strike=1.3
    )
    with pytest.raises(ValueError, match="one strategy"):
        hlx.products.straddle(option("call"), other)
    swap = hlx.products.vanilla_swap(
        "USD", D(2026, 1, 6), D(2031, 1, 6), fixed_rate=0.04, index="USD-SOFR", notional=1e6, side="receiver"
    )
    with pytest.raises(ValueError, match="FX options or European swaptions"):
        hlx.products.straddle(option("call"), swap)
