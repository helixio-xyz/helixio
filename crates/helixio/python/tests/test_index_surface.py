"""The index a Python caller holds, and the boundary it deliberately stops at.

Three properties carry this module.

**Reproduction.** The rate an index forecasts equals the rate a priced
instrument already reports for the coupon fixing on that date. The engine
computes that number through a path that never calls ``forecast``, so agreement
is evidence rather than tautology. Presence was never the check: with the
reproduction tests deleted, every name below still imports and still answers —
which is exactly why deleting them would not be caught by anything else here.

**Construction without mutation.** A caller may build a calendar and an index
for a market the registry does not carry. Neither registers anything, and the
tests assert the registry is unchanged afterwards rather than trusting the
docstring that says so.

**A pinned boundary.** A constructed index reaches a market and a curve query
and stops there: no product constructor takes one. That refusal is asserted, so
a later change that opens the pricing path fails here rather than passing
silently.
"""

from __future__ import annotations

import datetime as dt
import math

import pytest

import helixio as hlx

from support import REFERENCE

ASOF = dt.date(2026, 1, 30)
NOTIONAL = 10_000_000.0


def sloped_curve() -> hlx.curves.DiscountCurve:
    """A curve with shape. Flat, a wrong window still lands on the right rate."""
    pillars = []
    for days in (1, 30, 91, 182, 365, 730, 1825, 3650):
        t = days / 365.0
        zero = 0.03 + 0.02 * (1.0 - math.exp(-t / 3.0))
        pillars.append((ASOF + dt.timedelta(days=days), math.exp(-zero * t)))
    return hlx.curves.DiscountCurve(ASOF, pillars)


# --- the index answers for its conventions ------------------------------------


def test_an_index_reports_what_it_resolved():
    index = hlx.Index("EUR-EURIBOR-3M")
    assert index.kind() == hlx.IndexKind.Ibor
    assert index.name() == "EURIBOR"
    assert index.code() == "EUR-EURIBOR-3M"
    assert index.currency() == "EUR"
    assert str(index.tenor()) == "3M"
    assert index.day_count().code() == "ACT/360"
    assert index.fixing_lag_days() == 2
    assert isinstance(index.end_of_month(), bool)


def test_an_index_resolves_by_code_and_by_display_name():
    by_code = hlx.Index("EUR-EURIBOR-3M")
    by_name = hlx.Index("EURIBOR")
    # The display name is shared by every EURIBOR tenor, so it resolves to one of
    # them rather than failing — and reports which.
    assert by_name.name() == by_code.name()
    assert by_name.code().startswith("EUR-EURIBOR-")
    # Case does not matter to either.
    assert hlx.Index("eur-euribor-3m").code() == by_code.code()


def test_the_fixing_calendar_is_the_calendar_class():
    """The two surfaces compose rather than each carrying its own spelling."""
    index = hlx.Index("EUR-EURIBOR-3M")
    calendar = index.fixing_calendar()
    assert isinstance(calendar, hlx.Calendar)
    # And it is the engine's own calendar: its business days are EUTA's.
    assert calendar.is_business_day(dt.date(2026, 6, 1))
    assert not calendar.is_business_day(dt.date(2026, 6, 6))


def test_the_registered_set_is_enumerable():
    """The set an unknown-code error names is obtainable through `codes`."""
    codes = hlx.Index.codes()
    assert len(codes) > 20
    kinds = {kind for kind, _, _ in codes}
    assert {hlx.IndexKind.Ibor, hlx.IndexKind.Overnight, hlx.IndexKind.Price} <= kinds
    # The middle column is the display name a caller can match on, not the Rust
    # accessor identifier the core's own table carries there.
    for kind, name, code in codes:
        assert hlx.Index(code).name() == name, code


def test_an_accessor_a_kind_does_not_carry_names_the_kind():
    price = next(hlx.Index(c) for k, _, c in hlx.Index.codes() if k == hlx.IndexKind.Price)
    with pytest.raises(ValueError) as excinfo:
        price.tenor()
    assert "price index" in str(excinfo.value)
    assert "tenor" in str(excinfo.value)
    # A price index does carry its own conventions.
    assert price.region()
    assert price.observation_lag_months() >= 0


def test_an_unknown_index_names_the_registered_set():
    with pytest.raises(Exception) as excinfo:
        hlx.Index("EUR-NOTANINDEX-3M")
    message = str(excinfo.value)
    assert "EUR-NOTANINDEX-3M" in message
    assert "EUR-EURIBOR-3M" in message


# --- the reproduction gate ----------------------------------------------------


