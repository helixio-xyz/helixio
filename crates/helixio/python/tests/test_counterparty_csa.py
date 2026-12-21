"""A counterparty's CSA decides a trade's discount key, from Python: three USD
swaps facing three counterparties report three keys, a book of them values
each on its own curve, the draft reads back its collateral, and a market
carries a master by choice.

The key, the master and the last-stated rule.
`Counterparty`, the draft verbs and the market pin.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve, on, risk_pair

D = datetime.date
VAL = D(2026, 3, 2)
DATES = [D(2031, 3, 2), D(2041, 3, 2)]
MEGABANK = hlx.Counterparty("MEGABANK", "EUR-ESTR")
ACME = hlx.Counterparty("ACME", "USD-SOFR")


def draft():
    return hlx.templates.get("USD-SOFR-OIS").swap(VAL).with_fixed_rate(0.03)


def own_market():
    return (
        hlx.MarketContext(VAL)
        .with_discount("USD", flat_curve(VAL, 0.04, DATES))
        .with_projection("USD-SOFR", flat_curve(VAL, 0.04, DATES))
    )


def test_the_counterparty_names_its_csa_and_the_key_a_trade_declares():
    assert MEGABANK.acronym == "MEGABANK" and MEGABANK.csa == "EUR-ESTR"
    assert MEGABANK.collateral_currency() == "EUR"
    assert MEGABANK.collateral_for("USD") == "USD-CSA-EUR"
    assert MEGABANK.collateral_for("EUR") == "EUR"
    assert ACME.collateral_for("USD") == "USD"
    assert repr(MEGABANK) == "Counterparty('MEGABANK', csa='EUR-ESTR')"
    with pytest.raises(ValueError, match="USD-SOFR-TERM-3M"):
        hlx.Counterparty("X", "USD-SOFR-TERM-3M")


def test_three_usd_swaps_three_discount_keys_each_on_its_own_curve():
    under_eur = draft().with_counterparty(MEGABANK).build()
    under_usd = draft().with_counterparty(ACME).build()
    plain = draft().build()
    own = own_market()
    with pytest.raises(hlx.MissingMarketInputError, match="USD-CSA-EUR"):
        under_eur.npv(own)
    assert under_usd.npv(own) == plain.npv(own)
    market = own.with_discount("USD", flat_curve(VAL, 0.035, DATES), collateral="EUR")
    book = hlx.Book().add("MEGABANK-10Y", under_eur, 1.0).add("ACME-10Y", under_usd, 1.0).add("HOUSE-10Y", plain, 1.0)
    assert on(book, market).npv() == pytest.approx(sum(t.npv(market) for _, t, _ in book.trades()))
    assert abs(under_eur.npv(market) - plain.npv(market)) > 1.0, "the EUR-CSA swap discounts on the lower curve"
    _, risk = risk_pair(book, market)
    inputs = risk.to_dict()["input"]
    assert any(i.startswith("discount(USD-CSA-EUR)") for i in inputs), inputs
    assert any(i.startswith("discount(USD) ") for i in inputs), inputs


def test_the_draft_reads_back_its_collateral_and_the_later_statement_wins():
    assert "under" not in repr(draft())
    assert "under USD-CSA-EUR" in repr(draft().with_counterparty(MEGABANK))
    assert "under" not in repr(draft().with_counterparty(ACME)), "a USD CSA is the family default"
    explicit_last = draft().with_counterparty(MEGABANK).with_csa("USD").build()
    counterparty_last = draft().with_csa("USD").with_counterparty(MEGABANK).build()
    own = own_market()
    assert explicit_last.npv(own) == draft().build().npv(own)
    with pytest.raises(hlx.MissingMarketInputError, match="USD-CSA-EUR"):
        counterparty_last.npv(own)
    # A draft is a value: refining one leaves the other untouched.
    base = draft()
    facing = base.with_counterparty(MEGABANK)
    assert "under" not in repr(base) and "under USD-CSA-EUR" in repr(facing)


def test_a_csa_is_named_by_the_currency_it_posts():
    own = own_market()
    market = own.with_discount("USD", flat_curve(VAL, 0.035, DATES), collateral="EUR")
    under_eur = draft().with_csa("EUR").build()
    under_usd = draft().with_csa("USD").build()
    assert "under USD-CSA-EUR" in repr(draft().with_csa("EUR"))
    assert "under" not in repr(draft().with_csa("USD"))
    with pytest.raises(hlx.MissingMarketInputError, match="USD-CSA-EUR"):
        under_eur.npv(own)
    assert under_eur.npv(market) == draft().with_counterparty(MEGABANK).build().npv(market)
    assert under_usd.npv(market) == draft().build().npv(market)
    assert "under" not in repr(draft().with_counterparty(MEGABANK).with_csa("USD")), "the last stated wins"


def test_a_market_carries_a_master_by_choice():
    bare = hlx.MarketContext(VAL)
    assert bare.try_counterparty("ACME") is None
    market = bare.with_counterparties([ACME, MEGABANK])
    assert market.counterparty("ACME").collateral_currency() == "USD"
    assert market.counterparty("MEGABANK").collateral_for("USD") == "USD-CSA-EUR"
    assert market.try_counterparty("NOBODY") is None
    assert market == bare, "a master is reference data, not a market input"
    facing = market.counterparty("MEGABANK")
    assert "under USD-CSA-EUR" in repr(draft().with_counterparty(facing))


def test_a_basis_only_sheet_prices_a_swap_facing_a_eur_csa_counterparty():
    """Marked under USD-CSA-EUR, the sheet
    solves EUR under USD, and USD under EUR is read off it through the switch."""
    market = (
        own_market()
        .with_recipe_quotes("EUR", {"EUR-ESTR-OIS": {"1Y": 0.024, "5Y": 0.025, "10Y": 0.027}})
        .with_fx_rates([("EUR", "USD", 1.14)])
        .with_recipe_quotes("USD-CSA-EUR", {"EUR-USD-ESTR-SOFR-BASIS": {"2Y": -0.0011, "5Y": -0.0014, "10Y": -0.0013}})
    )
    assert market.discount_via("USD", collateral="EUR") == "USD"
    swap = draft().with_maturity("5Y").with_notional(1e7).with_counterparty(MEGABANK).build()
    assert swap.npv(market) != draft().with_maturity("5Y").with_notional(1e7).build().npv(market)
