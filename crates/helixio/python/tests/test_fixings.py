"""The fixing key is checked where it is published, and an instrument can be
asked which fixings a valuation will read.

The fixings store is a market binder over the same
namespace as the projection binder, and validates under the same policy — an
unregistered spelling is refused naming the row and the registered set, an
index value publishes without a lookup, FX keys are checked for shape, an
inflation print passes under the market's own key, and caller-defined labels
stay open. The discovery half —
``Instrument.fixings_needed`` reports the past resets in the store's own
spellings, so the typo has nowhere to enter.
"""

import datetime

import pytest

import helixio as hlx

from support import REFERENCE, flat_curve

D = datetime.date
VALUATION = D(2026, 7, 1)
DATES = [D(2028, 1, 1), D(2033, 1, 1)]


# --- the key is checked where it is published --------------------------------


@pytest.mark.parametrize("value", [float("nan"), float("inf"), float("-inf")])
def test_a_print_or_spot_that_is_not_finite_is_refused(value):
    # NaN passes a `<= 0` test, so without this check a feed's NaN tick would
    # price the whole book as NaN with nothing naming the input.
    with pytest.raises(hlx.MarketDataError, match="finite"):
        hlx.MarketContext(REFERENCE).with_fixings([("USD-SOFR", D(2026, 1, 2), value)])
    with pytest.raises(hlx.MarketDataError, match="finite"):
        hlx.MarketContext(REFERENCE).with_fx_rates([("EUR", "USD", value)])


def test_an_unregistered_fixing_key_is_refused_naming_the_row():
    # A case near-miss keys nothing: the store matches literally and every
    # coupon carries the registered casing, so the registry's forgiving
    # lookup must not rescue it.
    with pytest.raises(hlx.MarketDataError) as excinfo:
        hlx.MarketContext(REFERENCE).with_fixings(
            [
                ("USD-SOFR", D(2026, 1, 2), 0.0431),
                ("EUR-EURIBOR-3m", D(2026, 1, 2), 0.0265),
            ]
        )
    message = str(excinfo.value)
    assert "EUR-EURIBOR-3m" in message  # the offending key
    assert "2026-01-02" in message  # and its date: the row, not just the key
    assert "EUR-EURIBOR-3M" in message  # the registered set carries the fix


def test_the_two_binders_refuse_the_same_key_alike():
    # One namespace, one policy: the projection binder and the fixings store
    # refuse the same unregistered spelling, both naming the registered set.
    curve = flat_curve(D(2026, 1, 1), 0.03, DATES)
    with pytest.raises(ValueError, match="registered indices") as projection:
        hlx.MarketContext(REFERENCE).with_projection("SOFR", curve)
    with pytest.raises(hlx.MarketDataError, match="registered indices") as fixings:
        hlx.MarketContext(REFERENCE).with_fixings([("SOFR", D(2026, 1, 2), 0.043)])
    assert "USD-SOFR" in str(projection.value)
    assert "USD-SOFR" in str(fixings.value)


def test_an_index_value_publishes_without_being_registered():
    calendar = hlx.Calendar.from_holidays("FIXMKT", [])
    built = hlx.Index.ibor("MYFIX", "EUR", "3M", "ACT/360", calendar, 2)
    market = hlx.MarketContext(REFERENCE).with_fixings([(built, REFERENCE, 0.031)])
    # Stored under the name a leg on that index would carry.
    assert market.fixings().to_rows() == [(built.code(), REFERENCE, 0.031)]
    assert market.fixing(built.code(), REFERENCE) == 0.031
    # The registry is unchanged: the very same spelling, typed as a string,
    # still refuses — the value was taken at its word, not registered.
    with pytest.raises(hlx.MarketDataError):
        hlx.MarketContext(REFERENCE).with_fixings([(built.code(), REFERENCE, 0.031)])


def test_an_fx_key_is_checked_for_shape_not_membership():
    # FX fixings are a namespace no registry holds: a well-formed FX key is
    # stored, a malformed non-index key is refused.
    market = hlx.MarketContext(REFERENCE).with_fixings([("FX-EURUSD", REFERENCE, 1.10)])
    assert market.fixing("FX-EURUSD", REFERENCE) == 1.10
    for malformed in ["FX-EURUS", "FX-eurusd", "EURUSD"]:
        with pytest.raises(hlx.MarketDataError):
            hlx.MarketContext(REFERENCE).with_fixings([(malformed, REFERENCE, 1.10)])


