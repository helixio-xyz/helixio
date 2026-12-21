"""Hand-computed prices for explicit schedules and unequal principal amounts."""

import math
import pickle

import pytest
import helixio as h

TODAY = "2027-02-03"
CODE = "EUR-EURIBOR-3M-IRS"
INDEX = "EUR-EURIBOR-3M"
T = h.templates.get(CODE)
DATES = ["2028-03-08", "2028-09-08", "2029-03-08"]
S = h.dates.Schedule.from_dates(DATES)
P = DATES[1:]
BASIS = "ACT/360"


def market(r=0.0, sigma=0.009):
    flat = h.curves.DiscountCurve.flat
    return (
        h.MarketContext(TODAY)
        .with_discount("EUR", flat(TODAY, 0.0))
        .with_projection(INDEX, flat(TODAY, r))
        .with_hull_white("EUR", 0.04, sigma)
    )


def fixed(rates, face=1200, side="pay"):
    return h.Leg(h.legs.fixed_rate_coupons(S, P, "EUR", notional=face, fixed_rate=rates,
                                       day_count=BASIS), side, "EUR")


def funding(spreads, face=1200, side="receive"):
    return h.Leg(h.legs.ibor_coupons(S, P, "EUR", notional=face, index=INDEX,
                                  day_count=BASIS, gearing=[0.8, 1.1], spread=spreads), side, "EUR")


@pytest.mark.parametrize("intermediate", [False, True])
@pytest.mark.parametrize("final", [False, True])
def test_stepped_principal_and_coupon_price(intermediate, final):
    swap = T.nonstandard_swap(
        fixed([0.013, 0.024], [1200, 950]), funding([0.005, -0.002], [900, 740]),
        intermediate_exchange=intermediate, final_exchange=final,
    )
    expected = ((900 * 0.005 - 1200 * 0.013) * 184 + (-740 * 0.002 - 950 * 0.024) * 181) / 360
    expected += (160 - 250) * intermediate + (740 - 950) * final
    assert swap.npv(market()) == pytest.approx(expected, abs=1e-10)
    assert sum(swap.cashflow_records(market())["pv"]) == pytest.approx(expected)
    k = swap.par_rate(market())
    at_par = T.nonstandard_swap(fixed(k, [1200, 950]), funding([0.005, -0.002], [900, 740]),
                                intermediate_exchange=intermediate, final_exchange=final)
    assert abs(at_par.npv(market())) < 1e-9


@pytest.mark.parametrize("method", ["averaged", "spread_exclusive", "straight", "flat"])
def test_multiple_resets(method):
    def swap(spread):
        coupons = h.legs.multi_reset_coupons(S, P, "EUR", notional=1200, index=INDEX, day_count=BASIS,
                                          reset_tenor="3M", compounding=method, spread=spread)
        return h.products.multiple_reset_swap(CODE, fixed(0.031), h.Leg(coupons, "receive", "EUR"))

    ctx = market(0.027)
    x = swap(0.004)
    assert abs(swap(x.par_spread(ctx)).npv(ctx)) < 1e-8
    assert sum(x.cashflow_records(ctx)["pv"]) == pytest.approx(x.npv(ctx))
    if method != "straight":
        assert x.npv(market()) == pytest.approx((0.004 - 0.031) * 1200 * 365 / 360)


def test_exercise_uses_delivered_coupon_terms_and_rebate():
    ctx = market(0.0, 1e-7)
    swap = T.nonstandard_swap(fixed([-0.02, -0.04], [1200, 700]), funding(0.0))
    single = T.nonstandard_swaption(swap, [DATES[0]], rebates=[7.0])
    assert single.npv(ctx) == pytest.approx(swap.npv(ctx) + 7, abs=1e-6)
    late = T.nonstandard_swaption(swap, [DATES[1]])
    assert late.npv(ctx) == pytest.approx(700 * 0.04 * 181 / 360, abs=1e-6)
    both = h.products.nonstandard_swaption(CODE, swap, DATES[:2], rebates=[0, 25])
    assert both.npv(ctx) == pytest.approx(late.npv(ctx) + 25, abs=1e-6)
    assert pickle.loads(pickle.dumps(both)).npv(market()) == both.npv(market())
    with pytest.raises(ValueError):
        T.nonstandard_swaption(swap, [DATES[0]], rebates=[1, 2])


@pytest.mark.parametrize("growth", [True, False])
def test_cpi_coupons_principal_and_break_even(growth):
    curve = h.curves.InflationCurve(TODAY, [("2026-10-01", 144.0), ("2030-10-01", 144.0)])
    ctx = market().with_inflation_curve("EUR-HICPXT", curve)

    def build(rate, margin):
        real = h.legs.cpi_coupons(S, P, "EUR", notional=1000, fixed_rate=rate, day_count=BASIS,
                              index="EUR-HICPXT", base_index=120)
        return T.periodic_cpi_swap(h.Leg(real, "receive", "EUR"), funding(margin, side="pay"),
                                    growth_only=growth)

    x = build(0.025, 0.001)
    assert x.npv(ctx) == pytest.approx((1200 * 0.025 - 1200 * 0.001) * 365 / 360)
    assert sum(x.cashflow_records(ctx)["pv"]) == pytest.approx(x.npv(ctx))
    assert abs(build(x.par_rate(ctx), 0.001).npv(ctx)) < 1e-9
    assert abs(build(0.025, x.par_spread(ctx)).npv(ctx)) < 1e-9


