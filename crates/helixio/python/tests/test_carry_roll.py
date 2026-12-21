"""A book's carry and roll to a horizon, and a position sized to a DV01,
through the package.

Every market here is built from an illustrative quote sheet, made up for the
test, so no data source is set: the sheet is what the static curve rebuilds at
the horizon.
"""

import datetime
import math
import statistics
import time

import pytest

import helixio as hlx

d = datetime.date
TODAY = d(2026, 11, 20)
UPWARD = {"1Y": 0.0372, "2Y": 0.0362, "3Y": 0.0361, "5Y": 0.0368, "10Y": 0.0389, "30Y": 0.0405}


def market(rates=UPWARD) -> hlx.MarketContext:
    return hlx.MarketContext(TODAY).with_recipe_quotes("USD", {"USD-SOFR-OIS": rates})


def swap(m, tenor, side="receiver"):
    sofr = hlx.templates.get("USD-SOFR-OIS")
    return sofr.swap(TODAY).with_maturity(tenor).with_notional(100e6).with_side(side).at_par(m)


def bond():
    return hlx.products.fixed_rate_bond(
        "USD", d(2025, 5, 15), d(2035, 5, 15), coupon=0.04, frequency="6M", day_count="ACT/ACT.ICMA"
    ).instrument()


def dv01(book) -> float:
    return book.report([hlx.risk.rates.DV01]).where(measure="DV01").one("value")


# --- carry and roll ----------------------------------------------------------------


def test_a_tenor_horizon_reports_four_legs_that_sum():
    m = market()
    report = hlx.Book([("REC-5Y5Y", swap(m, "5Y5Y"), 1.0)], market=m).carry_roll("3M")
    assert report.horizon() == d(2027, 2, 20)
    assert report.as_of() == TODAY
    legs = report.records()
    assert list(legs["leg"]) == ["cash", "carry", "roll", "total"]
    by_leg = legs.to_map("leg", "value")
    assert by_leg["total"] == pytest.approx(by_leg["cash"] + by_leg["carry"] + by_leg["roll"])
    assert report.currency() == "USD"


def test_a_horizon_not_after_the_market_date_is_refused():
    m = market()
    book = hlx.Book([("REC", swap(m, "5Y5Y"), 1.0)], market=m)
    with pytest.raises(ValueError, match="2026-11-20"):
        book.carry_roll(TODAY)
    with pytest.raises(ValueError, match="horizon"):
        book.carry_roll("soon")


def test_a_forward_starter_at_par_carries_nothing_and_an_upward_curve_rolls_a_receiver_up():
    m = market()
    report = hlx.Book([("REC-5Y5Y", swap(m, "5Y5Y"), 1.0)], market=m).carry_roll("3M")
    assert report.amount("cash") == 0.0
    assert abs(report.bp("carry")) < 0.01
    assert report.amount("roll") > 0.0
    assert report.bp("roll") == pytest.approx(report.amount("roll") / abs(report.dv01()))


def test_a_flat_curve_rolls_nothing():
    m = market({t: 0.04 for t in UPWARD})
    report = hlx.Book([("REC-5Y5Y", swap(m, "5Y5Y"), 1.0)], market=m).carry_roll("3M")
    assert abs(report.bp("roll")) < 0.01


def test_a_book_with_no_rate_risk_has_no_bp():
    report = hlx.Book(market=market()).carry_roll("3M")
    assert report.bp("total") is None
    assert all(math.isnan(b) for b in report.records()["bp"])


def test_a_market_without_quotes_has_nothing_to_roll():
    m = market()
    hand_built = hlx.MarketContext(TODAY).with_discount("USD", m.curve("discount(USD)"))
    book = hlx.Book([("REC", swap(m, "5Y5Y"), 1.0)], market=hand_built)
    with pytest.raises(ValueError, match="with_recipe_quotes"):
        book.carry_roll("3M")


def test_by_trade_the_values_sum_to_the_book():
    m = market()
    book = hlx.Book([("PAY-2Y2Y", swap(m, "2Y2Y", "payer"), 1.0), ("RCV-5Y", swap(m, "5Y"), 1.0)], market=m)
    whole = book.carry_roll("3M")
    parts = book.carry_roll_by_trade("3M")
    assert parts.columns[:2] == ["trade", "leg"]
    for leg in ("cash", "carry", "roll", "total"):
        assert sum(parts.where(leg=leg)["value"]) == pytest.approx(whole.amount(leg), abs=1e-6)


def test_an_unknown_leg_is_refused_naming_the_four():
    m = market()
    report = hlx.Book([("REC", swap(m, "5Y5Y"), 1.0)], market=m).carry_roll("3M")
    with pytest.raises(ValueError, match="cash, carry, roll, total"):
        report.amount("theta")


# --- sizing to a DV01 ------------------------------------------------------------------


