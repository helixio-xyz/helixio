"""Year-on-year inflation options from Python.

The YoY optionlet vol is a market input pinned per
price index; a YoY coupon carries a collar or digital through the leg's own
verbs; a YoY cap/floor is a strip of the same optionlets. The first- and
second-order risk against bumps is asserted in Rust
(`tests/yoy_inflation_options.rs`).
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
BASE, MATURITY = D(2026, 1, 1), D(2030, 1, 1)


def market(surface: hlx.vols.YoyVolSurface | None) -> hlx.MarketContext:
    discount = hlx.curves.DiscountCurve(
        VALUATION,
        [(d, math.exp(-0.03 * (d - VALUATION).days / 365.0)) for d in (D(2027, 1, 4), D(2032, 1, 5))],
    )
    base = D(2025, 11, 1)
    nodes = []
    for m in range(60):
        month = D(base.year + (base.month - 1 + m) // 12, (base.month - 1 + m) % 12 + 1, 1)
        nodes.append((month, 324.0 * 1.025 ** ((month - base).days / 365.0)))
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", discount)
        .with_inflation_curve(INDEX, hlx.curves.InflationCurve(VALUATION, nodes))
        .with_fixings([(INDEX, D(2025, 10, 1), 323.2), (INDEX, base, 324.0)])
    )
    return m if surface is None else m.with_yoy_vols(INDEX, surface)


def cap(strike: float, kind: str = "cap") -> hlx.Instrument:
    return hlx.products.yoy_inflation_cap_floor(
        "USD", INDEX, BASE, MATURITY, notional=NOTIONAL, strike=strike, kind=kind,
    )


def leg(gearing: float = 1.0, spread: float = 0.0) -> hlx.Leg:
    dates = [D(2026 + i, 1, 1) for i in range(5)]
    coupons = [
        hlx.legs.yoy_inflation_coupon(
            "USD", s, e, e, notional=NOTIONAL, day_count="ACT/365.FIXED", index=INDEX,
            gearing=gearing, spread=spread,
        )
        for s, e in zip(dates, dates[1:])
    ]
    return hlx.Leg(coupons, "receive", "USD")


SURFACES = [
    hlx.vols.YoyVolSurface.flat(0.01),
    hlx.vols.YoyVolSurface.flat(0.2, "lognormal"),
    hlx.vols.YoyVolSurface.flat(0.01, "lognormal", 1.0),
]


@pytest.mark.parametrize("surface", SURFACES, ids=["normal", "lognormal", "displaced"])
def test_a_cap_is_the_plain_leg_less_the_capped_leg(surface):
    m = market(surface)
    k = 0.026
    plain = leg().npv(m)
    assert cap(k).npv(m) == pytest.approx(plain - leg().with_collar(cap=k).npv(m), abs=1e-6)
    assert cap(k, "floor").npv(m) == pytest.approx(
        leg().with_collar(floor=k).npv(m) - plain, abs=1e-6
    )
    # Cap less floor is the forward strip against the strike.
    fixed = leg(0.0, k).npv(m)
    assert cap(k).npv(m) - cap(k, "floor").npv(m) == pytest.approx(plain - fixed, abs=1e-6)


def test_the_surface_reads_back_and_is_validated():
    s = hlx.vols.YoyVolSurface(
        [1.0, 3.0], [0.02, 0.03], [[0.010, 0.012], [0.011, 0.013]], "normal"
    )
    assert s.expiries() == [1.0, 3.0]
    assert s.strikes() == [0.02, 0.03]
    assert s.vol(1.0, 0.025) == pytest.approx(0.011)
    assert s.vol_convention().code() == "normal"
    assert hlx.vols.YoyVolSurface.flat(0.01).strikes() is None
    assert hlx.vols.YoyVolSurface.flat(0.01, "lognormal", 1.0).displacement() == 1.0
    with pytest.raises(ValueError, match="only a lognormal surface is displaced"):
        hlx.vols.YoyVolSurface.flat(0.01, "normal", 1.0)
    with pytest.raises(ValueError):
        hlx.vols.YoyVolSurface.flat(-0.01)
    m = market(s)
    assert m.yoy_vols(INDEX).vol(3.0, 0.03) == pytest.approx(0.013)
    assert ("yoy_inflation_vol", INDEX) in m.contents()
    with pytest.raises(hlx.PricingError, match=INDEX):
        market(None).yoy_vols(INDEX)


def test_the_options_declare_the_index_vols_and_refuse_without_them():
    assert ("yoy_inflation_vol", INDEX) in cap(0.025).market_data_needs()
    collared = leg().with_collar(cap=0.03)
    assert ("yoy_inflation_vol", INDEX) in collared.market_data_needs()
    assert ("yoy_inflation_vol", INDEX) not in leg().market_data_needs()
    with pytest.raises(hlx.PricingError, match=INDEX):
        cap(0.025).npv(market(None))
    with pytest.raises(hlx.PricingError, match=INDEX):
        collared.npv(market(None))
    assert leg().npv(market(None)) > 0.0


def test_a_digital_is_its_call_spread():
    m = market(hlx.vols.YoyVolSurface.flat(0.01))
    k, cash, gap = 0.025, 0.01, 1e-4
    naked = leg().with_digital(call=(k, cash, True), naked=True).npv(m)
    spread = (cap(k - gap / 2).npv(m) - cap(k + gap / 2).npv(m)) / gap * cash
    assert naked == pytest.approx(spread, abs=1e-6)


def test_the_strip_is_the_coupons_period_by_period():
    schedule = hlx.dates.schedule(BASE, MATURITY, "1Y", hlx.Calendar("USNY"), "None")
    pays = [D(2027 + i, 1, 1) for i in range(4)]
    strip = hlx.legs.yoy_inflation_coupons(
        schedule, pays, "USD", notional=NOTIONAL, day_count="ACT/365.FIXED", index=INDEX,
    )
    m = market(None)
    assert hlx.Leg(strip, "receive", "USD").npv(m) == pytest.approx(leg().npv(m), abs=1e-6)
    assert [c.kind() for c in strip] == ["YoyInflation"] * 4


def test_vega_lands_on_the_inflation_vol_axis_and_a_scenario_moves_it():
    m = market(hlx.vols.YoyVolSurface.flat(0.01))
    book = hlx.Book().add("CAP", cap(0.026), 1.0)
    _, rows = risk_pair(book, m)
    vega = {k: v for k, v in rows.to_rows() if k.startswith("yoy inflation vol")}
    assert list(vega) == [f"yoy inflation vol {INDEX} 1y"], vega
    assert next(iter(vega.values())) > 0.0
    up = on(book, m).under(hlx.Scenario("yoy vol").shift(f"yoy_inflation_vol({INDEX})", 0.10)).npv()
    scaled = market(hlx.vols.YoyVolSurface.flat(0.011))
    assert up == pytest.approx(on(book, scaled).npv(), abs=1e-9)
    by_axis = on(book, m).under(hlx.Scenario("axis").shift("inflation_vol", 0.10)).npv()
    assert by_axis == pytest.approx(up, abs=1e-9)


def test_a_rolled_strip_pays_its_saturday_period_on_monday() -> None:
    """The payments roll; the observations do not."""
    rolled = {"payment_calendar": hlx.Calendar("USNY"), "payment_convention": "following"}

    def strip(**kw) -> hlx.Instrument:
        return hlx.products.yoy_inflation_cap_floor(
            "USD", INDEX, D(2026, 10, 4), D(2031, 10, 4), notional=NOTIONAL, strike=0.025, **kw
        )

    assert strip().final_payment_date() == D(2031, 10, 4)
    assert strip(**rolled).final_payment_date() == D(2031, 10, 6)
    m = market(SURFACES[0])
    assert 0.0 < strip(**rolled).npv(m) < strip().npv(m)
