"""The Python crossing of the intraday explain; the core's own tests hold the
arithmetic (`crates/helixrs/tests/intraday_pnl.rs`)."""

import datetime as dt
import math

import pytest

from helixio import products, risk

START = dt.datetime(2026, 12, 23, tzinfo=dt.timezone.utc)
END = START + dt.timedelta(hours=1)
FRESH = dt.timedelta(minutes=5)


def _contract(**terms):
    return products.LinearPerpetual("BTC", **({"quote": "USDC", "settlement": "USDC"} | terms))


def _activity(**changes):
    inputs = {
        "opening_quantity": 2.0,
        "closing_quantity": 1.5,
        "opening_mark": risk.MarkPrice(START, 100.0),
        "closing_mark": risk.MarkPrice(END, 110.0),
        "opening_average_entry": 90.0,
        "fills": [
            risk.PositionFill(
                START + dt.timedelta(minutes=20), -0.5, 104.0, fee=0.25, reference_price=103.0
            )
        ],
        "funding": [risk.FundingPayment(START + dt.timedelta(minutes=30), -0.75)],
    }
    return risk.PositionActivity("BTC", _contract(), **(inputs | changes))


def test_the_lines_cross_and_sum_to_the_total():
    report = risk.explain_intraday_pnl([_activity()], START, END, max_mark_age=FRESH)
    row = {name: values[0] for name, values in report.records().to_dict().items()}
    assert report.settlement == "USDC"
    assert report.total() == row["total"] == pytest.approx(16.0)
    lines = ("opening_move", "fills", "funding", "fees", "residual")
    assert sum(row[line] for line in lines) == pytest.approx(16.0)
    assert (row["realised"], row["unrealised_change"]) == pytest.approx((7.0, 10.0))
    fill = {name: values[0] for name, values in report.fill_records().to_dict().items()}
    assert fill["time"] == "2026-12-23T00:20:00Z"
    assert (fill["edge"], fill["market_move"], fill["fee"]) == pytest.approx((0.5, -3.5, 0.25))


def test_a_time_in_another_zone_is_the_same_instant():
    zone = dt.timezone(dt.timedelta(hours=3))
    shifted = risk.explain_intraday_pnl(
        [_activity()], START.astimezone(zone), END.astimezone(zone), max_mark_age=FRESH
    )
    assert shifted.total() == pytest.approx(16.0)


def test_a_time_without_a_zone_is_refused():
    with pytest.raises((TypeError, ValueError)):
        risk.MarkPrice(START.replace(tzinfo=None), 100.0)


def test_an_unknown_reference_reads_as_nan():
    fill = risk.PositionFill(START, -0.5, 104.0)
    report = risk.explain_intraday_pnl([_activity(fills=[fill])], START, END, max_mark_age=FRESH)
    assert math.isnan(report.records().to_dict()["fill_edge"][0])


def test_refusals_name_the_position_and_the_reason():
    with pytest.raises(ValueError, match="BTC at .*: no mark"):
        risk.explain_intraday_pnl([_activity(closing_mark=None)], START, END, max_mark_age=FRESH)
    with pytest.raises(ValueError, match="settles in its quote asset"):
        _contract(settlement="BTC")
    with pytest.raises(ValueError, match="whole number of increments"):
        _contract(quantity_increment=0.1).check_quantity(0.25)


def test_spot_crosses_with_a_base_fee_and_a_transfer():
    eth = products.SpotPair("ETH", "USDC")
    after = lambda minutes: START + dt.timedelta(minutes=minutes)
    held = risk.PositionActivity(
        "ETH",
        eth,
        closing_quantity=0.998,
        closing_mark=risk.MarkPrice(END, 2200.0),
        fills=[risk.PositionFill(after(5), 2.0, 2000.0, base_fee=0.002)],
        transfers=[risk.PositionTransfer(after(20), -1.0, 2150.0)],
    )
    report = risk.explain_intraday_pnl([held], START, END, max_mark_age=FRESH)
    row = {name: values[0] for name, values in report.records().to_dict().items()}
    assert row["total"] == pytest.approx(0.998 * 2200 - 4000 + 2150)
    assert (row["fees"], row["transfers"]) == pytest.approx((-4.0, -50.0))
    assert (row["realised"], row["unrealised_transferred"]) == pytest.approx((0.0, 150.0))
    with pytest.raises(ValueError, match="funding does not apply to a spot position"):
        paid = risk.PositionActivity("ETH", eth, funding=[risk.FundingPayment(START, 1.0)])
        risk.explain_intraday_pnl([paid], START, END, max_mark_age=FRESH)
    with pytest.raises(TypeError):
        risk.PositionActivity("ETH", "ETH/USDC")


