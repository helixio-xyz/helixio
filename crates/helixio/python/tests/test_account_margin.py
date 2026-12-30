"""The Python crossing of a subaccount's margin and its comparisons; the core's
own tests hold the arithmetic (`crates/helixrs/tests/account_margin.rs`). Every
account, price and rule is made up."""

import datetime as dt

import pytest

from helixio import products, risk

START = dt.datetime(2026, 12, 1, tzinfo=dt.timezone.utc)
NOW = dt.datetime(2026, 12, 30, 8, tzinfo=dt.timezone.utc)
PERPETUAL = products.LinearPerpetual("SYN", quote="USDC", settlement="USDC")
CONTINGENCY = risk.AccountMarginRules(
    confidence_threshold=0.5, confidence_scale=1.0, peg_threshold=0.99, peg_factor=2.0
)
ASSUMED = risk.CloseoutAssumption("SYN", price_spread=0.001, vol_spread=0.0, linear_depth=0.25, option_depth=0.25)


def rate(initial, maintenance):
    return risk.MarginRate(initial=initial, maintenance=maintenance)


def rulebook():
    standard = risk.StandardMarginRules(
        markets=[risk.StandardMarketRules("SYN", perpetual_rate=rate(0.1, 0.05))], contingency=CONTINGENCY
    )
    market = risk.UnderlyingMarginRules(
        scenarios=[risk.MarginScenario(0.1, "static"), risk.MarginScenario(-0.1, "static")],
        vol_shock=risk.VolShockRules(
            up=0.4, down=0.2, short_term_power=0.3, long_term_power=0.1, min_days=1.0, min_vol_up=0.0, min_vol_down=0.0
        ),
        skew=risk.SkewRules(
            linear_cap=0.0, linear_cap_slope=0.0, abs_cap=0.0, abs_cap_slope=0.0,
            min_width=0.01, width_scale=1.0, width_vol=0.5, dampening=0.0,
        ),
        forward=risk.ForwardRules(up=0.0, down=0.0, add_factor=0.0, mult_factor=0.0),
        discount=risk.OptionDiscountRules(long_factor=1.0, long_rate=0.0, short_factor=1.0, short_rate=0.0),
        loss_factor=rate(1.5, 1.0),
        perpetual_rate=rate(0.1, 0.05),
        short_option_rate=rate(0.02, 0.01),
    )
    collateral = risk.PortfolioCollateralRule(risk.CollateralRule("wSYN", haircut=rate(0.1, 0.05)), tracks="SYN")
    return risk.MarginRulebook(
        START,
        universes=[
            risk.RiskUniverse(
                "made up", settlement="USDC", managers=[risk.MarginManager("S", standard), risk.MarginManager("P")]
            )
        ],
        portfolio=[
            risk.PortfolioManagerRules(
                "P",
                markets=[risk.PortfolioMarketRules("SYN", market)],
                collateral=[collateral],
                contingency=CONTINGENCY,
            )
        ],
    )


def held(name="a", cash=200.0, **market):
    long = risk.MarginPerpetual("long", PERPETUAL, 1.0, price=1_000.0)
    return risk.Subaccount(
        name, cash=cash, markets=[risk.StandardMarket("SYN", spot=1_000.0, perpetuals=[long], **market)]
    )


def margin(manager, account=None, name="a"):
    assignment = risk.ManagerAssignment(name, manager, START)
    return risk.account_margin(account or held(name), [assignment], [rulebook()], as_of=NOW)


@pytest.mark.parametrize(
    "manager, method, initial, maintenance, detail, account",
    [
        ("S", "standard", 100.0, 150.0, risk.StandardMargin, risk.StandardMarginAccount),
        ("P", "portfolio", -50.0, 50.0, risk.PortfolioMargin, risk.MarginAccount),
    ],
)
def test_the_manager_settles_the_method(manager, method, initial, maintenance, detail, account):
    m = margin(manager)
    assert (m.method(), m.manager.method(), m.manager.manager) == (method, method, manager)
    assert m.initial_margin() == pytest.approx(initial)
    assert m.available_funds() == pytest.approx(initial)
    assert m.maintenance_margin() == pytest.approx(maintenance)
    assert m.mark_to_market() == pytest.approx(200.0)
    assert not m.breached()
    assert (m.settlement(), m.as_of, m.manager.assigned, m.manager.rules_effective) == ("USDC", NOW, START, START)
    assert m.manager.universe.name == "made up"
    assert (m.manager.portfolio is None) == (manager == "S")
    assert isinstance(m.detail, detail)
    assert isinstance(m.account, account)
    assert isinstance(m.subaccount, risk.Subaccount)
    rows = m.records().to_records()
    assert sum(r["maintenance"] for r in rows) == pytest.approx(maintenance)
    assert sum(r["initial"] for r in rows if r["kind"] == "value") == pytest.approx(200.0)


