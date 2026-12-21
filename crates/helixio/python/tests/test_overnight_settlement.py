"""Independent synthetic checks of observation growth, payment grids and par quotes."""

import math
import pickle

import pytest

import helixio as h


def market(today, rate=0.032):
    flat = h.curves.DiscountCurve.flat
    return (
        h.MarketContext(today)
        .with_discount("USD", flat(today, 0.0))
        .with_projection("USD-SOFR", flat(today, rate))
    )


def strip(**terms):
    coupon = h.legs.overnight_coupon(
        "USD", "2028-06-08", "2028-06-13", "2028-06-15",
        notional=720_000, index="USD-SOFR", calendar="USNY",
        day_count="ACT/360", index_day_count="ACT/360", **terms,
    )
    return h.Leg([coupon], "receive", "USD")


@pytest.mark.parametrize("today", ["2028-06-07", "2028-06-12", "2028-06-14"])
@pytest.mark.parametrize("margin", [-0.0053, 0.0, 0.0084])
def test_weekend_growth(today, margin):
    days = [("2028-06-08", 1, 0.028), ("2028-06-09", 3, 0.04), ("2028-06-12", 1, 0.037)]
    ctx = market(today).with_fixings([("USD-SOFR", d, r) for d, _, r in days if d < today])

    def growth(s):
        factors = []
        for d, n, fixing in days:
            income = fixing * n / 360 if d < today else math.expm1(0.032 * n / 365)
            factors.append(1 + income + s * n / 360)
        return (math.prod(factors) - 1) * 72 * 1.25

    simple = strip(gearing=1.25, spread=margin)
    daily = strip(gearing=1.25, spread=margin, spread_compounding="daily", rounding_precision=6)
    rates = daily.overnight_rates(ctx)
    assert simple.npv(ctx) == pytest.approx((growth(0) + margin) * 10000, abs=1e-8)
    assert rates["raw_rate"][0] == pytest.approx(growth(margin), abs=1e-12)
    assert rates["effective_spread"][0] == pytest.approx(growth(margin) - growth(0), abs=1e-12)
    assert rates["settlement_rate"][0] == round(growth(margin), 6)
    assert daily.npv(ctx) == pytest.approx(round(growth(margin), 6) * 10000, abs=1e-10)


@pytest.mark.parametrize("sign", [-1, 1])
def test_ties_round_away_from_zero(sign):
    leg = strip(spread=sign * 0.125, rounding_precision=2)
    ctx = market("2028-06-07", 0)
    assert leg.overnight_rates(ctx)["raw_rate"] == [sign * 0.125]
    assert leg.npv(ctx) == pytest.approx(sign * 1300)


def test_daily_cap_applies_before_margin():
    ctx = market("2028-06-07", 0.08)
    leg = strip(spread=0.011, observation_cap=0.029, spread_compounding="daily")
    expected = (1 + 0.04 / 360) ** 2 * (1 + 0.04 / 120) - 1
    assert leg.npv(ctx) == pytest.approx(expected * 720_000, abs=1e-8)


@pytest.mark.parametrize("precision", [-1, 17, 256])
def test_invalid_precision(precision):
    with pytest.raises(ValueError):
        strip(rounding_precision=precision)


def test_averaging_cannot_compound_spread():
    with pytest.raises(ValueError, match="compounded"):
        h.templates.get("USD-EFFR-AVERAGED-OIS").with_spread_compounding("daily")


