"""`MarketContext.with_recipe_quotes`: one statement from a quote sheet to a
market that prices, equal to the five-statement path to the bit.

A swaps-only sheet is the commonest mark: one template, its tenors. The roles
follow from the recipe's topology, the pinned curve is the long path's curve,
every option of `calibration.curve` is reachable by the same keyword, and the
long path is unchanged. The writer is served by
the identity scheme.
"""

import datetime

import pytest

import helixio as hlx

from support import on

D = datetime.date
VAL = D(2026, 10, 1)
# Synthetic SOFR par rates. The annual tenors follow the quickstart curve.
SOFR = {"1M": 0.0380, "3M": 0.0390, "1Y": 0.0400, "2Y": 0.0410, "3Y": 0.0420, "4Y": 0.0425,
        "5Y": 0.0430, "7Y": 0.0435, "10Y": 0.0440, "15Y": 0.0445, "20Y": 0.0455, "30Y": 0.0450}
ESTR = {"1Y": 0.0205, "2Y": 0.0218, "5Y": 0.0238, "10Y": 0.0252}
EURIBOR = {"1Y": 0.0225, "2Y": 0.0238, "5Y": 0.0258, "10Y": 0.0272}


def mark(quotes, market=None, **options):
    """`market` marked from a swaps-only USD SOFR sheet."""
    market = market or hlx.MarketContext(VAL)
    return market.with_recipe_quotes("USD", {"USD-SOFR-OIS": quotes}, **options)


def long_path(template: str, currency: str, index: str, quotes, **options):
    calibration_instruments = hlx.calibration.par_calibration_instruments(template, VAL, quotes, options.pop("notional", 1.0))
    curve = hlx.calibration.curve(VAL, calibration_instruments, **options).curve()
    return hlx.MarketContext(VAL).with_discount(currency, curve).with_projection(index, curve)


def swap(rate: float = 0.047):
    return hlx.templates.get("USD-SOFR-OIS").vanilla_swap(VAL, "2Y2Y", fixed_rate=rate, notional=100_000_000, side="receiver")


def test_one_statement_replaces_five():
    one = mark(SOFR)
    five = long_path("USD-SOFR-OIS", "USD", "USD-SOFR", SOFR)
    assert one == five
    book = hlx.Book().add("S", swap(), 1.0)
    assert swap().npv(one) == swap().npv(five)
    assert on(book, one).report([hlx.risk.rates.PAR_LADDER]).to_dict() == on(book, five).report([hlx.risk.rates.PAR_LADDER]).to_dict()


def test_the_quotes_you_have_are_the_pillars_you_get():
    market = mark(SOFR)
    assert market.curve("discount(USD)").parameter_count() == len(SOFR)
    for calibration_instrument in market.recipe_calibration_instruments("USD", {"USD-SOFR-OIS": SOFR}, notional=1_000_000):
        assert abs(calibration_instrument.instrument().npv(market)) < 1e-6


def test_an_ois_sheet_pins_two_roles_and_nothing_else():
    quotes = {"1Y": 0.0400, "2Y": 0.0410, "5Y": 0.0430}
    market = mark(quotes)
    assert sorted(market.contents()) == [("discount", "USD"), ("projection", "USD-SOFR")]
    disc, proj = market.curve("discount(USD)"), market.curve("projection(USD-SOFR)")
    for calibration_instrument in hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", VAL, quotes):
        assert disc.discount(calibration_instrument.pillar()) == proj.discount(calibration_instrument.pillar())


def test_the_eur_recipes_own_strip_projects_against_the_pinned_discount():
    with_estr = hlx.MarketContext(VAL).with_recipe_quotes("EUR", {"EUR-ESTR-OIS": ESTR})
    both = with_estr.with_recipe_quotes("EUR", {"EUR-EURIBOR-3M-IRS": EURIBOR})
    assert sorted(both.contents()) == [("discount", "EUR"), ("projection", "EUR-ESTR"), ("projection", "EUR-EURIBOR-3M")]
    five_years = D(2031, 10, 1)
    assert both.curve("discount(EUR)").discount(five_years) == with_estr.curve("discount(EUR)").discount(five_years)
    for calibration_instrument in hlx.calibration.par_calibration_instruments("EUR-EURIBOR-3M-IRS", VAL, EURIBOR, 1_000_000):
        assert abs(calibration_instrument.instrument().npv(both)) < 1e-6


def test_a_term_strip_without_its_discount_is_refused():
    empty = hlx.MarketContext(VAL)
    with pytest.raises(hlx.MissingMarketInputError) as refused:
        empty.with_recipe_quotes("EUR", {"EUR-EURIBOR-3M-IRS": EURIBOR})
    assert (refused.value.kind, refused.value.key) == ("discount", "EUR")
    assert "discount(EUR)" in str(refused.value)
    assert empty.contents() == []


