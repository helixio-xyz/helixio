"""A constructed price index, and the proof that it is not inert.

``Index`` builds a **Price** index — the inflation kind — on both sides, and
every spelling its readings print is one a constructor takes. A value nothing
accepts would be inert, so a market binder takes the built index where it takes
its spelling.
"""

import datetime

import pytest

import helixio as hlx

from support import REFERENCE

CONVENTIONS = ("CPURNSA", "US", "USD", "1M", 3, "Interpolated")
MATURITY = datetime.date(2036, 1, 15)


def _levels():
    return [(datetime.date(2026 + i, 1, 1), 250.0 * 1.02 ** (i - 0.5)) for i in range(12)]


def _linker(index_key: str):
    return hlx.products.inflation_linked_bond(
        "USD", index_key, base_index=250.0, real_coupon=0.01875, lag_months=3, frequency="SemiAnnual", day_count="ACT/ACT.ICMA", face=100.0,
        issue=datetime.date(2026, 1, 15), maturity=MATURITY,
    )


def test_every_convention_round_trips():
    """Rebuilt from the six conventions read off it, all six report identically."""
    registered = hlx.Index("US-CPI-U")
    made = hlx.Index.inflation(
        registered.name(),
        registered.region(),
        registered.currency(),
        registered.publication_frequency(),
        registered.observation_lag_months(),
        registered.interpolation(),
    )
    for reading in ("name", "kind", "region", "currency",
                    "publication_frequency", "observation_lag_months", "interpolation"):
        assert getattr(made, reading)() == getattr(registered, reading)(), reading


def test_a_constructed_index_binds_an_inflation_curve(curve):
    """Not inert: the value is accepted where the spelling is."""
    made = hlx.Index.inflation(*CONVENTIONS)
    m = (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", curve)
        .with_inflation_curve(made, hlx.curves.InflationCurve(REFERENCE, _levels()))
    )
    # Keyed under the code a linked product declares, not the bare name.
    assert ("inflation", "US-CPI-U") in m.contents()
    assert ("inflation", "CPURNSA") not in m.contents()


def test_a_linked_product_values_the_same_either_way(curve):
    """A market bound by value prices what a market bound by spelling prices."""
    levels = _levels()
    by_value = (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", curve)
        .with_inflation_curve(hlx.Index.inflation(*CONVENTIONS), hlx.curves.InflationCurve(REFERENCE, levels))
    )
    by_spelling = (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", curve)
        .with_inflation_curve("US-CPI-U", hlx.curves.InflationCurve(REFERENCE, levels))
    )
    linker = _linker("US-CPI-U")
    assert linker.npv(by_value) == linker.npv(by_spelling)


def test_an_unregistered_index_keys_under_its_own_name(curve):
    made = hlx.Index.inflation("ZACPI", "ZA", "ZAR", "1M", 2, "Month")
    m = (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", curve)
        .with_inflation_curve(made, hlx.curves.InflationCurve(REFERENCE, _levels()))
    )
    assert ("inflation", "ZACPI") in m.contents()
    assert _linker("ZACPI").npv(m) != 0.0


def test_constructing_leaves_the_registry_alone():
    before = hlx.Index.codes()
    hlx.Index.inflation(*CONVENTIONS)
    assert hlx.Index.codes() == before
    assert hlx.Index("US-CPI-U").name() == "CPURNSA"


def test_a_constructed_price_index_still_refuses_to_forecast(curve):
    """Construction widens what can be built, not what a price index does."""
    made = hlx.Index.inflation(*CONVENTIONS)
    with pytest.raises(Exception) as caught:
        made.forecast(curve, REFERENCE)
    assert "Price" in str(caught.value) or "price" in str(caught.value), str(caught.value)


def test_a_rate_index_is_refused_by_the_inflation_binder(curve):
    """An index of another kind pins no curve here; it would be read by nobody."""
    sofr = hlx.Index("USD-SOFR")
    with pytest.raises(ValueError) as caught:
        hlx.MarketContext(REFERENCE).with_inflation_curve(
            sofr, hlx.curves.InflationCurve(REFERENCE, _levels()))
    assert "price index" in str(caught.value), str(caught.value)


def test_every_constructible_kind_has_a_binder_that_takes_it(curve):
    """Enumerated, not listed: a kind that gains a builder and no binder fails."""
    builders = {
        "Ibor": lambda: hlx.Index.ibor("EURIBOR", "EUR", "3M", "ACT/360",
                                       hlx.Calendar("EUTA"), 2),
        "Overnight": lambda: hlx.Index.overnight("SOFR", "USD", "ACT/360",
                                                 hlx.Calendar("USNY")),
        "Price": lambda: hlx.Index.inflation(*CONVENTIONS),
    }
    for kind, build in builders.items():
        index = build()
        assert index.kind() == hlx.IndexKind.parse(kind)
        base = hlx.MarketContext(REFERENCE).with_discount("USD", curve)
        if kind == "Price":
            bound = base.with_inflation_curve(index, hlx.curves.InflationCurve(REFERENCE, _levels()))
        else:
            bound = base.with_projection(index, curve)
        assert bound.contents() != base.contents(), f"{kind} bound nothing"
