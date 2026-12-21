"""The simulated repack gap through the package: the crisis pin and its
labels, the simulation's charge, legs and profile, its reproducibility and
its reduction to the correlated closed form, the settings refusals, and risk
on common random numbers.

"""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
VALUATION = D(2026, 1, 1)
ISSUER = "ACME/SeniorUnSec/XR14/USD"
FACE = 1_000_000.0
INDEX = "USD-SOFR-TERM-3M"


def curve() -> hlx.curves.DiscountCurve:
    nodes = [(D(2026 + i, 1, 1), math.exp(-0.033 * (D(2026 + i, 1, 1) - VALUATION).days / 365.0)) for i in range(1, 16)]
    return hlx.curves.DiscountCurve(VALUATION, nodes)


def market(correlation=-0.3, crisis=(0.05, 0.02, 0.3)) -> hlx.MarketContext:
    c = curve()
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", c)
        .with_projection(INDEX, c)
        .with_credit_curve(ISSUER, hlx.curves.SurvivalCurve.flat_hazard(VALUATION, 0.03), 0.05)
        .with_hull_white("USD", 0.03, 0.01)
        .with_credit_intensity(ISSUER, "USD", 0.2, 0.01, correlation)
        .with_credit_crisis(ISSUER, *crisis)
    )


def note(**kw) -> hlx.Instrument:
    bond = hlx.products.callable_bond(
        hlx.products.fixed_rate_bond(
            "USD", D(2026, 2, 2), D(2032, 2, 2), coupon=0.06, frequency="Annual", day_count="30/360", face=FACE
        ),
        [],
    )
    swap = hlx.products.asset_swap(
        bond, D(2026, 2, 2), INDEX, "3M", notional=FACE, dirty_price=100.0, spread=0.008
    )
    return hlx.products.repack_note(swap, ISSUER, notional=FACE, **kw)


def test_the_crisis_labels_are_listed():
    labels = [key for kind, key in market().contents() if kind == "watched"]
    for suffix in ("CRISIS-RATE", "CRISIS-JUMP-MEAN", "CRISIS-DEFAULT"):
        assert f"CR-{ISSUER}-{suffix}" in labels


def test_the_simulation_reports_its_legs_and_profile():
    sim = hlx.credit.simulate_repack_gap(note(), market(), paths=500)
    assert sim.charge() > 0.0 and sim.standard_error() > 0.0
    legs = sim.legs()
    assert legs.columns == ["leg", "charge"]
    assert list(legs["leg"]) == ["diffusive_default", "crisis_default", "trigger_gapped", "trigger_slow"]
    assert sum(legs["charge"]) == pytest.approx(sim.charge(), rel=1e-12)
    profile = sim.profile()
    assert profile.columns == ["date", "default_weight", "expected_gap", "pfe"]
    assert len(profile["date"]) == 24
    assert "SimulatedGap" in repr(sim)


def test_the_same_seed_gives_the_same_numbers():
    a = hlx.credit.simulate_repack_gap(note(), market(), paths=500)
    b = hlx.credit.simulate_repack_gap(note(), market(), paths=500)
    assert a.charge() == b.charge()
    assert list(a.profile()["pfe"]) == list(b.profile()["pfe"])
    other = hlx.credit.simulate_repack_gap(note(), market(), paths=500, seed=99)
    assert other.charge() != a.charge()


def test_without_crises_the_simulation_is_the_correlated_engine():
    m = market(crisis=(0.0, 0.0, 0.0))
    sim = hlx.credit.simulate_repack_gap(note(), m, paths=5000)
    closed = hlx.credit.repack_gap(note(engine="correlated"), m).charge()
    assert abs(sim.charge() - closed) <= 3.0 * sim.standard_error()


def test_a_trigger_is_priced_by_the_simulation():
    monitoring = [VALUATION + datetime.timedelta(days=30 * k) for k in range(1, 72)]
    trigger = hlx.products.ValuationTrigger(0.75, monitoring, 10)
    sim = hlx.credit.simulate_repack_gap(note(trigger=trigger), market(), paths=500)
    assert sum(sim.legs()["charge"]) == pytest.approx(sim.charge(), rel=1e-12)
    with pytest.raises(hlx.PricingError, match="simulate_repack_gap"):
        hlx.credit.repack_gap(note(trigger=trigger), market())


