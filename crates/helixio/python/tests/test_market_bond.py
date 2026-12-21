"""A bond on a market by identifier: `MarketContext.bond(id)` fetches what
the market lacks in two steps and reads the bond's price, yield, spread and
risk with no argument.

The source here is a plain
class serving recipes, strips, prices and statics. The reference data, curves
and prices here are made up.
"""

import datetime as dt
import math

import pytest

import helixio as hlx

D = dt.date
AS_OF = D(2026, 10, 2)
UST, TICKER = "US0000000004", "UST 4.5 2033"
BUND = "DE0000000003"
CALLED = "US0000CALL01"
PAR_CALL = D(2033, 8, 15)
TENORS = ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"]

RECIPES = [
    hlx.curves.RecipeSpec("USD", "USD", [("swaps", "USD-SOFR-OIS")], {"SOFR": "telescoping"}),
    hlx.curves.RecipeSpec(
        "EUR", "EUR", [("swaps", "EUR-ESTR-OIS")],
        {
            "ESTR": "telescoping",
            "EUR-EURIBOR-6M": "EUR-EURIBOR-6M-IRS",
            "EUR-EURIBOR-3M": "EUR-EURIBOR-3M-IRS",
        },
    ),
]


def usd_bond(identifier, **terms):
    return hlx.bonds.BondSpec(
        identifier, "USD", "2023-11-15", "2033-11-15",
        coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA", **terms,
    )


def ust():
    return usd_bond(UST, aliases=[TICKER])


def bund():
    return hlx.bonds.BondSpec(
        BUND, "EUR", "2023-08-15", "2033-08-15",
        coupon=0.026, frequency="12M", day_count="ACT/ACT.ICMA",
    )


def called():
    return usd_bond(CALLED, calls=[(PAR_CALL, 100.0)])


class Desk:
    """Recipes, OIS strips, overnight prints, clean prices and statics: a plain
    class, no helixio base. It counts its calls and keeps what it was asked."""

    def __init__(self, prices=(), statics=(), withheld=()):
        self.prices = dict(prices)
        self.statics = list(statics)
        self.withheld = set(withheld)
        self.fetches, self.asks = [], []

    def recipes(self, ask):
        return RECIPES

    def securities(self, ask):
        self.asks.append(ask)
        return {
            i: spec for i in ask.ids for spec in self.statics
            if i == spec.identifier or i in spec.aliases
        }

    def fetch(self, demand, as_of):
        self.fetches.append(demand)
        levels = {
            "USD-SOFR-OIS": 0.04, "EUR-ESTR-OIS": 0.022,
            "EUR-EURIBOR-6M-IRS": 0.025, "EUR-EURIBOR-3M-IRS": 0.024,
        }
        wanted = set(demand.strips["template"]) - self.withheld
        fixings = demand.fixings
        return hlx.MarketData(
            strips=[(t, as_of, [(k, v) for k in TENORS]) for t, v in levels.items() if t in wanted],
            fixings=[(s, d, 0.04) for s, d in zip(fixings["series"], fixings["date"])],
            bond_quotes=[
                (i, as_of, self.prices[i], "clean") for i in demand.bond_quotes if i in self.prices
            ],
        )


def sourced(desk):
    return hlx.MarketContext(AS_OF).with_data_source(desk)


def held(specs, quotes=()):
    """An offline market holding a flat USD curve, discounting and projecting
    SOFR, `specs` and their clean quotes."""
    curve = hlx.curves.DiscountCurve.flat(AS_OF, 0.04)
    market = (
        hlx.MarketContext(AS_OF)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
        .with_securities(specs)
    )
    for identifier, value in quotes:
        market = market.with_bond_quote(identifier, value, "clean")
    return market


# --- A market resolves a bond by identifier into a handle --------------------


