"""Credit index series rolls, from Python.

A series rolls every six months from its family's
anchor, matures three months after its roll and its tenor on, and keeps that
maturity off the run, as Rust's `CreditIndexTemplate` reads them.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

D = datetime.date


def test_series_roll_and_mature_on_the_standard_dates():
    assert hlx.credit.series_roll("CDX.NA.IG", 45) == D(2025, 9, 20)
    assert hlx.credit.on_the_run("CDX.NA.IG", D(2026, 5, 21)) == 46
    assert hlx.credit.on_the_run("ITRAXX.EUROPE", D(2026, 5, 21)) == 45
    assert hlx.credit.series_maturity("CDX.NA.IG", 46, "5Y") == D(2031, 6, 20)
    with pytest.raises(ValueError):
        hlx.credit.on_the_run("CDX.NA.XO", D(2026, 5, 21))


def test_an_off_the_run_contract_keeps_its_launch_maturity():
    off = hlx.products.index_credit_default_swap("CDX.NA.IG", D(2026, 5, 21), 44, "5Y", notional=1e7)
    dates = dict(hlx.credit.premium_contract(off).contract_dates())
    assert dates["maturity"] == hlx.credit.series_maturity("CDX.NA.IG", 44, "5Y") == D(2030, 6, 20)


def test_high_yield_rolls_on_the_27th_and_matures_on_the_20th():
    assert hlx.credit.series_roll("CDX.NA.HY", 47) == D(2026, 9, 27)
    assert hlx.credit.on_the_run("CDX.NA.IG", D(2026, 9, 22)) == 47
    assert hlx.credit.on_the_run("CDX.NA.HY", D(2026, 9, 22)) == 46
    assert hlx.credit.on_the_run("CDX.NA.HY", D(2026, 9, 27)) == 47
    assert hlx.credit.series_maturity("CDX.NA.HY", 47, "5Y") == D(2031, 12, 20)


def test_crossover_rolls_with_itraxx_europe():
    for day in (D(2026, 3, 19), D(2026, 3, 20), D(2026, 11, 18)):
        assert hlx.credit.on_the_run("ITRAXX.XOVER", day) == hlx.credit.on_the_run("ITRAXX.EUROPE", day)
    assert hlx.credit.series_maturity("ITRAXX.XOVER", 46, "5Y") == D(2031, 12, 20)


@pytest.mark.parametrize(
    ("family", "series", "currency", "hazard", "recovery"),
    [("CDX.NA.HY", 47, "USD", 0.05 / 0.7, 0.30), ("ITRAXX.XOVER", 46, "EUR", 0.05 / 0.6, 0.40)],
)
def test_a_new_family_books_at_500_basis_points(family, series, currency, hazard, recovery):
    """On a flat hazard a contract's fair spread is close to the hazard times
    the loss, here 500 basis points: a contract carrying that coupon is worth
    little, where one carrying 100 would be worth a sixth of its notional."""
    trade = D(2026, 11, 18)
    swap = hlx.products.index_credit_default_swap(family, trade, series, "5Y", notional=1e7)
    dates = dict(hlx.credit.premium_contract(swap).contract_dates())
    assert dates["maturity"] == hlx.credit.series_maturity(family, series, "5Y") == D(2031, 12, 20)
    market = (
        hlx.MarketContext(trade)
        .with_discount(currency, flat_curve(trade, 0.03, [D(2032, 6, 20), D(2037, 6, 20)]))
        .with_credit_curve(f"{family}.{series}v1", hlx.curves.SurvivalCurve.flat_hazard(trade, hazard), recovery)
    )
    assert swap.par_rate(market) == pytest.approx(0.05, abs=0.003)
    assert abs(swap.npv(market)) < 0.015 * 1e7


def test_an_unregistered_family_names_the_four():
    with pytest.raises(ValueError) as refused:
        hlx.credit.on_the_run("CDX.NA.XO", D(2026, 5, 21))
    for family in ("CDX.NA.IG", "CDX.NA.HY", "ITRAXX.EUROPE", "ITRAXX.XOVER"):
        assert family in str(refused.value)


def test_a_high_yield_identity_past_version_one_is_read():
    market = hlx.MarketContext(D(2026, 11, 18)).with_credit_curve(
        "CDX.NA.HY.46v3", hlx.curves.SurvivalCurve.flat_hazard(D(2026, 11, 18), 0.05), 0.30
    )
    _curve, recovery = market.credit_curve("CDX.NA.HY.46v3")
    assert recovery == pytest.approx(0.30)
