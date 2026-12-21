"""Independent controls for weighted positive parts and interval loss."""

from math import exp

import pytest

import helixio as hlx


def test_weighted_exposure_and_unilateral_default():
    profile = hlx.ExposureProfile(
        [0.5, 1.0], [[-40, 60], [100, -20], [999, 999]], weights=[3, 1, 0], quantile=0.75
    )
    assert profile.records().to_dict() == {
        "years": [0.5, 1.0], "ee": [25, 45], "ene": [30, 5], "pfe": [0, 60]
    }
    result = profile.adjustments(
        [0.99, 0.98], [0.97, 0.90], [1, 1], [0, 0],
        counterparty_recovery=0.4, own_recovery=0.5,
    )
    loss = 0.6 * (25 * 0.99 * 0.03 + 45 * 0.98 * 0.07)
    assert result == pytest.approx({"cva": loss, "dva": 0, "fva": 0, "net": -loss})


def test_joint_default_and_funding_against_constant_intensities():
    profile = hlx.ExposureProfile([2.0], [[200.0], [-100.0]])
    result = profile.adjustments(
        [1], [exp(-0.06)], [exp(-0.02)], [0.01],
        counterparty_recovery=0.4, own_recovery=0.5,
    )
    mass = 1 - exp(-0.08)
    assert result["cva"] == pytest.approx(100 * 0.6 * 0.75 * mass)
    assert result["dva"] == pytest.approx(50 * 0.5 * 0.25 * mass)
    assert result["fva"] == pytest.approx(100 * 0.01 * mass / 0.04)
    assert result["net"] == pytest.approx(result["dva"] - result["cva"] - result["fva"])


@pytest.mark.parametrize("paths", [[], [[1]], [[1, float("nan")]]])
def test_bad_exposure_paths(paths):
    with pytest.raises(ValueError):
        hlx.ExposureProfile([1, 2], paths)


def test_calls_include_pending_transfers_and_closeout_freezes_settled_margin():
    csa = hlx.MarginAgreement(counterparty_threshold=10, own_threshold=5, minimum_transfer=5,
                              initial_balance=2, settlement_lag=2, margin_period=1)
    assert csa.schedule([30, 32, 35, -15, 0, 4]).to_dict() == {
        "call": [18, 0, 5, -35, 10, 0],
        "balance": [2, 2, 20, 20, 25, -10],
        "closeout_collateral": [2, 2, 2, 20, 20, 25],
        "net": [28, 30, 33, -35, -20, -21],
    }


def test_call_spacing_independent_amount_and_immediate_margin():
    csa = hlx.MarginAgreement(independent_amount=-2, call_every=2)
    assert csa.schedule([10, 15, -10, 7]).to_dict()["net"] == [2, 7, 2, 19]
    p = hlx.MarginAgreement().profile([1, 2], [[40, -5], [-10, 70]])
    assert p.records().to_dict()["pfe"] == [0, 0]


@pytest.mark.parametrize("terms", [{"minimum_transfer": -1}, {"call_every": 0},
                                   {"initial_balance": float("nan")}, {"own_threshold": -5}])
def test_bad_margin_terms(terms):
    with pytest.raises(ValueError):
        hlx.MarginAgreement(**terms)


def test_conditional_default_risk_and_matched_control():
    csa = hlx.MarginAgreement(margin_period=1)
    profile = csa.profile([1, 2], [[10, 40], [-10, -30]], weights=[1, 3])
    result = profile.wrong_way_adjustments(
        [1, 1], [[1, 0.8], [1, 1]], [1, 1], [0, 0],
        counterparty_recovery=0.4, own_recovery=0.4,
    )
    assert result.marginal_survival == pytest.approx([1, 0.95])
    assert result.conditional["cva"] == pytest.approx(0.9)
    assert result.independent["cva"] == pytest.approx(0.225)
    assert result.cva_change == pytest.approx(0.675)


@pytest.mark.parametrize("curves", [[[1.0]], [[0.9, 0.95]], [[0.9, 0]], [], [[1, 1], [1, 1]]])
def test_conditional_curve_validation(curves):
    profile = hlx.ExposureProfile([1, 2], [[1, 2]])
    with pytest.raises(ValueError):
        profile.wrong_way_adjustments([1, 1], curves, [1, 1], [0, 0],
                                      counterparty_recovery=0.4, own_recovery=0.4)


