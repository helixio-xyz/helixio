"""The Python crossing of option packages and their delta hedges; the core's own
tests hold the arithmetic (`crates/helixrs/tests/delta_hedge.rs` and
`option_package.rs`)."""

import datetime as dt

import pytest

from helixio import products, risk

START = dt.datetime(2026, 12, 23, 8, tzinfo=dt.timezone.utc)
DAY = dt.timedelta(days=1)
PERPETUAL = products.LinearPerpetual("SYN", quote="USD", settlement="USD")
Event = risk.LedgerEvent


def option(kind, strike, days=2):
    return products.ListedOption("SYN", quote="USD", strike=strike, expiry=START + days * DAY, kind=kind)


def test_every_strategy_crosses_with_its_quantities():
    call, put = (lambda k: option("call", k)), (lambda k: option("put", k))
    build = products.OptionPackage
    spot = products.SpotPair("SYN", "USD")
    cases = [
        (build.straddle(call(100.0), put(100.0), 2.0), [2.0, 2.0]),
        (build.strangle(put(90.0), call(110.0), 2.0), [2.0, 2.0]),
        (build.vertical(call(90.0), call(110.0), 2.0), [2.0, -2.0]),
        (build.calendar(call(90.0), option("call", 90.0, 3), 2.0), [-2.0, 2.0]),
        (build.butterfly(call(90.0), call(100.0), call(110.0), 2.0), [2.0, -4.0, 2.0]),
        (build.condor(put(85.0), put(95.0), call(105.0), call(115.0), 2.0), [2.0, -2.0, -2.0, 2.0]),
        (build.risk_reversal(put(90.0), call(110.0), 2.0), [-2.0, 2.0]),
        (build.covered_call(spot, call(110.0), 2.0), [2.0, -2.0]),
        (build.protective_put(PERPETUAL, put(90.0), 2.0), [2.0, 2.0]),
        (build.synthetic_future(call(100.0), put(100.0), 2.0), [2.0, -2.0]),
    ]
    for package, quantities in cases:
        assert [leg.quantity for leg in package.legs] == quantities
        assert (package.settlement, package.underlyings) == ("USD", ["SYN"])
        prices = [float(i + 3) for i in range(len(quantities))]
        by_leg = sum(leg.value(price) for leg, price in zip(package.legs, prices, strict=True))
        assert package.value(prices) == by_leg
        rebuilt = build([products.PackageLeg(leg.contract, leg.quantity) for leg in package.legs])
        assert rebuilt.value(prices) == by_leg


def test_a_strategy_refuses_the_wrong_contracts():
    with pytest.raises(ValueError, match="a straddle needs options with one strike"):
        products.OptionPackage.straddle(option("call", 100.0), option("put", 90.0), 1.0)
    with pytest.raises(ValueError, match="at least one option"):
        products.OptionPackage([products.PackageLeg(PERPETUAL, 1.0)])
    with pytest.raises(ValueError, match="needs 2 prices"):
        products.OptionPackage.straddle(option("call", 100.0), option("put", 100.0), 1.0).value([1.0])


def replay(events, end=START + 3 * DAY, **funding):
    call = option("call", 100.0)
    observations = [
        risk.PackageObservation(
            START + i * DAY,
            [risk.LegObservation(risk.MarkPrice(START + i * DAY, mark), risk.OptionMarket(START + i * DAY, spot, 0.5))],
            [risk.MarkPrice(START + i * DAY, spot)],
        )
        for i, (spot, mark) in enumerate([(100.0, 1.5), (104.0, 4.2), (107.0, 7.0)])
    ]
    hedge = risk.PerpetualHedge(PERPETUAL, events, initial_margin_rate=0.1, maintenance_margin_rate=0.05, **funding)
    package = products.OptionPackage([products.PackageLeg(call, 10.0)])
    executions = [risk.LegExecution(1.6, entry_fee=0.5)]
    return risk.replay_delta_hedge(package, executions, [hedge], observations, end, max_mark_age=dt.timedelta(0))


EVENTS = [
    Event.trade("a", START, -5.0, 99.9, fee=0.1),
    Event.trade("b", START + DAY, -4.0, 104.0, fee=0.1),
    Event.close("c", START + 2 * DAY, 107.1, fee=0.1),
]


def test_a_hedged_call_reconciles_and_closes_once():
    report = replay(EVENTS + EVENTS, rates=[risk.FundingRate(START, 0.0001, 100.0)], max_rate_age=9 * DAY)
    # The call: 10 × (7 − 1.6) − 0.5. The hedge: −5 × 4 − 9 × 3 on marks, 0.5 and
    # 0.9 of slippage, 0.3 of fees and 24 hours at 0.01 on 5 and then 9.
    assert report.leg_records().to_dict()["pnl"] == pytest.approx([53.5])
    hedge = report.hedge("SYN")
    assert hedge.pnl == pytest.approx(-47.0 - 1.4 - 0.3 + 3.36)
    assert (hedge.underlying, hedge.closed_at, hedge.ledger.quantity) == ("SYN", START + 2 * DAY, 0.0)
    assert hedge.ledger.records().to_dict()["kind"] == ["trade", "trade", "close"]
    assert (report.total(), report.interest) == pytest.approx((53.5 - 45.34, 0.0))
    whole = report.attribution()
    parts = "delta gamma theta volatility financing funding execution residual".split()
    assert sum(getattr(whole, part) for part in parts) == pytest.approx(report.total())
    assert whole.total() == pytest.approx(report.total())
    assert (whole.funding, whole.execution) == pytest.approx((3.36, -1.0 - 0.5 - 1.4 - 0.3))
    rows = report.records().to_dict()
    assert rows["hedge_quantity"] == [-5.0, -9.0, 0.0]
    assert sum(rows["pnl"]) == pytest.approx(report.total())
    margin = report.rebalance_records().to_dict()
    assert margin["initial_margin_change"] == pytest.approx([50.0, 41.6, -96.3])
    assert margin["maintenance_margin_after"] == pytest.approx([25.0, 46.8, 0.0])
    assert report.hedge("OTHER") is None


def test_a_hedge_left_open_or_misnamed_is_refused():
    with pytest.raises(ValueError, match="still held after the last expiry"):
        replay(EVENTS[:2])
    with pytest.raises(ValueError, match="event c at .* is outside the replay"):
        replay(EVENTS, end=START + 2 * DAY)
    with pytest.raises(ValueError, match="give rates with max_rate_age, or index alone"):
        replay(EVENTS, rates=[])


def test_a_listed_options_delta_is_its_slope():
    call = option("call", 100.0)
    price = lambda forward: call.model_price(risk.OptionMarket(START, forward, 0.5), START)  # noqa: E731
    slope = (price(101.001) - price(100.999)) / 0.002
    assert call.delta(risk.OptionMarket(START, 101.0, 0.5), START) == pytest.approx(slope, abs=1e-6)
    with pytest.raises(ValueError, match="expired"):
        call.delta(risk.OptionMarket(START, 101.0, 0.5), START + 3 * DAY)