def test_the_forecast_reproduces_the_rate_a_priced_swap_reports():
    """**The gate.** Presence proves nothing; recomputing the engine's own number does."""
    curve = sloped_curve()
    market = (
        hlx.MarketContext(ASOF)
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-3M", curve)
        .with_fixings([("EUR-EURIBOR-3M", hlx.Index("EUR-EURIBOR-3M").fixing_date(ASOF), 0.0325)])
    )
    swap = hlx.templates.get("EUR-EURIBOR-3M-IRS").vanilla_swap(
        effective=ASOF, termination=dt.date(2029, 1, 30), fixed_rate=0.035, notional=NOTIONAL, side="payer"
    )
    records = swap.cashflow_records(market)
    index = hlx.Index("EUR-EURIBOR-3M")

    checked = 0
    for kind, fixing_date, start, rate in zip(
        records["kind"], records["fixing_date"], records["accrual_start"], records["rate"]
    ):
        if kind != "Ibor" or fixing_date is None:
            continue
        # A reset on or before the valuation date came from the fixing store,
        # not the curve.
        if fixing_date <= ASOF:
            continue
        # The row fixes on the index's lag, and the forecast takes the window's start.
        assert index.fixing_date(start) == fixing_date
        assert index.forecast(curve, start) == pytest.approx(rate, abs=1e-12)
        checked += 1
    assert checked >= 10, f"the loop must actually check rows, saw {checked}"


def test_the_forecast_is_not_the_curves_forward_rate():
    """EURIBOR is simple on ACT/360; the curve's forward is continuous on ACT/365.

    The likeliest wrong implementation of ``forecast`` is a call to
    ``forward_rate``, and it would satisfy every presence check here.
    """
    curve = sloped_curve()
    index = hlx.Index("EUR-EURIBOR-3M")
    for days in (91, 365, 730):
        start = ASOF + dt.timedelta(days=days)
        end = index.maturity_date(start)
        assert index.forecast(curve, start) != pytest.approx(
            curve.forward_rate(start, end), abs=1e-6
        )


def test_a_price_or_fx_index_refuses_to_forecast():
    curve = sloped_curve()
    day = ASOF + dt.timedelta(days=90)
    for kind, seam in (("Price", "inflation curve"), ("Fx", "covered interest parity")):
        codes = [c for k, _, c in hlx.Index.codes() if k == hlx.IndexKind.parse(kind)]
        if not codes:
            continue
        with pytest.raises(Exception) as excinfo:
            hlx.Index(codes[0]).forecast(curve, day)
        assert seam in str(excinfo.value)


# --- construction, and what it does not do ------------------------------------


def test_a_calendar_is_built_from_a_holiday_set_and_changes_nothing_else():
    before = hlx.Calendar("GBLO").holidays(dt.date(2026, 1, 1), dt.date(2026, 12, 31))
    built = hlx.Calendar.from_holidays("MYMKT", [dt.date(2026, 3, 17)])
    assert built.is_holiday(dt.date(2026, 3, 17))
    assert not built.is_business_day(dt.date(2026, 3, 17))
    # Weekends still apply by default.
    assert not built.is_business_day(dt.date(2026, 3, 21))
    # And the registry resolves exactly what it did before.
    after = hlx.Calendar("GBLO").holidays(dt.date(2026, 1, 1), dt.date(2026, 12, 31))
    assert before == after


def test_a_built_calendar_may_not_impersonate_a_registered_centre():
    """The no-divergence guarantee, kept by a narrower rule than refusing outright."""
    with pytest.raises(ValueError) as excinfo:
        hlx.Calendar.from_holidays("GBLO", [dt.date(2026, 3, 17)])
    assert "GBLO" in str(excinfo.value)


def test_a_calendar_carries_no_holiday_mutation():
    """In-place amendment stays refused, and `amended` is not a way around it.

    `amended` takes a holiday delta, so the obvious misreading is that it
    amends in place. It does not: `amended` returns a NEW
    calendar and leaves the receiver's classification untouched. Deriving is
    not amending, and this test states which one is which.
    """
    built = hlx.Calendar.from_holidays("MYMKT", [])
    for forbidden in ("add_holiday", "remove_holiday", "set_holidays"):
        assert not hasattr(built, forbidden)
        assert not hasattr(hlx.Calendar("GBLO"), forbidden)

    # The derivation returns a new object; the receiver is unmoved.
    gblo = hlx.Calendar("GBLO")
    workday = dt.date(2026, 6, 2)
    assert gblo.is_business_day(workday)
    derived = gblo.amended(closing=[workday])
    assert derived is not gblo
    assert not derived.is_business_day(workday)
    assert gblo.is_business_day(workday), "the receiver must not have been amended"


def test_an_index_is_built_and_registers_nothing():
    before = hlx.Index.codes()
    calendar = hlx.Calendar.from_holidays("MYMKT", [dt.date(2026, 3, 17)])
    built = hlx.Index.ibor("MYIBOR", "EUR", "3M", "ACT/360", calendar, 2)

    assert built.kind() == hlx.IndexKind.Ibor
    assert built.day_count().code() == "ACT/360"
    assert built.code() == "EUR-MYIBOR-3M"
    # Nothing was registered: the set is unchanged and the code does not resolve.
    assert hlx.Index.codes() == before
    with pytest.raises(Exception):
        hlx.Index("EUR-MYIBOR-3M")