def cms(face):
    coupons = h.legs.cms_coupons(S, P, CODE, "4Y", notional=face, day_count=BASIS,
                             gearing=[0.75, 1.2], spread=[0.001, -0.002])
    return h.Leg(coupons, "receive", "EUR")


def test_cms_principal_and_coupon_reconciliation():
    surface = h.vols.RateVolSurface([0.5, 4.0], [1.0, 8.0], [[0.006]*2]*2, "normal")
    ctx = market(0.028).with_swaption_vols("EUR", surface)
    leg = cms(1800)
    bond = h.products.cms_rate_bond(CODE, leg, redemption=1.01)
    assert bond.npv(ctx) == pytest.approx(leg.npv(ctx) + 1818)
    amort = cms([1800, 1100])
    note = T.amortising_cms_rate_bond(amort)
    assert note.npv(ctx) == pytest.approx(amort.npv(ctx) + 1800)
    rows = note.cashflow_records(ctx)
    assert [a for a, k in zip(rows["amount"], rows["kind"]) if k == "Redemption"] == [700, 1100]
    assert math.isclose(sum(rows["pv"]), note.npv(ctx))
    with pytest.raises(ValueError):
        T.cms_rate_bond(amort)
    with pytest.raises(ValueError):
        T.amortising_cms_rate_bond(cms([100, 130]))


def test_explicit_reset_dates_and_short_final_group():
    dates = ["2028-03-08", "2028-06-08", "2028-09-08", "2029-03-08"]
    resets = h.legs.ibor_coupons(h.dates.Schedule.from_dates(dates), dates[1:], "EUR",
                             notional=1200, index=INDEX, spread=0.006, day_count=BASIS)
    leg = h.Leg(resets, "receive", "EUR")
    grouped = leg.group_resets(2, compounding="straight")
    amounts = grouped.cashflow_records(market())["amount"]
    assert amounts == pytest.approx([1200 * ((1 + 0.006 * 92 / 360)**2 - 1), 1200 * 0.006 * 181 / 360])
    assert T.multiple_reset_swap(fixed(0), grouped).npv(market()) == pytest.approx(sum(amounts))
    with pytest.raises(ValueError):
        leg.group_resets(0)


def test_cms_settlement_uses_outstanding_face_after_repayment():
    ctx = market(0.025).with_swaption_vols(
        "EUR", h.vols.RateVolSurface([0.5, 4.0], [1.0, 8.0], [[0.006]*2]*2, "normal")
    )
    source = cms([2000, 1100]).with_cms_fixing(in_arrears=True, fixing_days=0)
    note = T.amortising_cms_rate_bond(source)
    flows = source.cashflow_records(ctx)
    assert flows["fixing_date"] == flows["payment_date"]
    settle = note.cms_bond_settlement(ctx, "2028-09-20")
    assert settle["outstanding"] == [1100]
    assert settle["accrued"][0] == pytest.approx(100 * flows["rate"][1] * 12 / 360)
    assert settle["dirty_price"][0] == pytest.approx(100 * (1 + flows["rate"][1] * 181 / 360))
    assert settle["clean_price"][0] == pytest.approx(settle["dirty_price"][0] - settle["accrued"][0])
    with pytest.raises(h.PricingError):
        note.cms_bond_settlement(ctx, DATES[-1])


def test_reject_bad_strips():
    with pytest.raises(ValueError):
        T.nonstandard_swap(fixed([0.03]), funding(0))
    with pytest.raises(ValueError):
        T.nonstandard_swap(fixed(0.03), funding(0, side="pay"))
    with pytest.raises(ValueError):
        h.templates.get("EUR-EURIBOR-6M-IRS").nonstandard_swap(fixed(0.03), funding(0))
    with pytest.raises(ValueError):
        T.multiple_reset_swap(fixed(0.03), funding(0))


