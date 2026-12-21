"""`ibor_coupons(projection="accrual_period")`: each coupon forwards over its
own accrual period, a par coupon, rather than over the index's own six-month
window."""

import datetime

import pytest

import helixio as hlx

D = datetime.date
SIX = "EUR-EURIBOR-6M"
VAL = D(2025, 12, 1)


@pytest.fixture(scope="module")
def curve() -> hlx.curves.DiscountCurve:
    # Sloped, so a window a few days longer forwards at a different rate.
    return hlx.curves.DiscountCurve.from_zero_rates(VAL, [(VAL, 0.01), (D(2027, 1, 1), 0.03), (D(2029, 1, 1), 0.02)])


def rates(curve, **kw):
    # Sunday 31 January 2027 rolled Following accrues to Monday 1 February,
    # while the index's six months from Friday 31 July end, month-end and
    # modified following, on Friday 29 January.
    sch = hlx.dates.schedule(D(2026, 7, 31), D(2027, 7, 31), "6M", hlx.Calendar("EUTA"), "Following")
    pays = sch.payment_dates(0, hlx.Calendar("EUTA"))
    strip = hlx.legs.ibor_coupons(sch, pays, "EUR", notional=1e6, index=SIX, day_count="ACT/360", **kw)
    market = hlx.MarketContext(VAL).with_discount("EUR", curve).with_projection(SIX, curve)
    rows = hlx.Leg(strip, "receive", "EUR").cashflow_records(market)
    return list(zip(rows["accrual_start"], rows["accrual_end"], rows["rate"]))


def test_a_par_coupon_forwards_over_its_accrual(curve):
    par = rates(curve, projection="accrual_period")
    for start, end, rate in par:
        tau = (end - start).days / 360
        assert rate == pytest.approx((curve.discount(start) / curve.discount(end) - 1) / tau, abs=1e-14)
    indexed = rates(curve)
    assert indexed == rates(curve, projection="index_tenor")
    assert any(abs(p[2] - i[2]) > 1e-8 for p, i in zip(par, indexed)), "some window differs"


def test_contradictory_elections_are_refused(curve):
    with pytest.raises(ValueError, match="stub"):
        rates(curve, projection="par", stub_rate="index_tenor")
    with pytest.raises(ValueError):
        rates(curve, projection="sideways")


def test_a_vanilla_template_can_price_par_coupons(curve):
    """`with_leg_conventions("float", projection="accrual_period")` on a vanilla
    template: every floating coupon of the swap forwards over its own accrual."""
    template = hlx.templates.get("EUR-EURIBOR-6M-IRS")
    market = hlx.MarketContext(VAL).with_discount("EUR", curve).with_projection(SIX, curve)

    def float_rows(t):
        swap = t.vanilla_swap(effective=D(2026, 1, 30), termination=D(2029, 1, 30), fixed_rate=0.02, notional=1e6, side="receiver")
        rows = swap.cashflow_records(market).to_dict()
        return [
            (s, e, r) for k, s, e, r in zip(rows["kind"], rows["accrual_start"], rows["accrual_end"], rows["rate"])
            if k == "Ibor"
        ]

    par = float_rows(template.with_leg_conventions("float", projection="accrual_period"))
    for start, end, rate in par:
        tau = (end - start).days / 360
        assert rate == pytest.approx((curve.discount(start) / curve.discount(end) - 1) / tau, abs=1e-14)
    assert float_rows(template.with_leg_conventions("float", projection="index_tenor")) == float_rows(template)
    with pytest.raises(ValueError, match="fixed leg"):
        template.with_leg_conventions("fixed", projection="accrual_period")


def test_a_zero_coupon_template_can_price_par_resets(curve):
    """The same election on a zero-coupon swap's float strip: every reset
    forwards over its own accrual."""
    three = "EUR-EURIBOR-3M"
    template = hlx.templates.get("EUR-EURIBOR-3M-ZCS")
    market = hlx.MarketContext(VAL).with_discount("EUR", curve).with_projection(three, curve)

    def resets(t):
        rows = t.zero_coupon_swap(VAL, "3Y", notional=1e6, fixed_rate=0.02, side="payer").cashflow_records(market).to_dict()
        return [
            (s, e, r) for k, s, e, r in zip(rows["kind"], rows["accrual_start"], rows["accrual_end"], rows["rate"])
            if k == "Ibor"
        ]

    par = resets(template.with_leg_conventions("float", projection="accrual_period"))
    for start, end, rate in par:
        tau = (end - start).days / 360
        assert rate == pytest.approx((curve.discount(start) / curve.discount(end) - 1) / tau, abs=1e-14)
    assert resets(template.with_leg_conventions("float", projection="index_tenor")) == resets(template)


def test_a_template_par_coupon_forwards_between_its_indexs_value_dates(curve):
    """Good Friday 14 April 2028 is a Fed business day and a US
    government-securities holiday: a Term SOFR leg rolled on the Fed calendar
    accrues to the 14th and forwards to Monday the 17th on Act/360, the window
    `ibor_coupon(fixing_window="value_dates")` reads, not the raw accrual."""
    fed, term = hlx.Calendar("USNY.FED"), "USD-SOFR-TERM-3M"
    market = hlx.MarketContext(VAL).with_discount("USD", curve).with_projection(term, curve)
    template = (
        hlx.templates.get("USD-SOFR-TERM-3M-IRS")
        .with_calendar(fed)
        .with_business_day_convention("Following")
        .with_leg_conventions("float", projection="accrual_period")
    )
    swap = template.vanilla_swap(effective=D(2028, 1, 14), termination=D(2029, 1, 14), fixed_rate=0.02, notional=1e6, side="receiver")
    rows = swap.cashflow_records(market).to_dict()
    par = [
        (s, e, r) for k, s, e, r in zip(rows["kind"], rows["accrual_start"], rows["accrual_end"], rows["rate"])
        if k == "Ibor"
    ]
    assert D(2028, 4, 14) in [e for _, e, _ in par]
    composed = hlx.Leg(
        [hlx.legs.ibor_coupon("USD", s, e, e, notional=1e6, index=term, day_count="ACT/360",
                              fixing_window="value_dates") for s, e, _ in par],
        "receive", "USD",
    ).cashflow_records(market)
    assert [r for _, _, r in par] == pytest.approx(list(composed["rate"]), abs=1e-15)
    april = next(r for _, e, r in par if e == D(2028, 4, 14))
    raw = (curve.discount(D(2028, 1, 14)) / curve.discount(D(2028, 4, 14)) - 1) / (91 / 360)
    assert abs(april - raw) > 1e-9
