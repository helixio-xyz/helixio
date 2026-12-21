"""Zero-coupon inflation options from Python.

The zero-coupon CPI vol is a market input
pinned per price index; a zero-coupon cap/floor is one option on the index
ratio, a cap less a floor the zero-coupon swap; a CPI notional carries a
collar through the leg's own verb. First- and
second-order risk against bumps is asserted in Rust
(`tests/zero_coupon_inflation_options.rs`).
"""

import datetime
import math

import pytest

import helixio as hlx

from support import on, risk_pair

D = datetime.date
VALUATION = D(2026, 1, 2)
INDEX = "US-CPI-U"
NOTIONAL = 10_000_000.0
BASE, MATURITY = D(2026, 1, 1), D(2031, 1, 1)


def market(surface: hlx.vols.CpiVolSurface | None) -> hlx.MarketContext:
    discount = hlx.curves.DiscountCurve(
        VALUATION,
        [(d, math.exp(-0.03 * (d - VALUATION).days / 365.0)) for d in (D(2027, 1, 4), D(2032, 1, 5))],
    )
    base = D(2025, 11, 1)
    nodes = []
    for m in range(72):
        month = D(base.year + (base.month - 1 + m) // 12, (base.month - 1 + m) % 12 + 1, 1)
        nodes.append((month, 324.0 * 1.025 ** ((month - base).days / 365.0)))
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", discount)
        .with_inflation_curve(INDEX, hlx.curves.InflationCurve(VALUATION, nodes))
        .with_fixings([(INDEX, D(2025, 10, 1), 323.2), (INDEX, base, 324.0)])
    )
    return m if surface is None else m.with_cpi_vols(INDEX, surface)


def option(strike: float, kind: str = "cap") -> hlx.Instrument:
    return hlx.products.zero_coupon_inflation_cap_floor(
        "USD", INDEX, BASE, MATURITY, notional=NOTIONAL, strike=strike, kind=kind,
    )


@pytest.mark.parametrize("convention,vol", [("normal", 0.03), ("lognormal", 0.025)])
def test_a_cap_less_a_floor_is_the_swap_paying_the_strike(convention: str, vol: float) -> None:
    m = market(hlx.vols.CpiVolSurface.flat(vol, convention))
    for k in (0.015, 0.025, 0.035):
        swap = hlx.products.zero_coupon_inflation_swap(
            "USD", INDEX, BASE, MATURITY, notional=NOTIONAL, fixed_rate=k,
        )
        parity = option(k).npv(m) - option(k, "floor").npv(m)
        assert parity == pytest.approx(swap.npv(m), abs=1e-12 * NOTIONAL)


def test_the_option_declares_and_risks_the_cpi_vol() -> None:
    m = market(hlx.vols.CpiVolSurface([3.0, 6.0], [0.01, 0.03], [[0.03, 0.025], [0.031, 0.026]]))
    o = option(0.02, "floor")
    assert ("cpi_inflation_vol", INDEX) in o.market_data_needs()
    assert o.npv(m) > 0.0
    _, rows = risk_pair(hlx.Book().add("Z", o, 1.0), m)
    vega = {k: v for k, v in rows.to_rows() if k.startswith("cpi inflation vol")}
    assert len(vega) == 4, vega
    assert all(k.startswith(f"cpi inflation vol {INDEX} ") for k in vega)


def test_without_a_vol_the_option_is_refused_by_name() -> None:
    with pytest.raises(hlx.PricingError, match=INDEX):
        option(0.02).npv(market(None))
    with pytest.raises(hlx.PricingError, match=INDEX):
        market(None).cpi_vols(INDEX)


def test_a_malformed_option_is_refused() -> None:
    with pytest.raises(ValueError):
        option(float("nan"))
    with pytest.raises(ValueError):
        hlx.products.zero_coupon_inflation_cap_floor(
            "USD", INDEX, BASE, BASE, notional=NOTIONAL, strike=0.02,
        )


def test_a_scenario_shocks_the_surface() -> None:
    m = market(hlx.vols.CpiVolSurface.flat(0.025))
    book = hlx.Book().add("CAP", option(0.03), 1.0)
    up = on(book, m).under(hlx.Scenario("cpi vol").shift(f"cpi_inflation_vol({INDEX})", 0.10)).npv()
    scaled = market(hlx.vols.CpiVolSurface.flat(0.025 * 1.1))
    assert up == pytest.approx(on(book, scaled).npv(), abs=1e-9)
    assert up > on(book, m).npv()


def test_a_deflation_floor_on_the_notional_is_a_zero_coupon_floor() -> None:
    m = market(hlx.vols.CpiVolSurface.flat(0.025))
    # The base level the option observes for its base date: October 2025.
    redemption = hlx.legs.cpi_redemption(
        "USD", MATURITY, notional=NOTIONAL, index=INDEX, base_index=323.2,
        growth_only=False, base_date=BASE,
    )
    plain = hlx.Leg([redemption], "receive", "USD")
    floored = plain.with_collar(floor=0.0)
    assert ("cpi_inflation_vol", INDEX) in floored.market_data_needs()
    value = floored.npv(m) - plain.npv(m)
    assert value == pytest.approx(option(0.0, "floor").npv(m), abs=1e-12 * NOTIONAL)
    unanchored = hlx.Leg(
        [hlx.legs.cpi_redemption("USD", MATURITY, notional=NOTIONAL, index=INDEX, base_index=323.2)],
        "receive", "USD",
    ).with_collar(floor=0.0)
    with pytest.raises(Exception, match="base date"):
        unanchored.npv(m)


def test_the_surface_reads_back() -> None:
    s = hlx.vols.CpiVolSurface([1.0, 5.0], [0.01, 0.03], [[0.02, 0.03], [0.02, 0.03]], "normal")
    assert s.vol_convention().code() == "normal"
    assert s.expiries() == [1.0, 5.0]
    assert s.strikes() == [0.01, 0.03]
    assert s.vol(2.0, 0.02) == pytest.approx(0.025)
    assert hlx.vols.CpiVolSurface.flat(0.02).strikes() is None
    assert "CpiVolSurface" in repr(s)


def test_a_saturday_maturity_pays_monday_as_the_swap_does() -> None:
    """The payment rolls; the observation does not."""
    m = market(hlx.vols.CpiVolSurface.flat(0.025, "lognormal"))
    saturday = D(2031, 1, 4)
    rolled = {"payment_calendar": hlx.Calendar("USNY"), "payment_convention": "following"}

    def cap(kind: str = "cap", **kw) -> hlx.Instrument:
        return hlx.products.zero_coupon_inflation_cap_floor(
            "USD", INDEX, BASE, saturday, notional=NOTIONAL, strike=0.025, kind=kind, **kw
        )

    assert cap().final_payment_date() == saturday
    assert cap(**rolled).final_payment_date() == D(2031, 1, 6)
    assert 0.0 < cap(**rolled).npv(m) < cap().npv(m)
    swap = hlx.products.zero_coupon_inflation_swap(
        "USD", INDEX, BASE, saturday, notional=NOTIONAL, fixed_rate=0.025, **rolled
    )
    parity = cap(**rolled).npv(m) - cap("floor", **rolled).npv(m)
    assert parity == pytest.approx(swap.npv(m), abs=1e-12 * NOTIONAL)
