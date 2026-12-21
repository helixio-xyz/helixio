"""FX vol surfaces through the data-source port, from Python: a demand lists
them by pair, a plain Python source answers the numbers the market quotes, and
the fetch builds the surface under the pair's FX vol template.

All spots, forward points and volatility quotes are illustrative.
"""

import datetime as dt

import pytest

import helixio as hlx

from support import flat_curve

AS_OF = dt.date(2026, 10, 15)
OBSERVED = dt.date(2026, 10, 14)
DATES = [dt.date(2028, 1, 1), dt.date(2033, 1, 1)]
# (tenor, ATM, 25RR, 25BF, 10RR, 10BF), vol points.
QUOTES = [
    ("1M", 6.0, -0.50, 0.20, -0.95, 0.70),
    ("3M", 6.20, -0.60, 0.22, -1.10, 0.75),
    ("6M", 6.40, -0.65, 0.24, -1.20, 0.85),
]


def answered(omit=()):
    entries = [
        (tenor, quote, value / 100.0)
        for tenor, *values in QUOTES
        for quote, value in zip(("ATM", "25RR", "25BF", "10RR", "10BF"), values, strict=True)
        if (tenor, quote) not in omit
    ]
    return ("EUR/USD", OBSERVED, entries)


class VolDesk:
    """A plain class answering the EUR/USD quotes for whatever pair is asked."""

    def __init__(self, quotes):
        self.quotes = quotes
        self.asked = []

    def fetch(self, demand, as_of):
        self.asked.append(demand)
        return hlx.MarketData(fx_vols=[self.quotes] if "EUR/USD" in demand.fx_vols else [])


def market():
    return (
        hlx.MarketContext(AS_OF)
        .with_discount("USD", flat_curve(AS_OF, 0.040, DATES))
        .with_discount("EUR", flat_curve(AS_OF, 0.024, DATES))
        .with_fx_rates([("EUR", "USD", 1.10)])
    )


def option(base="EUR", quote="USD", strike=1.105):
    return hlx.products.fx_option(
        base, quote, base_amount=1_000_000.0, kind="call",
        expiry=dt.date(2027, 1, 14), value_date=dt.date(2027, 1, 19), strike=strike,
    )


def test_a_demand_lists_its_vol_surfaces_by_pair():
    demand = market().demand(hlx.Book().add("OPT", option(), 1.0))
    assert demand.fx_vols == ["EUR/USD"]
    assert not any(label.startswith("fx-vol") for label in demand.out_of_scope)
    assert demand.asks()
    gbp = market().demand(hlx.Book().add("OPT", option("GBP", "USD", 1.30), 1.0))
    assert gbp.fx_vols == []
    assert "fx-vol(GBP/USD)" in gbp.out_of_scope


def test_market_data_carries_vol_quotes_as_a_table():
    data = hlx.MarketData(fx_vols=[answered()])
    table = data.fx_vols.to_dict()
    assert len(table["pair"]) == 15
    assert table["quote"][:5] == ["ATM", "25RR", "25BF", "10RR", "10BF"]
    assert abs(table["value"][5] - 0.062) < 1e-15
    with pytest.raises(ValueError, match="15RR"):
        hlx.MarketData(fx_vols=[("EUR/USD", OBSERVED, [("3M", "15RRR", 0.01)])])


def test_a_keyed_fetch_builds_the_surface_and_prices_an_option():
    desk = VolDesk(answered())
    fetched = market().with_data_source(desk).fetch([("fx_vol", "EUR/USD")])
    assert desk.asked[0].fx_vols == ["EUR/USD"]
    surface = fetched.fx_vols("EUR", "USD")
    assert surface.expiries() == [dt.date(2026, 11, 17), dt.date(2027, 1, 14), dt.date(2027, 4, 15)]
    assert surface.smile(dt.date(2027, 1, 14)).quotes() == ["10P", "25P", "ATM", "25C", "10C"]
    put25, atm = surface.vol_at_quote(dt.date(2027, 1, 14), "25P"), surface.vol_at_quote(dt.date(2027, 1, 14), "ATM")
    assert abs(atm - 0.062) < 1e-15 and abs(put25 - 0.0672) < 1e-12
    assert option().npv(fetched) > 0.0