def test_a_held_bond_is_resolved_without_a_source_call():
    desk = Desk()
    bond = held([ust()], [(UST, 98.5)]).with_data_source(desk).bond(TICKER)
    assert isinstance(bond, hlx.bonds.MarketBond)
    assert bond.identifier == UST
    assert bond.spec == ust()
    assert hlx.bonds.BondSpec.of(UST, bond.bond) == hlx.bonds.BondSpec.of(UST, ust().to_bond())
    assert desk.fetches == [] and desk.asks == []


def test_an_undated_market_is_refused():
    with pytest.raises(hlx.PricingError, match="dated market"):
        hlx.MarketContext().bond(UST)


# --- A handle fetches what the market lacks ----------------------------------


def test_an_identifier_alone_yields_a_priced_bond():
    desk = Desk(prices={UST: 98.5}, statics=[ust()])
    market = sourced(desk)
    bond = market.bond(TICKER)
    built = bond.market
    for kind, key in [("security", UST), ("discount", "USD"), ("bond_quote", UST),
                      ("security-spread", UST)]:
        assert built.has(kind, key), (kind, key)
    assert [ask.ids for ask in desk.asks] == [[TICKER]]
    assert desk.asks[0].quotes_as_of is None
    assert len(desk.fetches) == 1
    assert "USD-SOFR-OIS" in set(desk.fetches[0].strips["template"])
    assert desk.fetches[0].bond_quotes == [UST]
    assert not market.has("security", UST) and not market.has("discount", "USD")
    assert bond.clean == pytest.approx(98.5, abs=1e-7)


def test_a_held_curve_is_not_fetched_again():
    desk = Desk(prices={UST: 98.5})
    held([ust()]).with_data_source(desk).bond(UST)
    assert len(desk.fetches) == 1
    assert len(desk.fetches[0].strips) == 0
    assert desk.fetches[0].bond_quotes == [UST]
    assert desk.asks == []


def test_an_unanswered_identifier_is_a_named_gap():
    desk = Desk()
    with pytest.raises(hlx.SnapshotError) as caught:
        sourced(desk).bond(UST)
    gaps = caught.value.gaps
    assert list(zip(gaps["family"], gaps["key"])) == [("security", UST)]
    assert desk.fetches == []


def test_an_unanswered_price_is_a_named_gap():
    desk = Desk(statics=[ust()])
    with pytest.raises(hlx.SnapshotError) as caught:
        sourced(desk).bond(UST)
    gaps = caught.value.gaps
    assert ("bond_quote", UST) in set(zip(gaps["family"], gaps["key"]))


# --- Many bonds are resolved with one call per step ---------------------------


def test_two_currencies_cost_two_source_calls():
    desk = Desk(prices={UST: 98.5, BUND: 97.0}, statics=[ust(), bund()])
    bonds = sourced(desk).bonds([UST, BUND])
    assert [b.identifier for b in bonds] == [UST, BUND]
    assert len(desk.asks) == 1 and len(desk.fetches) == 1
    assert {"USD-SOFR-OIS", "EUR-ESTR-OIS"} <= set(desk.fetches[0].strips["template"])
    assert sorted(desk.fetches[0].bond_quotes) == [BUND, UST]


def test_every_gap_is_named_together():
    desk = Desk(statics=[ust()])
    with pytest.raises(hlx.SnapshotError) as caught:
        sourced(desk).bonds([UST, BUND, CALLED])
    gaps = caught.value.gaps
    assert list(zip(gaps["family"], gaps["key"])) == [("security", BUND), ("security", CALLED)]


# --- A handle reads the bond's price and settlement ---------------------------


def test_dirty_is_clean_plus_accrued():
    bond = held([ust()], [(UST, 98.5)]).bond(UST)
    assert bond.as_of == AS_OF
    assert bond.settlement == ust().to_bond().settlement_date(AS_OF)
    assert bond.clean == pytest.approx(98.5, abs=1e-7)
    assert bond.accrued == pytest.approx(ust().to_bond().accrued(bond.settlement))
    assert bond.dirty == pytest.approx(98.5 + bond.accrued, abs=1e-7)