def test_an_inflation_print_publishes_under_the_markets_own_key():
    # An index level is a fixing the pricers DO read, keyed by the caller's
    # own inflation key — so a key the market pins an inflation curve under
    # passes unchecked, and the same spelling on a bare market refuses.
    levels = [(D(2026 + i, 1, 1), 250.0 * 1.02**i) for i in range(4)]
    curve = hlx.curves.InflationCurve(D(2026, 1, 1), levels)
    pinned = hlx.MarketContext(REFERENCE).with_inflation_curve("USCPI", curve)
    printed = pinned.with_fixings([("USCPI", REFERENCE, 260.0)])
    assert printed.fixing("USCPI", REFERENCE) == 260.0
    with pytest.raises(hlx.MarketDataError):
        hlx.MarketContext(REFERENCE).with_fixings([("USCPI", REFERENCE, 260.0)])


def test_a_bespoke_index_publishes_under_the_projection_it_is_pinned_as():
    # An index bound as a value pins its projection under the code its legs
    # carry, drawn from no registry; a fixing published under that code is
    # what those legs read, so the market that pins it accepts the spelling
    # and a bare market still refuses it.
    index = hlx.Index.ibor(
        "DESK-TERM-3M", "USD", "3M", "ACT/365.FIXED", hlx.Calendar("EVERYDAY"), 2, "Following", False
    )
    curve = flat_curve(D(2026, 1, 1), 0.03, DATES)
    pinned = hlx.MarketContext(REFERENCE).with_projection(index, curve)
    published = pinned.with_fixings([(index.code(), REFERENCE, 0.031)])
    assert published.fixing(index.code(), REFERENCE) == 0.031
    with pytest.raises(hlx.MarketDataError):
        hlx.MarketContext(REFERENCE).with_fixings([(index.code(), REFERENCE, 0.031)])


def test_caller_defined_labels_stay_unchecked():
    # Repo keys, security spreads, credit entities and watch labels are drawn
    # from no registry: open namespaces, deliberately.
    curve = flat_curve(D(2026, 1, 1), 0.03, DATES)
    survival = hlx.curves.SurvivalCurve.flat_hazard(D(2026, 1, 1), 0.02)
    market = (
        hlx.MarketContext(REFERENCE)
        .with_repo_curve("DESK-REPO", curve)
        .with_security_spread("MY-BOND-42", hlx.curves.SpreadCurve.flat(D(2026, 1, 1), 0.004))
        .with_credit_curve("ACME/SeniorUnSec/XR14/USD", survival, 0.4)
        .with_pinned_input("house-parameter", 1.25)
    )
    assert market.pinned_input("house-parameter") == 1.25


# --- the discovery half: fixings_needed --------------------------------------


def part_way_swap() -> hlx.Instrument:
    """A two-year quarterly swap, part-way through at VALUATION."""
    return hlx.products.vanilla_swap(
        "EUR", D(2026, 1, 15), D(2028, 1, 15), fixed_rate=0.03, index="EUR-EURIBOR-3M", notional=1_000_000.0, side="receiver"
    )


def test_a_part_way_swap_reports_exactly_its_past_resets():
    swap = part_way_swap()
    reported = swap.fixings_needed(VALUATION)
    # Cross-checked against the instrument's own compiled legs: exactly the
    # resets before the stated date of coupons not yet paid — the ones a
    # valuation refuses without — and none on or after it, none of a coupon
    # already paid.
    expected = set()
    for leg in swap.legs():
        for coupon in leg.coupons():
            reset = coupon.fixing_date()
            if reset is not None and reset < VALUATION and coupon.payment_date() > VALUATION:
                expected.add(("EUR-EURIBOR-3M", reset))
    assert set(reported) == expected
    assert expected  # the valuation is mid-swap, so resets have passed
    # The January coupon paid in April: its reset is not read, so not needed.
    assert all(reset >= D(2026, 4, 1) for _, reset in reported)
    # A valuation before the first reset reports none — and does not refuse.
    assert swap.fixings_needed(D(2026, 1, 1)) == []


def test_a_market_built_from_the_report_values_without_a_gap():
    swap = part_way_swap()
    reported = swap.fixings_needed(VALUATION)
    assert reported
    curve = flat_curve(VALUATION, 0.03, DATES)
    # Every reported key is accepted by the checked binder without refusal —
    # the spellings are the canonical store keys, so nothing is retyped.
    market = (
        hlx.MarketContext(datetime.date(2026, 7, 1))
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-3M", curve)
        .with_fixings([(index, date, 0.03) for index, date in reported])
    )
    # And a market holding exactly the reported fixings values the
    # instrument with no missing-fixing error.
    assert isinstance(swap.npv(market), float)


def test_an_overnight_strip_reports_each_started_day():
    swap = hlx.products.vanilla_swap(
        "USD", D(2026, 6, 1), D(2027, 6, 1), fixed_rate=0.03, index="USD-SOFR", notional=1_000_000.0, side="receiver"
    )
    asof = D(2026, 6, 15)
    reported = swap.fixings_needed(asof)
    assert reported
    assert all(index == "USD-SOFR" for index, _ in reported)
    assert all(date < asof for _, date in reported)
    curve = flat_curve(asof, 0.03, [D(2027, 6, 1), D(2028, 6, 1)])
    market = (
        hlx.MarketContext(datetime.date(2026, 6, 15))
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
        .with_fixings([(index, date, 0.03) for index, date in reported])
    )
    assert isinstance(swap.npv(market), float)


