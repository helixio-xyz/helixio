"""CMS caplets, floorlets and a collared CMS swap from Python.

A CMS rate can be capped and floored. The options replicate the
linear TSR payoff off the swaption smile, so a caplet less a floorlet is the
rate less the strike; a CMS swap's coupons take a collar as an IBOR coupon's
do.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

D = datetime.date
VALUATION = D(2026, 1, 2)
TERMS = ("EUR-EURIBOR-6M-IRS", "10Y", D(2028, 1, 3), D(2029, 1, 5))
KAPPA = 0.01


def market(vol=0.0080, convention="normal"):
    pillars = [D(2027, 1, 2), D(2045, 1, 2)]
    grid = [[vol] * 2 for _ in range(3)]
    surface = hlx.vols.RateVolSurface([0.25, 1.0, 5.0], [1.0, 30.0], grid, convention)
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", flat_curve(VALUATION, 0.024, pillars))
        .with_projection("EUR-EURIBOR-6M", flat_curve(VALUATION, 0.027, pillars))
        .with_swaption_vols("EUR", surface)
    )


@pytest.mark.parametrize("vol,convention", [(0.0080, "normal"), (0.25, "lognormal")])
def test_parity_reprices_the_rate(vol, convention):
    m = market(vol, convention)
    _, rate = hlx.rates.cms_rate(*TERMS, market=m, mean_reversion=KAPPA)
    for strike in (rate - 0.01, rate, rate + 0.015):
        cap = hlx.rates.cms_option(*TERMS, market=m, mean_reversion=KAPPA, strike=strike, kind="Call")
        floor = hlx.rates.cms_option(*TERMS, market=m, mean_reversion=KAPPA, strike=strike, kind=hlx.products.OptionKind.Put)
        assert cap - floor == pytest.approx(rate - strike, abs=1e-12)


def swap(**payoff):
    dates = [D(2027 + y, 1, 5) for y in range(6)]
    schedule = hlx.dates.Schedule.from_dates(dates)
    fixed = hlx.Leg(
        hlx.legs.fixed_rate_coupons(
            schedule, [end for _, end in schedule.periods()], "EUR", notional=1e7,
            fixed_rate=0.03, day_count="30/360",
        ),
        "pay",
        "EUR",
    )
    return hlx.products.cms_swap(
        "EUR-EURIBOR-6M-IRS", "10Y", schedule, "ACT/360", notional=1e7, other=fixed, **payoff
    )


def test_a_collar_caps_and_floors_the_coupons():
    m = market()
    plain = swap().npv(m)
    assert swap(cap=1.0).npv(m) == pytest.approx(plain, abs=1e-8)
    assert swap(cap=0.03).npv(m) < plain < swap(floor=0.03).npv(m)
    with pytest.raises(hlx.PricingError, match="par_spread on a CMS leg with a payoff"):
        swap(cap=0.03).par_spread(m)
    with pytest.raises(ValueError, match="floor"):
        swap(cap=0.02, floor=0.03)


def test_a_coupon_carries_a_collar_or_a_digital():
    m = market()
    _, rate = hlx.rates.cms_rate(*TERMS, market=m, mean_reversion=KAPPA)
    assert hlx.rates.cms_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA) == rate
    both = hlx.rates.cms_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA, call=(rate, 0.01, True), put=(rate, 0.01, True), naked=True
    )
    assert both == pytest.approx(0.01, abs=1e-10)
    capped = hlx.rates.cms_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA, cap=rate)
    cap = hlx.rates.cms_option(*TERMS, market=m, mean_reversion=KAPPA, strike=rate, kind="Call")
    assert capped == pytest.approx(rate - cap, abs=1e-15)
    with pytest.raises(ValueError, match="a collar or a digital, not both"):
        hlx.rates.cms_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA, cap=0.03, call=(0.03, 0.01, True))


def test_a_cms_swap_takes_a_digital():
    m = market()
    plain = swap().npv(m)
    # A long cash call on every coupon adds to the receiver's value.
    assert swap(call=(0.03, 0.005, True)).npv(m) > plain
