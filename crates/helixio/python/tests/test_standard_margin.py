"""The Python crossing of standard margin; the core's own tests hold the
arithmetic (`crates/helixrs/tests/standard_margin.rs`).

The rules and the account are those of a venue's published example: Derive,
https://docs.derive.xyz/standard-margin, read 2026-12-28."""

import datetime as dt

import pytest

from helixio import products, risk

NOW = dt.datetime(2026, 12, 28, 8, tzinfo=dt.timezone.utc)
PERPETUAL = products.LinearPerpetual("BTC", quote="USDC", settlement="USDC")


def rate(initial, maintenance):
    return risk.MarginRate(initial=initial, maintenance=maintenance)


SHORT_OPTIONS = risk.ShortOptionRules(
    call_spot=rate(0.15, 0.09),
    call_floor=0.13,
    put_spot=rate(0.15, 0.09),
    put_strike=rate(0.13, 0.09),
    uncovered_call=rate(1.2, 1.1),
)
RULES = risk.StandardMarginRules(
    markets=[
        risk.StandardMarketRules(name, perpetual_rate=rate(0.066, 0.05), short_options=SHORT_OPTIONS)
        for name in ("BTC", "ETH")
    ],
    collateral=[
        risk.CollateralRule("BTC", haircut=rate(0.3025, 0.25)),
        risk.CollateralRule("ETH", haircut=rate(0.25, 0.2), borrow_haircut=rate(0.3, 0.24)),
    ],
    contingency=risk.AccountMarginRules(
        confidence_threshold=0.55, confidence_scale=1.0, peg_threshold=0.99, peg_factor=2.0
    ),
)
UNIVERSES = [
    risk.RiskUniverse("Prime", settlement="USDC", managers=[risk.MarginManager("1", RULES), risk.MarginManager("5")])
]


def call(strike, quantity):
    expiry = NOW + dt.timedelta(days=14)
    contract = products.ListedOption("ETH", quote="USDC", strike=strike, expiry=expiry, kind="call")
    return risk.MarginOption(f"call {strike:.0f}", contract, quantity, forward=2_105.0, vol=0.925, discount=1.0)


def perpetual(quantity):
    return risk.MarginPerpetual("perpetual", PERPETUAL, quantity, price=100_000.0)


def account(manager="1", *, cash_price=1.0, orders=None, borrowed="ETH", **feeds):
    return risk.StandardMarginAccount(
        manager,
        cash=25_000.0,
        cash_price=cash_price,
        collateral=[
            risk.CollateralBalance("BTC", 0.5, price=100_000.0),
            risk.CollateralBalance(borrowed, -5.0, price=2_100.0),
        ],
        markets=[
            risk.StandardMarket("ETH", spot=2_100.0, options=[call(1_700.0, -8.0), call(1_900.0, 8.0)]),
            risk.StandardMarket("BTC", spot=100_000.0, perpetuals=[perpetual(0.3)], orders=orders, **feeds),
        ],
    )


def margin(held):
    return risk.standard_margin(held, UNIVERSES, as_of=NOW)


def test_the_published_example_crosses():
    report = margin(account())
    assert (report.universe, report.settlement) == ("Prime", "USDC")
    assert report.initial_margin == pytest.approx(42_645.0)
    assert report.maintenance_margin == pytest.approx(46_380.0)
    assert report.open_orders_margin == 0.0
    assert report.available_funds() == report.initial_margin
    addends = report.records().to_dict()
    assert sum(addends["initial"]) == pytest.approx(report.initial_margin)
    assert sum(addends["maintenance"]) == pytest.approx(report.maintenance_margin)
    assert report.gross_notional == pytest.approx(16 * 2_100.0 + 30_000.0)
    assert report.leverage() == pytest.approx(report.gross_notional / report.mark_to_market)


def test_the_feed_and_peg_charges_have_rows_of_their_own():
    report = margin(account(cash_price=0.7, perpetual_confidence=0.5))
    assert report.initial_margin == pytest.approx(501.0)
    assert report.maintenance_margin == pytest.approx(46_380.0)
    charged = {
        (row["underlying"], row["item"]): (row["initial"], row["maintenance"])
        for row in report.records().to_records()
        if row["item"] in ("low_confidence", "depeg")
    }
    assert charged[("BTC", "low_confidence")] == pytest.approx((-15_000.0, 0.0))
    assert charged[("BTC", "depeg")] == pytest.approx((-17_400.0, 0.0))
    assert charged[("ETH", "depeg")] == pytest.approx((-9_744.0, 0.0))
    assert len(charged) == 3


def test_open_orders_reserve_initial_margin_only():
    before = margin(account())
    orders = [
        risk.OpenOrder(perpetual(0.2), 100_500.0),
        risk.OpenOrder(perpetual(-0.4), price=100_000.0),
    ]
    report = margin(account(orders=orders))
    assert report.initial_margin == before.initial_margin
    assert report.maintenance_margin == before.maintenance_margin
    # The bid is charged 6.6% of 20,000 and loses 100 at once. The offer flattens.
    assert report.open_orders_margin == pytest.approx(-1_420.0)
    assert report.order_records().to_dict()["fills"] == [1.0, 0.0]
    room = {row["underlying"]: row for row in report.capacity_records().to_records()}
    assert room["BTC"]["buy"] == pytest.approx(report.available_funds() / 6_600.0)
    assert room["BTC"]["sell"] > room["BTC"]["buy"]


def test_the_manager_is_resolved_or_refused():
    universe, manager = risk.resolve_margin_manager(UNIVERSES, "5")
    assert (universe.name, universe.settlement, manager.id, manager.rules) == ("Prime", "USDC", "5", None)
    with pytest.raises(ValueError, match="manager 5 has no standard margin rules"):
        margin(account("5"))
    with pytest.raises(ValueError, match="no single risk universe has manager 9"):
        margin(account("9"))
    with pytest.raises(ValueError, match="manager 1 does not list SOL to borrow"):
        margin(account(borrowed="SOL"))