def test_a_separate_fee_a_short_spot_holding_and_a_sequence_cross():
    after = lambda minutes: START + dt.timedelta(minutes=minutes)
    short = risk.PositionActivity(
        "ETH",
        products.SpotPair("ETH", "USDC"),
        opening_quantity=1.0,
        closing_quantity=-0.5,
        opening_mark=risk.MarkPrice(START, 2000.0),
        closing_mark=risk.MarkPrice(END, 2200.0),
        opening_average_entry=1900.0,
        fills=[risk.PositionFill(after(5), -0.5, 2100.0, sequence=2)],
        transfers=[risk.PositionTransfer(after(5), -1.0, 2100.0, sequence=1)],
        fees=[risk.FeePayment(after(9), 3.0)],
    )
    report = risk.explain_intraday_pnl([short], START, END, max_mark_age=FRESH)
    row = {name: values[0] for name, values in report.records().to_dict().items()}
    # 100 on the size sent, then -0.5 x (2200 - 2100), then the fee.
    assert (row["total"], row["fees"]) == pytest.approx((47.0, -3.0))
    # Sent before the sale, all of the opening gain leaves unrealised.
    assert (row["realised"], row["unrealised_transferred"]) == pytest.approx((0.0, 200.0))


def test_an_option_crosses_with_its_markets_and_settlement():
    expiry = START + dt.timedelta(minutes=30)
    call = products.ListedOption(
        "BTC", quote="USDC", strike=100.0, expiry=expiry, kind="call", multiplier=2.0
    )
    opening = risk.OptionMarket(START, 104.0, 0.5, discount=0.5)
    held = {
        "opening_quantity": 3.0,
        "opening_mark": risk.MarkPrice(START, 4.5),
        "opening_average_entry": 4.0,
    }
    settled = risk.PositionActivity(
        "call",
        call,
        settlement=risk.OptionSettlement(expiry, -3.0, 7.0),
        opening_market=opening,
        closing_market=risk.OptionMarket(expiry, 107.0, 0.5),
        **held,
    )
    report = risk.explain_intraday_pnl([settled], START, END, max_mark_age=FRESH)
    row = {name: values[0] for name, values in report.records().to_dict().items()}
    assert (row["total"], row["settlement_cash"], row["realised"]) == pytest.approx((15.0, 42.0, 18.0))
    why = {name: values[0] for name, values in report.option_records().to_dict().items()}
    assert why["closing_model_price"] == pytest.approx(7.0)
    assert why["opening_model_price"] == call.model_price(opening, START)
    assert why["model_move"] + why["basis_move"] == pytest.approx(row["opening_move"])
    model = ("theta", "delta", "gamma", "vega", "volga", "cross", "discounting", "higher_order")
    assert sum(why[part] for part in model) == pytest.approx(why["model_move"])

    unsettled = risk.PositionActivity("call", call, closing_quantity=3.0, **held)
    with pytest.raises(ValueError, match="call at .*: the option expired at .* and has not settled"):
        risk.explain_intraday_pnl([unsettled], START, END, max_mark_age=FRESH)
    with pytest.raises(ValueError, match="expired"):
        call.model_price(opening, END)
    assert call.expiry_years(START) == pytest.approx(0.5 / 24 / 365)
    assert call.notional(-1.0, 3.0) == -6.0
    assert (call.strike, call.multiplier, call.expiry) == (100.0, 2.0, expiry)
    assert call.kind == products.OptionKind.Call
