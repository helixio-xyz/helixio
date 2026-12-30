"""Impact prices and perpetual marks. Expected figures are worked by hand in the
comments. Books, prices and reference marks are synthetic."""

import datetime as dt

import pytest

from helixio import risk

T0 = dt.datetime(2026, 12, 30, tzinfo=dt.timezone.utc)


def at(minutes: int) -> dt.datetime:
    return T0 + dt.timedelta(minutes=minutes)


def book() -> risk.OrderBook:
    return risk.OrderBook(
        T0,
        [risk.BookLevel(99.0, 3.0), risk.BookLevel(100.0, 2.0)],
        [risk.BookLevel(102.0, 4.0), risk.BookLevel(101.0, 1.0)],
    )


def profile() -> risk.MarkProfile:
    return risk.MarkProfile(
        perp_price="mid", window=dt.timedelta(minutes=30), lower_ratio=0.94, upper_ratio=1.06
    )


def test_contracts_fill_the_best_levels_first():
    # Bids: 2 at 100 and 1 at 99 = 299 over 3. Asks: 1 at 101 and 2 at 102 = 305 over 3.
    prices = risk.impact_prices(book(), risk.ImpactNotional.contracts(3.0))
    assert prices.impact_bid == pytest.approx(299 / 3)
    assert prices.impact_ask == pytest.approx(305 / 3)


def test_a_short_side_is_refused_with_what_it_holds():
    # The bids hold 2 + 3 = 5 contracts.
    with pytest.raises(ValueError, match="the bid side holds 5 contracts, short of the 10"):
        risk.impact_prices(book(), risk.ImpactNotional.contracts(10.0))


def test_mark_is_spot_plus_time_weighted_premium_over_uneven_intervals():
    # Premium +1 for 10 minutes, +0.5 for 15, +3 for 5: 32.5 over 30 minutes.
    series = [
        risk.MarkObservation(at(0), 101.0, 100.0),
        risk.MarkObservation(at(10), 100.5, 100.0),
        risk.MarkObservation(at(25), 103.0, 100.0),
    ]
    mark = risk.reconstruct_mark(series, at(30), profile())
    assert mark.premium == pytest.approx(32.5 / 30)
    assert mark.mark == pytest.approx(100 + 32.5 / 30)
    assert mark.clamp is None


def test_both_band_edges_are_hit_and_flagged():
    high = risk.reconstruct_mark([risk.MarkObservation(at(0), 110.0, 100.0)], at(30), profile())
    assert (high.mark, high.clamp) == (106.0, "upper")
    low = risk.reconstruct_mark([risk.MarkObservation(at(0), 90.0, 100.0)], at(30), profile())
    assert (low.mark, low.clamp) == (94.0, "lower")


def test_missing_history_is_refused_not_averaged_around():
    with pytest.raises(ValueError, match="no observation is in force at the window's start"):
        risk.reconstruct_mark([risk.MarkObservation(at(10), 101.0, 100.0)], at(30), profile())


def test_reference_rows_carry_a_reason_where_no_mark_is_built():
    series = [risk.MarkObservation(at(0), 101.0, 100.0)]
    rows = risk.reconcile_marks(series, profile(), [(at(30), 101.0), (at(5), 100.0)])
    assert rows[0].difference == pytest.approx(100 + 1.0 - 101.0)
    assert rows[1].mark is None and rows[1].difference is None
    assert "window's start" in rows[1].reason


def test_profile_keeps_the_perp_price_the_caller_named():
    assert profile().perp_price == "mid"
