"""A European equity option through the package: Black-Scholes on the
dividend-free forward against the closed form, and its delta and vega on the
equity axes.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import risk_pair

D = datetime.date
VALUATION = D(2014, 10, 8)
EXPIRY = D(2015, 1, 8)
RATE, VOL = 0.01, 0.20


def market(vols: bool = True) -> hlx.MarketContext:
    pillar = D(2030, 1, 1)
    df = math.exp(-RATE * (pillar - VALUATION).days / 360)
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", hlx.curves.DiscountCurve(VALUATION, [(pillar, df)]))
        .with_equity_spot("ACME", 100.0)
    )
    surface = hlx.vols.FutureOptionVolSurface.flat(VALUATION, VOL)
    return m.with_equity_vols("ACME", surface) if vols else m


def option(kind: str = "call", quantity: float = 1.0) -> hlx.Instrument:
    return hlx.products.equity_option(
        "ACME", "USD", strike=100.0, expiry=EXPIRY, kind=kind, quantity=quantity
    )


def closed_form() -> tuple[float, float]:
    p = math.exp(-RATE * 92 / 360)
    tau = 92 / 365
    f, sd = 100.0 / p, VOL * math.sqrt(tau)
    d1 = math.log(f / 100.0) / sd + sd / 2
    n = hlx.models.norm_cdf
    return p * (f * n(d1) - 100.0 * n(d1 - sd)), n(d1)


def test_the_call_is_black_scholes_on_the_forward() -> None:
    value, _ = closed_form()
    assert option().npv(market()) == pytest.approx(value, abs=1e-12)
    parity = option().npv(market()) - option("put").npv(market())
    assert parity == pytest.approx(100.0 - 100.0 * math.exp(-RATE * 92 / 360), abs=1e-12)
    assert option().product().code() == "EquityOption"


def test_delta_and_vega_land_on_the_equity_axes() -> None:
    _, delta = closed_form()
    _, rows = risk_pair(hlx.Book().add("OPT", option(), 1.0), market())
    got = dict(rows.to_rows())
    assert got["equity spot ACME"] == pytest.approx(delta, abs=1e-12)
    assert got["equity vol ACME"] > 0.0


def test_a_barrier_matches_reference_and_has_an_exact_delta() -> None:
    # Both measures ACT/365F.
    pillar = D(2030, 1, 1)
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount(
            "USD",
            hlx.curves.DiscountCurve(
                VALUATION, [(pillar, math.exp(-RATE * (pillar - VALUATION).days / 365))]
            ),
        )
        .with_equity_spot("ACME", 100.0)
        .with_equity_vols("ACME", hlx.vols.FutureOptionVolSurface.flat(VALUATION, VOL))
    )
    down_out = hlx.products.equity_option(
        "ACME", "USD", strike=95.0, expiry=EXPIRY, kind="call",
        barrier=90.0, barrier_kind=hlx.products.BarrierKind.DownOut, rebate=1.5,
    )
    assert down_out.npv(m) == pytest.approx(7.282254631241446, abs=1e-10)
    _, rows = risk_pair(hlx.Book().add("B", down_out, 1.0), m)
    assert dict(rows.to_rows())["equity spot ACME"] == pytest.approx(
        (down_out.npv(m.with_equity_spot("ACME", 100.0001))
         - down_out.npv(m.with_equity_spot("ACME", 99.9999))) / 0.0002,
        abs=1e-6,
    )
    with pytest.raises(ValueError):
        hlx.products.equity_option(
            "ACME", "USD", strike=95.0, expiry=EXPIRY, kind="call", barrier=90.0
        )


def test_the_figures_on_act_360_for_rate_and_vol() -> None:
    # Act/360 for the rate and for the vol.
    surface = hlx.vols.FutureOptionVolSurface.flat(VALUATION, VOL, day_count="ACT/360")
    assert surface.day_count().code() == "ACT/360"
    m = market(vols=False).with_equity_vols("ACME", surface)
    up_in = hlx.products.equity_option(
        "ACME", "USD", strike=100.0, expiry=EXPIRY, kind="call",
        barrier=120.0, barrier_kind="up_in", rebate=30.0,
    )
    assert option().npv(m) == pytest.approx(4.155543462156205, abs=1e-12)
    assert up_in.npv(m) == pytest.approx(29.24999528163375, abs=1e-11)


def test_what_it_cannot_price_is_refused() -> None:
    with pytest.raises(hlx.PricingError, match="with_equity_vols"):
        option().npv(market(vols=False))
    with pytest.raises(ValueError):
        hlx.products.equity_option("ACME", "USD", strike=0.0, expiry=EXPIRY, kind="call")
    with pytest.raises(ValueError):
        option(quantity=0.0)


def test_an_american_put_is_worth_more_than_the_european() -> None:
    m = market()
    american = hlx.products.equity_option(
        "ACME", "USD", strike=100.0, expiry=EXPIRY, kind="put", exercise="american"
    )
    assert american.npv(m) > option("put").npv(m)
    with pytest.raises(ValueError, match="American or has a barrier"):
        hlx.products.equity_option(
            "ACME", "USD", strike=100.0, expiry=EXPIRY, kind="put", exercise="american",
            barrier=80.0, barrier_kind="down_out",
        )


def test_grid_prices_and_bermudan_dates():
    m = market()
    put = option("put")
    ref = put.npv(m)
    rows = put.grid_prices(m, [4, 128, 256], reference=ref)
    assert rows[0]["warning"] and rows[0]["order"] is None
    assert rows[-1]["price"] == pytest.approx(ref, abs=0.01)
    assert rows[-1]["error"] == pytest.approx(rows[-1]["price"] - ref)
    assert rows[-1]["order"] > 0
    early = put.grid_prices(m, [256], exercise=[D(2014, 12, 2)])
    assert early[0]["price"] > rows[-1]["price"]
    with pytest.raises(hlx.PricingError):
        put.grid_prices(m, [32, 16])
