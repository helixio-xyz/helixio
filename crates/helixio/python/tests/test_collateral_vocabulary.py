"""One word per idea. `collateral` is a currency
code, `csa` is the agreement (named by its currency or its overnight index),
and the market's discount verbs are all keyed by currency and collateral."""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

D = datetime.date
VAL = D(2026, 10, 19)
DATES = [D(2027, 10, 19), D(2031, 10, 18), D(2036, 10, 16)]


def market():
    return (
        hlx.MarketContext(VAL)
        .with_discount("USD", flat_curve(VAL, 0.03, DATES))
        .with_discount("EUR", flat_curve(VAL, 0.04, DATES))
        .with_discount("TRY", flat_curve(VAL, 0.30, DATES), collateral="USD")
        .with_discount("EUR", flat_curve(VAL, 0.038, DATES), collateral="USD")
        .with_discount("USD", flat_curve(VAL, 0.032, DATES), collateral="EUR")
        .with_projection("USD-SOFR", flat_curve(VAL, 0.03, DATES))
        .with_discount_via("TRY", "USD", collateral="EUR")
    )


# --- the market -------------------------------------------------------------------


def test_own_and_cross_curves_pin_through_one_verb():
    m = market()
    assert ("discount", "USD") in m.contents()
    assert ("discount", "TRY-CSA-USD") in m.contents()
    m.curve("discount(USD)")
    m.curve("discount(TRY-CSA-USD)")


def test_a_derived_curve_reads_back_its_hub():
    m = market()
    assert m.discount_via("TRY", collateral="EUR") == "USD"
    assert m.discount_via("EUR", collateral="USD") is None


def test_one_reader_serves_own_and_derived_factors():
    m = market()
    date = DATES[1]
    own = m.discount_factor("USD", date)
    assert own == pytest.approx(m.discount_factor("USD", date, collateral="USD"))
    derived = m.discount_factor("TRY", date, collateral="EUR")
    expected = (
        m.discount_factor("EUR", date)
        * m.discount_factor("TRY", date, collateral="USD")
        / m.discount_factor("EUR", date, collateral="USD")
    )
    assert derived == pytest.approx(expected, abs=1e-14)


@pytest.mark.parametrize("bad", ["EUR-ESTR", "USD-CSA-EUR"])
def test_collateral_that_is_not_a_currency_is_refused(bad):
    with pytest.raises(ValueError, match="collateral is a currency code"):
        hlx.MarketContext(VAL).with_discount("TRY", flat_curve(VAL, 0.3, DATES), collateral=bad)


# --- the trade ----------------------------------------------------------------------


def draft():
    return hlx.templates.get("USD-SOFR-OIS").swap(VAL).with_notional(10e6).with_fixed_rate(0.03)


def test_a_csa_by_currency_or_by_index_gives_the_same_key_on_a_draft():
    by_currency = draft().with_csa("EUR").build()
    by_index = draft().with_csa("EUR-ESTR").build()
    assert dict(by_currency.market_data_needs())["discount"] == "USD-CSA-EUR"
    assert dict(by_index.market_data_needs())["discount"] == "USD-CSA-EUR"
    assert by_currency.npv(market()) == by_index.npv(market())


def ccs(csa):
    return (
        hlx.templates.get("TRY-USD-CCS")
        .with_csa(csa)
        .cross_currency_swap(D(2026, 10, 21), D(2031, 10, 21), notional=1e7, fx_rate=1 / 49.5, fixed_rate=0.35)
    )


@pytest.mark.parametrize("csa", ["EUR-ESTR", "EUR"])
def test_a_template_takes_the_same_verb_in_both_forms(csa):
    assert dict(ccs(csa).market_data_needs())["foreign_discount"] == "TRY-CSA-EUR"


def test_a_currency_resolves_to_its_default_overnight_index_on_a_template():
    m = market().with_fx_rates([("TRY", "USD", 1 / 49.5)])
    assert ccs("EUR").npv(m) == ccs("EUR-ESTR").npv(m)


def test_a_currency_without_a_default_index_is_refused_on_a_template():
    with pytest.raises(ValueError, match="RON.*overnight index code"):
        hlx.templates.get("TRY-USD-CCS").with_csa("RON")


@pytest.mark.parametrize("bad", ["EURO", "E", "EUR-NOT-AN-INDEX"])
def test_a_malformed_csa_is_refused(bad):
    with pytest.raises(ValueError):
        draft().with_csa(bad)


def test_a_malformed_csa_names_both_forms():
    with pytest.raises(ValueError, match="collateral currency.*overnight index"):
        draft().with_csa("EURO")


def test_a_raw_discount_key_has_its_own_verb():
    trade = draft().with_discount_key("CSA-ACME-2026").build()
    assert dict(trade.market_data_needs())["discount"] == "CSA-ACME-2026"


# --- recipes --------------------------------------------------------------------------


def test_a_recipe_round_trips_its_hub():
    recipe = hlx.curves.RecipeSpec("TRY-CSA-EUR", "TRY", via="USD").to_recipe()
    assert recipe.discount_via() == "USD"
    again = hlx.curves.RecipeSpec.of("TRY-CSA-EUR", recipe).to_recipe()
    assert again.discount_via() == "USD"