def test_a_yield_quote_gives_the_same_price():
    on_clean = held([ust()], [(UST, 98.5)]).bond(UST)
    on_yield = held([ust()]).with_bond_quote(UST, on_clean.quoted_yield(), "yield").bond(UST)
    assert on_yield.clean == pytest.approx(on_clean.clean, abs=1e-7)
    assert on_yield.dirty == pytest.approx(on_clean.dirty, abs=1e-7)


# --- A handle reads yield and spread ------------------------------------------


def test_the_yield_reprices_the_bond():
    bond = held([ust()], [(UST, 98.5)]).bond(UST)
    assert bond.bond.price(bond.quoted_yield(), bond.settlement) == pytest.approx(bond.clean, abs=1e-7)


def test_the_z_spread_is_the_derived_spread():
    bond = held([ust()], [(UST, 98.5)]).bond(UST)
    expected = hlx.bonds.z_spread(ust().to_bond(), held([ust()]), 98.5, "clean")
    assert bond.z_spread() == pytest.approx(expected, abs=1e-9)


# --- A handle reads yield-space risk ------------------------------------------


def test_the_readings_equal_the_bonds_own():
    bond = held([ust()], [(UST, 98.5)]).bond(UST)
    y, s, fixed = bond.quoted_yield(), bond.settlement, bond.bond
    assert bond.dv01() == pytest.approx(fixed.dv01(y, s), rel=1e-12)
    assert bond.modified_duration() == pytest.approx(fixed.modified_duration(y, s), rel=1e-12)
    assert bond.macaulay_duration() == pytest.approx(fixed.macaulay_duration(y, s), rel=1e-12)
    assert bond.convexity() == pytest.approx(fixed.convexity(y, s), rel=1e-12)


# --- A handle reads its par call -----------------------------------------------


def test_a_premium_bond_is_worst_to_its_call():
    bond = held([called()], [(CALLED, 103.0)]).bond(CALLED)
    assert bond.call_date == PAR_CALL
    assert bond.yield_to_call() < bond.yield_to_maturity()
    assert bond.yield_to_worst() == (PAR_CALL, bond.yield_to_call())


def test_a_premium_callable_is_quoted_to_its_call():
    bond = held([called()], [(CALLED, 103.0)]).bond(CALLED)
    assert bond.quoted_yield() == bond.yield_to_worst()[1] == bond.yield_to_call()
    assert bond.quoted_yield() < bond.yield_to_maturity()


def test_a_bullet_is_quoted_to_maturity():
    bond = held([ust()], [(UST, 98.5)]).bond(UST)
    assert bond.quoted_yield() == bond.yield_to_maturity()


def test_a_discount_bond_is_worst_to_maturity():
    bond = held([called()], [(CALLED, 95.0)]).bond(CALLED)
    date, worst = bond.yield_to_worst()
    assert date == D(2033, 11, 15)
    assert worst == bond.quoted_yield()
    assert worst == pytest.approx(bond.yield_to_maturity(), abs=1e-9)


def test_a_bullet_has_no_call():
    bond = held([ust()], [(UST, 98.5)]).bond(UST)
    assert bond.call_date is None
    assert bond.yield_to_worst() == (D(2033, 11, 15), bond.quoted_yield())
    with pytest.raises(ValueError, match=UST):
        bond.yield_to_call()


def test_calls_do_not_move_the_price_or_the_spread():
    market = held([usd_bond(UST), called()], [(UST, 103.0), (CALLED, 103.0)])
    bullet, callable_ = market.bond(UST), market.bond(CALLED)
    assert callable_.clean == pytest.approx(bullet.clean, abs=1e-9)
    assert callable_.yield_to_maturity() == pytest.approx(bullet.quoted_yield(), abs=1e-12)
    assert callable_.z_spread() == pytest.approx(bullet.z_spread(), abs=1e-12)
    assert callable_.dv01() == pytest.approx(bullet.dv01(), abs=1e-12)


