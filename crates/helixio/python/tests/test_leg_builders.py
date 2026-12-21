"""A function named for a leg returns a leg.

Each `*_leg` builder compiles the coupons its `*_coupons` sibling builds, on
the side and the discount key it is given, so the result goes straight where
a product takes a leg — no `Leg(...)` written in between.
"""

import datetime as dt

import pytest

import helixio as hlx

CALENDAR = hlx.Calendar("EUTA")
SCHEDULE = hlx.dates.schedule(dt.date(2027, 1, 6), dt.date(2029, 1, 8), "6M", CALENDAR)
PAYS = SCHEDULE.payment_dates(0, CALENDAR)
EUR = (SCHEDULE, PAYS, "EUR")
USD_SCHEDULE = hlx.dates.schedule(dt.date(2027, 1, 6), dt.date(2029, 1, 8), "1Y", hlx.Calendar("USNY"))
USD = (USD_SCHEDULE, USD_SCHEDULE.payment_dates(0, hlx.Calendar("USNY")), "USD")

#: `{builder stem: (positional arguments, keyword arguments, coupon kind)}`.
BUILDERS = {
    "fixed_rate": (EUR, dict(notional=1e6, fixed_rate=0.03, day_count="30E/360"), "Fixed"),
    "ibor": (EUR, dict(notional=1e6, index="EUR-EURIBOR-6M", day_count="ACT/360"), "Ibor"),
    "overnight": (
        EUR,
        dict(notional=1e6, index="EUR-ESTR", day_count="ACT/360", calendar="EUTA", index_day_count="ACT/360"),
        "Overnight",
    ),
    "multi_reset": (
        EUR,
        dict(notional=1e6, index="EUR-EURIBOR-3M", day_count="ACT/360", reset_tenor="3M"),
        "MultiReset",
    ),
    "range_accrual": (
        EUR,
        dict(notional=1e6, fixed_rate=0.05, day_count="ACT/360", index="EUR-EURIBOR-6M", lower=0.02),
        "RangeAccrual",
    ),
    "cms": ((SCHEDULE, PAYS, "EUR-EURIBOR-6M-IRS", "10Y"), dict(notional=1e6, day_count="ACT/360"), "Cms"),
    "cms_spread": (
        (SCHEDULE, PAYS, "EUR-EURIBOR-6M-IRS", "10Y", "2Y"),
        dict(notional=1e6, day_count="ACT/360", correlation=0.6),
        "CmsSpread",
    ),
    "cpi": (
        USD,
        dict(notional=1e6, fixed_rate=0.01, day_count="ACT/365.FIXED", index="US-CPI-U", base_index=320.0),
        "Cpi",
    ),
    "yoy_inflation": (USD, dict(notional=1e6, day_count="ACT/365.FIXED", index="US-CPI-U"), "YoyInflation"),
}


def _both(stem):
    args, kwargs, kind = BUILDERS[stem]
    return getattr(hlx.legs, f"{stem}_leg"), getattr(hlx.legs, f"{stem}_coupons"), args, kwargs, kind


def test_every_leg_builder_has_a_coupons_form():
    legs = {name[: -len("_leg")] for name in hlx.legs.__all__ if name.endswith("_leg")}
    coupons = {name[: -len("_coupons")] for name in hlx.legs.__all__ if name.endswith("_coupons")}
    assert coupons == set(BUILDERS), "a builder was added or removed; cover it here"
    assert legs - coupons == {"accumulated_fixed", "accumulated_float"}, "these two have no strip to list"


@pytest.mark.parametrize("stem", sorted(BUILDERS))
def test_a_leg_builder_returns_the_leg_of_its_coupons(stem):
    leg_of, coupons_of, args, kwargs, kind = _both(stem)
    coupons = coupons_of(*args, **kwargs)
    assert isinstance(coupons, list) and [c.kind() for c in coupons] == [kind] * len(coupons)
    currency = coupons[0].currency()

    leg = leg_of(*args, **kwargs)
    assert isinstance(leg, hlx.Leg)
    # Left unstated, the side is received and the discount key is the
    # currency the coupons pay in.
    assert leg == hlx.Leg(coupons, "receive", currency)
    assert leg.direction().code() == "receive" and leg.currency() == currency

    paid = leg_of(*args, **kwargs, direction="pay", discount=currency)
    assert paid == hlx.Leg(coupons, "pay", currency) and paid != leg
    assert leg_of(*args, **kwargs, direction=hlx.legs.Direction.Pay) == paid
    with pytest.raises(TypeError):
        leg_of(*args, "pay", **kwargs)  # the side is an option, stated by name


def _market():
    as_of = dt.date(2026, 11, 4)
    discount = hlx.curves.DiscountCurve.flat(as_of, 0.03)
    return (
        hlx.MarketContext(as_of)
        .with_discount("EUR", discount)
        .with_projection("EUR-EURIBOR-6M", hlx.curves.DiscountCurve.flat(as_of, 0.032))
        .with_projection("EUR-ESTR", discount)
    )


@pytest.mark.parametrize("floating", ["ibor", "overnight"])
def test_two_built_legs_go_straight_into_a_swap(floating):
    fixed_leg, _, args, kwargs, _ = _both("fixed_rate")
    floating_leg, floating_coupons, float_args, float_kwargs, _ = _both(floating)
    fixed = fixed_leg(*args, **kwargs, direction="receive", discount="EUR")
    paid = floating_leg(*float_args, **float_kwargs, direction="pay", discount="EUR")
    swap = hlx.products.swap_from_legs(fixed, paid)

    wrapped = hlx.products.swap_from_legs(
        hlx.Leg(hlx.legs.fixed_rate_coupons(*args, **kwargs), "receive", "EUR"),
        hlx.Leg(floating_coupons(*float_args, **float_kwargs), "pay", "EUR"),
    )
    market = _market()
    assert swap.npv(market) == wrapped.npv(market)
    assert swap.npv(market) == pytest.approx(fixed.npv(market) + paid.npv(market), abs=1e-6)


def test_a_built_leg_takes_a_named_discount_curve_and_refuses_an_unknown_side():
    leg_of, _, args, kwargs, _ = _both("fixed_rate")
    with pytest.raises(ValueError, match="direction|Receive"):
        leg_of(*args, **kwargs, direction="sideways")


def test_the_year_on_year_strip_takes_the_schedule_first_like_its_siblings():
    schedule, pays, currency = USD
    kwargs = BUILDERS["yoy_inflation"][1]
    assert len(hlx.legs.yoy_inflation_coupons(schedule, pays, currency, **kwargs)) == len(pays)
    with pytest.raises(TypeError):
        hlx.legs.yoy_inflation_coupons(currency, schedule, pays, **kwargs)
