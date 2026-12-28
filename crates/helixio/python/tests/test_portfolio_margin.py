"""The Python crossing of portfolio margin; the core's own tests hold the
arithmetic (`crates/helixrs/tests/portfolio_margin.rs`).

The rules are the reference profile of those tests: Derive's published BTC
parameters, https://docs.derive.xyz/portfolio-margin-parameters, read
2026-12-28."""

import datetime as dt
import math

import pytest

from helixio import products, risk

NOW = dt.datetime(2026, 12, 28, 8, tzinfo=dt.timezone.utc)
EXPIRY = NOW + dt.timedelta(days=30)

RULES = risk.UnderlyingMarginRules(
    scenarios=risk.MarginScenario.grid(0.035, 4)
    + [risk.MarginScenario(-0.66, "up", dampening=0.122624), risk.MarginScenario(1.0, "up", dampening=0.080871)],
    vol_shock=risk.VolShockRules(
        up=0.40,
        down=0.25,
        short_term_power=0.3,
        long_term_power=0.13,
        min_days=1.0,
        min_vol_up=0.5,
        min_vol_down=0.5,
    ),
    skew=risk.SkewRules(
        linear_cap=0.25,
        linear_cap_slope=-0.1,
        abs_cap=0.25,
        abs_cap_slope=-0.1,
        min_width=0.01,
        width_scale=4.0,
        width_vol=0.6,
    ),
    forward=risk.ForwardRules(up=0.035, down=-0.035, add_factor=0.5, mult_factor=2.0),
    discount=risk.OptionDiscountRules(long_factor=0.98, long_rate=0.1, short_factor=1.02, short_rate=0.1),
    loss_factor=risk.MarginRate(initial=1.0, maintenance=0.8),
    perpetual_rate=risk.MarginRate(initial=0.015, maintenance=0.0075),
    short_option_rate=risk.MarginRate(initial=0.0025, maintenance=0.0015),
)
ACCOUNT_RULES = risk.AccountMarginRules(
    confidence_threshold=0.55, confidence_scale=0.4, peg_threshold=0.99, peg_factor=4.0
)
PERPETUAL = products.LinearPerpetual("BTC", quote="USDC", settlement="USDC")


def option(kind, strike, quantity, **given):
    contract = products.ListedOption("BTC", quote="USDC", strike=strike, expiry=EXPIRY, kind=kind)
    discount = math.exp(-0.05 * 30 / 365)
    return risk.MarginOption(
        f"{kind} {strike:.0f}", contract, quantity, forward=100_500.0, vol=0.55, discount=discount, **given
    )


def token(quantity):
    haircut = risk.MarginRate(initial=0.14, maintenance=0.126)
    return risk.MarginCollateral("cbBTC", quantity, price=100_000.0, haircut=haircut)


def account(cash, *, cash_price=1.0, **held):
    bucket = risk.MarginBucket("BTC", spot=100_000.0, rules=RULES, **held)
    return risk.MarginAccount("USDC", cash=cash, cash_price=cash_price, buckets=[bucket], rules=ACCOUNT_RULES)


def hedged(quantity, **feeds):
    perpetuals = [risk.MarginPerpetual("hedge", PERPETUAL, quantity, price=100_000.0)] if quantity else []
    return account(60_000.0, options=[option("put", 95_000.0, -1.0)], perpetuals=perpetuals, **feeds)


def test_the_published_example_crosses():
    options = [option("call", 100_000.0, -0.1), option("call", 115_000.0, 0.1)]
    margin = risk.portfolio_margin(account(2_000.0, options=options, collateral=[token(0.1)]), as_of=NOW)
    assert margin.settlement == "USDC"
    assert margin.mark_to_market == pytest.approx(11_531.14, abs=0.0051)
    assert margin.maintenance_margin == pytest.approx(9_342.34, abs=0.01)
    assert margin.initial_margin == pytest.approx(8_963.89, abs=0.01)
    bucket = margin.bucket_records().to_records()[0]
    assert (bucket["underlying"], bucket["shock"]) == ("BTC", "23")
    assert bucket["worst_loss"] == pytest.approx(-1_142.25, abs=0.0051)
    addends = margin.records().to_dict()
    assert sum(addends["initial"]) == pytest.approx(margin.initial_margin)
    assert sum(addends["maintenance"]) == pytest.approx(margin.maintenance_margin)
    scenarios = margin.scenario_records().to_dict()
    assert scenarios["shock"][-2:] == ["skew", "forward"]
    assert scenarios["vol_shock"][:4] == ["up", "up", "static", "down"]
    positions = margin.position_records().to_dict()
    assert sum(positions["worst_pnl"]) == pytest.approx(bucket["worst_loss"])