def test_a_built_index_forecasts_under_its_own_day_count():
    curve = sloped_curve()
    calendar = hlx.Calendar("EUTA")
    act360 = hlx.Index.ibor("A", "EUR", "3M", "ACT/360", calendar, 2)
    act365 = hlx.Index.ibor("A", "EUR", "3M", "ACT/365.FIXED", calendar, 2)
    start = ASOF + dt.timedelta(days=180)
    a, b = act360.forecast(curve, start), act365.forecast(curve, start)
    assert a != pytest.approx(b, abs=1e-6)
    # ACT/360 divides by the larger year fraction, so it quotes the lower rate.
    assert a < b


def test_a_built_index_is_pinnable_without_being_registered():
    curve = sloped_curve()
    calendar = hlx.Calendar.from_holidays("MYMKT", [])
    built = hlx.Index.ibor("MYIBOR", "EUR", "3M", "ACT/360", calendar, 2)
    market = hlx.MarketContext(ASOF).with_discount("EUR", curve).with_projection(built, curve)
    assert market is not None
    # A typed string naming nothing is still refused, naming the registered set.
    with pytest.raises(Exception) as excinfo:
        hlx.MarketContext(REFERENCE).with_projection("EUR-MYIBOR-3M", curve)
    assert "EUR-MYIBOR-3M" in str(excinfo.value)


# --- the pinned boundary ------------------------------------------------------


def test_a_built_index_does_not_reach_a_product_constructor():
    """**A declared boundary, not an omission.**

    Every product constructor resolves its index by naming a registry code. A
    constructor that accepts a built index fails this test, so opening that
    path is a deliberate decision rather than drift.
    """
    calendar = hlx.Calendar.from_holidays("MYMKT", [])
    hlx.Index.ibor("MYIBOR", "EUR", "3M", "ACT/360", calendar, 2)
    with pytest.raises(Exception) as excinfo:
        hlx.products.vanilla_swap(
            "EUR", ASOF, dt.date(2029, 1, 30), fixed_rate=0.035, index="EUR-MYIBOR-3M", notional=NOTIONAL, side="receiver"
        )
    message = str(excinfo.value)
    assert "EUR-MYIBOR-3M" in message
    assert "EUR-EURIBOR-3M" in message, "the refusal must name the registered set"


# --- the fixing store reads back ----------------------------------------------


def test_a_pinned_fixing_reads_back_under_the_key_it_was_pinned_under():
    """The store keys by the string it was given, and so does the pricer.

    There is no folding of a code onto a display name anywhere in the engine —
    a coupon carries the index string its leg was built from, and the store is
    keyed by that literally. Reading under a *different* spelling would hand back
    a number the pricer could not find, so this reads what it wrote — and a
    spelling no coupon carries is now refused where it is published, rather
    than stored as a key nothing would ever read.
    """
    market = hlx.MarketContext(ASOF).with_fixings([("USD-SOFR", ASOF, 0.0430)])
    assert market.fixing("USD-SOFR", ASOF) == pytest.approx(0.0430)
    assert market.try_fixing("SOFR", ASOF) is None

    with pytest.raises(hlx.MarketDataError, match="registered indices"):
        hlx.MarketContext(ASOF).with_fixings([("SOFR", ASOF, 0.0430)])


def test_the_observations_round_trip():
    """What `fixings` returns is what `with_fixings` takes — on a market as of
    the prints' date, which has seen them all."""
    observations = [
        ("USD-SOFR", ASOF, 0.0430),
        ("USD-SOFR", ASOF - dt.timedelta(days=1), 0.0428),
        ("EUR-EURIBOR-3M", ASOF, 0.0325),
    ]
    market = hlx.MarketContext(ASOF).with_fixings(observations)
    read_back = market.fixings().to_rows()
    assert len(read_back) == len(observations)

    again = hlx.MarketContext(ASOF).with_fixings(read_back)
    assert again.fixings().to_rows() == read_back
    for index, date, value in observations:
        assert again.fixing(index, date) == pytest.approx(value)


def test_an_empty_store_is_not_an_absent_one():
    """Empty is not absent: a market with no observations reports each as missing
    rather than being unable to tell the two apart."""
    market = hlx.MarketContext(REFERENCE)
    assert market.fixings().to_rows() == []
    assert market.try_fixing("USD-SOFR", ASOF) is None


# --- two things called a fixing date ------------------------------------------