LADDERED = "US0000LADR01"
LADDER = [(D(2028, 11, 15), 102.0), (D(2029, 11, 15), 101.0), (D(2031, 11, 15), 100.0)]


def laddered():
    return usd_bond(LADDERED, calls=LADDER)


def test_a_ladder_is_quoted_to_its_worst_calibration_instrument():
    bond = held([laddered()], [(LADDERED, 106.0)]).bond(LADDERED)
    assert bond.call_date == LADDER[0][0]
    date, worst = bond.yield_to_worst()
    assert date < D(2033, 11, 15)
    assert bond.quoted_yield() == worst < bond.yield_to_maturity()


def test_a_discount_ladder_is_quoted_to_maturity():
    bond = held([laddered()], [(LADDERED, 92.0)]).bond(LADDERED)
    assert bond.yield_to_worst() == (D(2033, 11, 15), bond.quoted_yield())
    assert bond.quoted_yield() == pytest.approx(bond.yield_to_maturity(), abs=1e-9)


# --- A handle can be repriced at a given price -------------------------------


def test_a_what_if_price_moves_the_readings():
    bond = held([ust()], [(UST, 98.5)]).bond(UST)
    lower = bond.with_price(97.5)
    assert lower.clean == pytest.approx(97.5, abs=1e-7)
    assert lower.quoted_yield() > bond.quoted_yield()
    assert lower.z_spread() > bond.z_spread()
    assert bond.clean == pytest.approx(98.5, abs=1e-7)
    assert bond.market.bond_quote(UST) == (98.5, hlx.bonds.BondMeasure.CleanPrice)


# --- Readings are returned as a table ----------------------------------------


def test_a_table_of_two_bonds():
    bonds = held([ust(), called()], [(UST, 98.5), (CALLED, 103.0)]).bonds([UST, CALLED])
    table = hlx.bonds.readings(bonds)
    assert len(table) == 2
    assert table.columns == [
        "id", "as_of", "settlement", "clean", "dirty", "accrued", "yield",
        "yield_to_maturity", "z_spread", "dv01", "modified_duration", "macaulay_duration",
        "convexity", "call_date", "yield_to_call", "worst_date", "yield_to_worst",
        "i_spread", "asset_swap_spread",
    ]
    columns = table.to_dict()
    assert columns["yield"][1] == columns["yield_to_worst"][1] == bonds[1].quoted_yield()
    assert columns["yield_to_maturity"] == [bonds[0].quoted_yield(), bonds[1].yield_to_maturity()]
    assert columns["id"] == [UST, CALLED]
    assert columns["call_date"] == [None, PAR_CALL]
    assert math.isnan(columns["yield_to_call"][0]) and math.isfinite(columns["yield_to_call"][1])
    single = bonds[1].readings()
    assert len(single) == 1 and single.to_dict()["id"] == [CALLED]


# --- Swap spreads ----------------------------------------------------------------

GILT = "GB0000000003"


def gilt():
    return hlx.bonds.BondSpec(
        GILT, "GBP", "2023-10-22", "2033-10-22",
        coupon=0.04, frequency="6M", day_count="ACT/ACT.ICMA",
    )


def par_rate(market, code, end):
    """The par rate of `code`'s swap from its spot date to `end` on `market`."""
    template = hlx.templates.get(code)
    swap = template.vanilla_swap(
        effective=template.spot_date(AS_OF), termination=end, fixed_rate=0.0, notional=1.0,
        side="receiver",
    )
    return swap.par_rate(market)


def test_the_reference_projection_is_fetched_with_the_curve():
    desk = Desk(prices={BUND: 97.0}, statics=[bund()])
    bond = sourced(desk).bond(BUND)
    assert len(desk.fetches) == 1
    assert {"EUR-ESTR-OIS", "EUR-EURIBOR-6M-IRS"} <= set(desk.fetches[0].strips["template"])
    assert desk.fetches[0].bond_quotes == [BUND]
    assert bond.market.has("projection", "EUR-EURIBOR-6M")


