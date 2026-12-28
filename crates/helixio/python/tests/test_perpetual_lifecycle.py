"""The Python crossing of perpetual definitions, valuation, attribution and
reconciliation; the core's own tests hold the arithmetic
(`crates/helixrs/tests/perpetual_lifecycle.rs`)."""

import datetime as dt
import math

import pytest

from helixio import products, risk

START = dt.datetime(2026, 12, 23, tzinfo=dt.timezone.utc)
HOUR = dt.timedelta(hours=1)
Event = risk.LedgerEvent


def definition(effective_from=START, **terms):
    stated = {
        "settlement": "USDC", "multiplier": 1.0, "quantity_increment": 0.0, "convergence_hours": 8.0,
        "interest_rate": 1.25e-5, "interest_bound": 6.25e-5, "min_rate": -math.inf, "max_rate": 0.001,
    }
    return products.PerpetualDefinition(
        "Venue", "1", "SYN-PERP", effective_from, underlying="SYN", quote="USDC", **(stated | terms)
    )


def test_a_definition_crosses_and_only_the_one_in_force_is_read():
    book = products.PerpetualDefinitions([definition(START + 5 * HOUR, multiplier=10.0), definition()])
    found = [book.in_force("Venue", "1", "SYN-PERP", START + h * HOUR) for h in (0, 4, 5)]
    assert [d.contract().multiplier for d in found] == [1.0, 1.0, 10.0]
    assert found[0].contract().quantity_increment is None
    assert found[0].funding_policy().hourly_rate(0.0) == pytest.approx(1.25e-5)
    with pytest.raises(ValueError, match="is in force at"):
        book.in_force("Venue", "1", "SYN-PERP", START - HOUR)
    with pytest.raises(ValueError, match="is in force at"):
        book.in_force("Venue", "2", "SYN-PERP", START)
    with pytest.raises(ValueError, match="take effect at"):
        products.PerpetualDefinitions([definition(), definition()])


def test_an_unresolved_term_is_refused_with_its_readings():
    readings = [products.TermEvidence("max_rate", v, s, START) for v, s in (("1%", "page A"), ("2%", "page B"))]
    d = definition(max_rate=None, unresolved=["max_rate"], evidence=readings)
    assert (d.unresolved, [e.source for e in d.evidence]) == (["max_rate"], ["page A", "page B"])
    with pytest.raises(ValueError, match="max_rate is unresolved: 1% from page A.*2% from page B"):
        d.funding_policy()
    for read in (d.index_source, d.mark_source, d.collateral, d.trading_calendar, d.funding_interval_hours):
        with pytest.raises(ValueError, match="does not state"):
            read()
    with pytest.raises(ValueError, match="listed as unresolved"):
        definition(unresolved=["max_rate"])


def held():
    opened = risk.PerpetualLedger(definition().contract(), START)
    events = [
        Event.trade("a", START, 2.0, 100.0, fee=0.5),
        Event.collateral("b", START, 40.0),
        Event.settlement("c", START + HOUR, 103.0),
        Event.borrowing("d", START + HOUR, 0.25),
    ]
    rates = [risk.FundingRate(START, 0.001, 100.0)]
    return opened, opened.replay(events, START + 3 * HOUR, rates=rates, max_rate_age=24 * HOUR), rates


def test_the_views_of_funding_and_the_prices_cross():
    _, ledger, rates = held()
    # 2 units pay 0.1 each an hour: one hour settled, two pending.
    assert [p.amount for p in ledger.funding_history()] == pytest.approx([-0.2])
    assert (ledger.pending_funding, ledger.cumulative_funding()) == pytest.approx((-0.4, -0.6))
    end = START + 5 * HOUR
    projected = ledger.project_funding(end, rates=rates, max_rate_age=24 * HOUR, payments=[START + 4 * HOUR])
    assert (projected.paid(), projected.closing_accrued) == pytest.approx((-0.2, -0.2))

    prices = risk.PerpetualPrices(START + 3 * HOUR, index=104.0, mark=105.0, settlement=106.0)
    value = risk.value_perpetual(ledger, prices, funding_hours=8.0, max_price_age=dt.timedelta(0))
    assert (value.unrealised, value.unsettled, value.mark_basis) == pytest.approx((10.0, 4.0, 1.0))
    assert (value.settlement_amount, value.funding_sensitivity) == pytest.approx((5.6, -0.1664))
    assert (value.fair_basis, value.premium) == (None, None)
    assert value.records().to_dict()["kind"] == ["index", "mark", "settlement"]
    with pytest.raises(ValueError, match="no mark is given"):
        risk.value_perpetual(
            ledger, risk.PerpetualPrices(START + 3 * HOUR, index=1.0), funding_hours=1.0, max_price_age=HOUR
        )


def test_attribution_and_a_statement_cross():
    opened, ledger, _ = held()
    row = risk.attribute_perpetual("T1", "SYN-PERP", opened, ledger, closing_mark=105.0)
    assert (row.trading(), row.funding(), row.total()) == pytest.approx((10.0, -0.6, 8.65))
    assert (row.fees, row.borrowing, row.collateral_moved) == (0.5, 0.25, 40.0)
    statement = risk.SubaccountStatement(
        "7", "USDC", START, START + 3 * HOUR, positions={"SYN-PERP": 2.0, "OLD-PERP": 1.0},
        funding_settled=-0.3, fees=0.5,
    )
    report = risk.reconcile_subaccount([row], statement)
    found = [(d.item, d.instrument, d.difference()) for d in report.differences(1e-9)]
    assert found == [("quantity", "OLD-PERP", 1.0), ("funding_settled", None, pytest.approx(-0.1))]
    assert [t.trade for t in report.trades] == report.trade_records().to_dict()["trade"] == ["T1"]
    rows = report.records().to_dict()
    assert math.isnan(rows["statement"][rows["item"].index("closing_cash")])
    with pytest.raises(ValueError, match="T1 is given twice"):
        risk.reconcile_subaccount([row, row], statement)
    with pytest.raises(ValueError, match="not the opening ledger replayed further"):
        risk.attribute_perpetual("T1", "SYN-PERP", ledger, opened, opening_mark=1.0)


def test_nothing_is_paid_or_accrued_after_the_close():
    _, ledger, rates = held()
    source = {"rates": rates, "max_rate_age": 24 * HOUR}
    closed = ledger.replay(
        [Event.close("x", START + 4 * HOUR, 104.0, settlement_price=104.0)], START + 5 * HOUR, **source
    )
    later = closed.replay([], START + 9 * HOUR, **source)
    assert (later.cash, later.pending_funding) == (closed.cash, 0.0)
    with pytest.raises(ValueError, match="while no size is held"):
        closed.replay([Event.funding("late", START + 6 * HOUR, 1.0)], START + 7 * HOUR)