def test_two_margins_are_explained():
    comparison = risk.compare_margins(margin("S"), margin("P", name="b"))
    assert (comparison.base_name, comparison.other_name) == ("a (standard)", "b (portfolio)")
    assert comparison.initial_change() == pytest.approx(-150.0)
    assert comparison.maintenance_change() == pytest.approx(-100.0)
    for records in (comparison.records(), comparison.item_records()):
        assert sum(r["maintenance"] for r in records.to_records()) == pytest.approx(-100.0)
    assert "worst_loss on SYN -100.00" in comparison.explanation()


def snapshot(**changes):
    terms = dict(as_of=NOW, settlement="USDC", initial_margin=79.0, maintenance_margin=140.0) | changes
    return risk.MarginSnapshot("a", **terms)


def test_a_snapshot_is_explained():
    charged = risk.SnapshotFigure("perpetual", underlying="SYN", initial=-120.0, maintenance=-60.0)
    comparison = risk.compare_to_snapshot(margin("S"), snapshot(figures=[charged]))
    rows = {r["item"]: r for r in comparison.records().to_records()}
    assert set(rows) == {"perpetual", "not_itemised"}
    assert rows["perpetual"]["base_maintenance"] == pytest.approx(-60.0)
    assert rows["perpetual"]["other_maintenance"] == pytest.approx(-50.0)
    assert rows["perpetual"]["initial"] == pytest.approx(20.0)
    assert rows["not_itemised"]["initial"] == pytest.approx(1.0)
    with pytest.raises(ValueError, match="the time is"):
        risk.compare_to_snapshot(margin("S"), snapshot(as_of=START))
    with pytest.raises(ValueError, match="cover the same perpetual"):
        risk.compare_to_snapshot(margin("S"), snapshot(figures=[charged, charged]))


def test_a_breach_a_stress_and_a_closeout():
    m = margin("P")
    still = risk.ShockRange(-0.1, 0.1, steps=1)
    boundary = m.liquidation_boundary(spot=risk.ShockRange(-0.5, 0.5), vol=still, collateral=still)
    assert boundary.threshold() == ("spot", pytest.approx(-50.0 / 850.0))

    stressed = m.stress(spot=-0.1, confidence=0.4, assumptions=[ASSUMED], perpetual_fee=0.0005)
    rows = {r["effect"]: r for r in stressed.records().to_records()}
    assert list(rows) == ["spot", "vol", "collateral", "oracle_confidence", "liquidity", "interaction"]
    # 100 lost, and 10% less of the 150 required.
    assert rows["spot"]["maintenance"] == pytest.approx(-85.0)
    assert (rows["oracle_confidence"]["initial"], rows["oracle_confidence"]["maintenance"]) == (
        pytest.approx(-600.0),
        0.0,
    )
    assert rows["liquidity"]["maintenance"] == pytest.approx(-4.5)
    assert stressed.maintenance_before == pytest.approx(50.0)
    assert stressed.initial_before == pytest.approx(-50.0)
    assert stressed.maintenance_after() == pytest.approx(100.0 - 135.0 - 4.05)
    assert stressed.initial_after() == pytest.approx(100.0 - 225.0 - 540.0 - 4.05)
    with pytest.raises(ValueError, match="closeout assumptions"):
        m.stress(perpetual_fee=0.0005)

    breached = margin("P", held(cash=140.0))
    assert breached.breached()
    closeout = breached.partial_closeout(
        [risk.PartialClose("SYN", "long", 0.5)], assumptions=[ASSUMED], perpetual_fee=0.0005
    )
    assert closeout.outcome() == "restored"
    assert closeout.margin_after == pytest.approx(63.75)


def test_what_is_not_in_force_is_refused():
    early = START - dt.timedelta(seconds=1)
    assignment = risk.ManagerAssignment("a", "S", START)
    with pytest.raises(ValueError, match="no manager of a is in force"):
        risk.resolve_subaccount_manager("a", [assignment], [rulebook()], as_of=early)
    with pytest.raises(ValueError, match="more than one margin rulebook"):
        risk.resolve_subaccount_manager("a", [assignment], [rulebook(), rulebook()], as_of=NOW)
    order = risk.OpenOrder(risk.MarginPerpetual("order", PERPETUAL, 1.0, price=1_000.0), 990.0)
    with pytest.raises(ValueError, match="leave them out"):
        margin("P", held(orders=[order]))