@pytest.mark.parametrize("precision", [None, 5])
@pytest.mark.parametrize("fixed", [0.025, 0.043])
def test_template_builder_calibration_and_par(fixed, precision):
    today = "2028-02-08"
    ctx = market(today)
    terms = (
        h.templates.get("USD-SOFR-OIS")
        .with_spread(0.0037)
        .with_spread_compounding("daily")
        .with_rounding_precision(precision)
    )
    builder = terms.swap(today).with_maturity("18M").with_fixed_rate(fixed).with_notional(750000)
    swap = builder.build()
    calibration_instrument = h.calibration.helpers.swap(terms, today, "18M", fixed, notional=750000)
    assert calibration_instrument.instrument().npv(ctx) == pytest.approx(swap.npv(ctx), abs=1e-8)
    assert pickle.loads(pickle.dumps(swap)).npv(ctx) == swap.npv(ctx)
    assert abs(builder.at_par(ctx).npv(ctx)) < 1e-8
    quote = swap.par_spread(ctx)
    residual = abs(builder.with_spread(quote).build().npv(ctx))
    if precision is None:
        assert residual < 1e-6
    else:
        for bump in [-1e-6, 1e-6]:
            assert residual <= abs(builder.with_spread(quote + bump).build().npv(ctx)) + 1e-8


def test_settlement_risk_resolves_plateaus_and_jumps():
    today = "2028-02-08"
    swap = (
        h.templates.get("USD-SOFR-OIS").swap(today).with_maturity("1Y")
        .with_fixed_rate(0.03).with_rounding_precision(3).build()
    )
    for step in [1e-8, 0.002]:
        down, up = market(today, 0.032 - step), market(today, 0.032 + step)
        delta = swap.settlement_delta(down, up, step)
        assert delta == (swap.npv(up) - swap.npv(down)) / (2 * step)
        assert (delta == 0) == (step < 1e-6)


@pytest.mark.parametrize("precision", [None, 5])
def test_calibration_reprices_a_reachable_quote_and_preserves_window_terms(precision):
    today = "2028-02-08"
    terms = (
        h.templates.get("USD-SOFR-OIS")
        .with_spread(0.002)
        .with_spread_compounding(h.legs.OvernightSpreadCompounding.Daily)
        .with_rounding_precision(precision)
    )
    helper = h.calibration.helpers.swap
    annual = helper(terms, today, "1Y", 0.034)
    fitted = h.MarketContext(today).with_curve_helpers([annual])
    assert annual.instrument().npv(fitted) == pytest.approx(0, abs=1e-11)
    window = helper(terms, today, ("2028-02-10", "2028-05-10"), 0.034)
    leg = window.instrument().legs()[1]
    rates = leg.overnight_rates(fitted)
    assert rates["effective_spread"][0] > 0.002
    raw = rates["raw_rate"][0]
    expected = raw if precision is None else round(raw, precision)
    flows = leg.cashflow_records(fitted)
    assert flows["rate"] == [expected]
    assert flows["amount"] == [0.25 * expected]


@pytest.mark.parametrize("precision", [0, 16])
def test_precision_boundaries(precision):
    leg = strip(spread=0.125, rounding_precision=precision)
    ctx = market("2028-06-07", 0)
    assert leg.npv(ctx) == pytest.approx(0 if precision == 0 else 1250)


def test_payment_grid_on_each_coupon_with_a_shift_and_lockout():
    calendar = h.Calendar("USNY")
    schedule = h.dates.schedule("2028-03-07", "2028-09-07", "2M", calendar)
    coupons = h.legs.overnight_coupons(
        schedule, schedule.payment_dates(2, calendar), "USD", notional=430_000,
        index="USD-SOFR", day_count="ACT/360", calendar="USNY", index_day_count="ACT/360",
        spread=0.0062, spread_compounding="daily", rounding_precision=5,
        observation_shift=2, lockout=2,
    )
    leg = h.Leg(coupons, "receive", "USD")
    ctx = market("2028-02-08")
    rows = leg.overnight_rates(ctx)
    assert len(rows["raw_rate"]) == 3
    assert all(s > 0.0062 for s in rows["effective_spread"])
    expected = [round(rate, 5) for rate in rows["raw_rate"]]
    assert rows["settlement_rate"] == expected
    assert leg.cashflow_records(ctx)["rate"] == expected