def test_the_reported_fixing_date_is_the_publication_date_and_the_window_starts_at_the_accrual():
    """**A naming hazard, pinned.**

    The ``fixing_date`` column of a cashflow record holds the date the rate is
    *published* — the accrual start stepped back by the index's lag, which is
    what ``Index.fixing_date`` returns for that start and what the fixing store
    is keyed by. The window the rate is projected over still starts at the
    accrual start, which is why ``Index.forecast`` takes the window start and
    applies no lag: passing it the publication date would land the window
    late. Swept across the registry so an index whose lag changes cannot drift.
    """
    curve = sloped_curve()
    swept = 0
    for kind, _, code in hlx.Index.codes():
        if kind != hlx.IndexKind.Ibor:
            continue
        index = hlx.Index(code)
        lag = index.fixing_lag_days()
        if lag == 0:
            continue
        currency = index.currency()
        market = (
            hlx.MarketContext(ASOF)
            .with_discount(currency, curve)
            .with_projection(code, curve)
            # Spot lags differ by market, so the first reset may fall a day or
            # two before the valuation date. Publish a short window rather than
            # guessing which day each index needs.
            .with_fixings(
                [(code, ASOF - dt.timedelta(days=n), 0.03) for n in range(8)]
            )
        )
        try:
            swap = hlx.products.vanilla_swap(
                currency, ASOF, dt.date(2028, 1, 30), fixed_rate=0.035, index=code, notional=NOTIONAL, side="receiver"
            )
        except Exception:
            # Not every registered index has a swap template — the refusal names
            # the index registry, but the constraint is the template one.
            continue
        records = swap.cashflow_records(market)
        calendar = index.fixing_calendar()

        rows = 0
        for row_kind, accrual_start, fixing_date in zip(
            records["kind"], records["accrual_start"], records["fixing_date"]
        ):
            if row_kind != "Ibor" or fixing_date is None:
                continue
            # What the record reports is the publication date — the index's
            # fixing date for the accrual start — which is strictly earlier by
            # the lag in good business days; the window starts at the accrual.
            published = index.fixing_date(accrual_start)
            assert fixing_date == published, code
            assert published < accrual_start, code
            assert calendar.business_days_between(published, accrual_start) == lag, code
            rows += 1
        assert rows > 0, code
        swept += 1
    assert swept >= 3, f"the sweep must cover several indices, saw {swept}"


def test_a_term_swap_fixes_on_the_index_lag_and_reprices_the_reference_build():
    """A swap's term coupons fix two business days before
    they accrue, on the same day the note's do, and the indexed-coupon par
    rate this test pins for a 1Y-forward 5Y EUR swap on 6M Euribor is
    reproduced to round-off."""
    index = hlx.Index("EUR-EURIBOR-6M")
    zeros = [(dt.date(2027, 1, 1), 0.0280), (dt.date(2031, 1, 1), 0.0310), (dt.date(2036, 1, 1), 0.0330), (dt.date(2041, 1, 1), 0.0340)]
    valuation = dt.date(2026, 1, 1)
    curve = hlx.curves.DiscountCurve(valuation, [(d, math.exp(-z * (d - valuation).days / 365.0)) for d, z in zeros])
    market = hlx.MarketContext(valuation).with_discount("EUR", curve).with_projection("EUR-EURIBOR-6M", curve)
    swap = hlx.products.vanilla_swap("EUR", dt.date(2027, 1, 5), dt.date(2032, 1, 5), fixed_rate=0.03, index="EUR-EURIBOR-6M", notional=1e7, side="payer")
    assert abs(swap.par_rate(market) - 0.032_913_746_579_125_72) < 1e-14
    assert abs(swap.npv(market) - 128_790.005_580_661_59) < 1e-6
    rows = swap.cashflow_records(market)
    first = next(i for i, k in enumerate(rows["kind"]) if k == "Ibor")
    assert rows["fixing_date"][first] == index.fixing_date(rows["accrual_start"][first]) == dt.date(2026, 12, 31)
    note = hlx.products.floating_rate_note("EUR-EURIBOR-6M", dt.date(2027, 1, 5), dt.date(2032, 1, 5), quoted_margin=0.0, face=1e7)
    assert note.legs()[0].coupons()[0].fixing_date() == dt.date(2026, 12, 31)
    # A seasoned swap reads its realised reset on the publication date.
    seasoned = hlx.products.vanilla_swap("EUR", dt.date(2025, 12, 5), dt.date(2030, 12, 5), fixed_rate=0.03, index="EUR-EURIBOR-6M", notional=1e7, side="payer")
    published = index.fixing_date(dt.date(2025, 12, 5))
    assert seasoned.fixings_needed(valuation) == [("EUR-EURIBOR-6M", published)]
    with_reset = market.with_fixings([("EUR-EURIBOR-6M", published, 0.031)])
    assert math.isfinite(seasoned.npv(with_reset))
    with pytest.raises(hlx.PricingError):
        seasoned.npv(market)