def test_a_fixed_instrument_reports_nothing():
    forward = hlx.products.fx_forward("EUR", "USD", base_amount=1_000_000.0, contract_rate=1.10, value_date=D(2026, 7, 1))
    assert forward.fixings_needed(VALUATION) == []


# --- a reset dated today ------------------------------------------------------


def test_an_ois_starting_today_prices_before_todays_print_is_out():
    # The overnight print for today is published tomorrow: a spot-starting
    # OIS priced today projects that day rather than refusing, and reading
    # the print once it is out moves the value.
    today = D(2026, 6, 15)
    swap = hlx.products.vanilla_swap(
        "USD", today, D(2027, 6, 15), fixed_rate=0.03, index="USD-SOFR", notional=1_000_000.0, side="receiver"
    )
    curve = flat_curve(today, 0.03, [D(2027, 6, 15), D(2028, 6, 15)])
    market = (
        hlx.MarketContext(today)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
    )
    projected = swap.npv(market.with_fixings([]))
    printed = swap.npv(market.with_fixings([("USD-SOFR", today, 0.25)]))
    assert projected != printed
    # The report does not name today's reset: nothing refuses without it. A
    # swap whose first reset is dated today needs no fixing at all.
    assert swap.fixings_needed(today) == []
    # A day later it is history, and an empty store refuses.
    later = D(2026, 6, 16)
    curve_later = flat_curve(later, 0.03, [D(2027, 6, 15), D(2028, 6, 15)])
    stale = (
        hlx.MarketContext(later)
        .with_discount("USD", curve_later)
        .with_projection("USD-SOFR", curve_later)
        .with_fixings([])
    )
    with pytest.raises(hlx.PricingError, match="USD-SOFR on 2026-06-15"):
        swap.npv(stale)


def test_a_swap_whose_resets_are_all_ahead_reports_nothing():
    # A reset a week after the valuation date is projected off the curve; the
    # report lists only what a store must hold, so it is empty.
    swap = hlx.products.vanilla_swap(
        "USD", D(2026, 6, 22), D(2027, 6, 22), fixed_rate=0.03, index="USD-SOFR", notional=1_000_000.0, side="receiver"
    )
    assert swap.fixings_needed(D(2026, 6, 15)) == []


def test_a_sofr_swap_started_this_week_reports_each_day_but_today():
    # Traded the previous Thursday, effective Monday 28 September 2026, marked
    # at the Thursday 1 October close: the 1 October print comes out the next
    # morning, so the desk needs exactly three prints.
    swap = hlx.products.vanilla_swap(
        "USD", D(2026, 9, 28), D(2031, 9, 28), fixed_rate=0.0466, index="USD-SOFR", notional=50_000_000.0, side="receiver"
    )
    asof = D(2026, 10, 1)
    assert swap.fixings_needed(asof) == [
        ("USD-SOFR", D(2026, 9, 28)),
        ("USD-SOFR", D(2026, 9, 29)),
        ("USD-SOFR", D(2026, 9, 30)),
    ]
    curve = flat_curve(asof, 0.039, [D(2031, 10, 1), D(2036, 10, 1)])
    market = (
        hlx.MarketContext(asof)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
        .with_fixings([(index, date, 0.039) for index, date in swap.fixings_needed(asof)])
    )
    assert isinstance(swap.npv(market), float)
    # Without them the valuation refuses, naming the first day it lacks.
    unprinted = hlx.MarketContext(asof).with_discount("USD", curve).with_projection("USD-SOFR", curve)
    with pytest.raises(hlx.PricingError, match="USD-SOFR on 2026-09-28"):
        swap.npv(unprinted)


def test_a_zero_coupon_swap_keeps_every_past_reset_until_it_pays():
    # A compounding zero-coupon leg pays once, at maturity, the growth of every
    # reset: two years in, every reset behind the valuation date is still read,
    # and the day after the payment none is.
    zcs = hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(effective=D(2024, 1, 15), maturity=D(2029, 1, 15), notional=1_000_000.0, fixed_rate=0.03
, side="payer"    )
    past = {
        ("EUR-EURIBOR-3M", coupon.fixing_date())
        for leg in zcs.legs()
        for coupon in leg.coupons()
        if coupon.fixing_date() is not None and coupon.fixing_date() < VALUATION
    }
    assert len(past) >= 9
    assert set(zcs.fixings_needed(VALUATION)) == past
    assert zcs.fixings_needed(D(2029, 1, 22)) == []
