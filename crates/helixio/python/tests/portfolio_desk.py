"""A desk and three described books for the portfolio tests. Quotes and prices
are made up."""

import datetime

import helixio as hlx

D = datetime.date
D1 = D(2026, 10, 1)
D2 = D(2026, 10, 2)
LATER = D(2026, 10, 16)
TENORS = ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"]
UST = "US0000000006"
GILT = "GB0000000002"
FIELDS = ("name", "portfolio", "desk", "business", "trading_location", "accounting_treatment")

RECIPES = [
    hlx.curves.RecipeSpec("USD", "USD", [("swaps", "USD-SOFR-OIS")], {"SOFR": "telescoping"}),
    hlx.curves.RecipeSpec("GBP", "GBP", [("swaps", "GBP-SONIA-OIS")], {"SONIA": "telescoping"}),
]


def securities():
    return [
        hlx.bonds.BondSpec(UST, "USD", "2023-11-15", "2033-11-15", coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA"),
        hlx.bonds.BondSpec(GILT, "GBP", "2009-09-07", "2034-09-07", coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA"),
    ]


class Desk:
    """USD and GBP swap strips, SOFR prints, GBP/USD and clean prices for the
    two bonds. Every level moves on every call, the prints included. It counts
    its calls, and refuses them once `down` is set."""

    def __init__(self):
        self.calls = 0
        self.down = False

    def recipes(self, ask):
        return RECIPES

    def fetch(self, demand, as_of):
        if self.down:
            raise RuntimeError("the desk is down")
        n = self.calls
        self.calls += 1
        levels = {"USD-SOFR-OIS": 0.040 + 1e-4 * n, "GBP-SONIA-OIS": 0.038 - 1e-4 * n}
        prices = {UST: 101.0 + 0.25 * n, GILT: 99.0 - 0.15 * n}
        fixings = demand.fixings
        return hlx.MarketData(
            strips=[
                (template, as_of, [(tenor, levels[template] + 0.0005 * i) for i, tenor in enumerate(TENORS)])
                for template in demand.strips["template"]
                if template in levels
            ],
            fixings=[(s, d, 0.0431 + 1e-6 * n) for s, d in zip(fixings["series"], fixings["date"])],
            fx=[("GBP/USD", as_of, 1.30 + 0.01 * n)] if len(demand.fx) else [],
            bond_quotes=[(i, as_of, prices[i], "clean") for i in demand.bond_quotes if i in prices],
        )


def swap(trade_date, rate):
    return hlx.templates.get("USD-SOFR-OIS").swap(trade_date).with_fixed_rate(rate).build()


def bond(spec):
    return hlx.products.callable_bond(spec.to_bond(), [], security_spread=spec.identifier)


def swaps():
    """A seasoned swap paying a coupon in October 2026, and a new one sold."""
    return [("OLD", swap(D(2025, 10, 3), 0.03), 1.0), ("NEW", swap(D1, 0.04), -2.0)]


def treasuries():
    return [("UST", bond(securities()[0]), 3.0)]


def gilts():
    return [("GILT", bond(securities()[1]), -2.0)]


def books():
    """Swaps in London, Treasuries in New York, gilts in London."""
    return [
        hlx.Book(swaps(), name="SWAPS", desk="RATES", trading_location="LDN", accounting_treatment="FVTPL"),
        hlx.Book(treasuries(), name="UST", desk="GOVT", trading_location="NYC", accounting_treatment="FVTPL"),
        hlx.Book(gilts(), name="GILTS", desk="GOVT", trading_location="LDN"),
    ]


def desk_market(desk):
    """An undated market holding the two securities, fetching from `desk`."""
    return hlx.MarketContext().with_securities(securities()).with_data_source(desk)


def portfolio(desk=None):
    """The three books as a USD portfolio, fetched at `D1`. Returns it with its desk."""
    desk = desk or Desk()
    held = hlx.Portfolio(books(), market=desk_market(desk).on(D1), reporting_currency="USD")
    return held, desk


def sums(parts, whole):
    """Whether `parts` sum to `whole` within a relative tolerance of 1e-9."""
    return abs(sum(parts) - whole) <= 1e-9 * sum(abs(p) for p in parts) + 1e-9
