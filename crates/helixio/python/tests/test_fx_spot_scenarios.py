"""FX spot scenarios from Python.

``"fx(EUR/USD)"`` moves one quoted spot relatively and
``"fx"`` moves every quoted spot; rate curves are held.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve, on

D = datetime.date
VALUATION = D(2026, 1, 1)


def market():
    dates = [D(2028, 1, 1), D(2033, 1, 1)]
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, 0.045, dates))
        .with_discount("EUR", flat_curve(VALUATION, 0.025, dates))
        .with_fx_rates([("EUR", "USD", 1.10)])
    )


def book():
    forward = hlx.products.fx_forward("EUR", "USD", base_amount=1_000_000.0, contract_rate=1.10, value_date=D(2027, 1, 1))
    return hlx.Book().add("FWD", forward, 1.0)


def test_one_pair_and_the_axis_move_an_fx_forward():
    m, b = market(), book()
    base = on(b, m).npv()
    up = on(b, m).under(hlx.Scenario("EURUSD +1%").shift("fx(EUR/USD)", 0.01)).npv()
    down = on(b, m).under(hlx.Scenario("EURUSD -1%").shift("fx(EUR/USD)", -0.01)).npv()
    assert down < base < up
    assert on(b, m).under(hlx.Scenario("all +1%").shift("fx", 0.01)).npv() == pytest.approx(up, rel=1e-12)


def test_an_unquoted_pair_is_refused():
    with pytest.raises(ValueError, match="EUR/JPY"):
        market().under(hlx.Scenario("x").shift("fx(EUR/JPY)", 0.01))


def test_a_pair_several_hops_apart_prices_on_its_legs():
    """SEK/JPY on a market quoting EUR/SEK, EUR/USD and USD/JPY is chained
    through EUR and USD, to 15.209375,
    so a SEK/JPY forward prices as on a market quoting that cross, and each of
    the three legs moves it while the unquoted cross is no axis at all."""
    dates = [D(2028, 1, 1), D(2033, 1, 1)]
    curves = (
        hlx.MarketContext(VALUATION)
        .with_discount("SEK", flat_curve(VALUATION, 0.025, dates))
        .with_discount("JPY", flat_curve(VALUATION, 0.005, dates))
    )
    legs = [("EUR", "SEK", 11.20), ("EUR", "USD", 1.0850), ("USD", "JPY", 157.0)]
    chained = curves.with_fx_rates(legs)
    quoted = curves.with_fx_rates([("SEK", "JPY", 15.209375)])
    forward = hlx.products.fx_forward(
        "SEK", "JPY", base_amount=10_000_000.0, contract_rate=15.0, value_date=D(2027, 1, 1)
    )
    b = hlx.Book().add("FWD", forward, 1.0)
    base = on(b, chained).npv()
    assert base == pytest.approx(on(b, quoted).npv(), rel=1e-12)
    for base_ccy, quote_ccy, _ in legs:
        moved = on(b, chained).under(hlx.Scenario("leg").shift(f"fx({base_ccy}/{quote_ccy})", 0.01)).npv()
        assert moved != pytest.approx(base, rel=1e-9), f"{base_ccy}/{quote_ccy} did not move it"
    with pytest.raises(ValueError, match="SEK/JPY"):
        chained.under(hlx.Scenario("x").shift("fx(SEK/JPY)", 0.01))


def test_a_vol_leg_moves_in_vol_points_and_by_expiry():
    """`shift_type="absolute"` moves a vol in vol points, the member and the
    string alike; a bucket reaches only the expiries inside it; a spot asked
    for an absolute move, or a curve for a relative one, is refused."""
    m = market().with_fx_vols(
        hlx.vols.FxVolSurface(
            "EUR", "USD", VALUATION,
            [(D(2026, 7, 1), 0.10, 0.0, 0.0), (D(2027, 7, 1), 0.10, 0.0, 0.0)],
            delta_convention="forward",
        )
    )
    option = hlx.products.fx_option(
        "EUR", "USD", base_amount=1_000_000.0, kind="call", expiry=D(2026, 7, 1), value_date=D(2026, 7, 6), strike=1.10
    )
    b = hlx.Book().add("OPT", option, 1.0)
    base = on(b, m).npv()
    points = on(b, m).under(hlx.Scenario("+1 vol").shift("fx_vol", 0.01, shift_type="absolute")).npv()
    member = on(b, m).under(hlx.Scenario("+1 vol").shift("fx_vol", 0.01, shift_type=hlx.risk.ShiftType.Absolute)).npv()
    relative = on(b, m).under(hlx.Scenario("+10%").shift("fx_vol", 0.10)).npv()
    assert points == member == pytest.approx(relative, rel=1e-12)
    assert points > base
    # Only the second expiry is in the bucket, and the option expires first.
    later = hlx.Scenario("back").bucket("fx_vol", D(2027, 1, 1), D(2028, 1, 1), 0.01, shift_type="absolute")
    assert on(b, m).under(later).npv() == base
    with pytest.raises(ValueError, match="absolute"):
        m.under(hlx.Scenario("x").shift("fx(EUR/USD)", 0.01, shift_type="absolute"))
    with pytest.raises(ValueError, match="relative"):
        m.under(hlx.Scenario("x").shift("rate", 0.01, shift_type="relative"))


def test_a_smile_shape_leg_moves_the_wings():
    """`fx_rr(PAIR)` moves the smile's risk reversal in vol points, `fx_bf(PAIR)`
    its butterfly: a surface quoted `(atm, rr, bf)` becomes the one quoted with
    the quote moved, and an out-of-the-money call gains under positive skew
    while an out-of-the-money put loses."""
    def surface(rr, bf):
        return hlx.vols.FxVolSurface(
            "EUR", "USD", VALUATION,
            [(D(2026, 7, 1), 0.10, rr, bf), (D(2027, 7, 1), 0.11, rr, bf)],
            delta_convention="forward",
        )

    m = market().with_fx_vols(surface(0.01, 0.003))
    skewed = m.under(hlx.Scenario("rr").shift("fx_rr(EUR/USD)", 0.002))
    fattened = m.under(hlx.Scenario("bf").shift("fx_bf(EUR/USD)", 0.002))
    assert skewed == market().with_fx_vols(surface(0.012, 0.003)).under(hlx.Scenario("none"))
    assert fattened == market().with_fx_vols(surface(0.01, 0.005)).under(hlx.Scenario("none"))

    def value(mkt, kind, strike):
        option = hlx.products.fx_option(
            "EUR", "USD", base_amount=1_000_000.0, kind=kind, expiry=D(2026, 7, 1), value_date=D(2026, 7, 6), strike=strike
        )
        return on(hlx.Book().add("O", option, 1.0), mkt).npv()

    up = m.under(hlx.Scenario("rr").shift("fx_rr(EUR/USD)", 0.01))
    assert value(up, "call", 1.16) > value(m, "call", 1.16)
    assert value(up, "put", 1.04) < value(m, "put", 1.04)
    with pytest.raises(ValueError, match="relative"):
        m.under(hlx.Scenario("x").shift("fx_rr(EUR/USD)", 0.1, shift_type="relative"))


def test_holding_outrights_makes_an_fx_shock_the_ad_delta():
    """USD discounts on a curve implied from EUR's by EUR/USD and its outrights.
    Holding the outrights, an FX shock moves that curve's spot with the pair and
    its P&L is the AD FX delta; holding the implied rates (the default) misses
    the curve's spot row."""
    import math

    eur = flat_curve(VALUATION, 0.025, [D(2028, 1, 1), D(2033, 1, 1)])
    forwards = [
        (d, 1.10 * math.exp(0.02 * (d - VALUATION).days / 365.0))
        for d in (D(2027, 1, 1), D(2028, 1, 1), D(2033, 1, 1))
    ]
    usd = hlx.curves.DiscountCurve.fx_implied(eur, "EUR/USD", 1.10, VALUATION, forwards)
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", eur)
        .with_discount("USD", usd)
        .with_fx_rates([("EUR", "USD", 1.10)])
    )
    forward = hlx.products.fx_forward("EUR", "USD", base_amount=1_000_000.0, contract_rate=1.12, value_date=D(2027, 6, 1))
    b = hlx.Book().add("FWD", forward, 1.0)
    ad = on(b, m).report(["delta:fx"])["value"][0]
    h = 1e-5

    def per_spot(held):
        def at(s):
            scenario = hlx.Scenario("fx").shift("fx", s)
            return on(b, m).under(scenario.holding_outrights() if held else scenario).npv()

        return (at(h) - at(-h)) / (2 * h * 1.10)

    assert per_spot(True) == pytest.approx(ad, rel=1e-6)
    assert per_spot(False) != pytest.approx(ad, rel=1e-3)