def test_security_haircuts_and_collateral_wrong_way_risk():
    agreement = hlx.MarginAgreement(margin_period=1)
    falling = hlx.CollateralPath([100, 100, 80], haircuts=[0, 0.10, 0.25])
    stable = hlx.CollateralPath([100] * 3, haircuts=[0, 0.10, 0.10])
    ledger = agreement.collateral_schedule([0.5, 1], [90, 90], falling).to_dict()
    assert ledger["balance"] == [90, 90]
    assert ledger["market_value"] == [100, 120]
    assert ledger["call_units"] == [1, 0.5]
    assert ledger["closeout_collateral"] == [0, 60]
    profile = agreement.collateral_profile([0.5, 1], [[90, 90]] * 2, [falling, stable])
    assert profile.records().to_dict()["ee"] == [90, 15]
    risk = profile.wrong_way_adjustments(
        [1, 1], [[1, 0.8], [1, 1]], [1, 1], [0, 0],
        counterparty_recovery=0.4, own_recovery=0.4,
    )
    assert risk.conditional["cva"] == pytest.approx(1.8)
    assert risk.independent["cva"] == pytest.approx(0.9)


def test_negative_interest_and_initial_collateral():
    agreement = hlx.MarginAgreement(initial_balance=90, minimum_transfer=1000)
    asset = hlx.CollateralPath([100] * 3, haircuts=[0.1] * 3, rates=[-0.02, 0.04])
    ledger = agreement.collateral_schedule([0.5, 0.75], [0, 0], asset).to_dict()
    assert ledger["remuneration"] == pytest.approx([-1, 0.99])
    assert ledger["units"] == pytest.approx([0.99, 0.9999])
    assert ledger["net"] == pytest.approx([-89.1, -89.991])


@pytest.mark.parametrize("terms", [
    {"prices": [1, 0]}, {"prices": [1, float("inf")]},
    {"prices": [1, 1], "haircuts": [0, 1]}, {"prices": [1, 1], "rates": []},
    {"prices": [1, 1], "haircuts": [0]}, {"prices": [1, 1], "rates": [float("nan")]},
])
def test_invalid_collateral_path(terms):
    with pytest.raises(ValueError):
        hlx.CollateralPath(**terms)


def test_collateral_must_align_with_paths():
    agreement = hlx.MarginAgreement()
    asset = hlx.CollateralPath([1, 1])
    with pytest.raises(ValueError):
        agreement.collateral_profile([1], [[10], [20]], [asset])
    with pytest.raises(ValueError):
        agreement.collateral_schedule([1, 2], [10, 20], asset)


def test_basket_matches_single_asset_for_lagged_calls_and_interest():
    path = hlx.CollateralPath([100, 90, 92, 85, 110], haircuts=[0.1] * 5, rates=[0.03, -0.02, 0, 0.01])
    csa = hlx.MarginAgreement(initial_balance=25, settlement_lag=1, margin_period=1)
    times, values = [0.25, 0.5, 0.75, 1], [80, -35, 110, 10]
    basket = hlx.CollateralBasket([hlx.CollateralAsset("bond", path, [0.01] * 5)])
    reference = csa.collateral_schedule(times, values, path).to_dict()
    actual = csa.basket_schedule(times, values, basket).to_dict()
    for field, expected in reference.items():
        assert actual["portfolio_net" if field == "net" else field] == pytest.approx(expected)


def test_cost_ranking_and_inventory_limits_after_haircuts():
    path = hlx.CollateralPath([10] * 3)
    bond = hlx.CollateralPath([10] * 3, haircuts=[0.5] * 3)
    assets = [
        hlx.CollateralAsset("bond", bond, [0.01, 0.01, 0.004], inventory=10, group="A"),
        hlx.CollateralAsset("bill", path, [0.015] * 3, limit=0.4, group="A"),
        hlx.CollateralAsset("cash", path, [0.03] * 3),
    ]
    basket = hlx.CollateralBasket(assets, group_limits={"A": 0.6})
    csa = hlx.MarginAgreement()
    ledger = csa.basket_schedule([1, 2], [100, 100], basket).to_dict()
    assert ledger["committed"] == pytest.approx([20, 40, 40, 50, 10, 40])
    assert ledger["units"] == pytest.approx([4, 4, 4, 10, 1, 4])
    assert ledger["call"] == pytest.approx([20, 40, 40, 30, -30, 0])
    assert ledger["annual_cost"] == pytest.approx([0.4, 0.6, 1.2, 0.4, 0.15, 1.2])
    retained = hlx.CollateralBasket(assets, group_limits={"A": 0.6}, substitute=False)
    assert csa.basket_schedule([1, 2], [100, 100], retained).to_dict()["call"][3:] == pytest.approx([0]*3)


