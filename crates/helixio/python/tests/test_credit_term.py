"""Every credit constructor says how long it runs the same way: a whole-year
`tenor`, rolled to the standard maturity, or the `maturity` a confirm states.

Four of the five took only a count of years, so a contract off the standard
roll could not be built on them at all.
"""

import datetime as dt
import pickle

import pytest

import helixio as hlx

TRADE = dt.date(2026, 5, 21)
STATED = dt.date(2030, 9, 20)

BUILDERS = {
    "credit_default_swap": lambda **term: hlx.products.credit_default_swap(
        TRADE, "ACME", "USD", notional=1e7, coupon=0.01, **term
    ),
    "credit_linked_note": lambda **term: hlx.products.credit_linked_note(
        TRADE, "ACME", "USD", notional=1e7, coupon=0.05, **term
    ),
    "index_credit_default_swap": lambda **term: hlx.products.index_credit_default_swap(
        "CDX.NA.IG", TRADE, 46, notional=1e7, **term
    ),
    "cdo_tranche": lambda **term: hlx.products.cdo_tranche(
        "CDX.NA.IG", TRADE, 46, pool_notional=1e7, attach=0.03, detach=0.07, coupon=0.01, **term
    ),
    "nth_to_default_swap": lambda **term: hlx.products.nth_to_default_swap(
        TRADE, ["ACME", "GLOBEX"], 1, "USD", notional=1e7, coupon=0.01, correlation=0.3, **term
    ),
}


def _state(instrument):
    """The contract as its saved state: two instruments are the same contract
    exactly when this is the same bytes."""
    return pickle.dumps(instrument)


#: The standard maturity each product rolls a five-year tenor to.
STANDARD = {
    name: (
        hlx.credit.series_maturity("CDX.NA.IG", 46, "5Y")
        if name in ("index_credit_default_swap", "cdo_tranche")
        else hlx.dates.cds_standard_maturity(TRADE, "5Y")
    )
    for name in BUILDERS
}


@pytest.mark.parametrize("name", sorted(BUILDERS))
def test_a_tenor_is_a_period_or_its_spelling(name):
    build = BUILDERS[name]
    assert _state(build(tenor="5Y")) == _state(build(tenor=hlx.dates.Period.parse("5Y")))
    assert _state(build(tenor="5Y")) == _state(build(tenor="60M")), "sixty months is five years"
    assert _state(build(tenor="5Y")) != _state(build(tenor="7Y"))


@pytest.mark.parametrize("name", sorted(BUILDERS))
def test_a_stated_maturity_builds_the_contract_the_tenor_cannot(name):
    build = BUILDERS[name]
    assert _state(build(maturity=STATED)) != _state(build(tenor="5Y"))
    # Stating the date the tenor rolls to is the same contract, so the stated
    # date is what the contract runs to.
    assert _state(build(maturity=STANDARD[name])) == _state(build(tenor="5Y"))
    assert _state(build(maturity=STANDARD[name].isoformat())) == _state(build(tenor="5Y"))


@pytest.mark.parametrize("name", sorted(BUILDERS))
def test_exactly_one_of_tenor_and_maturity_is_taken(name):
    build = BUILDERS[name]
    with pytest.raises(ValueError, match=f"{name} takes tenor or the stated maturity, not both"):
        build(tenor="5Y", maturity=STATED)
    with pytest.raises(ValueError, match=f"{name} takes tenor or the stated maturity$"):
        build()
    with pytest.raises(ValueError, match="runs forwards"):
        build(maturity=dt.date(2026, 1, 1))


@pytest.mark.parametrize("name", sorted(BUILDERS))
@pytest.mark.parametrize("tenor", ["6M", "18M", "0Y", "3W"])
def test_a_tenor_off_the_whole_year_roll_is_refused_naming_the_remedy(name, tenor):
    with pytest.raises(ValueError, match="whole number of years from 1Y to 200Y") as refused:
        BUILDERS[name](tenor=tenor)
    assert "maturity=" in str(refused.value)


def test_a_count_of_years_is_no_longer_a_tenor():
    with pytest.raises((TypeError, ValueError)):
        BUILDERS["credit_default_swap"](tenor=5)


def test_a_series_matures_at_its_tenor():
    five = hlx.credit.series_maturity("CDX.NA.IG", 46, "5Y")
    assert five == hlx.credit.series_maturity("CDX.NA.IG", 46, hlx.dates.Period.parse("5Y"))
    assert five == STANDARD["index_credit_default_swap"]
    with pytest.raises(ValueError, match="whole number of years"):
        hlx.credit.series_maturity("CDX.NA.IG", 46, "6M")
