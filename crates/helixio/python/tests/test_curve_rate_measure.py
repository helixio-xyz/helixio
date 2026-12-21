"""A curve's day count is the measure it forms a *rate* under, not what it discounts.

A pillar is a dated discount factor, so naming a
measure moves no factor the caller gave — it is read where a log factor is
divided into a rate, and on a volatility surface where a quote per unit of time
is turned into total variance.

The pair of claims held here is the same pair the Rust gate holds, taken from
the other side of the binding, because a parameter that crosses and is dropped
on the way looks exactly like one that is honoured.
"""

from __future__ import annotations

import datetime as dtm
import math

import pytest

import helixio as hlx

REFERENCE = dtm.date(2026, 1, 1)
PILLARS = [
    (dtm.date(2026, 4, 1), 0.9900),
    (dtm.date(2027, 1, 1), 0.9605),
    (dtm.date(2029, 1, 1), 0.8850),
    (dtm.date(2031, 1, 1), 0.8100),
]
GRID = [
    dtm.date(2026, 2, 14),
    dtm.date(2027, 1, 1),
    dtm.date(2028, 2, 29),
    dtm.date(2030, 6, 15),
    dtm.date(2033, 12, 31),
]


def curve(measure: str | None = None, interpolation: str = "loglinear"):
    if measure is None:
        return hlx.curves.DiscountCurve(REFERENCE, PILLARS, interpolation)
    return hlx.curves.DiscountCurve(
        REFERENCE, PILLARS, interpolation, rate_day_count=measure
    )


def test_absent_means_act_365_fixed():
    assert curve().rate_day_count().code() == "ACT/365.FIXED"
    assert curve("ACT/365.FIXED").rate_day_count().code() == "ACT/365.FIXED"


@pytest.mark.parametrize(
    "interpolation", ["loglinear", "linearzero", "naturalcubic", "monotoneconvex"]
)
def test_the_measure_moves_no_discount_factor(interpolation):
    """Exactly equal, not close: a tolerance here would pass a curve whose
    abscissa is rescaled and the difference hidden inside log-linear."""
    base = curve("ACT/365.FIXED", interpolation)
    for measure in ("ACT/360", "ACT/ACT.ISDA", "30/360"):
        moved = curve(measure, interpolation)
        for at in GRID:
            assert base.discount(at) == moved.discount(at), (
                f"{interpolation} under {measure} moved the factor at {at}"
            )


def test_the_measure_moves_the_rate_by_its_own_ratio():
    """A rate divides by tau, so Act/360 — a longer year fraction over the same
    days — is a *lower* quoted rate, by 360/365."""
    on365, on360 = curve("ACT/365.FIXED"), curve("ACT/360")
    for at in GRID:
        r365, r360 = on365.zero_rate(at), on360.zero_rate(at)
        assert r360 / r365 == pytest.approx(360.0 / 365.0, abs=1e-14)


def test_an_unknown_measure_is_refused_by_name():
    with pytest.raises(ValueError) as caught:
        curve("ACT/CHOCOLATE")
    assert "ACT/CHOCOLATE" in str(caught.value)


def test_an_fx_surface_carries_the_measure_its_variance_is_quoted_in():
    expiry = dtm.date(2026, 4, 11)
    flat = [(expiry, 0.20, 0.0, 0.0)]
    default = hlx.vols.FxVolSurface("EUR", "USD", REFERENCE, flat)
    assert default.day_count().code() == "ACT/365.FIXED"
    on360 = hlx.vols.FxVolSurface("EUR", "USD", REFERENCE, flat, day_count="ACT/360")
    assert on360.day_count().code() == "ACT/360"


def test_the_surface_measure_reaches_a_price():
    """The binding is only real if the number moves. A quote per unit of time
    read under a longer year is more variance, so the option is worth more —
    and by the amount the restatement `sigma * sqrt(365/360)` would have given,
    which is what makes this a measure rather than a label."""
    expiry = dtm.date(2026, 4, 11)
    vol = 0.20
    horizon = dtm.date(2031, 1, 1)

    def market(day_count: str, sigma: float) -> hlx.MarketContext:
        flat_one = hlx.curves.DiscountCurve(REFERENCE, [(horizon, 1.0)], "loglinear")
        return (
            hlx.MarketContext(REFERENCE)
            .with_discount("EUR", flat_one)
            .with_discount("USD", flat_one)
            .with_fx_rates([("EUR", "USD", 1.10)])
            .with_fx_vols(
                hlx.vols.FxVolSurface(
                    "EUR",
                    "USD",
                    REFERENCE,
                    [(expiry, sigma, 0.0, 0.0)],
                    day_count=day_count,
                )
            )
        )

    option = hlx.products.fx_option(
        "EUR", "USD", base_amount=1.0, kind="call", expiry=expiry, value_date=expiry, strike=1.10
    )
    on365 = float(option.npv(market("ACT/365.FIXED", vol)))
    on360 = float(option.npv(market("ACT/360", vol)))
    assert on360 > on365, "a longer year fraction must be more variance"

    # The exact equivalence: the same variance, stated two ways.
    restated = float(option.npv(market("ACT/365.FIXED", vol * math.sqrt(365.0 / 360.0))))
    assert on360 == pytest.approx(restated, rel=1e-14)
