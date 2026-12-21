"""Every pin has a reader, in the shape its binder takes.

A model parameter pinned through `with_hull_white`, `with_credit_intensity`,
`with_credit_crisis` or a correlation binder has a reader of its own, beside
`pinned_input` under a label the caller has to know; the FX spots and the
counterparty master are listable. Each reader here
hands back what its binder was given, so the pair round-trips.
"""

import datetime

import pytest

import helixio as hlx

VAL = datetime.date(2026, 10, 5)
ACME = "ACME/SeniorUnSec/XR14/USD"


def test_hull_white_reads_back_flat_and_dated_as_pinned():
    base = hlx.MarketContext(VAL)
    assert base.try_hull_white("USD") is None
    flat = base.with_hull_white("USD", 0.03, 0.009)
    assert flat.hull_white("USD") == (0.03, 0.009)
    assert flat.try_hull_white("EUR") is None
    pieces = [(datetime.date(2028, 10, 5), 0.011), (datetime.date(2027, 10, 5), 0.009)]
    dated = flat.with_hull_white("USD", 0.02, pieces)
    mean_reversion, sigma = dated.hull_white("USD")
    assert mean_reversion == 0.02
    assert sigma == sorted(pieces), "pieces come back by interval end"
    assert base.with_hull_white("USD", mean_reversion, sigma) == base.with_hull_white("USD", 0.02, pieces)


def test_credit_dynamics_read_back_as_pinned():
    base = hlx.MarketContext(VAL)
    assert base.try_credit_intensity(ACME, "USD") is None
    assert base.try_credit_crisis(ACME) is None
    market = base.with_credit_intensity(ACME, "USD", 0.1, 0.5, -0.2).with_credit_crisis(ACME, 0.05, 0.02, 0.3)
    assert market.credit_intensity(ACME, "USD") == (0.1, 0.5, -0.2)
    assert market.try_credit_intensity(ACME, "EUR") is None, "the correlation is with one currency's factor"
    assert market.credit_crisis(ACME) == (0.05, 0.02, 0.3)
    with pytest.raises(ValueError):
        market.credit_crisis("ACME")


def test_correlations_read_back_as_pinned():
    market = (
        hlx.MarketContext(VAL)
        .with_fx_rate_correlation("EUR", "USD", "USD", 0.25)
        .with_fx_credit_correlation("EUR", "USD", ACME, -0.15)
        .with_rate_correlation("USD", "EUR", 0.6)
    )
    assert market.fx_rate_correlation("EUR", "USD", "USD") == 0.25
    assert market.try_fx_rate_correlation("EUR", "USD", "EUR") is None
    assert market.fx_credit_correlation("EUR", "USD", ACME) == -0.15
    assert market.rate_correlation("EUR", "USD") == market.rate_correlation("USD", "EUR") == 0.6
    assert market.try_rate_correlation("USD", "GBP") is None


def test_fx_rates_round_trip_through_their_binder():
    quotes = {"EUR/USD": 1.085, "USD/JPY": 151.2}
    market = hlx.MarketContext(VAL).with_fx_rates(quotes)
    assert market.fx_rates() == quotes
    assert hlx.MarketContext(VAL).with_fx_rates(market.fx_rates()) == market
    assert hlx.MarketContext(VAL).fx_rates() == {}


def test_the_counterparty_master_is_listable():
    assert hlx.MarketContext(VAL).counterparties() == []
    master = [hlx.Counterparty("ZED", "EUR-ESTR"), hlx.Counterparty("ABC", "USD-SOFR")]
    listed = hlx.MarketContext(VAL).with_counterparties(master).counterparties()
    assert sorted((c.acronym, c.csa) for c in listed) == [("ABC", "USD-SOFR"), ("ZED", "EUR-ESTR")]


# --- The reading contract: x refuses, try_x answers None -----------------------



def _contract_market():
    import datetime as dt

    ref = dt.date(2026, 1, 5)
    curve = hlx.curves.DiscountCurve(ref, [(dt.date(2036, 1, 5), 0.7)])
    spread = hlx.curves.RepoSpreadCurve(ref, [(dt.date(2026, 2, 5), 0.0003)])
    security = hlx.curves.SpreadCurve(ref, [(dt.date(2036, 1, 5), 0.002)])
    market = (
        hlx.MarketContext(ref)
        .with_discount("USD", curve)
        .with_discount("EUR", curve, collateral="USD")
        .with_projection("USD-SOFR", curve)
        .with_repo_curve("GC", curve)
        .with_repo_spread("SPECIAL", spread, "repo(GC)")
        .with_security_spread("BOND", security)
        .with_hull_white("USD", 0.03, 0.009)
        .with_pinned_input("MY-LABEL", 1.5)
        .with_rate_correlation("EUR", "USD", 0.6)
        .with_counterparties([hlx.Counterparty("ACME", "EUR-ESTR")])
    )
    return market, curve


#: Each input: how it is read, the arguments that find it, and those that miss.
READINGS = {
    "discount": (("USD",), ("JPY",)),
    "projection": (("USD-SOFR",), ("EUR-ESTR",)),
    "repo_curve": (("GC",), ("NOPE",)),
    "repo_spread": (("SPECIAL",), ("GC",)),
    "security_spread": (("BOND",), ("NOPE",)),
    "hull_white": (("USD",), ("EUR",)),
    "pinned_input": (("MY-LABEL",), ("NOPE",)),
    "rate_correlation": (("EUR", "USD"), ("USD", "GBP")),
    "fx_rate_correlation": (None, ("EUR", "USD", "EUR")),
    "fx_credit_correlation": (None, ("EUR", "USD", ACME)),
    "credit_intensity": (None, (ACME, "USD")),
    "credit_crisis": (None, (ACME,)),
    "counterparty": (("ACME",), ("NOBODY",)),
    "recipe": (("USD",), ("CSA-ACME-2026",)),
    "meetings": (("FED",), ("NO-SUCH-BANK",)),
}


@pytest.mark.parametrize("name", sorted(READINGS))
def test_an_input_is_returned_refused_or_tried(name):
    market, _ = _contract_market()
    present, absent = READINGS[name]
    read, tried = getattr(market, name), getattr(market, f"try_{name}")
    if present is not None:
        assert read(*present) is not None
        assert tried(*present) is not None
    with pytest.raises(hlx.MissingMarketInputError):
        read(*absent)
    assert tried(*absent) is None


def test_a_stated_collateral_reads_the_cross_curve():
    market, curve = _contract_market()
    assert market.discount("EUR", collateral="USD").nodes().to_dict() == curve.nodes().to_dict()
    assert market.try_discount("EUR") is None, "only the USD-collateralised EUR curve is pinned"
    spread, over = market.repo_spread("SPECIAL")
    assert over == "repo(GC)" and isinstance(spread, hlx.curves.RepoSpreadCurve)
    assert market.try_repo_curve("SPECIAL") is None, "a spread is not a whole curve"
