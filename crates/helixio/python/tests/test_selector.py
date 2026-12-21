"""A scenario's selector has a typed twin beside its spelling.

The spelling is a small language — `rate_quotes(discount(USD))` — that an
editor cannot complete and that is only read when the scenario runs. The
typed form is built from named parts through the same parser, so the two
cannot name different inputs.
"""

import datetime as dt

import pytest

import helixio as hlx

S = hlx.Selector
V = dt.date(2026, 9, 25)
QUOTES = {"1Y": 0.0400, "2Y": 0.0410, "3Y": 0.0420, "5Y": 0.0430, "10Y": 0.0440}

SPELLINGS = [
    (S.axis("rate"), "rate"),
    (S.axis(hlx.risk.Axis.Credit), "credit"),
    (S.discount("USD"), "discount(USD)"),
    (S.projection("USD-SOFR"), "projection(USD-SOFR)"),
    (S.inflation("US-CPI-U"), "inflation(US-CPI-U)"),
    (S.fx("EUR", "USD"), "fx(EUR/USD)"),
    (S.fx_vol("EUR", "USD"), "fx_vol(EUR/USD)"),
    (S.fx_risk_reversal("EUR", "USD"), "fx_rr(EUR/USD)"),
    (S.fx_butterfly("EUR", "USD"), "fx_bf(EUR/USD)"),
    (S.rate_quotes(S.discount("USD")), "rate_quotes(discount(USD))"),
    (S.rate_quotes("projection(USD-SOFR)"), "rate_quotes(projection(USD-SOFR))"),
]


@pytest.mark.parametrize("typed, spelling", SPELLINGS, ids=[s for _, s in SPELLINGS])
def test_a_typed_selector_is_its_spelling(typed, spelling):
    assert typed == S.parse(spelling)
    assert S.parse(typed.code()) == typed
    assert repr(typed) == f"Selector({typed.code()})"


def test_a_misspelt_part_is_refused_where_it_is_written():
    with pytest.raises(ValueError, match="unknown risk axis"):
        S.axis("rates")
    with pytest.raises(ValueError):
        S.fx("EUR", "EUR")
    with pytest.raises(ValueError, match="selects nothing; accepted:"):
        S.parse("rates")
    with pytest.raises(ValueError):
        S.rate_quotes("fx(EUR/USD)")


def _book() -> hlx.Book:
    calibration_instruments = hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", V, QUOTES)
    market = hlx.MarketContext(V).with_recipe_quotes("USD", {"USD-SOFR-OIS": QUOTES})
    assert calibration_instruments
    swap = hlx.templates.get("USD-SOFR-OIS").vanilla_swap(V, "5Y", fixed_rate=0.047, notional=1e7, side="receiver")
    return hlx.Book().add("T", swap).attach_market(market)


def test_a_scenario_takes_the_typed_selector_or_its_spelling():
    book = _book()
    base = book.npv()
    for typed, spelling in (
        (S.axis("rate"), "rate"),
        (S.discount("USD"), "discount(USD)"),
        (S.rate_quotes(S.discount("USD")), "rate_quotes(discount(USD))"),
    ):
        by_type = book.under(hlx.Scenario("typed").shift(typed, 0.0001)).npv()
        by_spelling = book.under(hlx.Scenario("spelled").shift(spelling, 0.0001)).npv()
        assert by_type == by_spelling != base
    start, end = dt.date(2027, 1, 1), dt.date(2030, 1, 1)
    typed = hlx.Scenario("s").slope(S.axis("rate"), 0.0, 0.0001, 5.0).bucket(S.discount("USD"), start, end, 0.0001)
    spelled = hlx.Scenario("s").slope("rate", 0.0, 0.0001, 5.0).bucket("discount(USD)", start, end, 0.0001)
    assert book.under(typed).npv() == book.under(spelled).npv()
    assert book.under(hlx.Scenario("t").tent(S.axis("rate"), start, 0.0001)).npv() != base