def test_the_settings_refusals():
    for kw in ({"paths": 1}, {"paths": 3}, {"pfe_quantile": 1.0}):
        with pytest.raises(ValueError):
            hlx.credit.simulate_repack_gap(note(), market(), **kw)
    with pytest.raises(hlx.PricingError, match="CRISIS-DEFAULT"):
        hlx.credit.simulate_repack_gap(note(), market(crisis=(0.05, 0.02, 1.2)), paths=10)


def test_simulated_risk_is_a_table_of_inputs():
    risk = hlx.credit.simulate_repack_gap_risk(note(), market(crisis=(0.0, 0.0, 0.0)), paths=200)
    assert risk.columns == ["input", "value"]
    inputs = list(risk["input"])
    assert any("CRISIS-RATE" in i for i in inputs)
    assert any(v != 0.0 for v in risk["value"])


def test_a_stochastic_recovery_never_lowers_the_charge_and_vanishes_at_zero():
    fixed = hlx.credit.simulate_repack_gap(note(), market(), paths=500)
    spread = hlx.credit.simulate_repack_gap(note(), market(), paths=500, recovery_volatility=0.03)
    tight = hlx.credit.simulate_repack_gap(note(), market(), paths=500, recovery_volatility=1e-9)
    assert spread.charge() >= fixed.charge()
    assert tight.charge() == pytest.approx(fixed.charge(), abs=1e-6 * max(abs(fixed.charge()), 1.0))
    with pytest.raises(ValueError, match="recovery volatility"):
        hlx.credit.simulate_repack_gap(note(), market(), paths=500, recovery_volatility=-0.1)


def test_a_cross_currency_note_is_simulated_and_more_fx_volatility_charges_more():
    euro = hlx.curves.DiscountCurve(
        VALUATION,
        [(D(2026 + i, 1, 1), math.exp(-0.022 * (D(2026 + i, 1, 1) - VALUATION).days / 365.0)) for i in range(1, 16)],
    )
    bond = hlx.products.callable_bond(
        hlx.products.fixed_rate_bond(
            "EUR", D(2026, 2, 2), D(2032, 2, 2), coupon=0.04, frequency="Annual", day_count="30/360", face=FACE
        ),
        [],
    )
    swap = hlx.products.asset_swap(
        bond, D(2026, 2, 2), INDEX, "3M", notional=FACE, dirty_price=100.0, spread=0.008, fx_rate=1.10
    )
    xnote = hlx.products.repack_note(swap, ISSUER, notional=FACE)
    assert xnote.npv_currency() == "USD"

    def cross(fx_vol):
        return (
            market(crisis=(0.2, 0.05, 0.1))
            .with_discount("EUR", euro, collateral="USD")
            .with_hull_white("EUR", 0.02, 0.008)
            .with_fx_rates([("EUR", "USD", 1.08)])
            .with_fx_vols(hlx.vols.FxVolSurface("EUR", "USD", VALUATION, [(D(2033, 1, 1), fx_vol, 0.0, 0.0)]))
            .with_fx_rate_correlation("EUR", "USD", "USD", 0.2)
            .with_fx_rate_correlation("EUR", "USD", "EUR", -0.1)
            .with_fx_credit_correlation("EUR", "USD", ISSUER, -0.3)
            .with_rate_correlation("EUR", "USD", 0.6)
            .with_credit_intensity(ISSUER, "EUR", 0.2, 0.01, 0.05)
            .with_credit_intensity(ISSUER, "USD", 0.2, 0.01, -0.3)
        )

    calm = hlx.credit.simulate_repack_gap(xnote, cross(0.05), paths=500).charge()
    wild = hlx.credit.simulate_repack_gap(xnote, cross(0.20), paths=500).charge()
    assert wild > max(calm, 0.0)
    with pytest.raises(hlx.PricingError, match="simulate_repack_gap"):
        xnote.npv(cross(0.10))
