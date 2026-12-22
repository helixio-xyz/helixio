"""Inputs pinned by hand under a carry and roll: held at today's values,
listed, and asked of no source. One that nothing provides is still refused.

Every market here is flat and made up, so a held input leaves nothing to roll.
"""

import datetime

import pytest

import helixio as hlx

d = datetime.date
TODAY = d(2026, 11, 20)
TENORS = ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"]
ACME, ISIN, ZN = "ACME/SeniorUnSec/XR14/USD", "US0000000004", "CBOT-ZN-2027-12"
FLAT_VOL = hlx.vols.FutureOptionVolSurface.flat(TODAY, 0.2)


def rates():
    return (
        hlx.MarketContext(TODAY)
        .with_recipe_quotes("USD", {"USD-SOFR-OIS": dict.fromkeys(TENORS, 0.04)})
        .with_recipe_quotes("EUR", {"EUR-ESTR-OIS": dict.fromkeys(TENORS, 0.02)})
    )


def credit(m, hazard=0.02):
    return m.with_credit_curve(ACME, hlx.curves.SurvivalCurve.flat_hazard(TODAY, hazard), 0.4)


def spec():
    return hlx.bonds.BondSpec(
        ISIN, "USD", "2023-11-15", "2033-11-15",
        coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA",
    )


def fx_vols(m):
    smiles = [(d(2027, 1, 15), 0.07, 0.0, 0.001), (d(2028, 6, 15), 0.07, 0.0, 0.001)]
    return m.with_fx_vols(hlx.vols.FxVolSurface("EUR", "USD", TODAY, smiles))


P = hlx.products
CDS = P.credit_default_swap(TODAY, ACME, "USD", "5Y", notional=1e7, coupon=0.01)
EQUITY = P.equity_option("SIM", "USD", strike=100.0, expiry=d(2027, 12, 15), kind="call", quantity=1_000.0)
FX = P.fx_option(
    "EUR", "USD", base_amount=1e6, kind="call", expiry=d(2027, 12, 15), value_date=d(2027, 12, 17), strike=1.16
)
FUTURE = P.bond_future_option(
    ZN, d(2027, 11, 19), strike=110.0, currency="USD", kind="call", premium_style="paid", exercise="european"
)
BOND = P.callable_bond(spec().to_bond(), [], security_spread=ISIN)

CASES = {
    "credit": (CDS, lambda m: m, credit, "credit(", ACME),
    "equity spot": (
        EQUITY, lambda m: m.with_equity_vols("SIM", FLAT_VOL),
        lambda m: m.with_equity_spot("SIM", 105.0), "equity_spot(", "SIM",
    ),
    "fx vol": (FX, lambda m: m.with_fx_rates({"EUR/USD": 1.16}), fx_vols, "fx_vol(", "EUR/USD"),
    "fx spot": (FX, fx_vols, lambda m: m.with_fx_rates({"EUR/USD": 1.16}), "fx(", "EUR/USD"),
    "future price": (
        FUTURE, lambda m: m.with_future_option_vols(ZN, FLAT_VOL),
        lambda m: m.with_future_price(ZN, 111.0), "future_price(", ZN,
    ),
    "bond quote": (
        BOND, lambda m: m.with_securities([spec()]),
        lambda m: m.with_bond_quote(ISIN, 98.5, "clean"), "spread(", ISIN,
    ),
}


def carry_roll(product, market):
    return hlx.Book([("X", product, 1.0)], market=market).carry_roll("3M")


@pytest.mark.parametrize("name", CASES)
def test_a_hand_pinned_input_is_held_and_listed(name):
    product, rest, pin, kind, key = CASES[name]
    report = carry_roll(product, pin(rest(rates())))
    assert any(kind in held and key in held for held in report.held()), report.held()
    assert abs(report.amount("roll")) < 1.0


@pytest.mark.parametrize("name", CASES)
def test_an_input_nobody_pinned_is_refused_by_name(name):
    product, rest, _, _, key = CASES[name]
    with pytest.raises(hlx.SnapshotError, match=key):
        carry_roll(product, rest(rates()))


class Desk:
    """Rates and one credit ladder."""

    def recipes(self, _ask):
        return [hlx.curves.RecipeSpec("USD", "USD", [("swaps", "USD-SOFR-OIS")], {"SOFR": "telescoping"})]

    def fetch(self, _demand, as_of):
        return hlx.MarketData(
            strips=[("USD-SOFR-OIS", as_of, [(t, 0.04) for t in TENORS])],
            credit=[(ACME, as_of, 0.4, 0.01, [("5Y", 0.01, "spread")])],
        )


def test_a_curve_pinned_over_a_fetched_one_is_the_one_held():
    book = hlx.Book([("X", CDS, 1.0)], market=hlx.MarketContext(TODAY).with_data_source(Desk()))
    book.fetch_market_data(as_of=TODAY)
    fetched = book.market_context()
    by_hand = carry_roll(CDS, credit(rates()))
    report = carry_roll(CDS, credit(fetched))
    assert abs(report.amount("roll")) < 1.0
    assert report.amount("carry") == pytest.approx(by_hand.amount("carry"), rel=1e-6)