def test_a_held_projection_is_not_fetched_again():
    desk = Desk(prices={BUND: 97.0}, statics=[bund()])
    market = sourced(desk).fetch([("discount", "EUR"), ("projection", "EUR-EURIBOR-6M")])
    before = len(desk.fetches)
    market.bond(BUND)
    assert len(desk.fetches) == before + 1
    assert len(desk.fetches[-1].strips) == 0
    assert desk.fetches[-1].bond_quotes == [BUND]


def test_a_currency_with_no_reference_swap_fetches_no_projection():
    desk = Desk(prices={GILT: 99.0})
    curve = hlx.curves.DiscountCurve.flat(AS_OF, 0.04)
    market = (
        hlx.MarketContext(AS_OF).with_discount("GBP", curve).with_securities([gilt()])
        .with_data_source(desk)
    )
    bond = market.bond(GILT)
    assert len(desk.fetches) == 1 and len(desk.fetches[0].strips) == 0
    assert math.isfinite(bond.quoted_yield()) and math.isfinite(bond.z_spread())
    with pytest.raises(ValueError, match="GBP"):
        bond.i_spread()
    with pytest.raises(ValueError, match="GBP"):
        bond.asset_swap_spread()


def test_an_unanswered_projection_is_a_named_gap():
    desk = Desk(prices={BUND: 97.0}, statics=[bund()], withheld=["EUR-EURIBOR-6M-IRS"])
    with pytest.raises(hlx.SnapshotError) as caught:
        sourced(desk).bond(BUND)
    gaps = caught.value.gaps
    assert any("EUR-EURIBOR-6M" in key for key in gaps["key"]), gaps.to_dict()


def test_the_default_reference_of_a_eur_bond():
    desk = Desk(prices={BUND: 97.0}, statics=[bund()])
    bond = sourced(desk).bond(BUND)
    expected = bond.quoted_yield() - par_rate(bond.market, "EUR-EURIBOR-6M-IRS", bond.bond.maturity())
    assert bond.i_spread() == pytest.approx(expected, abs=1e-12)
    assert bond.i_spread("EUR-EURIBOR-6M-IRS") == bond.i_spread()


def test_the_i_spread_is_the_yield_over_the_par_swap_rate_restated_semi_annually():
    # The Treasury's yield compounds semi-annually and the SOFR OIS pays
    # annually: the par rate is restated semi-annually before it is subtracted.
    bond = held([ust()], [(UST, 98.5)]).bond(UST)
    par = par_rate(bond.market, "USD-SOFR-OIS", bond.bond.maturity())
    expected = bond.yield_to_maturity() - 2.0 * ((1.0 + par) ** 0.5 - 1.0)
    assert bond.i_spread() == pytest.approx(expected, abs=1e-12)
    # The semi-annual equivalent of an annual rate is lower, so the spread is wider.
    assert bond.i_spread() > bond.yield_to_maturity() - par


def test_a_cheaper_price_widens_the_i_spread():
    bond = held([ust()], [(UST, 98.5)]).bond(UST)
    cheaper = bond.with_price(97.5)
    rise = cheaper.quoted_yield() - bond.quoted_yield()
    assert rise > 0
    assert cheaper.i_spread() - bond.i_spread() == pytest.approx(rise, abs=1e-12)


def test_a_named_template_overrides_the_default():
    desk = Desk(prices={BUND: 97.0}, statics=[bund()])
    market = sourced(desk).fetch([("discount", "EUR"), ("projection", "EUR-EURIBOR-3M")])
    bond = market.bond(BUND)
    end = bond.bond.maturity()
    six = par_rate(bond.market, "EUR-EURIBOR-6M-IRS", end)
    three = par_rate(bond.market, "EUR-EURIBOR-3M-IRS", end)
    named = bond.i_spread("EUR-EURIBOR-3M-IRS")
    assert named - bond.i_spread() == pytest.approx(six - three, abs=1e-12)