def test_what_the_fetch_left_out_is_in_its_report():
    desk = VolDesk(answered(omit={("6M", "25BF")}))
    fetched = market().with_data_source(desk).fetch([("fx_vol", "EUR/USD")])
    report = fetched.last_fetch().to_dict()
    row = report["family"].index("fx_vol")
    assert report["key"][row] == "EUR/USD" and report["status"][row] == "answered"
    assert "6M left out: no 25BF" in report["reason"][row]


def test_an_unanswered_surface_is_a_gap_named_fx_vol():
    desk = VolDesk(("EUR/USD", OBSERVED, []))
    with pytest.raises(hlx.SnapshotError) as refused:
        market().with_data_source(desk).fetch([("fx_vol", "EUR/USD")])
    gaps = refused.value.gaps.to_dict()
    assert list(zip(gaps["family"], gaps["key"], strict=True)) == [("fx_vol", "EUR/USD")]


def test_an_option_under_usd_collateral_prices_on_the_market_outright():
    """A EUR/USD option under USD collateral reads EUR on EUR-CSA-USD, the
    curve the forward points build, so its forward is the 3M outright: on 15
    October 2026, spot 19 October and the 3M far date 19 January 2027."""
    spot, outright = 1.10, 1.10 + 35.0e-4
    market = (
        hlx.MarketContext(AS_OF)
        .with_discount("USD", flat_curve(AS_OF, 0.040, DATES))
        .with_discount("EUR", flat_curve(AS_OF, 0.024, DATES))
        .with_fx_rates([("EUR", "USD", spot)])
        .with_recipe_quotes(
            "EUR-CSA-USD",
            {"EUR-USD-FXSWAP": {"1M": spot + 12.0e-4, "3M": outright, "6M": spot + 70.0e-4}},
        )
        .with_fx_vols(hlx.vols.FxVolSurface("EUR", "USD", AS_OF, [(dt.date(2027, 1, 14), 0.062, 0.0, 0.0)]))
    )
    under = hlx.products.fx_option(
        "EUR", "USD", base_amount=1_000_000.0, kind="call", expiry=dt.date(2027, 1, 14),
        value_date=dt.date(2027, 1, 19), strike=outright, collateral="USD",
    )
    assert abs(under.diagnostics(market).forward - outright) < 1e-9
    own = option(strike=outright)
    assert abs(own.diagnostics(market).forward - outright) > 1e-5, "own curves: parity only"
    with pytest.raises(ValueError, match="SOFR"):
        hlx.products.fx_option(
            "EUR", "USD", base_amount=1.0, kind="call", expiry=dt.date(2027, 1, 14),
            value_date=dt.date(2027, 1, 19), strike=1.1, collateral="SOFR",
        )


def test_an_option_fetched_for_its_book_alone_values():
    class Desk:
        def fetch(self, demand, as_of):
            return hlx.MarketData(
                fx=[(p, OBSERVED, 1.10) for p in demand.fx],
                fx_vols=[answered()] if demand.fx_vols else [],
            )

    bare = (
        hlx.MarketContext(AS_OF)
        .with_discount("USD", flat_curve(AS_OF, 0.040, DATES))
        .with_discount("EUR", flat_curve(AS_OF, 0.024, DATES))
        .with_data_source(Desk())
    )
    held = hlx.Book().add("OPT", option(), 1.0)
    assert bare.demand(held).fx == ["EUR/USD"]
    assert option().npv(bare.fetch(held)) > 0.0


def test_a_pair_without_a_template_is_refused_before_the_source():
    desk = VolDesk(answered())
    with pytest.raises(Exception, match="GBP/USD"):
        market().with_data_source(desk).fetch([("fx_vol", "GBP/USD")])
    assert desk.asked == []
