"""One reader and one binder over every vol surface, keyed as `contents()` lists it.

`vols(id)` and `with_vols(id, surface)` take the `kind(key)` spelling a
`contents()` row composes into, so a market's surfaces can be walked and
carried to another market without knowing which of the nine typed pairs each
belongs to. They fill and read the store the typed pairs do: a market built
either way is the same market.
"""

import datetime

import pytest

import helixio as hlx

VAL = datetime.date(2026, 10, 5)
ACME = "ACME/SeniorUnSec/XR14/USD"
EXPIRY = datetime.date(2027, 10, 5)


def _grid():
    return hlx.vols.RateVolSurface([1.0], [5.0], [[0.008]])


def _sabr():
    return hlx.vols.SabrVolSurface([1.0], [5.0], "hagan_normal", 0.5, 0.01, [[0.0085]], [[-0.2]], [[0.4]])


def _listed():
    return hlx.vols.FutureOptionVolSurface.flat(VAL, 0.2)


#: Each kind: its id, a surface of its class, and the typed binder it twins.
CASES = [
    ("fx_vol(EUR/USD)", lambda: hlx.vols.FxVolSurface("EUR", "USD", VAL, [(EXPIRY, 0.1, 0.0, 0.0)]),
     lambda m, s: m.with_fx_vols(s)),
    ("swaption_vol(USD)", _grid, lambda m, s: m.with_swaption_vols("USD", s)),
    ("swaption_vol(EUR)", _sabr, lambda m, s: m.with_swaption_vols("EUR", s)),
    ("cap_vol(USD)", _grid, lambda m, s: m.with_cap_vols("USD", s)),
    ("bond_yield_vol(USD)", _grid, lambda m, s: m.with_bond_yield_vols("USD", s)),
    (f"credit_vol({ACME})", lambda: hlx.vols.CreditVolSurface.flat(0.4), lambda m, s: m.with_credit_vols(ACME, s)),
    ("yoy_inflation_vol(UKRPI)", lambda: hlx.vols.YoyVolSurface.flat(0.01), lambda m, s: m.with_yoy_vols("UKRPI", s)),
    ("cpi_inflation_vol(UKRPI)", lambda: hlx.vols.CpiVolSurface.flat(0.02), lambda m, s: m.with_cpi_vols("UKRPI", s)),
    ("future_option_vol(CBOT-ZN-2027-03)", _listed, lambda m, s: m.with_future_option_vols("CBOT-ZN-2027-03", s)),
    ("equity_vol(ACME)", _listed, lambda m, s: m.with_equity_vols("ACME", s)),
]


@pytest.mark.parametrize(("id", "build", "typed"), CASES, ids=[c[0] for c in CASES])
def test_the_id_binder_is_the_typed_binder_and_the_reader_round_trips(id, build, typed):
    surface = build()
    base = hlx.MarketContext(VAL)
    by_id = base.with_vols(id, surface)
    assert by_id == typed(base, surface), "one store, two spellings"
    read = by_id.vols(id)
    assert type(read) is type(surface), "a surface comes back as the class it was pinned as"
    assert base.with_vols(id, read) == by_id, "what is read pins back unchanged"


def test_every_vol_row_of_contents_is_readable_by_its_own_spelling():
    market = hlx.MarketContext(VAL)
    for id, build, _ in CASES:
        market = market.with_vols(id, build())
    rows = [(kind, key) for kind, key in market.contents() if kind.endswith("_vol")]
    assert len(rows) == len(CASES)
    carried = hlx.MarketContext(VAL)
    for kind, key in rows:
        carried = carried.with_vols(f"{kind}({key})", market.vols(f"{kind}({key})"))
    assert carried == market


def test_a_surface_the_market_does_not_hold_is_named():
    with pytest.raises(hlx.MissingMarketInputError) as caught:
        hlx.MarketContext(VAL).vols("swaption_vol(USD)")
    assert (caught.value.kind, caught.value.key) == ("swaption_vol", "USD")


def test_a_spelling_that_names_no_surface_is_refused():
    market = hlx.MarketContext(VAL)
    with pytest.raises(ValueError, match="discount"):
        market.vols("discount(USD)")
    with pytest.raises(ValueError):
        market.with_vols("swaption_vol", _grid())


def test_a_surface_of_another_class_is_refused_naming_the_one_the_kind_takes():
    market = hlx.MarketContext(VAL)
    with pytest.raises(TypeError, match="FxVolSurface"):
        market.with_vols("fx_vol(EUR/USD)", _grid())
    with pytest.raises(TypeError, match="RateVolSurface or a SabrVolSurface"):
        market.with_vols("cap_vol(USD)", _listed())
    with pytest.raises(TypeError, match="CreditVolSurface"):
        market.with_vols(f"credit_vol({ACME})", 0.4)


def test_an_fx_surface_is_refused_under_another_pair():
    surface = hlx.vols.FxVolSurface("EUR", "USD", VAL, [(EXPIRY, 0.1, 0.0, 0.0)])
    with pytest.raises(ValueError, match="EUR/USD"):
        hlx.MarketContext(VAL).with_vols("fx_vol(GBP/USD)", surface)