def test_each_direction_has_its_own_volatility_floor():
    def rules(**floors):
        return risk.VolShockRules(
            up=0.4, down=0.25, short_term_power=0.3, long_term_power=0.13, min_days=1.0, **floors
        )

    assert repr(rules(min_vol_up=0.5, min_vol_down=0.0)) == (
        "VolShockRules(up=0.4, down=0.25, min_vol_up=0.5, min_vol_down=0)"
    )
    with pytest.raises(TypeError, match="min_vol_down"):
        rules(min_vol_up=0.5)


def test_a_hedge_lowers_the_requirement():
    without, held = (risk.portfolio_margin(hedged(quantity), as_of=NOW) for quantity in (0.0, -0.35))
    assert held.mark_to_market == pytest.approx(without.mark_to_market)
    assert held.initial_margin > without.initial_margin
    assert held.maintenance_margin > without.maintenance_margin
    assert without.bucket_records().to_dict()["hedge_offset"][0] == pytest.approx(0.0)
    assert held.bucket_records().to_dict()["hedge_offset"][0] > 0.0


@pytest.mark.parametrize("feed", ["spot_confidence", "perpetual_confidence"])
def test_low_confidence_moves_initial_margin_only(feed):
    before = risk.portfolio_margin(hedged(-0.35), as_of=NOW)
    after = risk.portfolio_margin(hedged(-0.35, **{feed: 0.5}), as_of=NOW)
    assert after.maintenance_margin == before.maintenance_margin
    # 0.4 of 135,000 of notional, times one less 0.5.
    assert before.initial_margin - after.initial_margin == pytest.approx(27_000.0)


def test_the_supplementary_stresses_cross():
    held = account(
        1_000.0,
        perpetuals=[risk.MarginPerpetual("hedge", PERPETUAL, -0.5, price=100_000.0)],
        collateral=[token(0.5)],
    )
    move = risk.UnderlyingStress("BTC", spot_shock=-0.4, collateral_basis=-0.05)
    stress = risk.stress_margin_account(held, [move], as_of=NOW)
    assert (stress.settlement, stress.mark_to_market) == ("USDC", 51_000.0)
    assert stress.total() == pytest.approx(-1_500.0)
    assert stress.stressed_value() == pytest.approx(49_500.0)
    assumed = risk.CloseoutAssumption("BTC", price_spread=0.001, vol_spread=0.02, linear_depth=0.25, option_depth=1.0)
    cost = risk.closeout_cost(held, [assumed], as_of=NOW)
    assert cost.records().to_dict()["pnl"] == pytest.approx([-100.0, -100.0])


def test_a_scenario_reads_back():
    scenario = risk.MarginScenario(0.1, risk.MarginVolShock.Down, dampening=0.5)
    assert (scenario.spot_shock, scenario.vol_shock, scenario.dampening) == (0.1, risk.MarginVolShock.Down, 0.5)


def test_refusals_name_the_reason():
    with pytest.raises(ValueError, match="option confidence is not valid"):
        risk.portfolio_margin(account(0.0, options=[option("call", 1e5, 1.0, confidence=2.0)]), as_of=NOW)
    with pytest.raises(ValueError, match="expired"):
        risk.portfolio_margin(account(0.0, options=[option("call", 1e5, 1.0)]), as_of=EXPIRY + dt.timedelta(seconds=1))
    with pytest.raises(ValueError, match="holds nothing on SOL"):
        risk.stress_margin_account(hedged(0.0), [risk.UnderlyingStress("SOL")], as_of=NOW)
    with pytest.raises(ValueError, match="linear_depth"):
        assumed = risk.CloseoutAssumption(
            "BTC", price_spread=0.0, vol_spread=0.0, linear_depth=0.0, option_depth=1.0
        )
        risk.closeout_cost(hedged(0.0), [assumed], as_of=NOW)
