"""The date a market is a market as of.

A market declares its date, and every pin is checked against it. Without that
check a market holding a January discount curve and a June projection curve
would build, lift and price without complaint.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import PILLARS, REFERENCE, on


def _curve(reference: datetime.date) -> hlx.curves.DiscountCurve:
    return hlx.curves.DiscountCurve(reference, PILLARS)


def test_a_market_states_the_date_it_is_as_of():
    """Declared at construction, and readable before anything is pinned.

    Derived-from-the-first-curve was the alternative, and it makes bind order
    decide which input a later mismatch is blamed on.
    """
    m = hlx.MarketContext(REFERENCE)
    assert m.as_of() == REFERENCE
    assert m.with_discount("USD", _curve(REFERENCE)).as_of() == REFERENCE


def test_the_receiver_is_unchanged_by_a_refusal():
    """A pin that raises leaves the market it was called on alone."""
    m = hlx.MarketContext(REFERENCE)
    with pytest.raises(ValueError):
        m.with_discount("USD", _curve(datetime.date(2026, 6, 1)))
    # Still empty, and still usable.
    assert m.as_of() == REFERENCE
    assert m.with_discount("USD", _curve(REFERENCE)).as_of() == REFERENCE


def test_an_undated_market_takes_no_dated_input():
    """A market built without a date holds reference data only: it says it has
    no date, and a dated curve is refused until it is moved to one."""
    undated = hlx.MarketContext()
    assert undated.as_of() is None
    assert undated.dates() == []
    curve = hlx.curves.DiscountCurve(AS_OF, [(datetime.date(2031, 1, 2), 0.8)])
    with pytest.raises(ValueError, match="no date"):
        undated.with_discount("USD", curve)
    assert undated.on(AS_OF).with_discount("USD", curve).as_of() == AS_OF


# --- every binder, not one ----------------------------------------------------
#
# Every binder refuses a curve as of another date, not only `with_discount`.
# The binding is built in the release profile, where the core's own check is a
# compiled-out debug assertion, so the refusal has to be the binder's own.

AS_OF = datetime.date(2026, 1, 2)
STALE = datetime.date(2025, 7, 1)
_PILLARS = [datetime.date(2027, 1, 4), datetime.date(2029, 1, 2), datetime.date(2031, 1, 2)]


def _flat(reference: datetime.date, rate: float) -> hlx.curves.DiscountCurve:
    return hlx.curves.DiscountCurve(
        reference, [(p, math.exp(-rate * (p - reference).days / 365)) for p in _PILLARS]
    )


def _eur_swap_market(projection: hlx.curves.DiscountCurve) -> hlx.MarketContext:
    return (
        hlx.MarketContext(AS_OF)
        .with_discount("EUR", _flat(AS_OF, 0.020))
        .with_projection("EUR-EURIBOR-6M", projection)
    )


def test_a_stale_projection_curve_does_not_reach_a_valuation():
    """A stale curve would price the trade at the opposite sign.

    A 5y EUR swap on 10m against a market as of 2026-01-02. With a matching
    projection curve it is an asset; on a projection curve as of 2025-07-01,
    bound silently, the same trade (on a four-pillar curve) comes back at
    -277,648.68 against +10,373.67 — a liability reported against an asset.
    """
    swap = hlx.products.vanilla_swap(
        "EUR", datetime.date(2026, 1, 6), datetime.date(2031, 1, 6), fixed_rate=0.0245,
        index="EUR-EURIBOR-6M", notional=10_000_000,
        side="receiver",
    )
    book = hlx.Book().add("SWAP", swap, 1.0)
    # Receiving 2.45% fixed against a 2.4% curve: an asset, and it prices as one.
    assert on(book, _eur_swap_market(_flat(AS_OF, 0.024))).npv() > 0

    with pytest.raises(ValueError) as caught:
        _eur_swap_market(_flat(STALE, 0.030))
    message = str(caught.value)
    for part in ("EUR-EURIBOR-6M", "2026-01-02", "2025-07-01"):
        assert part in message, message


# How each `with_*` binder stands. A dated one maps to the arguments that pin a
# curve as of STALE and the key the refusal must name; an exempt one to why it
# binds no dated curve. A binder in neither fails the guard below, so a store
# added to the binding without a check names itself.
_DATED = {
    "with_discount": (("EUR", _flat(STALE, 0.02)), "EUR"),
    "with_projection": (("EUR-EURIBOR-6M", _flat(STALE, 0.02)), "EUR-EURIBOR-6M"),
    "with_repo_curve": (("BUND-5Y", _flat(STALE, 0.02)), "BUND-5Y"),
    "with_repo_spread": (
        ("EUR", hlx.curves.RepoSpreadCurve(STALE, [(_PILLARS[-1], -0.001)]), "discount(EUR)"),
        "EUR",
    ),
    "with_security_spread": (
        ("DE0000000002", hlx.curves.SpreadCurve.flat(STALE, 0.005)),
        "DE0000000002",
    ),
    "with_credit_curve": (("ACME/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(STALE, 0.02)), "ACME/SeniorUnSec/XR14/USD"),
    "with_inflation_curve": (
        ("EUHICPXT", hlx.curves.InflationCurve(STALE, [(STALE, 100.0), (_PILLARS[-1], 112.0)])),
        "EUHICPXT",
    ),
}
_EXEMPT = {
    "with_discount_via": "derives a key from three others; it binds no curve",
    "with_base_correlation": "a correlation skew by detachment; it carries no date",
    "with_basket_correlation": "a basket correlation is a scalar; it carries no date",
    "with_recovery_floor": "a recovery floor is a scalar per index; it carries no date",
    "with_future_price": "a quoted futures price is a scalar per contract; it carries no date",
    "with_equity_spot": "a quoted equity spot is a scalar per name; it carries no date",
    "with_future_option_vols": "a vol surface, not a curve; market-as-of names curve stores",
    "with_equity_vols": "a vol surface, not a curve; market-as-of names curve stores",
    "with_copula_dof": "degrees of freedom are scalars per index; they carry no date",
    "with_cms_spread_correlation": "a CMS spread correlation is keyed by expiry in years, not by date",
    "with_fixings": "past observations, each dated by its own key, not a curve",
    "with_data_source": "where the market fetches from; reference data, no date",
    "with_fx_rates": "spot rates; no reference date",
    "with_fx_vols": "a vol surface, not a curve; market-as-of names curve stores",
    "with_vols": "a vol surface by its id, not a curve; market-as-of names curve stores",
    "with_swaption_vols": "a rate vol grid; carries no reference date",
    "with_bond_yield_vols": "a rate vol grid; carries no reference date",
    "with_cap_vols": "a rate vol grid; carries no reference date",
    "with_credit_vols": "a vol term structure by expiry in years; carries no reference date",
    "with_yoy_vols": "a YoY vol grid by expiry in years and strike; carries no reference date",
    "with_cpi_vols": "a CPI vol grid by expiry in years and annualised strike; carries no reference date",
    "with_flat_swaption_vol": "builds its grid from dates it is given; binds no curve",
    "with_hull_white": "two model parameters; no curve",
    "with_pinned_input": "one watched scalar; no curve",
    "with_credit_intensity": "three model parameters; no curve",
    "with_fx_rate_correlation": "one correlation; no curve",
    "with_fx_credit_correlation": "one correlation; no curve",
    "with_rate_correlation": "one correlation; no curve",
    "with_credit_crisis": "three model parameters; no curve",
    "with_meetings": "a bank's decision days; holds no curve",
    "with_counterparties": "the counterparties a draft resolves through; holds no curve",
    "with_curve_helpers": "solves its curves at this market's own as_of, so no other date can reach it",
    "with_recipe_quotes": "solves its curves at this market's own as_of, so no other date can reach it",
    "with_market_data": "solves its curves at this market's own as_of, and refuses a strip or spot stamped after it",
    "with_credit_quotes": "takes quotes and no curve: the survival curve it solves is built as of this "
                          "market's own as_of",
    "with_recipes_from": "construction instructions for curves; binds no curve",
    "with_securities": "bond reference data, held at every date; binds no curve",
    "with_securities_from": "bond reference data from a source, asked with no date; a quote it binds "
                            "goes through with_bond_quote",
    "with_bond_quote": "takes a value and a measure, no curve: the flat spread it derives is built as of "
                       "this market's own as_of, and an undated market refuses",
}


def test_every_binder_is_classified():
    """Read off the class, so a binder added without a place here fails naming itself."""
    binders = {n for n in dir(hlx.MarketContext) if n.startswith("with_")}
    assert len(binders) >= 17, sorted(binders)
    unplaced = binders - _DATED.keys() - _EXEMPT.keys()
    assert not unplaced, f"binders neither checked for a reference date nor exempt: {unplaced}"
    stale_entries = (_DATED.keys() | _EXEMPT.keys()) - binders
    assert not stale_entries, f"classified binders the class no longer has: {stale_entries}"


@pytest.mark.parametrize("binder", sorted(_DATED))
def test_every_dated_binder_refuses_a_curve_as_of_another_date(binder):
    """Each one names its own key and both dates, in the release build."""
    args, key = _DATED[binder]
    with pytest.raises(ValueError) as caught:
        getattr(hlx.MarketContext(AS_OF), binder)(*args)
    message = str(caught.value)
    for part in (key, "2026-01-02", "2025-07-01"):
        assert part in message, f"{binder}: {message}"


@pytest.mark.parametrize("binder", sorted(_DATED))
def test_every_dated_binder_accepts_a_matching_curve(binder):
    """The same arguments, re-dated to the market, bind."""
    matching = {
        "with_discount": ("EUR", _flat(AS_OF, 0.02)),
        "with_projection": ("EUR-EURIBOR-6M", _flat(AS_OF, 0.02)),
        "with_repo_curve": ("BUND-5Y", _flat(AS_OF, 0.02)),
        "with_repo_spread": (
            "EUR",
            hlx.curves.RepoSpreadCurve(AS_OF, [(_PILLARS[-1], -0.001)]),
            "discount(EUR)",
        ),
        "with_security_spread": ("DE0000000002", hlx.curves.SpreadCurve.flat(AS_OF, 0.005)),
        "with_credit_curve": ("ACME/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(AS_OF, 0.02)),
        "with_inflation_curve": (
            "EUHICPXT",
            hlx.curves.InflationCurve(AS_OF, [(AS_OF, 100.0), (_PILLARS[-1], 112.0)]),
        ),
    }[binder]
    assert getattr(hlx.MarketContext(AS_OF), binder)(*matching).as_of() == AS_OF


def test_spot_fx_is_pinned_by_a_mapping_of_pair_to_rate_or_by_triples():
    undated = hlx.MarketContext(AS_OF)
    by_pair = undated.with_fx_rates({"EUR/USD": 1.085, "GBPUSD": 1.27})
    by_triple = undated.with_fx_rates([("EUR", "USD", 1.085), ("GBP", "USD", 1.27)])
    assert by_pair == by_triple
    assert by_pair.fx_rate("EUR", "USD") == 1.085 and by_pair.fx_rate("GBP", "USD") == 1.27
    with pytest.raises(ValueError, match="EUR-USD is not a currency pair; write BASE/QUOTE"):
        undated.with_fx_rates({"EUR-USD": 1.085})
    with pytest.raises(TypeError):
        undated.with_fx_rates({"EUR/USD": "1.085"})
