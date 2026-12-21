"""A structured note from Python.

A note pays any composed coupon leg and redeems
its face. A note on a floating strip is worth its coupons plus the face; a
collar on the coupons moves it as it moves the leg; a paid leg is refused.
The issuer's marks: a security spread on the discounting, the issuer's
credit, and the z-spread that inverts a pinned spread.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

D = datetime.date
VALUATION = D(2026, 1, 2)
FACE = 1_000_000.0


def market() -> hlx.MarketContext:
    pillars = [D(2027, 1, 4), D(2032, 1, 6)]
    grid = [[0.0080] * 2 for _ in range(2)]
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", flat_curve(VALUATION, 0.024, pillars))
        .with_projection("EUR-EURIBOR-6M", flat_curve(VALUATION, 0.028, pillars))
        .with_cap_vols("EUR", hlx.vols.RateVolSurface([0.25, 5.0], [0.25, 1.0], grid, "normal"))
    )


SCHEDULE = hlx.dates.Schedule.from_dates([D(2026, 7, 6), D(2027, 1, 6), D(2027, 7, 6), D(2028, 1, 6)])
ENDS = [end for _, end in SCHEDULE.periods()]


def leg() -> hlx.Leg:
    strip = hlx.legs.ibor_coupons(SCHEDULE, ENDS, "EUR", notional=FACE, index="EUR-EURIBOR-6M", day_count="ACT/360")
    return hlx.Leg(strip, "receive", "EUR")


def test_a_note_is_its_coupons_and_its_face():
    m = market()
    note = hlx.products.structured_note(leg(), face=FACE)
    assert note.product().code() == "StructuredNote"
    kinds = note.cashflow_records(m)["kind"]
    assert kinds.count("Redemption") == 1
    df = m.curve("discount(EUR)").discount(ENDS[-1])
    assert note.npv(m) == pytest.approx(leg().npv(m) + FACE * df, rel=1e-12)
    assert hlx.bonds.note_dirty_price(note, m) == pytest.approx(note.npv(m) / FACE * 100.0, rel=1e-14)


def test_a_capped_note_is_worth_less_and_declares_the_cap_vols():
    m = market()
    capped = hlx.products.structured_note(leg().with_collar(cap=0.029), face=FACE)
    assert ("cap_vol", "EUR") in capped.market_data_needs()
    assert capped.npv(m) < hlx.products.structured_note(leg(), face=FACE).npv(m)


def test_a_paid_leg_or_no_face_is_refused():
    with pytest.raises(ValueError, match="receives its coupons"):
        hlx.products.structured_note(hlx.Leg(leg().coupons(), "pay", "EUR"), face=FACE)
    with pytest.raises(ValueError, match="face must be positive"):
        hlx.products.structured_note(leg(), face=0.0)


def test_a_security_spread_marks_the_discounting():
    m = market().with_security_spread("NOTE", hlx.curves.SpreadCurve.flat(VALUATION, 0.01))
    plain = hlx.products.structured_note(leg(), face=FACE)
    marked = hlx.products.structured_note(leg(), face=FACE, security_spread="NOTE")
    assert ("security_spread", "NOTE") in marked.market_data_needs()
    rows, marked_rows = plain.cashflow_records(m), marked.cashflow_records(m)
    assert rows["amount"] == marked_rows["amount"]
    assert marked.npv(m) == pytest.approx(sum(marked_rows["pv"]), rel=1e-12)
    assert marked.npv(m) < plain.npv(m)


def test_the_z_spread_inverts_its_pin():
    note = hlx.products.structured_note(leg(), face=FACE)
    z = hlx.bonds.note_z_spread(note, market(), 97.0)
    pinned = market().with_security_spread("NOTE", hlx.curves.SpreadCurve.flat(VALUATION, z))
    marked = hlx.products.structured_note(leg(), face=FACE, security_spread="NOTE")
    assert hlx.bonds.note_dirty_price(marked, pinned) == pytest.approx(97.0, abs=1e-8)


def test_an_issuer_tagged_note_is_survival_weighted():
    def m(hazard):
        return market().with_credit_curve("ACME/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(VALUATION, hazard), 0.4)

    plain = hlx.products.structured_note(leg(), face=FACE)
    tagged = hlx.products.structured_note(leg(), face=FACE, issuer="ACME/SeniorUnSec/XR14/USD")
    assert tagged.npv(m(0.0)) == pytest.approx(plain.npv(m(0.0)), rel=1e-12)
    assert tagged.npv(m(0.03)) < plain.npv(m(0.03))
