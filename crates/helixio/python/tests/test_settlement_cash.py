"""Cash in a P&L across days, for products whose payments are not a cashflow
table. A payment left out shows as a loss of its own size, so each test reads
the total against the plain product, or against what is exchanged.

Every rate, spot and print is made up.
"""

import datetime

import pytest

import helixio as hlx

d = datetime.date
OPEN, CLOSE = d(2027, 1, 14), d(2027, 1, 19)
RATES = {"USD-SOFR-OIS": 0.04, "EUR-ESTR-OIS": 0.02}
TENORS = ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"]
SPOT, PRINT = 1.16, 1.20
ACME = "ACME/SeniorUnSec/XR14/USD"


class Desk:
    """Flat curves, one spot, and the prints it is asked for."""

    def __init__(self):
        self.asked = []

    def recipes(self, _ask):
        return [
            hlx.curves.RecipeSpec(c, c, [("swaps", t)], {i: "telescoping"})
            for c, t, i in (("USD", "USD-SOFR-OIS", "SOFR"), ("EUR", "EUR-ESTR-OIS", "ESTR"))
        ]

    def fetch(self, demand, as_of):
        asked = list(zip(demand.fixings["series"], demand.fixings["date"]))
        self.asked += asked
        pillars = [(e, q, v) for e in ("1M", "1Y") for q, v in (("ATM", 0.07), ("25RR", 0.0), ("25BF", 0.001))]
        return hlx.MarketData(
            strips=[(t, as_of, [(x, RATES[t]) for x in TENORS]) for t in demand.strips["template"]],
            fixings=[(s, x, PRINT if s.startswith("FX-") else 0.04) for s, x in asked],
            fx=[("EUR/USD", as_of, SPOT)] if len(demand.fx) else [],
            fx_vols=[("EUR/USD", as_of, pillars)] if len(demand.fx_vols) else [],
            credit=[(ACME, as_of, 0.4, 0.01, [("5Y", 0.0001, "spread")])] if len(demand.credit) else [],
        )


def explain(product, desk=None):
    market = hlx.MarketContext(OPEN).with_data_source(desk or Desk())
    book = hlx.Book([("X", product, 1.0)], reporting_currency="USD", market=market)
    book.npv(as_of=OPEN)
    report = book.explain_pnl(OPEN, CLOSE)
    legs = report.records().to_dict()
    return dict(zip(legs["axis"], legs["value"]))["cash"], report.actual()


def bond():
    return hlx.products.fixed_rate_bond(
        "USD", d(2025, 1, 15), d(2032, 1, 15), coupon=0.05, frequency="6M",
        day_count="ACT/ACT.ICMA", face=1e6,
    )


def fx_call(strike, expiry):
    return hlx.products.fx_option(
        "EUR", "USD", base_amount=1e6, kind="call", expiry=expiry, value_date=CLOSE, strike=strike
    )


def test_a_credit_tagged_bond_is_paid_its_coupon():
    plain_cash, plain = explain(bond().instrument())
    cash, total = explain(hlx.products.callable_bond(bond(), [], issuer=ACME))
    assert plain_cash == pytest.approx(25_000)
    assert cash == pytest.approx(25_000)
    assert total == pytest.approx(plain, abs=100)


def test_a_settling_fx_forward_exchanges_both_currencies():
    forward = hlx.products.fx_forward(
        "EUR", "USD", base_amount=1e6, contract_rate=1.0, value_date=d(2027, 1, 15)
    )
    cash, total = explain(forward)
    # Converted at today's rate: the quote carried back from its settlement
    # date, five days of a 2% rate difference on 1.16m.
    assert cash == pytest.approx(1e6 * (SPOT - 1.0), abs=400)
    assert abs(total) < 200


def test_an_option_expiring_inside_the_window_settles_on_the_print_the_source_is_asked_for():
    desk, expiry = Desk(), d(2027, 1, 15)
    cash, _ = explain(fx_call(1.0, expiry), desk)
    assert ("FX-EURUSD", expiry) in desk.asked
    assert cash == pytest.approx(1e6 * (PRINT - 1.0))
    assert explain(fx_call(1.5, expiry))[0] == 0.0


def test_an_option_expiring_on_the_closing_date_needs_no_print():
    desk = Desk()
    cash, _ = explain(fx_call(1.0, CLOSE), desk)
    assert not [s for s, _ in desk.asked if s.startswith("FX-")]
    assert cash == pytest.approx(1e6 * (SPOT - 1.0), rel=1e-3)


def test_a_call_nobody_would_use_loses_no_coupon():
    market = hlx.MarketContext(d(2026, 11, 20)).with_recipe_quotes(
        "USD", {"USD-SOFR-OIS": dict.fromkeys(TENORS, 0.04)}
    ).with_hull_white("USD", mean_reversion=0.03, sigma=0.005)
    schedule = [{"date": d(2031, 1, 15), "price": 1_000.0, "kind": "call"}]
    plain, unused = (
        hlx.Book([("X", i, 1.0)], market=market).carry_roll("3M")
        for i in (bond().instrument(), hlx.products.callable_bond(bond(), schedule))
    )
    assert unused.amount("cash") == pytest.approx(plain.amount("cash"))
    assert unused.amount("total") == pytest.approx(plain.amount("total"), abs=50)
