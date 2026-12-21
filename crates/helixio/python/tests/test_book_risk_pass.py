"""A book's report against its value, below and above one risk block.

A book of more than 256 trades is risked in blocks across the machine's
cores. Whatever the size, the value a report carries is `npv()` to the bit,
and a report that asks for no derivative makes no risk pass at all.
"""

import datetime

import pytest

import helixio as hlx

CLOSE = datetime.date(2026, 11, 20)
QUOTES = {"1Y": 0.0372, "2Y": 0.0362, "3Y": 0.0361, "5Y": 0.0368, "10Y": 0.0389, "30Y": 0.0405}
TENORS = ("1Y", "2Y", "3Y", "5Y", "7Y", "10Y", "15Y", "20Y", "30Y")


def book(trades: int, tenors=TENORS) -> hlx.Book:
    market = hlx.MarketContext(CLOSE).with_recipe_quotes("USD", {"USD-SOFR-OIS": QUOTES})
    sofr = hlx.templates.get("USD-SOFR-OIS")
    swaps = [
        sofr.swap(CLOSE).with_maturity(tenor).with_notional(1e6 * (1 + k)).with_fixed_rate(0.03 + 0.001 * k).build()
        for k, tenor in enumerate(tenors)
    ]
    rows = [(f"T{i}", swaps[i % len(swaps)], 1.0 if i % 3 else -1.0) for i in range(trades)]
    return hlx.Book(rows, market=market)


@pytest.mark.parametrize("trades", [1, 200, 256, 257, 3_000])
def test_a_report_of_values_alone_is_the_value(trades):
    b = book(trades)
    value = b.npv()
    assert b.report(["npv"]).one("value") == value
    assert b.report(hlx.risk.NPV).one("value") == value


@pytest.mark.parametrize("trades", [200, 257, 3_000])
def test_the_value_beside_a_derivative_is_the_value(trades):
    b = book(trades)
    report = b.report([hlx.risk.NPV, hlx.risk.rates.DV01])
    assert report.where(measure="NPV").one("value") == b.npv()
    assert b.risk().npv() == b.npv()


def test_a_bumped_measure_is_still_refused_before_any_valuation():
    with pytest.raises(ValueError):
        book(3).report(["npv", "gamma:rate"])


def test_a_large_books_risk_repeats_to_the_bit():
    b = book(3_000)
    measures = [hlx.risk.rates.DV01, hlx.risk.rates.PAR_LADDER]
    assert b.report(measures).to_dict() == b.report(measures).to_dict()


def test_a_large_books_dv01_is_its_trades_dv01s_summed():
    """The blocked pass against small passes: each trade's DV01 alone, summed,
    is the book's to rounding."""
    b = book(900)
    by_trade = b.report_by_trade([hlx.risk.rates.DV01]).to_dict()["value"]
    whole = b.report([hlx.risk.rates.DV01]).one("value")
    assert whole == pytest.approx(sum(by_trade), rel=1e-9)


def test_no_risk_past_the_last_cashflow_on_a_large_book():
    """Nothing in the book reaches past five years, so the ladder's long
    calibration_instruments are exactly zero from the blocked pass, as from one pass."""
    b = book(3_000, tenors=("1Y", "2Y", "3Y", "5Y"))
    rows = b.report([hlx.risk.rates.PAR_LADDER]).to_dict()
    long_calibration_instruments = [v for label, v in zip(rows["label"], rows["value"]) if label in ("10Y", "30Y")]
    assert long_calibration_instruments == [0.0, 0.0]


def test_risk_pool_reuses_workers_without_reusing_market_inputs():
    b = book(567)
    pool = hlx.RiskPool(b, workers=3, tape_bytes=256 * 1024)
    for shift in (0.0, 0.001, 0.0):
        quotes = {term: rate + shift for term, rate in QUOTES.items()}
        market = hlx.MarketContext(CLOSE).with_recipe_quotes("USD", {"USD-SOFR-OIS": quotes})
        expected = hlx.Book(b.trades(), market=market).risk()
        actual = pool.risk_on(market)
        assert actual.npv() == expected.npv()
        assert actual.read("rate")["value"][0] == pytest.approx(expected.read("rate")["value"][0])


@pytest.mark.parametrize("kwargs", [{"workers": 0}, {"tape_bytes": 0}])
def test_risk_pool_invalid_settings(kwargs):
    with pytest.raises(ValueError):
        hlx.RiskPool(hlx.Book(), **kwargs)


def test_book_cache_prices_and_risk_use_independent_snapshots():
    b = book(300)
    base = hlx.MarketContext(CLOSE).with_recipe_quotes("USD", {"USD-SOFR-OIS": QUOTES})
    bumped = {term: rate + 0.001 for term, rate in QUOTES.items()}
    shock = hlx.MarketContext(CLOSE).with_recipe_quotes("USD", {"USD-SOFR-OIS": bumped})
    cache = hlx.BookCache(b, base, workers=2)
    expected = hlx.Book(b.trades(), market=shock).risk()
    assert cache.prices([base, shock, base]) == [(b.npv(), 0), (expected.npv(), 300), (b.npv(), 0)]
    assert cache.npv_on(shock) == (expected.npv(), 300)
    for market, ref, count in [(base, b.risk(), 0), (shock, expected, 300)]:
        frame, actual = cache.risk_on(market)
        assert actual == count
        assert frame.npv() == ref.npv()
        assert frame.read("rate")["value"] == pytest.approx(ref.read("rate")["value"])
    with pytest.raises(ValueError):
        hlx.BookCache(b, base, workers=0)
