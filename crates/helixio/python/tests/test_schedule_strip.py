"""A schedule reaches a valued leg with no date written down in between.

Without a strip, the `Schedule` that `hlx.dates.schedule(...)` produces can
only be read back through `.dates()` and handed date-by-date to
`fixed_rate_coupon`, so a loan's caller writes the accrual dates down rather
than passing `3m` and a calendar. A
strip is the smallest edge that closes that without inventing a leg-shaped
product the library does not otherwise have.
"""

import datetime

import pytest

import helixio as hlx

EFFECTIVE = datetime.date(2026, 1, 15)
TERMINATION = datetime.date(2028, 1, 15)


def _schedule():
    return hlx.dates.schedule(EFFECTIVE, TERMINATION, "6M", hlx.Calendar("EUTA"))


def _pays(sch):
    return sch.payment_dates(2, hlx.Calendar("EUTA"))


def test_a_strip_equals_the_coupons_enumerated_by_hand():
    """One for one against the loop a caller would write by hand."""
    sch = _schedule()
    pays = _pays(sch)
    strip = hlx.legs.fixed_rate_coupons(sch, pays, "EUR", notional=1_000_000.0, fixed_rate=0.03, day_count="30E/360")

    by_hand = [
        hlx.legs.fixed_rate_coupon("EUR", start, end, pay, notional=1_000_000.0, fixed_rate=0.03, day_count="30E/360")
        for (start, end), pay in zip(sch.periods(), pays)
    ]

    assert len(strip) == len(by_hand) == len(sch.periods())
    for got, want in zip(strip, by_hand):
        assert got.accrual_start() == want.accrual_start()
        assert got.accrual_end() == want.accrual_end()
        assert got.payment_date() == want.payment_date()
        assert got.year_fraction() == want.year_fraction()
        assert got.kind() == want.kind()


def test_a_schedule_reaches_a_valued_leg_with_no_date_written_down():
    """The whole point: dates are generated, never typed in by hand."""
    sch = _schedule()
    leg = hlx.Leg(
        hlx.legs.fixed_rate_coupons(sch, _pays(sch), "EUR", notional=1_000_000.0, fixed_rate=0.03, day_count="30E/360"),
        "receive",
        "EUR",
    )
    assert len(leg.coupons()) == len(sch.periods())
    assert leg.currency() == "EUR"
    # A multi-coupon leg sums; only an accumulation with one payment date
    # reports one, so `pays()` is None here and that is the right answer.
    assert leg.accumulation() == "per_coupon"
    assert leg.pays() is None
    # The coupons are in payment order, which is what a leg promises.
    dates = [c.payment_date() for c in leg.coupons()]
    assert dates == sorted(dates)


def test_the_strips_are_one_per_coupon_kind():
    """Derived from the closed set, not from a list written here.

    `AnyCoupon` holds five kinds; redemption is a single flow with no
    schedule, so four of the five take a strip and the fifth says why not.
    """
    sch = _schedule()
    pays = _pays(sch)
    built = {
        "Fixed": hlx.legs.fixed_rate_coupons(sch, pays, "EUR", notional=1e6, fixed_rate=0.03, day_count="30E/360"),
        "Ibor": hlx.legs.ibor_coupons(sch, pays, "EUR", notional=1e6, index="EUR-EURIBOR-3M", day_count="ACT/360"),
        "Overnight": hlx.legs.overnight_coupons(
            sch, pays, "EUR", notional=1e6, index="EUR-ESTR", day_count="ACT/360", calendar="EUTA", index_day_count="ACT/360"),
        "MultiReset": hlx.legs.multi_reset_coupons(
            sch, pays, "EUR", notional=1e6, index="EUR-EURIBOR-3M", day_count="ACT/360", reset_tenor="3M"),
    }
    for kind, strip in built.items():
        assert {c.kind() for c in strip} == {kind}, kind
        assert len(strip) == len(sch.periods())

    # The fourth kind is a single flow, so it has no schedule to strip over.
    assert hlx.legs.redemption("EUR", TERMINATION, amount=1e6).kind() == "Redemption"


def test_a_missing_payment_date_is_refused_naming_both_counts():
    """Refused, not defaulted to the accrual ends.

    A schedule does not carry payment dates — `payment_dates` computes them from a lag,
    a calendar and a convention, which are terms of the leg rather than of the
    schedule. Defaulting would silently price a leg the caller did not describe.
    """
    sch = _schedule()
    with pytest.raises(ValueError) as caught:
        hlx.legs.fixed_rate_coupons(sch, _pays(sch)[:-1], "EUR", notional=1e6, fixed_rate=0.03, day_count="30E/360")
    message = str(caught.value)
    assert str(len(sch.periods())) in message, message
    assert "payment date" in message, message


def test_a_strip_takes_a_day_count_value_too():
    """The strips are ordinary entry points: both forms, like the sixteen."""
    sch = _schedule()
    pays = _pays(sch)
    by_spelling = hlx.legs.fixed_rate_coupons(sch, pays, "EUR", notional=1e6, fixed_rate=0.03, day_count="30E/360")
    by_value = hlx.legs.fixed_rate_coupons(
        sch, pays, "EUR", notional=1e6, fixed_rate=0.03, day_count=hlx.dates.DayCountFraction("30E/360"))
    assert [c.year_fraction() for c in by_spelling] == [c.year_fraction() for c in by_value]
