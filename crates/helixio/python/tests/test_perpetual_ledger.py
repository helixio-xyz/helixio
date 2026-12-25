"""The Python crossing of the perpetual ledger; the core's own tests hold the
arithmetic (`crates/helixrs/tests/perpetual_ledger.rs`)."""

import datetime as dt
import math

import pytest

from helixio import products, risk

START = dt.datetime(2026, 12, 23, tzinfo=dt.timezone.utc)
HOUR = dt.timedelta(hours=1)
CONTRACT = products.LinearPerpetual("SYN", quote="USD", settlement="USD")
RATES = {"rates": [risk.FundingRate(START, 0.001, 100.0)], "max_rate_age": 24 * HOUR}
Event = risk.LedgerEvent


def life():
    return [
        Event.trade("open", START, 10.0, 100.0, fee=1.0),
        Event.settlement("settle", START + HOUR, 104.0),
        Event.trade("reverse", START + 2 * HOUR, -15.0, 106.0, fee=2.0, settlement_price=105.0),
        Event.trade("reduce", START + 3 * HOUR, 2.0, 103.0),
        Event.close("exit", START + 4 * HOUR, 107.0, fee=0.5, settlement_price=105.0),
    ]


def test_a_life_crosses_and_a_second_delivery_changes_nothing():
    opened = risk.PerpetualLedger(CONTRACT, START)
    ledger = opened.replay(life(), START + 5 * HOUR, **RATES)
    assert (ledger.quantity, ledger.average_entry, ledger.settlement_price) == (0.0, None, None)
    assert ledger.cash == pytest.approx(58.3)
    assert (ledger.trading_settled, ledger.realised) == pytest.approx((63.0, 63.0))
    assert (ledger.funding_settled, ledger.fees, ledger.pending_funding) == pytest.approx((-1.2, 3.5, 0.0))
    rows = ledger.records().to_dict()
    assert rows["kind"] == ["trade", "settlement", "trade", "trade", "close"]
    assert rows["average_entry"][:4] == [100.0, 100.0, 106.0, 106.0]
    assert rows["settlement_price"][1] == 104.0 and math.isnan(rows["settlement_price"][4])
    again = ledger.replay(life(), START + 6 * HOUR, **RATES)
    assert (again.cash, len(again.records()), again.time) == (ledger.cash, 5, START + 6 * HOUR)
    assert (opened.cash, len(opened.records())) == (0.0, 0)


def test_an_opening_balance_and_every_other_event_cross():
    ledger = risk.PerpetualLedger(
        CONTRACT, START, quantity=10.0, average_entry=100.0, settlement_price=104.0, pending_funding=0.5, cash=7.0
    )
    assert (ledger.unsettled(105.0), ledger.unrealised(105.0), ledger.equity(105.0)) == (10.0, 50.0, 17.5)
    after = ledger.replay(
        [
            Event.cash("withdrawal", START, -3.0, settlement_price=105.0),
            Event.funding("funding", START, 2.0),
            Event.fee("fee", START, 1.0),
            Event.transfer("sent", START, -2.0, 106.0),
            Event.transfer("received", START, 2.0, 106.0, average_entry=100.0, received_settlement_price=105.0),
            Event.liquidation("liquidation", START, -4.0, 104.0, fee=0.5),
        ],
        START + HOUR,
    )
    # 7 + 0.5 + 10 - 3 + 2 - 1 - 4 - 0.5
    assert after.cash == pytest.approx(11.0)
    assert (after.quantity, after.cash_moved, after.unsettled_transferred) == pytest.approx((6.0, -3.0, 0.0))


def test_sequence_and_an_index_cross():
    index = [risk.FundingIndex(START, 5.0), risk.FundingIndex(START + HOUR, 5.2)]
    ledger = risk.PerpetualLedger(CONTRACT, START).replay(
        [Event.trade("b", START, 1.0, 100.0, sequence=2), Event.trade("a", START, 1.0, 100.0, sequence=1)],
        START + HOUR,
        index=index,
    )
    assert ledger.records().to_dict()["id"] == ["a", "b"]
    assert ledger.pending_funding == pytest.approx(-0.4)


def test_refusals_name_the_reason():
    ledger = risk.PerpetualLedger(CONTRACT, START)
    trade = Event.trade("a", START, 1.0, 100.0)
    with pytest.raises(ValueError, match="event a is given twice"):
        ledger.replay([trade, Event.trade("a", START, 2.0, 100.0)], START + HOUR)
    with pytest.raises(ValueError, match="give rates with max_rate_age, or index alone"):
        ledger.replay([trade], START + HOUR, rates=[])
    with pytest.raises(ValueError, match="one or the other"):
        ledger.replay([Event.funding("f", START, 1.0)], START + HOUR, **RATES)
    with pytest.raises(ValueError, match="opening settlement price"):
        risk.PerpetualLedger(CONTRACT, START, quantity=1.0, average_entry=100.0)