def test_basket_wrong_way_risk_uses_frozen_positions():
    def basket(end):
        bond = hlx.CollateralPath([100, 100, end])
        cash = hlx.CollateralPath([1] * 3)
        return hlx.CollateralBasket([
            hlx.CollateralAsset("bond", bond, [0.01] * 3, limit=0.5),
            hlx.CollateralAsset("cash", cash, [0.02] * 3),
        ])
    csa = hlx.MarginAgreement(margin_period=1)
    profile = csa.basket_profile([1, 2], [[100, 100]] * 2, [basket(60), basket(100)])
    assert profile.records().to_dict()["ee"] == pytest.approx([100, 10])
    risk = profile.wrong_way_adjustments(
        [1, 1], [[1, 0.8], [1, 1]], [1, 1], [0, 0], counterparty_recovery=0.4, own_recovery=0.4
    )
    assert risk.cva_change == pytest.approx(0.6)


def test_basket_rejects_ambiguous_or_infeasible_terms():
    path = hlx.CollateralPath([1, 1])
    a = hlx.CollateralAsset("A", path, [0, 0], inventory=1)
    with pytest.raises(ValueError):
        hlx.CollateralBasket([a, a])
    with pytest.raises(ValueError):
        hlx.CollateralAsset("A", path, [0])
    with pytest.raises(ValueError):
        hlx.CollateralBasket([a], group_limits={"missing": 0.5})
    with pytest.raises(ValueError, match="insufficient"):
        hlx.MarginAgreement().basket_schedule([1], [2], hlx.CollateralBasket([a]))


def test_lot_switching_cost_at_call_includes_pending_units():
    path = hlx.CollateralPath([10] * 5, haircuts=[0.2] * 5)
    bond = hlx.CollateralAsset("bond", path, [0.01] * 5, switching_fee=0.005, lot_size=2)
    basket = hlx.CollateralBasket([bond])
    csa = hlx.MarginAgreement(settlement_lag=1)
    rows = csa.basket_schedule([1, 2, 3, 4], [16, 16, -16, 0], basket).to_dict()
    assert rows["call_units"] == pytest.approx([2, 0, -4, 2])
    assert rows["switching_cost"] == pytest.approx([0.1, 0, 0.2, 0.1])
    assert rows["portfolio_net"] == pytest.approx([16, 0, -32, 16])
    with pytest.raises(ValueError, match="exact delivery"):
        csa.basket_schedule([1, 2, 3, 4], [15] * 4, basket)


def test_carry_horizon_changes_substitution_after_opening_balance():
    path = hlx.CollateralPath([1, 1])
    a = hlx.CollateralAsset("a", path, [0, 0.015], switching_fee=0.003)
    b = hlx.CollateralAsset("b", path, [0.01] * 2, switching_fee=0.003)
    csa = hlx.MarginAgreement(initial_balance=100)
    for horizon, fees in [(1, [0, 0]), (2, [0.3, 0.3])]:
        basket = hlx.CollateralBasket([a, b], holding_years=horizon)
        rows = csa.basket_schedule([1], [100], basket).to_dict()
        assert rows["switching_cost"] == pytest.approx(fees)


def test_invalid_lot_delivery_terms():
    path = hlx.CollateralPath([1, 1], rates=[0.02])
    for terms in [dict(lot_size=0), dict(lot_size=1), dict(switching_fee=-1)]:
        with pytest.raises(ValueError):
            hlx.CollateralAsset("a", path, [0, 0], **terms)
    with pytest.raises(ValueError):
        hlx.CollateralBasket([hlx.CollateralAsset("a", path, [0, 0])], holding_years=0)