def test_a_re_mark_replaces_the_curve():
    first = mark({"1Y": 0.0400, "5Y": 0.0430})
    second = mark({"1Y": 0.0430, "5Y": 0.0460}, market=first)
    assert len(second.contents()) == 2
    five = hlx.templates.get("USD-SOFR-OIS").vanilla_swap(VAL, "5Y", fixed_rate=0.0430, notional=1e7, side="receiver")
    assert abs(five.npv(first)) < 1e-6
    assert abs(five.npv(second)) > 1_000


def test_the_markets_own_prints_feed_the_solve():
    prints = [("USD-SOFR", D(2026, 9, 28), 0.0375), ("USD-SOFR", D(2026, 9, 29), 0.0370), ("USD-SOFR", D(2026, 9, 30), 0.0375)]
    with_prints = mark(SOFR, market=hlx.MarketContext(VAL).with_fixings(prints))
    without = mark(SOFR)
    # Spot-starting swaps read no print, so the curves agree.
    assert with_prints.curve("discount(USD)").discount(D(2031, 10, 1)) == without.curve("discount(USD)").discount(D(2031, 10, 1))
    # A seasoned swap reads the prints the market carries, and refuses without.
    seasoned = hlx.templates.get("USD-SOFR-OIS").vanilla_swap(effective=D(2026, 9, 28), termination=D(2031, 9, 28), fixed_rate=0.0466, notional=5e7, side="receiver")
    assert isinstance(seasoned.npv(with_prints), float)
    with pytest.raises(hlx.MissingMarketInputError, match="2026-09-28"):
        seasoned.npv(without)


def test_a_quote_scenario_re_solves_the_one_step_curve():
    one = mark(SOFR)
    five = long_path("USD-SOFR-OIS", "USD", "USD-SOFR", SOFR)
    up = hlx.Scenario("+25bp").shift("rate_quotes(discount(USD))", 0.0025)
    book = hlx.Book().add("S", swap(), 1.0)
    assert on(book, one.under(up)).npv() - on(book, one).npv() == on(book, five.under(up)).npv() - on(book, five).npv()


def test_an_option_reaches_the_solve():
    quotes = {"1Y": 0.0400, "2Y": 0.0410, "5Y": 0.0430, "10Y": 0.0440}
    one = mark(quotes, interpolation="monotoneconvex", notional=1_000_000)
    five = long_path("USD-SOFR-OIS", "USD", "USD-SOFR", quotes, interpolation="monotoneconvex", notional=1_000_000)
    assert one == five
    assert one.curve("discount(USD)").interpolation().code() == "monotoneconvex"
    for calibration_instrument in hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", VAL, quotes, 1_000_000):
        assert abs(calibration_instrument.instrument().npv(one)) < 1e-6


def _sep27_forward(market):
    curve = market.curve("discount(USD)")
    start, end = D(2027, 9, 15), D(2027, 12, 15)
    tau = hlx.dates.DayCountFraction("ACT/360").year_fraction(start, end)
    return (curve.discount(start) / curve.discount(end) - 1.0) / tau


def test_a_futures_quote_may_state_its_convexity():
    val = D(2026, 11, 18)
    price, convexity = 96.00, 0.00005
    rate = (100.0 - price) / 100.0

    def marked(quote):
        return hlx.MarketContext(val).with_recipe_quotes(
            "USD", {"USD-SOFR-3M-FUT": {"SEP27": quote}, "USD-SOFR-OIS": {"4Y": 0.0425}}
        )

    assert abs(_sep27_forward(marked((price, convexity))) - (rate - convexity)) < 1e-9
    # A price alone is an adjustment of zero.
    assert abs(_sep27_forward(marked(price)) - rate) < 1e-9
    assert marked(price) == marked((price, 0.0))
    # The binder builds the same calibration instruments the verb solves.
    calibration_instruments = hlx.MarketContext(val).recipe_calibration_instruments(
        "USD", {"USD-SOFR-3M-FUT": {"SEP27": (price, convexity)}, "USD-SOFR-OIS": {"4Y": 0.0425}}
    )
    assert hlx.MarketContext(val).with_curve_helpers(calibration_instruments) == marked((price, convexity))


def test_an_adjustment_on_a_swap_quote_is_refused_by_template():
    with pytest.raises(ValueError, match="USD-SOFR-OIS") as refused:
        hlx.MarketContext(D(2026, 11, 18)).with_recipe_quotes("USD", {"USD-SOFR-OIS": {"4Y": (0.0425, 0.0001)}})
    assert "rate-future" in str(refused.value)


def test_the_pinned_curve_reads_back_as_the_long_paths():
    one = mark(SOFR)
    calibration_instruments = hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", VAL, SOFR)
    long = hlx.calibration.curve(VAL, calibration_instruments).curve()
    read = one.curve("discount(USD)")
    for calibration_instrument in calibration_instruments:
        assert read.discount(calibration_instrument.pillar()) == long.discount(calibration_instrument.pillar())
    assert read.parameter_count() == long.parameter_count()
    # The ladder came with it: a par ladder reports one row per calibration instrument.
    table = on(hlx.Book().add("S", swap(), 1.0), one).report([hlx.risk.rates.PAR_LADDER])
    assert len(table) == len(SOFR)
    assert list(table["label"]) == list(SOFR)