def test_an_unknown_template_is_refused():
    bond = held([ust()], [(UST, 98.5)]).bond(UST)
    with pytest.raises(ValueError, match="USD-NOPE-IRS"):
        bond.i_spread("USD-NOPE-IRS")
    with pytest.raises(ValueError, match="USD-NOPE-IRS"):
        bond.asset_swap_spread(template="USD-NOPE-IRS")


def test_a_usd_bond_near_par_has_an_asset_swap_spread_near_its_z_spread():
    bond = held([ust()], [(UST, 100.0)]).bond(UST)
    assert bond.asset_swap_spread() == pytest.approx(bond.z_spread(), abs=1e-4)


def test_a_cheaper_bond_has_a_wider_asset_swap_spread():
    bond = held([ust()], [(UST, 98.5)]).bond(UST)
    assert bond.with_price(97.5).asset_swap_spread() > bond.asset_swap_spread()


def test_a_par_call_bond_reads_its_bullets_swap_spreads():
    market = held([ust(), called()], [(UST, 103.0), (CALLED, 103.0)])
    bullet, with_call = market.bond(UST), market.bond(CALLED)
    assert with_call.asset_swap_spread() == pytest.approx(bullet.asset_swap_spread(), abs=1e-12)
    assert with_call.i_spread() == pytest.approx(bullet.i_spread(), abs=1e-12)


def test_a_bond_with_no_reference_swap_in_a_table():
    curve = hlx.curves.DiscountCurve.flat(AS_OF, 0.04)
    market = (
        held([ust(), gilt()], [(UST, 98.5)])
        .with_discount("GBP", curve)
        .with_bond_quote(GILT, 99.0, "clean")
    )
    columns = hlx.bonds.readings(market.bonds([UST, GILT])).to_dict()
    for name in ("i_spread", "asset_swap_spread"):
        assert math.isfinite(columns[name][0]), name
        assert math.isnan(columns[name][1]), name


# --- A handle on a bond with a switch reads to the switch --------------------

SWITCHED, TO_SWITCH = "US0000BANK29", "US0000BANK28"
SWITCH_DATE = D(2032, 11, 15)


def switched():
    return usd_bond(SWITCHED, switch={"date": SWITCH_DATE, "index": "USD-SOFR", "margin": 0.0128})


def to_switch():
    return hlx.bonds.BondSpec(
        TO_SWITCH, "USD", "2023-11-15", SWITCH_DATE,
        coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA",
    )


def switched_pair(price):
    market = held([switched(), to_switch()], [(SWITCHED, price), (TO_SWITCH, price)])
    return market.bond(SWITCHED), market.bond(TO_SWITCH)


def test_the_yield_of_a_bond_with_a_switch_is_the_yield_to_the_switch():
    bond, bullet = switched_pair(101.0)
    assert bond.quoted_yield() == bond.yield_to_call()
    assert bond.quoted_yield() == pytest.approx(bullet.quoted_yield(), abs=1e-12)


def test_the_call_date_of_a_bond_with_a_switch_is_the_switch():
    bond, _ = switched_pair(101.0)
    assert bond.call_date == SWITCH_DATE
    assert bond.yield_to_worst() == (SWITCH_DATE, bond.quoted_yield())


def test_every_reading_of_a_bond_with_a_switch_is_the_bullets_to_the_switch():
    bond, bullet = switched_pair(98.5)
    for name in ("clean", "dirty", "accrued"):
        assert getattr(bond, name) == pytest.approx(getattr(bullet, name), abs=1e-10), name
    for name in ("z_spread", "dv01", "modified_duration", "macaulay_duration", "convexity",
                 "i_spread", "asset_swap_spread"):
        ours, theirs = getattr(bond, name)(), getattr(bullet, name)()
        assert ours == pytest.approx(theirs, abs=1e-10), name


def test_the_specification_keeps_the_real_maturity():
    bond, _ = switched_pair(101.0)
    assert bond.spec.maturity == D(2033, 11, 15)
    assert bond.spec.switch["date"] == SWITCH_DATE
    assert bond.bond.maturity() == SWITCH_DATE


