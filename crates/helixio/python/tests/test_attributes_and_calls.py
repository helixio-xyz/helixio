"""An attribute is something an object holds; a call is something it works out.

The objects that do the work read through calls only, as their Rust twins do,
so a caller never has to remember which of `market.as_of` and `market.dates()`
takes brackets. A record hands back the fields it was given as attributes.
"""

import datetime as dt

import helixio as hlx

#: The objects that do the work. Each reads through calls only.
WORKERS = [
    hlx.Book,
    hlx.MarketContext,
    hlx.Instrument,
    hlx.Template,
    hlx.Leg,
    hlx.Calendar,
    hlx.Index,
    hlx.Scenario,
    hlx.Lens,
    hlx.RiskFrame,
    hlx.curves.DiscountCurve,
    hlx.curves.SurvivalCurve,
    hlx.curves.InflationCurve,
    hlx.products.ProductBuilder,
]


def _attributes(cls) -> list[str]:
    return sorted(
        name
        for name, member in vars(cls).items()
        if not name.startswith("_") and type(member).__name__ == "getset_descriptor"
    )


def test_an_object_that_does_the_work_reads_through_calls_only():
    assert {cls.__name__: _attributes(cls) for cls in WORKERS if _attributes(cls)} == {}


def test_a_record_hands_back_what_it_was_given_as_attributes():
    party = hlx.Counterparty("ACME", "EUR-ESTR")
    assert (party.acronym, party.csa) == ("ACME", "EUR-ESTR")
    assert party.collateral_currency() == "EUR", "derived from the CSA, so a call"
    curve = hlx.curves.DiscountCurve(dt.date(2026, 1, 1), [(dt.date(2027, 1, 1), 0.96)])
    nodes = curve.nodes()
    assert len(nodes.columns) == len(nodes.column_kinds) > 0
    assert set(nodes.column_kinds) <= set(hlx.ColumnKind.members())
    assert _attributes(hlx.Records) == ["column_kinds", "columns"]


def test_a_book_reads_its_market_through_a_call():
    market = hlx.MarketContext(dt.date(2026, 1, 1)).with_data_source(None)
    book = hlx.Book().attach_market(market)
    assert book.market_context() == market and book.market_context().as_of() == market.as_of()
    assert hlx.Book().market_context() is None


#: What a product resolved to when it was priced. Each holds the values it
#: reports, so they are attributes; a value worked out from them is a call.
DIAGNOSTICS = {
    hlx.credit.CdsDiagnostics: {"npv"},
    hlx.credit.CreditLinkedSwapDiagnostics: {"npv"},
    hlx.fx.FxOptionDiagnostics: set(),
    hlx.bonds.BondFutureOptionDiagnostics: set(),
    hlx.bonds.BondOptionDiagnostics: set(),
}


def test_diagnostics_hold_their_values_as_attributes_and_work_out_the_rest():
    for cls, derived in DIAGNOSTICS.items():
        public = {name for name in vars(cls) if not name.startswith("_")}
        assert set(_attributes(cls)) == public - derived, cls.__name__
        assert all(callable(getattr(cls, name)) for name in derived), cls.__name__
        assert _attributes(cls), cls.__name__


def test_the_diagnostics_of_a_priced_trade_read_without_brackets():
    market = hlx.MarketContext(dt.date(2026, 1, 5)).with_discount(
        "USD", hlx.curves.DiscountCurve(dt.date(2026, 1, 5), [(dt.date(2036, 1, 5), 0.7)])
    ).with_credit_curve(
        "ACME/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(dt.date(2026, 1, 5), 0.02), 0.4
    )
    swap = hlx.products.credit_default_swap(dt.date(2026, 1, 5), "ACME/SeniorUnSec/XR14/USD", "USD", "5Y", notional=1e7, coupon=0.01)
    parts = swap.diagnostics(market)
    assert isinstance(parts.premium, float) and isinstance(parts.annuity, float)
    total = parts.premium + parts.accrual + parts.rebate + parts.upfront + parts.protection
    assert abs(parts.npv() - total) < 1e-6 * max(1.0, abs(total)), "the parts, already signed, add up"
