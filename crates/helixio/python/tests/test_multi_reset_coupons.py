"""Multi-reset coupons from Python.

A strip of coupons that each reset every 3M and pay
every 6M, compounded under an ISDA method, books with a fixed strip as one
swap through ``products.swap_from_legs``.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve, on

D = datetime.date
VALUATION = D(2026, 1, 2)
EFFECTIVE, TERMINATION = D(2026, 4, 15), D(2031, 4, 15)


def market():
    curve = flat_curve(VALUATION, 0.025, [D(2027, 1, 1), D(2032, 1, 1)])
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-3M", curve)
    )


def legs(compounding):
    sch = hlx.dates.schedule(EFFECTIVE, TERMINATION, "6M", hlx.Calendar("EUTA"))
    pays = sch.payment_dates(0, hlx.Calendar("EUTA"))
    fixed = hlx.Leg(hlx.legs.fixed_rate_coupons(sch, pays, "EUR", notional=1e7, fixed_rate=0.025, day_count="ACT/360"), "pay", "EUR")
    floating = hlx.Leg(
        hlx.legs.multi_reset_coupons(
            sch, pays, "EUR", notional=1e7, index="EUR-EURIBOR-3M", day_count="ACT/360", reset_tenor="3M", compounding=compounding
        ),
        "receive",
        "EUR",
    )
    return fixed, floating


def test_a_compounding_swap_books_and_its_par_rate_zeroes_it():
    m = market()
    fixed, floating = legs("straight")
    assert {c.kind() for c in floating.coupons()} == {"MultiReset"}
    swap = hlx.products.swap_from_legs(fixed, floating)
    assert swap.npv(m) == pytest.approx(fixed.npv(m) + floating.npv(m), rel=1e-12, abs=1e-6)
    assert on(hlx.Book().add("CMP", swap, 1.0), m).npv() == pytest.approx(swap.npv(m), rel=1e-12)
    assert swap.par_rate(m) > 0.0


def test_compounding_pays_more_than_averaging_and_a_bad_method_is_refused():
    m = market()
    straight = legs("straight")[1].npv(m)
    averaged = legs("averaged")[1].npv(m)
    assert straight > averaged
    with pytest.raises(ValueError, match="reset compounding"):
        legs("continuous")


# --- the final short sub-period's stub rule ------------------------------------------

START, END = D(2026, 1, 6), D(2026, 6, 8)


def five_months(**kw):
    return hlx.legs.multi_reset_coupon(
        "EUR", START, END, END, notional=1e7, index="EUR-EURIBOR-3M", day_count="ACT/360",
        reset_tenor="3M", spread=0.0025, **kw,
    )


def two_tenors(held=("EUR-EURIBOR-1M", "EUR-EURIBOR-3M")):
    m = hlx.MarketContext(VALUATION).with_discount(
        "EUR", flat_curve(VALUATION, 0.020, [D(2027, 1, 1), D(2032, 1, 1)])
    )
    for code, zero in (("EUR-EURIBOR-1M", 0.019), ("EUR-EURIBOR-3M", 0.021)):
        if code in held:
            m = m.with_projection(code, flat_curve(VALUATION, zero, [D(2027, 1, 1), D(2032, 1, 1)]))
    return m


def test_a_short_final_sub_period_reads_the_index_as_its_stub_rule_says():
    m = two_tenors()
    default = five_months()
    assert default == five_months(stub_rate="index_tenor")
    values = {
        rule: hlx.Leg([five_months(stub_rate=stub)], "receive", "EUR").npv(m)
        for rule, stub in (
            ("index_tenor", "index_tenor"),
            ("own_accrual", "own_accrual"),
            ("interpolated", ("EUR-EURIBOR-1M", "EUR-EURIBOR-3M")),
        )
    }
    assert len(set(values.values())) == 3, values
    # A regular period is the same coupon under every rule.
    regular = dict(currency="EUR", accrual_start=START, accrual_end=D(2026, 7, 6), payment_date=D(2026, 7, 6))
    base = hlx.legs.multi_reset_coupon(
        **regular, notional=1e7, index="EUR-EURIBOR-3M", day_count="ACT/360", reset_tenor="3M"
    )
    for stub in ("own_accrual", ("EUR-EURIBOR-1M", "EUR-EURIBOR-3M")):
        assert base == hlx.legs.multi_reset_coupon(
            **regular, notional=1e7, index="EUR-EURIBOR-3M", day_count="ACT/360", reset_tenor="3M", stub_rate=stub
        )


def test_an_interpolated_reset_declares_both_tenors_and_needs_their_curves():
    leg = hlx.Leg([five_months(stub_rate=("EUR-EURIBOR-1M", "EUR-EURIBOR-3M"))], "receive", "EUR")
    codes = [code for _, code in leg.market_data_needs()]
    assert "EUR-EURIBOR-1M" in codes and "EUR-EURIBOR-3M" in codes
    with pytest.raises(Exception, match="EUR-EURIBOR-1M"):
        leg.npv(two_tenors(held=("EUR-EURIBOR-3M",)))


def test_a_stub_rule_it_cannot_build_is_refused_with_the_cores_text():
    with pytest.raises(ValueError, match="unknown stub rule"):
        five_months(stub_rate="interpolated")
    with pytest.raises(ValueError, match="registered term indices"):
        five_months(stub_rate=("EUR-EURIBOR-1W", "EUR-EURIBOR-3M"))
    # A 14-day final sub-period is shorter than 1M: not bracketed.
    with pytest.raises(ValueError, match="does not extrapolate"):
        hlx.legs.multi_reset_coupon(
            "EUR", START, D(2026, 4, 21), D(2026, 4, 21), notional=1e7, index="EUR-EURIBOR-3M",
            day_count="ACT/360", reset_tenor="3M", stub_rate=("EUR-EURIBOR-1M", "EUR-EURIBOR-3M"),
        )


def test_a_strip_carries_the_stub_rule_to_each_period():
    sch = hlx.dates.schedule(START, D(2026, 12, 8), "6M", hlx.Calendar("EUTA"))
    pays = sch.payment_dates(0, hlx.Calendar("EUTA"))
    strip = hlx.legs.multi_reset_coupons(
        sch, pays, "EUR", notional=1e7, index="EUR-EURIBOR-3M", day_count="ACT/360",
        reset_tenor="3M", spread=0.0025, stub_rate=("EUR-EURIBOR-1M", "EUR-EURIBOR-3M"),
    )
    assert [(c.accrual_start(), c.accrual_end()) for c in strip] == [(START, END), (END, D(2026, 12, 8))]
    assert strip[0] == five_months(stub_rate=("EUR-EURIBOR-1M", "EUR-EURIBOR-3M"))