def test_a_table_row_of_a_bond_with_a_switch_reads_to_the_switch():
    market = held([ust(), switched()], [(UST, 98.5), (SWITCHED, 101.0)])
    columns = hlx.bonds.readings(market.bonds([UST, SWITCHED])).to_dict()
    assert columns["call_date"] == [None, SWITCH_DATE]
    assert columns["worst_date"][1] == SWITCH_DATE
    assert columns["yield"][1] == columns["yield_to_call"][1] == columns["yield_to_worst"][1]
    assert math.isnan(columns["yield_to_call"][0])


# --- A sinker is quoted per 100 of the face alive ------------------------------

SINKER = "US0000SINK01"


def test_a_sinkers_price_is_per_100_of_the_face_alive():
    sunk = usd_bond(SINKER, sinking=[(D(2025, 5, 15), 25.0)])
    bond = held([sunk], [(SINKER, 98.5)]).bond(SINKER)
    assert bond.clean == pytest.approx(98.5, abs=1e-7)
    fixed = sunk.to_bond()
    alive = fixed.outstanding_fraction(bond.settlement)
    assert alive == pytest.approx(0.75, abs=1e-15)
    assert bond.accrued * alive == pytest.approx(fixed.accrued(bond.settlement), abs=1e-12)
    assert fixed.price(bond.quoted_yield(), bond.settlement) == pytest.approx(98.5 * alive, abs=1e-7)


def test_a_sinkers_table_row_adds_up_on_the_face_alive():
    sunk = usd_bond(SINKER, sinking=[(D(2025, 5, 15), 25.0)])
    bond = held([sunk], [(SINKER, 98.5)]).bond(SINKER)
    row = bond.readings().to_dict()
    clean, dirty, accrued = row["clean"][0], row["dirty"][0], row["accrued"][0]
    assert clean == pytest.approx(98.5, abs=1e-7)
    assert accrued > 0.0
    assert dirty == pytest.approx(clean + accrued, abs=1e-12)
    assert dirty == bond.dirty


# --- An inflation-linked bond's handle ----------------------------------------

TIPS = "TEST-TIPS"


def tips():
    return hlx.bonds.BondSpec(
        TIPS, "USD", "2024-01-01", "2040-01-01",
        coupon=0.02, frequency="6M", day_count="ACT/ACT.ICMA",
        linker={"index": "US-CPI-U", "base_index": 200.0, "lag_months": 3, "index_interpolation": "Interpolated", "redemption_floor": True},
    )


def test_a_linkers_handle_reads_its_index_ratio_from_the_markets_prints():
    market = held([tips()], [(TIPS, 95.0)]).with_fixings(
        [("US-CPI-U", "2026-07-01", 210.0), ("US-CPI-U", "2026-08-01", 213.1)]
    )
    bond = market.bond(TIPS)
    # Settling 2 October: July's print plus one day of thirty-one to August's.
    reference = 210.0 + (1 / 31) * (213.1 - 210.0)
    ratio = bond.index_ratio()
    assert ratio == pytest.approx(reference / 200.0, abs=1e-12)
    assert bond.nominal_dirty() == pytest.approx(bond.dirty * ratio, abs=1e-12)
    assert bond.nominal_accrued() == pytest.approx(bond.accrued * ratio, abs=1e-12)
    assert bond.clean == pytest.approx(95.0, abs=1e-9), "the price stays real"


def test_a_linker_with_a_missing_print_is_a_named_gap():
    market = held([tips()], [(TIPS, 95.0)]).with_fixings(
        [("US-CPI-U", "2026-07-01", 210.0)]
    )
    with pytest.raises(hlx.HelixError, match="US-CPI-U"):
        market.bond(TIPS)


def test_a_nominal_bond_has_no_index_ratio():
    bond = held([ust()], [(UST, 98.5)]).bond(UST)
    with pytest.raises(ValueError, match="not inflation-linked"):
        bond.index_ratio()
