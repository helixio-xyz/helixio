"""What a source asks helixio about its own vocabulary before any demand
exists: a pair's conventional quotation, whether a text is a locator, and the
parts of a listed-future contract code. Each answer is the one the port gives.
"""

import datetime as dt
import itertools

import pytest

import helixio as hlx

DAY = dt.date(2026, 11, 13)
G10 = ["USD", "EUR", "JPY", "GBP", "CHF", "AUD", "NZD", "CAD", "SEK", "NOK"]


# --- a pair's conventional quotation -----------------------------------------


@pytest.mark.parametrize(
    "spelled",
    ["USD/EUR", "EUR/USD", "USDEUR", "EURUSD", " USD/EUR "],
)
def test_a_pair_is_answered_in_its_conventional_quotation(spelled):
    assert hlx.fx.conventional_pair(spelled) == "EUR/USD"


def test_the_answer_is_the_text_a_demand_lists():
    market = hlx.MarketContext(DAY)
    for a, b in itertools.permutations(G10, 2):
        asked = market.demand_of([("fx", f"{a}/{b}")]).fx
        assert asked == [hlx.fx.conventional_pair(f"{a}/{b}")], (a, b)


def test_an_unranked_currency_quotes_against_the_dollar():
    assert hlx.fx.conventional_pair("KRW/USD") == "USD/KRW"


@pytest.mark.parametrize("text", ["EUR", "EUR/EUR", "EUR/XX", "not a pair", ""])
def test_text_that_is_not_a_pair_is_refused_naming_it(text):
    with pytest.raises(ValueError) as refused:
        hlx.fx.conventional_pair(text)
    assert text.strip() in str(refused.value)


# --- a locator ---------------------------------------------------------------


@pytest.mark.parametrize(
    ("text", "canonical"),
    [
        ("5Y", "5Y"),
        (" 3M ", "3M"),
        ("2027-03-18", "2027-03-18"),
        (dt.date(2027, 3, 18), "2027-03-18"),
        ("sep27", "SEP27"),
        ("SEP27 - DEC27", "SEP27..DEC27"),
    ],
)
def test_a_locator_is_accepted_and_spelled_canonically(text, canonical):
    assert hlx.curves.locator(text) == canonical
    # The canonical spelling is itself a locator, and its own.
    assert hlx.curves.locator(canonical) == canonical


@pytest.mark.parametrize("text", ["five years", "5Q", ""])
def test_unreadable_text_is_refused_as_market_data_refuses_it(text):
    with pytest.raises(ValueError) as checked:
        hlx.curves.locator(text)
    with pytest.raises(ValueError) as answered:
        hlx.MarketData(strips=[("USD-SOFR-OIS", DAY, [(text, 0.03)])])
    assert str(checked.value) == str(answered.value)
    assert text in str(checked.value)


def test_a_value_that_is_neither_text_nor_a_date_is_refused():
    with pytest.raises(ValueError, match="a locator is a sheet spelling"):
        hlx.curves.locator(5)


@pytest.mark.parametrize("text", ["5Y", "2027-03-18", dt.date(2027, 3, 18), "SEP27"])
def test_an_accepted_text_builds_an_answer(text):
    data = hlx.MarketData(strips=[("USD-SOFR-OIS", DAY, [(text, 0.03)])])
    assert data.strips["locator"] == [hlx.curves.locator(text)]


# --- a listed-future contract code -------------------------------------------


def test_a_contract_code_is_read_into_its_parts():
    exchange, root, year, month = hlx.products.listed_future_id("CBOT-ZN-2027-03")
    assert (exchange, root, year, month) == ("CBOT", "ZN", 2027, 3)
    assert f"{exchange}-{root}-{year:04d}-{month:02d}" == "CBOT-ZN-2027-03"


def test_a_read_code_is_one_an_answer_carries():
    code = "CBOT-ZN-2027-03"
    hlx.products.listed_future_id(code)
    data = hlx.MarketData(future_prices=[(code, DAY, 110.5)])
    assert data.future_prices["contract"] == [code]


@pytest.mark.parametrize(
    ("code", "names"),
    [
        ("NOWHERE-ZN-2027-03", "NOWHERE"),
        ("CBOT-ZN-2027-13", "13 is not a delivery month"),
        ("CBOT-ZN-27-03", "27 is not a delivery year"),
        ("CBOT-zn-2027-03", "is not a futures root"),
        ("CBOT-ZN", "CBOT-ZN is not a listed future"),
    ],
)
def test_a_code_helixio_does_not_read_is_refused_naming_the_part(code, names):
    with pytest.raises(ValueError, match=names) as read:
        hlx.products.listed_future_id(code)
    with pytest.raises(ValueError) as answered:
        hlx.MarketData(future_prices=[(code, DAY, 110.5)])
    assert str(read.value) == str(answered.value)
