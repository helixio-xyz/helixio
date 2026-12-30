"""The Python crossing of liquidation boundaries and partial closeouts; the
core's own tests hold the arithmetic (`crates/helixrs/tests/liquidation.rs`).
Every account, price and rule is made up."""

import datetime as dt
import math

import pytest

from helixio import products, risk

NOW = dt.datetime(2026, 12, 30, 8, tzinfo=dt.timezone.utc)
PERPETUAL = products.LinearPerpetual("SYN", quote="USDC", settlement="USDC")


def rate(maintenance):
    return risk.MarginRate(initial=2.0 * maintenance, maintenance=maintenance)


CONTINGENCY = risk.AccountMarginRules(
    confidence_threshold=0.5, confidence_scale=1.0, peg_threshold=0.99, peg_factor=2.0
)
UNIVERSES = [
    risk.RiskUniverse(
        "made up",
        settlement="USDC",
        managers=[
            risk.MarginManager(
                "1",
                risk.StandardMarginRules(
                    markets=[risk.StandardMarketRules("SYN", perpetual_rate=rate(0.05))],
                    collateral=[risk.CollateralRule("wSYN", haircut=rate(0.25))],
                    contingency=CONTINGENCY,
                ),
            )
        ],
    )
]
RANGES = dict(
    spot=risk.ShockRange(-0.5, 0.5), vol=risk.ShockRange(-0.5, 0.5, steps=2), collateral=risk.ShockRange(-0.6, 0.0)
)
ASSUMED = risk.CloseoutAssumption("SYN", price_spread=0.001, vol_spread=0.05, linear_depth=0.25, option_depth=0.25)


def standard(cash, *, quantity=1.0, tokens=0.0):
    held = [risk.MarginPerpetual("long", PERPETUAL, quantity, price=1_000.0)] if quantity else []
    collateral = [risk.CollateralBalance("wSYN", tokens, price=1_000.0)] if tokens else []
    market = risk.StandardMarket("SYN", spot=1_000.0, perpetuals=held)
    return risk.StandardMarginAccount("1", cash=cash, collateral=collateral, markets=[market])


def portfolio(cash):
    rules = risk.UnderlyingMarginRules(
        scenarios=[risk.MarginScenario(0.0, "static")],
        vol_shock=risk.VolShockRules(
            up=0.4, down=0.2, short_term_power=0.3, long_term_power=0.1, min_days=1.0, min_vol_up=0.0, min_vol_down=0.0
        ),
        skew=risk.SkewRules(
            linear_cap=0.0, linear_cap_slope=0.0, abs_cap=0.0, abs_cap_slope=0.0,
            min_width=0.01, width_scale=1.0, width_vol=0.5, dampening=0.0,
        ),
        forward=risk.ForwardRules(up=0.0, down=0.0, add_factor=0.0, mult_factor=0.0),
        discount=risk.OptionDiscountRules(long_factor=1.0, long_rate=0.0, short_factor=1.0, short_rate=0.0),
        loss_factor=rate(1.0),
        perpetual_rate=rate(0.05),
        short_option_rate=rate(0.0),
    )
    # Worth their payoff, so they lose most at 900 and gain below it.
    options = [
        risk.MarginOption(
            label,
            products.ListedOption("SYN", quote="USDC", strike=strike, expiry=NOW + dt.timedelta(days=30), kind="put"),
            quantity,
            forward=1_000.0,
            vol=0.0,
            discount=1.0,
        )
        for label, strike, quantity in [("sold", 1_000.0, -1.0), ("bought", 900.0, 2.0)]
    ]
    bucket = risk.MarginBucket("SYN", spot=1_000.0, rules=rules, options=options)
    return risk.MarginAccount("USDC", cash=cash, buckets=[bucket], rules=CONTINGENCY)


def test_one_factor_crossed_once_gives_a_threshold():
    # 100 + 1000 s - 50 (1 + s) is zero at -50 / 950.
    boundary = risk.liquidation_boundary(standard(100.0), as_of=NOW, universes=UNIVERSES, **RANGES)
    factor, shock = boundary.threshold()
    assert (factor, boundary.reasons) == ("spot", [])
    assert shock == pytest.approx(-50.0 / 950.0, abs=1e-10)
    assert boundary.maintenance_margin == pytest.approx(50.0)
    assert "beyond a spot move of -5.2632%" in boundary.explanation()
    assert boundary.records().to_dict()["crossing"] == ["breach"]
    for step, covered in [(1e-6, True), (-1e-6, False)]:
        moved = risk.shock_margin_account(standard(100.0), spot=shock + step)
        margin = risk.standard_margin(moved, UNIVERSES, as_of=NOW).maintenance_margin
        assert (margin >= 0.0) is covered


