"""The market date and the collateral are named wherever a verb takes them.

`as_of` and `collateral` are keyword-only on every function and method of the
package, so no call site depends on where either sits. The one place a date is
positional is the market's own constructor, where the date is what is being
built rather than an option of it.
"""

import datetime
import inspect

import pytest

import helixio as hlx
import helixio._core as core

NAMED = ("as_of", "collateral")

#: Where a named word is positional, and why.
POSITIONAL = {
    ("MarketContext", "as_of"): "the constructor's subject: `MarketContext(date)` is the dated market",
}


def _callables():
    for name in dir(core):
        if name.startswith("_"):
            continue
        thing = getattr(core, name)
        if inspect.isclass(thing):
            yield name, thing
            for member in dir(thing):
                if not member.startswith("_"):
                    yield f"{name}.{member}", getattr(thing, member)
        elif callable(thing):
            yield name, thing


def _signature(thing):
    try:
        return inspect.signature(thing)
    except (TypeError, ValueError):
        return None


def test_the_date_and_the_collateral_are_keyword_only():
    faults, seen = [], set()
    for where, thing in _callables():
        signature = _signature(thing)
        if signature is None:
            continue
        for parameter in signature.parameters.values():
            if parameter.name not in NAMED:
                continue
            seen.add((where, parameter.name))
            if parameter.kind is not parameter.KEYWORD_ONLY and (where, parameter.name) not in POSITIONAL:
                faults.append(f"{where}({parameter.name})")
    assert not faults, faults
    assert len(seen) > 25, "the scan is not reaching the package"
    for entry in POSITIONAL:
        assert entry in seen, f"{entry} is listed and no longer exists"


def test_a_positional_date_or_collateral_is_refused():
    market = hlx.MarketContext("2026-01-05").with_fx_rates({"EUR/USD": 1.10})
    with pytest.raises(TypeError):
        market.fx_rate_today("EUR", "USD", "USD")
    with pytest.raises(TypeError):
        hlx.Book([]).fetch_market_data(datetime.date(2026, 1, 5))
    with pytest.raises(TypeError):
        hlx.Portfolio([hlx.Book([])]).report(["npv"], datetime.date(2026, 1, 5))


def test_spot_rows_read_key_date_value():
    day = datetime.date(2026, 1, 5)
    data = hlx.MarketData(
        fx=[("EUR/USD", day, 1.10)],
        equity_spots=[("ACME", day, 123.0)],
        future_prices=[("CBOT-ZN-2027-03", day, 111.25)],
        bond_quotes=[("US0000000004", day, 98.5, "clean")],
        fixings=[("USD-SOFR", day, 0.043)],
    )
    assert data.fx.to_rows() == [("EUR/USD", day, 1.10)]
    assert data.equity_spots.to_rows() == [("ACME", day, 123.0)]
    assert data.future_prices.to_rows() == [("CBOT-ZN-2027-03", day, 111.25)]
    assert data.bond_quotes.to_rows() == [("US0000000004", day, 98.5, "clean")]
    for table in (data.fx, data.equity_spots, data.future_prices, data.bond_quotes, data.fixings):
        columns = list(table.to_dict())
        assert columns.index("observed" if "observed" in columns else "date") == 1, columns
    with pytest.raises(TypeError):
        hlx.MarketData(fx=[("EUR/USD", 1.10, day)])


def test_the_default_source_is_read_back():
    class Desk:
        def fetch(self, demand, as_of):
            return hlx.MarketData()

    assert hlx.data_source() is None
    desk = Desk()
    hlx.set_data_source(desk)
    try:
        assert hlx.data_source() is desk
        assert hlx.MarketContext("2026-01-05").data_source() is desk
    finally:
        hlx.set_data_source(None)
    assert hlx.data_source() is None