def test_basket_recovers_a_level_swap_and_near_zero_vol_rebate_discount():
    surface = h.vols.RateVolSurface([0.1, 3.0], [0.1, 4.0], [[0.008]*2]*2, "normal")
    ctx = market(0.027).with_swaption_vols("EUR", surface)
    coupons = h.legs.ibor_coupons(S, P, "EUR", notional=1200, index=INDEX, day_count=BASIS)
    swap = T.nonstandard_swap(fixed(0.025), h.Leg(coupons, "receive", "EUR"))
    option = T.nonstandard_swaption(swap, DATES[:2])
    naive = option.swaption_basket(ctx)
    assert naive["nominal"] == [1.0, 1.0]
    assert naive["volatility"] == pytest.approx([0.008, 0.008])
    assert all(p > 0 for p in naive["market_value"])
    matched = option.swaption_basket(ctx, method=h.products.BasketMethod.DeltaGamma)
    assert matched.to_dict() == option.swaption_basket(ctx, method="delta_gamma").to_dict()
    assert matched["nominal"] == pytest.approx([1200, 1200], rel=1e-8)
    assert matched["strike"] == pytest.approx([0.025, 0.025], abs=1e-10)
    assert matched["value_residual"] == pytest.approx([0, 0], abs=1e-8)
    with pytest.raises(ValueError, match="invalid.*naive, delta_gamma"):
        option.swaption_basket(ctx, method="invalid")
    curve = h.curves.DiscountCurve.flat(TODAY, 0.04)
    ctx = market(0.027, 1e-7).with_discount("EUR", curve)
    delayed = T.nonstandard_swaption(swap, DATES[:1], rebates=[100], rebate_lag=2)
    immediate = T.nonstandard_swaption(swap, DATES[:1], rebates=[100])
    assert delayed.npv(ctx) < immediate.npv(ctx)
    assert delayed.npv(ctx) == pytest.approx(swap.npv(ctx) + 100 * math.exp(-0.04 * 401 / 365), abs=1e-5)


def test_cms_projected_yield_quote_round_trip():
    ctx = market(0.025).with_swaption_vols(
        "EUR", h.vols.RateVolSurface([0.5, 4.0], [1.0, 8.0], [[0.006]*2]*2, "normal")
    )
    note = T.amortising_cms_rate_bond(cms([2000, 1100]))
    settle = "2028-05-04"
    price = note.cms_bond_settlement(ctx, settle, yield_=0.041)
    quoted = note.cms_bond_settlement(ctx, settle, clean_price=price["clean_price"][0])
    assert quoted["yield"] == pytest.approx([0.041], abs=1e-10)
    assert quoted["settlement_value"] == pytest.approx([20 * price["dirty_price"][0]])
    with pytest.raises(h.PricingError):
        note.cms_bond_settlement(ctx, settle, yield_=0.041, clean_price=100)


def test_real_bps_at_zero_coupon_excludes_principal():
    levels = h.curves.InflationCurve(TODAY, [("2026-10-01", 144.0), ("2030-10-01", 144.0)])
    ctx = market().with_inflation_curve("EUR-HICPXT", levels)
    real = h.legs.cpi_coupons(S, P, "EUR", notional=1000, fixed_rate=0.0, day_count=BASIS,
                          index="EUR-HICPXT", base_index=120)
    indexed = h.Leg(real, "receive", "EUR")
    swap = h.products.periodic_cpi_swap(CODE, indexed, funding(0, side="pay"))
    assert swap.legs()[0].bps(ctx) == pytest.approx(1200 * 365 / 360 * 1e-4)
    with pytest.raises(ValueError):
        T.nonstandard_swaption(swap, DATES[:1])


def test_receiver_exercise_enters_only_the_remaining_exchanges():
    # On the final exercise the first principal reduction has already occurred.
    swap = T.nonstandard_swap(
        fixed([0.024, 0.031], [950, 780], "receive"), funding(0, [820, 720], "pay"),
        intermediate_exchange=True, final_exchange=True,
    )
    option = T.nonstandard_swaption(swap, [DATES[1]], rebates=[-3.5])
    assert option.npv(market(0.0, 1e-7)) == pytest.approx(60 + 780 * 0.031 * 181 / 360 - 3.5, abs=1e-6)
    with pytest.raises(ValueError):
        T.nonstandard_swaption(swap, [DATES[1], DATES[0]])


def test_missing_inputs_are_reported():
    with pytest.raises(h.PricingError):
        T.cms_rate_bond(cms(1800)).npv(market())
    x = T.nonstandard_swaption(T.nonstandard_swap(fixed(0.02), funding(0)), DATES[:1])
    with pytest.raises(h.PricingError):
        x.swaption_basket(market())


@pytest.mark.parametrize("side", ["pay", "receive"])
@pytest.mark.parametrize("owner", ["holder", "counterparty"])
def test_scheduled_cancellation_cash_to_holder(side, owner):
    opposite = "receive" if side == "pay" else "pay"
    swap = T.nonstandard_swap(fixed([0.013, 0.024], [1200, 950], side),
                              funding([0.005, -0.002], [900, 740], opposite))
    fee = 100.0 if owner == "holder" else -100.0
    # A dominant signed settlement terminates the remaining second period.
    right = T.nonstandard_swaption(swap, [DATES[1]], rebates=[fee], rebate_lag=2)
    product = h.products.scheduled_callable_swap(right, callable_by=owner)
    first = (900 * 0.005 - 1200 * 0.013) * 184 / 360
    expected = (first if side == "pay" else -first) + fee
    assert product.npv(market(sigma=1e-7)) == pytest.approx(expected, abs=1e-6)
    assert pickle.loads(pickle.dumps(product)).npv(market()) == product.npv(market())
    deterministic = h.models.Gaussian2(0.04, 0.2, 0., 0., -0.3)
    pv, error = deterministic.bermudan_lsm(market(), right, paths=128)
    late = (-740 * 0.002 - 950 * 0.024) * 181 / 360
    assert pv == pytest.approx(max(0, fee + (late if side == "pay" else -late)), abs=1e-8)
    assert error < 1e-10