def test_option_risk_that_turns_gives_no_threshold():
    boundary = risk.liquidation_boundary(portfolio(50.0), as_of=NOW, **RANGES)
    assert boundary.threshold() is None
    assert boundary.reasons == ["several_crossings"]
    rows = boundary.records().to_dict()
    assert rows["shock"] == pytest.approx([-0.15, -0.05], abs=1e-10)
    assert rows["crossing"] == ["recovery", "breach"]
    factors = boundary.factor_records().to_dict()
    assert factors["factor"] == ["spot", "vol", "collateral"]
    assert (factors["matters"], factors["monotone"]) == ([1.0, 0.0, 0.0], [0.0, 1.0, 1.0])
    assert factors["crossings"] == [2.0, 0.0, 0.0]


def test_tracking_collateral_gives_a_surface():
    # 750 (1 + s)(1 + c) covers a loan of 500.
    held = standard(-500.0, quantity=0.0, tokens=1.0)
    boundary = risk.liquidation_boundary(held, as_of=NOW, universes=UNIVERSES, tracking=["wSYN"], **RANGES)
    assert boundary.reasons == ["several_factors"]
    rows = boundary.surface_records().to_records()
    assert len(rows) == 3 * 11
    for row in rows:
        expected = 500.0 / 750.0 / (1.0 + row["collateral_shock"]) - 1.0
        if expected > 0.5:
            assert math.isnan(row["spot_shock"]) and row["crossing"] == ""
        else:
            assert row["spot_shock"] == pytest.approx(expected, abs=1e-10)


def test_a_partial_close_says_whether_coverage_is_restored():
    fallen = risk.shock_margin_account(standard(100.0), spot=-0.06)

    def close(fraction):
        return risk.partial_closeout(
            fallen,
            [risk.PartialClose("SYN", "long", fraction)],
            assumptions=[ASSUMED],
            perpetual_fee=0.001,
            as_of=NOW,
            universes=UNIVERSES,
        )

    half = close(0.5)
    assert (half.margin_before, half.margin_after) == pytest.approx((-7.0, 15.09))
    assert (half.value_before, half.value_after) == pytest.approx((40.0, 38.59))
    assert (half.requirement_released(), half.cost()) == pytest.approx((23.5, -1.41))
    assert half.outcome() == "restored"
    assert half.explanation().startswith("coverage is restored")
    row = half.records().to_records()[0]
    assert (row["position"], row["quantity"]) == ("long", 0.5)
    assert (row["proceeds"], row["slippage"], row["fee"]) == pytest.approx((-30.0, -0.94, -0.47))
    assert isinstance(half.residual, risk.StandardMarginAccount)
    left = risk.standard_margin(half.residual, UNIVERSES, as_of=NOW)
    assert left.maintenance_margin == pytest.approx(half.margin_after)
    assert close(0.1).outcome() == "still_breached"


def test_a_portfolio_account_keeps_its_class():
    report = risk.partial_closeout(
        portfolio(50.0), [risk.PartialClose("SYN", "bought", 1.0)], assumptions=[ASSUMED], as_of=NOW
    )
    assert isinstance(report.residual, risk.MarginAccount)
    assert isinstance(risk.shock_margin_account(portfolio(50.0), vol=0.1), risk.MarginAccount)


def test_refusals_name_the_reason():
    with pytest.raises(ValueError, match="needs the universes"):
        risk.liquidation_boundary(standard(100.0), as_of=NOW, **RANGES)
    with pytest.raises(ValueError, match="for a StandardMarginAccount only"):
        risk.liquidation_boundary(portfolio(50.0), as_of=NOW, universes=UNIVERSES, **RANGES)
    with pytest.raises(ValueError, match="spot low"):
        risk.liquidation_boundary(portfolio(50.0), as_of=NOW, **RANGES | {"spot": risk.ShockRange(-1.0, 0.5)})
    with pytest.raises(ValueError, match="holds nothing on ALT"):
        risk.shock_margin_account(portfolio(50.0), spot=0.1, underlying="ALT")
    for closes, assumptions, message in [
        ([risk.PartialClose("SYN", "none", 0.5)], [ASSUMED], "not the name of exactly one"),
        ([risk.PartialClose("SYN", "sold", 1.5)], [ASSUMED], "fraction is not valid"),
        ([risk.PartialClose("SYN", "sold", 0.5)], [], "no closeout assumption is given for SYN"),
    ]:
        with pytest.raises(ValueError, match=message):
            risk.partial_closeout(portfolio(50.0), closes, assumptions=assumptions, as_of=NOW)
