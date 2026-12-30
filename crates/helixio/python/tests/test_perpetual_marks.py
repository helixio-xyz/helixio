"""Impact prices and perpetual marks. Expected figures are worked by hand in the
comments. Books, prices and reference marks are synthetic."""

import datetime as dt

import pytest

from helixio import products, risk

T0 = dt.datetime(2026, 12, 30, tzinfo=dt.timezone.utc)


def at(minutes: int) -> dt.datetime:
    return T0 + dt.timedelta(minutes=minutes)


def book() -> risk.OrderBook:
    return risk.OrderBook(
        T0,
        [risk.BookLevel(99.0, 3.0), risk.BookLevel(100.0, 2.0)],
        [risk.BookLevel(102.0, 4.0), risk.BookLevel(101.0, 1.0)],
    )


def profile(**kwargs) -> risk.MarkProfile:
    return risk.MarkProfile(
        perp_price="mid",
        window=dt.timedelta(minutes=30),
        lower_ratio=0.94,
        upper_ratio=1.06,
        **kwargs,
    )


def test_contracts_fill_the_best_levels_first():
    # Bids: 2 at 100 and 1 at 99 = 299 over 3. Asks: 1 at 101 and 2 at 102 = 305 over 3.
    prices = risk.impact_prices(book(), risk.ImpactNotional.contracts(3.0))
    assert prices.impact_bid == pytest.approx(299 / 3)
    assert prices.impact_ask == pytest.approx(305 / 3)


def test_a_short_bid_side_is_refused_with_what_it_holds():
    # The bids hold 2 + 3 = 5 contracts.
    with pytest.raises(ValueError, match="the bid side holds 5 contracts, short of the 10"):
        risk.impact_prices(book(), risk.ImpactNotional.contracts(10.0))


def test_a_short_ask_side_is_refused_with_what_it_holds():
    # The asks hold 1 + 4 = 5 contracts; the bids are made deep so the ask side is refused.
    deep = risk.OrderBook(
        T0,
        [risk.BookLevel(100.0, 2.0), risk.BookLevel(99.0, 3.0), risk.BookLevel(98.0, 100.0)],
        [risk.BookLevel(102.0, 4.0), risk.BookLevel(101.0, 1.0)],
    )
    with pytest.raises(ValueError, match="the ask side holds 5 contracts, short of the 10"):
        risk.impact_prices(deep, risk.ImpactNotional.contracts(10.0))


def test_a_quote_notional_counts_the_multiplier():
    # Multiplier 0.01: selling 3 of quote, the 2 contracts at 100 are worth 2 of
    # quote and the last 1 takes 1/0.99 contracts at 99.
    prices = risk.impact_prices(
        book(), risk.ImpactNotional.quote(3.0, multiplier=0.01)
    )
    assert prices.impact_bid == pytest.approx(3.0 / (0.01 * (2.0 + 1.0 / 0.99)))
    # Buying 3 of quote: 1 contract at 101 is worth 1.01; 1.99 takes 1.99/1.02 at 102.
    assert prices.impact_ask == pytest.approx(3.0 / (0.01 * (1.0 + 1.99 / 1.02)))


def test_a_short_quote_side_is_refused_in_quote_units():
    # Asks hold 1 × 101 + 4 × 102 = 509 of quote at multiplier 1.
    deep = risk.OrderBook(
        T0,
        [risk.BookLevel(100.0, 2.0), risk.BookLevel(99.0, 3.0), risk.BookLevel(98.0, 100.0)],
        [risk.BookLevel(102.0, 4.0), risk.BookLevel(101.0, 1.0)],
    )
    with pytest.raises(ValueError, match="the ask side holds 509 quote, short of the 600"):
        risk.impact_prices(deep, risk.ImpactNotional.quote(600.0, multiplier=1.0))


def test_the_notional_and_book_read_back():
    notional = risk.ImpactNotional.quote(300.0, multiplier=0.01)
    assert (notional.amount, notional.unit, notional.multiplier) == (300.0, "quote", 0.01)
    contracts = risk.ImpactNotional.contracts(3.0)
    assert (contracts.amount, contracts.unit, contracts.multiplier) == (3.0, "contracts", None)
    prices = risk.impact_prices(book(), contracts)
    assert prices.notional.unit == "contracts"
    assert [level.price for level in book().bids] == [99.0, 100.0]
    assert book().time == T0


def test_impact_prices_feed_the_perpetual_premium():
    # Impact bid 299/3 at spot 99: premium (299/3 - 99)/99 = (2/3)/99 = 2/297.
    prices = risk.impact_prices(book(), risk.ImpactNotional.contracts(3.0))
    expected = 2.0 / 297.0
    assert risk.funding_premium(prices.impact_bid, prices.impact_ask, 99.0) == pytest.approx(expected)
    ledger = risk.PerpetualLedger(
        products.LinearPerpetual("BTC", quote="USDC", settlement="USDC"), T0
    )
    reading = risk.PerpetualPrices(
        T0, index=99.0, spot=99.0,
        impact_bid=prices.impact_bid, impact_ask=prices.impact_ask,
    )
    value = risk.value_perpetual(ledger, reading, funding_hours=8.0, max_price_age=dt.timedelta(0))
    assert value.premium == pytest.approx(expected)


def test_both_band_edges_are_hit_and_flagged():
    high = risk.reconstruct_mark([risk.MarkObservation(at(0), 110.0, 100.0)], at(30), profile())
    assert (high.mark, high.clamp) == (106.0, "upper")
    low = risk.reconstruct_mark([risk.MarkObservation(at(0), 90.0, 100.0)], at(30), profile())
    assert (low.mark, low.clamp) == (94.0, "lower")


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


def test_missing_history_is_refused_not_averaged_around():
    with pytest.raises(ValueError, match="no observation is in force at the window's start"):
        risk.reconstruct_mark([risk.MarkObservation(at(10), 101.0, 100.0)], at(30), profile())


def test_a_hole_inside_the_window_is_refused_when_max_gap_is_set():
    series = [risk.MarkObservation(at(0), 101.0, 100.0), risk.MarkObservation(at(25), 103.0, 100.0)]
    with pytest.raises(ValueError, match="no observation between"):
        risk.reconstruct_mark(series, at(30), profile(max_gap=dt.timedelta(minutes=10)))
    # The same series builds with max_gap unset: +1 for 25 minutes, +3 for 5 = 40 over 30.
    assert risk.reconstruct_mark(series, at(30), profile()).premium == pytest.approx(40 / 30)


def test_reference_rows_carry_a_reason_where_no_mark_is_built():
    series = [risk.MarkObservation(at(0), 101.0, 100.0)]
    rows = risk.reconcile_marks(series, profile(), [(at(30), 101.0), (at(5), 100.0)])
    assert rows[0].difference == pytest.approx(100 + 1.0 - 101.0)
    assert rows[1].mark is None and rows[1].difference is None
    assert "window's start" in rows[1].reason


def test_profile_keeps_the_perp_price_and_settings_the_caller_named():
    p = profile(max_gap=dt.timedelta(minutes=5))
    assert p.perp_price == "mid"
    assert p.window == dt.timedelta(minutes=30)
    assert (p.lower_ratio, p.upper_ratio) == (0.94, 1.06)
    assert p.max_gap == dt.timedelta(minutes=5)
    assert profile().max_gap is None