def test_a_forward_swap_is_sized_to_ten_thousand_of_dv01():
    m = market()
    book = hlx.Book(market=m).add("REC-5Y5Y", swap(m, "5Y5Y"), dv01=10_000)
    assert abs(dv01(book)) == pytest.approx(10_000, abs=0.01)


def test_a_long_bond_against_a_payer_nets_to_no_dv01():
    m = market()
    book = (
        hlx.Book(market=m)
        .add("BOND", bond(), dv01=10_000)
        .add("PAY-10Y", swap(m, "10Y", "payer"), dv01=10_000)
    )
    assert abs(dv01(book)) < 0.01
    assert all(t.quantity > 0 for t in book.trades())


def test_a_negative_target_is_short():
    book = hlx.Book(market=market()).add("SHORT", bond(), dv01=-10_000)
    assert book.trades()[0].quantity < 0


def test_sizing_refusals_name_what_to_fix():
    m = market()
    with pytest.raises(ValueError, match="only one may be given"):
        hlx.Book(market=m).add("X", bond(), 2.0, dv01=10_000)
    with pytest.raises(ValueError, match="non-zero"):
        hlx.Book(market=m).add("X", bond(), dv01=0)
    with pytest.raises(ValueError, match="market"):
        hlx.Book().add("X", bond(), dv01=10_000)
    fee = hlx.products.fee("USD", TODAY, amount=1_000.0)
    with pytest.raises(ValueError, match="Fee"):
        hlx.Book(market=m).add("FEE", fee, dv01=10_000)


# --- a bond's funding ------------------------------------------------------------------


def test_a_refused_sized_add_leaves_the_book_as_it_was():
    m = market()
    book = hlx.Book(market=m).add("REC-5Y5Y", swap(m, "5Y5Y"), dv01=10_000)
    before = [(t.id, t.quantity) for t in book.trades()]
    with pytest.raises(ValueError):
        book.add("X", bond(), dv01=0.0)
    with pytest.raises(ValueError):
        book.add("X", bond(), 2.0, dv01=10_000)
    assert [(t.id, t.quantity) for t in book.trades()] == before


def test_a_sized_add_costs_the_same_in_a_large_book():
    """One unit is risked alone, so a sized add into a book of ten thousand
    trades costs what it costs into a book of one. Alternate the order and
    compare paired timings so changes in machine load affect both sizes."""
    m = market()
    held = swap(m, "5Y5Y")

    def populated(start):
        book = hlx.Book(market=m)
        book.extend([(f"T{i}", held, 1.0) for i in range(start)])
        return book

    def batch(book, run):
        began = time.perf_counter_ns()
        for i in range(200):
            book.add(f"S{run}-{i}", held, dv01=1_000)
        return time.perf_counter_ns() - began

    small, large = populated(1), populated(10_000)
    ratios = []
    for run in range(7):
        if run % 2:
            big, little = batch(large, run), batch(small, run)
        else:
            little, big = batch(small, run), batch(large, run)
        ratios.append(big / little)
    assert statistics.median(ratios) < 2.0, f"large / small batch timings: {ratios}"


def test_without_a_repo_curve_a_bond_funds_at_discount_plus_the_spread():
    book = hlx.Book(market=market()).add("BOND", bond(), dv01=10_000)
    default = book.carry_roll("3M")
    assert default.assumed() == ["repo(USD) = discount(USD) + 15bp flat"]
    wider = book.carry_roll("3M", repo_spread=0.0025)
    assert wider.assumed() == ["repo(USD) = discount(USD) + 25bp flat"]
    assert wider.amount("carry") < default.amount("carry")


def test_a_swap_book_assumes_no_repo():
    m = market()
    report = hlx.Book([("REC", swap(m, "5Y"), 1.0)], market=m).carry_roll("3M")
    assert report.assumed() == []


def test_a_bond_carries_its_yield_over_its_funding():
    book = hlx.Book(market=market()).add("BOND", bond(), dv01=10_000)
    cheap = book.carry_roll("3M", repo_spread=0.0)
    assert cheap.amount("cash") + cheap.amount("carry") > 0
    dear = book.carry_roll("3M", repo_spread=0.01)
    assert dear.amount("cash") + dear.amount("carry") < 0


def test_a_cash_bond_with_no_yield_reading_carries_on_forwards_realised_and_says_so():
    bill = hlx.products.zero_coupon_bond("USD", 990, TODAY, d(2027, 5, 20), face=1e6, discount_yield=0.037)
    report = hlx.Book([("BILL", bill, 1.0)], market=market()).carry_roll("3M")
    assert any("carry of BILL on forwards realised" in a for a in report.assumed()), report.assumed()


def test_a_dv01_matched_package_reports_no_book_bp_but_reads_by_trade():
    m = market()
    book = hlx.Book(market=m).add("BOND", bond(), dv01=10_000).add("PAY", swap(m, "10Y", "payer"), dv01=10_000)
    assert book.carry_roll("3M").bp("total") is None
    parts = book.carry_roll_by_trade("3M")
    assert not any(math.isnan(b) for b in parts["bp"])
