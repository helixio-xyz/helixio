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
            risk.PerpetualFill(
                START + dt.timedelta(minutes=20), -0.5, 104.0, fee=0.25, reference_price=103.0
            )
        ],
        "funding": [risk.FundingPayment(START + dt.timedelta(minutes=30), -0.75)],
    }
    return risk.PerpetualActivity("BTC", _contract(), **(inputs | changes))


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
    fill = risk.PerpetualFill(START, -0.5, 104.0)
    report = risk.explain_intraday_pnl([_activity(fills=[fill])], START, END, max_mark_age=FRESH)
    assert math.isnan(report.records().to_dict()["fill_edge"][0])


def test_refusals_name_the_position_and_the_reason():
    with pytest.raises(ValueError, match="BTC at .*: no mark"):
        risk.explain_intraday_pnl([_activity(closing_mark=None)], START, END, max_mark_age=FRESH)
    with pytest.raises(ValueError, match="settles in its quote asset"):
        _contract(settlement="BTC")
    with pytest.raises(ValueError, match="whole number of increments"):
        _contract(quantity_increment=0.1).check_quantity(0.25)
