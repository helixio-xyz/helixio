"""A spelling the surface prints is a spelling some constructor takes.

`Calendar.expression()` goes back into `Calendar(...)`; `Index.code()` back into
`Index(...)`. Without a test the property holds only by construction, and a
printer such as `imm_code_of` could print `"MAR22"` while the function
resolving it is not public.

The obligation set is **computed, not listed**: every reading whose declared
return type carries a `str` is owed a classification. `CLASSIFICATION` must cover
exactly that set, so a reading added — or an existing one whose return type
becomes a spelling — fails here until someone decides which of three things it is:

  round_trip  a closed vocabulary, and the named constructor takes what it prints
  open        not a constructor vocabulary at all — a caller's own label, or a
              description nothing is built from
  gap         a closed vocabulary that **no** constructor takes: a one-way door

An empty gap set means every closed vocabulary has a constructor.
"""

from __future__ import annotations

import ast
import datetime
import re

import pytest

import helixio as hlx

from support import on

import source_seam
import support

d = datetime.date

# --- the obligation set, computed from the stub -------------------------------


def _spelling_returning_readings() -> set[str]:
    """Every reading whose declared return type carries a `str`.

    `Records` counts as carrying one. A table's text columns are spellings the
    engine prints — a risk-factor label, a measure name, a curve key — and they
    are spellings whether a reading returns them loose or in a table. Matching
    the type name keeps the obligation from lapsing at the boundary.
    """
    tree = ast.parse(source_seam.stub_text(50_000))
    found: set[str] = set()

    def carries_a_spelling(node: ast.FunctionDef) -> bool:
        if node.returns is None:
            return False
        return bool(re.search(r"\b(str|Records)\b", ast.unparse(node.returns)))

    for node in tree.body:
        if isinstance(node, ast.FunctionDef) and carries_a_spelling(node):
            found.add(node.name)
        if isinstance(node, ast.ClassDef):
            for member in node.body:
                if (
                    isinstance(member, ast.FunctionDef)
                    and not member.name.startswith("_")
                    and carries_a_spelling(member)
                ):
                    found.add(f"{node.name}.{member.name}")
    assert found, "the stub walk found no readings; the walk has stopped working"
    return found


READINGS = _spelling_returning_readings()


# --- live instances, built once ------------------------------------------------


def _curve() -> hlx.curves.DiscountCurve:
    return hlx.curves.DiscountCurve(
        d(2026, 1, 5),
        [(d(2027, 1, 5), 0.97), (d(2029, 1, 5), 0.91), (d(2031, 1, 5), 0.86)],
        "loglinear",
    )


def _swap() -> hlx.Instrument:
    return hlx.products.vanilla_swap(
        "EUR", d(2026, 1, 7), d(2031, 1, 7), fixed_rate=0.03, index="EUR-EURIBOR-3M", notional=1_000_000.0, side="receiver"
    )


def _leg() -> hlx.Leg:
    return _swap().legs()[0]


def _bond() -> hlx.products.FixedRateBond:
    return hlx.products.fixed_rate_bond("USD", d(2026, 1, 5), d(2031, 1, 5), coupon=0.04, frequency="SemiAnnual", day_count="30/360")


def _index() -> hlx.Index:
    return hlx.Index("EUR-EURIBOR-3M")


def _market() -> hlx.MarketContext:
    return (
        hlx.MarketContext(d(2026, 1, 5))
        .with_discount("EUR", _curve())
        .with_projection("EUR-EURIBOR-3M", _curve())
    )


def _moved_market() -> hlx.MarketContext:
    """`_market()` with its curve's discount factors a touch lower: a move of
    every rate parameter, which the P&L verbs read as the rate axis."""
    curve = hlx.curves.DiscountCurve(
        d(2026, 1, 5),
        [(d(2027, 1, 5), 0.968), (d(2029, 1, 5), 0.908), (d(2031, 1, 5), 0.858)],
        "loglinear",
    )
    return (
        hlx.MarketContext(d(2026, 1, 5))
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-3M", curve)
    )


def _future_option_market() -> hlx.MarketContext:
    return (
        hlx.MarketContext(d(2026, 1, 5))
        .with_discount("USD", _curve())
        .with_future_price("CBOT-ZN-2026-06", 111.0)
        .with_future_option_vols(
            "CBOT-ZN-2026-06", hlx.vols.FutureOptionVolSurface.flat(d(2026, 1, 5), 0.06)
        )
    )


def _future_option(premium_style, exercise="american") -> hlx.Instrument:
    return hlx.products.bond_future_option(
        "CBOT-ZN-2026-06", d(2026, 5, 22), strike=118.0, currency="USD", kind="put",
        premium_style=premium_style, exercise=exercise,
    )


def _perpetual() -> hlx.products.LinearPerpetual:
    return hlx.products.LinearPerpetual("BTC", quote="USDC", settlement="USDC")


def _listed_slice(quote_convention="vol") -> hlx.vols.ListedVolSlice:
    time = datetime.datetime(2026, 12, 28, 8, tzinfo=datetime.timezone.utc)
    svi = hlx.vols.SviParameters(1e-4, 0.01, -0.3, 0.0, 0.03)
    return hlx.vols.ListedVolSlice(
        time + datetime.timedelta(days=1), time, 100.0, svi, quote_convention=quote_convention)


def _listed_vols(**terms) -> hlx.vols.ListedVolSurface:
    return hlx.vols.ListedVolSurface(**{"underlying": "BTC", "quote": "USDC", **terms}, slices=[_listed_slice()])


def _crypto_option(**terms) -> hlx.products.CryptoOption:
    expiry = datetime.datetime(2026, 12, 25, 8, tzinfo=datetime.timezone.utc)
    given = dict(underlying="BTC", index="BTC/USD", premium_currency="USD",
                 settlement_currency="USDC") | terms
    return hlx.products.CryptoOption(
        **given, strike=100.0, expiry=expiry, trading_cutoff=expiry,
        cash_asset="USDC", kind="call")


def _listed_option(**terms) -> hlx.products.ListedOption:
    given = {"underlying": "BTC", "quote": "USDC"} | terms
    expiry = datetime.datetime(2026, 12, 25, 8, tzinfo=datetime.timezone.utc)
    return hlx.products.ListedOption(
        given["underlying"], quote=given["quote"], strike=100.0, expiry=expiry, kind="call")


def _book() -> hlx.Book:
    return hlx.Book().add("t1", _swap(), 1.0)


def _pins(pairs: list[tuple[str, str]]) -> hlx.MarketContext:
    """Rebuild a market from an instrument's declared needs, by their spellings."""
    m = hlx.MarketContext(d(2026, 1, 5))
    for field, spelling in pairs:
        if field == "discount":
            m = m.with_discount(spelling, _curve())
        elif field == "projection":
            m = m.with_projection(spelling, _curve())
        else:  # pragma: no cover - the fixture declares only these two
            raise AssertionError(f"the fixture grew a need this probe cannot pin: {field}")
    return m


# --- the declared table --------------------------------------------------------
#
# One row per reading. `round_trip` names the constructor and carries a probe
# returning (printed, recovered); the two must agree, and a constructor that
# refuses the spelling raises instead. `open` and `gap` carry a reason and no
# probe — the difference between them is whether a caller could reasonably want
# to build from the spelling and cannot.

ROUND_TRIP, OPEN, GAP = "round_trip", "open", "gap"


def _swaption(engine) -> hlx.Instrument:
    return hlx.products.european_swaption(_swap(), datetime.date(2027, 1, 5), strike=0.03, side="payer", engine=engine)


_STEP_DATES = [d(2026, 3, 18), d(2026, 6, 17), d(2026, 12, 31)]


def _step():
    return hlx.curves.DiscountCurve.step_forward(
        d(2026, 1, 1),
        list(zip(_STEP_DATES, ["meeting:FED", "meeting:FED", "turn"])),
        [0.99, 0.98, 0.97],
    )


def _recipes() -> hlx.MarketContext:
    return hlx.MarketContext(d(2026, 1, 5))


def _cpty() -> hlx.Counterparty:
    return hlx.Counterparty("MEGABANK", "EUR-ESTR")


def _estr_calibration_instruments():
    return hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", d(2026, 1, 2), {"1Y": 0.023, "2Y": 0.0245})


def _joint():
    return hlx.calibration.joint_curves(
        d(2026, 1, 2), [(["discount(EUR)", "projection(EUR-ESTR)"], _estr_calibration_instruments())])


def _settled(entity: str):
    index = hlx.products.index_credit_default_swap("CDX.NA.IG", d(2026, 5, 21), 46, "5Y", notional=1e7)
    return hlx.credit.after_credit_event(index, entity, 1 / 125, 0.4, d(2026, 7, 10))[1]


def _eroded(entity: str):
    tranche = hlx.products.cdo_tranche(
        "CDX.NA.IG", d(2026, 5, 21), 46, "5Y", pool_notional=1e7, attach=0.0, detach=0.03, coupon=0.01)
    return hlx.credit.after_credit_event(tranche, entity, 1 / 125, 0.4, d(2026, 7, 10))[1]


def _repack(repack_role="swap_counterparty", engine="independent"):
    """A repack note on a one-year asset swap, booked as named."""
    bond = hlx.products.callable_bond(
        hlx.products.fixed_rate_bond("USD", d(2026, 2, 2), d(2031, 2, 2), coupon=0.05,
                                     frequency="Annual", day_count="30/360", face=1_000_000.0), [])
    swap = hlx.products.asset_swap(bond, d(2026, 2, 2), "USD-SOFR-TERM-3M", "3M",
                                   notional=1_000_000.0, dirty_price=100.0, spread=0.008)
    return hlx.products.repack_note(swap, "ACME/SeniorUnSec/XR14/USD", notional=1_000_000.0,
                                    repack_role=repack_role, engine=engine)


def _hw_strip_fit(shape):
    """A one-point Hull-White strip fit under `shape`, the member or its spelling."""
    val = d(2026, 1, 1)
    m = hlx.MarketContext(val).with_discount(
        "USD", support.flat_curve(val, 0.045, [d(2028, 1, 1), d(2033, 1, 1)])
    ).with_flat_swaption_vol("USD", d(2028, 6, 15), d(2031, 1, 1), 0.006)
    return hlx.calibration.hull_white_strip(m, "USD", [(d(2028, 6, 15), d(2031, 1, 1))], 0.03, shape=shape)


def _repo_spread() -> hlx.curves.RepoSpreadCurve:
    return hlx.curves.RepoSpreadCurve(d(2026, 1, 5), [(d(2026, 2, 5), 0.0003)])


def _repo_market() -> hlx.MarketContext:
    return hlx.MarketContext(d(2026, 1, 5)).with_repo_spread("USD", _repo_spread(), "discount(USD)")


def _triangulated_market() -> hlx.MarketContext:
    return hlx.MarketContext(d(2026, 1, 5)).with_discount_via("TRY", "USD", collateral="EUR")


def _bond_spec(identifier="US0000000004", **terms) -> hlx.bonds.BondSpec:
    return hlx.bonds.BondSpec(
        identifier, "USD", "2023-11-15", "2033-11-15",
        coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA", **terms)


def _held_bond() -> hlx.bonds.MarketBond:
    """A bond on an offline market holding its curve and its clean quote, read
    by an alias."""
    spec = _bond_spec(aliases=["UST 4.5 2033"])
    market = (
        hlx.MarketContext("2026-10-02")
        .with_discount("USD", hlx.curves.DiscountCurve.flat("2026-10-02", 0.04))
        .with_securities([spec])
        .with_bond_quote(spec.identifier, 98.5, "clean")
    )
    return market.bond("UST 4.5 2033")


def _security_ask() -> hlx.SecurityAsk:
    """The ask a security source receives for two identifiers."""
    asks = []

    class Desk:
        def securities(self, ask):
            asks.append(ask)
            return {i: _bond_spec(i) for i in ask.ids}

    hlx.MarketContext(d(2026, 1, 5)).with_securities_from(["US0000000004", "UST 4.5 2033"], Desk())
    return asks[0]


def _carry_roll():
    """A one-swap book carried three months on a quote-sheet market."""
    sheet = {"USD-SOFR-OIS": {"1Y": 0.0372, "2Y": 0.0362, "5Y": 0.0368, "10Y": 0.0389}}
    market = hlx.MarketContext(d(2026, 1, 5)).with_recipe_quotes("USD", sheet)
    swap = hlx.templates.get("USD-SOFR-OIS").swap(d(2026, 1, 5)).with_maturity("5Y").at_par(market)
    return hlx.Book([("REC-5Y", swap, 1.0)], market=market).carry_roll("3M")


def _rt(target, probe):
    return (ROUND_TRIP, target, probe)


def _listed_and_reported(listing, only=None):
    """The risk-pass names a listing prints, and the row keys a report of
    exactly those names comes back under — the same names, in the same order."""
    names = [
        n for n, how in zip(listing["name"], listing["how"])
        if how == "report" and (only is None or n in only)
    ]
    keys = on(_book(), _market()).report(names)["measure"]
    return names, list(dict.fromkeys(keys))


def _curve_on(scheme) -> hlx.curves.DiscountCurve:
    """A four-pillar curve read under `scheme`."""
    return hlx.curves.DiscountCurve(
        d(2026, 1, 5), [(d(2027, 1, 5), 0.97), (d(2029, 1, 5), 0.90), (d(2031, 1, 5), 0.84), (d(2036, 1, 5), 0.70)], scheme
    )


def _cube(strike_axis) -> hlx.vols.RateVolSurface:
    """A one-cell swaption cube on the named strike axis."""
    return hlx.vols.RateVolSurface.cube(
        [1.0, 2.0], [5.0], [-0.01, 0.0, 0.01], [[[0.2, 0.2, 0.2]], [[0.2, 0.2, 0.2]]],
        strike_axis=strike_axis,
    )


_SNAP = d(2026, 10, 2)


def _quotes_demand() -> hlx.Demand:
    """One bond quote, demanded by key for a security the market holds."""
    return (hlx.MarketContext(_SNAP).with_securities([_bond_spec()])
            .demand_of([("bond_quote", "US0000000004")]))


_CREDIT = "ACME/SeniorUnSec/XR14/USD"


def _credit_demand() -> hlx.Demand:
    """One credit curve, demanded by key."""
    return hlx.MarketContext(_SNAP).demand_of([("credit", _CREDIT)])


def _credit() -> hlx.MarketData:
    """The answer to `_credit_demand`: a ladder of two upfronts."""
    return hlx.MarketData(credit=[
        (_CREDIT, _SNAP, 0.40, 0.01, [("1Y", 0.001, "upfront"), ("5Y", 0.012, "upfront")])])


def _ladders(records) -> list:
    """A credit table's rows, one a tenor, as the ladders `MarketData` takes."""
    ladders: dict = {}
    for credit, tenor, quote, kind, recovery, coupon, observed in records.to_rows():
        ladders.setdefault((credit, observed, recovery, coupon), []).append((tenor, quote, kind))
    return [(*key, entries) for key, entries in ladders.items()]


def _vol_demand() -> hlx.Demand:
    """One FX vol surface, demanded by key."""
    return hlx.MarketContext(_SNAP).demand_of([("fx_vol", "EUR/USD")])


def _vols() -> hlx.MarketData:
    """The answer to `_vol_demand`: one tenor's three core quotes."""
    return hlx.MarketData(fx_vols=[
        ("EUR/USD", _SNAP, [("3M", "ATM", 0.0615), ("3M", "25RR", -0.006), ("3M", "25BF", 0.002)])])


def _vol_rows(records) -> list:
    """An FX vol table's rows, one a quote, as the surfaces `MarketData` takes."""
    surfaces: dict = {}
    for pair, tenor, quote, value, observed in records.to_rows():
        surfaces.setdefault((pair, observed), []).append((tenor, quote, value))
    return [(*key, entries) for key, entries in surfaces.items()]


def _quotes() -> hlx.MarketData:
    """The answer to `_quotes_demand`."""
    return hlx.MarketData(bond_quotes=[("US0000000004", _SNAP, 98.5, "clean")])


def _marks_demand() -> hlx.Demand:
    """One equity spot and one listed-future price, demanded by key."""
    return hlx.MarketContext(_SNAP).demand_of(
        [("equity_spot", "ACME"), ("future_price", "CBOT-ZN-2027-03")])


def _marks() -> hlx.MarketData:
    """The answer to `_marks_demand`."""
    return hlx.MarketData(equity_spots=[("ACME", _SNAP, 123.0)],
                          future_prices=[("CBOT-ZN-2027-03", _SNAP, 111.25)])


def _demand() -> hlx.Demand:
    """A seasoned USD swap and a EUR swap in a USD book, on a bare market."""
    def swap(code, trade):
        return hlx.templates.get(code).swap(trade).with_fixed_rate(0.03).build()
    book = (hlx.Book().add("U", swap("USD-SOFR-OIS", d(2026, 6, 1)), 1.0)
            .add("E", swap("EUR-ESTR-OIS", _SNAP), 1.0).reporting_in("USD"))
    return hlx.MarketContext(_SNAP).demand(book)


def _data() -> hlx.MarketData:
    return hlx.MarketData(
        strips=[("USD-SOFR-OIS", _SNAP, [("5Y", 0.04)])],
        fixings=[("USD-SOFR", d(2026, 10, 1), 0.043)],
        fx=[("EUR/USD", _SNAP, 1.1)],
    )


def _futures_strip() -> hlx.MarketData:
    """A futures strip, each pillar with its convexity adjustment: the strips
    table's five columns all hold a value, so the table reads back whole."""
    return hlx.MarketData(strips=[
        ("USD-SOFR-3M-FUT", _SNAP, [("SEP27", 96.00, 0.00005), ("DEC27", 95.95, 0.00010)])])


def _classify(entries):
    table = {}
    for reading, classification in entries:
        if reading in table:
            raise ValueError(f"duplicate reading {reading}")
        table[reading] = classification
    return table


def test_duplicate_readings_are_rejected():
    entry = ("Side.code", (OPEN, "example", None))
    with pytest.raises(ValueError, match="duplicate reading Side[.]code"):
        _classify([entry, entry])


CLASSIFICATION: dict[str, tuple[str, str, object]] = _classify([
    # --- free functions ---
    ("templates", _rt("template", lambda: (
        hlx.templates.catalogue()["code"][0], hlx.templates.get(hlx.templates.catalogue()["code"][0]).code()))),
    ("imm_code_of", _rt("imm_code_to_dates", lambda: (
        hlx.dates.imm_code_of(d(2022, 3, 16)),
        hlx.dates.imm_code_of(hlx.dates.imm_code_to_dates(hlx.dates.imm_code_of(d(2022, 3, 16)))[0])))),
    ("default_order", _rt("explain_pnl", lambda: (
        hlx.risk.default_order(),
        hlx.risk.explain_pnl(_book(), _market(), _market(), hlx.risk.default_order()).order()))),
    # What a source asks about its own keys: each answer is a spelling the
    # port takes back unchanged.
    ("conventional_pair", _rt("MarketData", lambda: (
        hlx.fx.conventional_pair("USD/EUR"),
        hlx.MarketData(fx=[(hlx.fx.conventional_pair("USD/EUR"), _SNAP, 1.1)]).fx["pair"][0]))),
    ("locator", _rt("MarketData", lambda: (
        hlx.curves.locator("SEP27 - DEC27"),
        hlx.MarketData(strips=[(
            "USD-SOFR-OIS", _SNAP, [(hlx.curves.locator("SEP27 - DEC27"), 0.04)],
        )]).strips["locator"][0]))),
    ("listed_future_id", _rt("listed_future_id", lambda: (
        hlx.products.listed_future_id("CBOT-ZN-2027-03"),
        hlx.products.listed_future_id("{}-{}-{:04d}-{:02d}".format(
            *hlx.products.listed_future_id("CBOT-ZN-2027-03")))))),

    # --- curves ---
    ("MarketContext.discount_via", _rt("MarketContext.with_discount_via", lambda: (
        _triangulated_market().discount_via("TRY", collateral="EUR"),
        hlx.MarketContext(d(2026, 1, 5))
        .with_discount_via("TRY", _triangulated_market().discount_via("TRY", collateral="EUR"), collateral="EUR")
        .discount_via("TRY", collateral="EUR")))),
    ("MarketContext.repo_base", _rt("MarketContext.with_repo_spread", lambda: (
        _repo_market().repo_base("USD"),
        hlx.MarketContext(d(2026, 1, 5))
        .with_repo_spread("USD", _repo_spread(), _repo_market().repo_base("USD"))
        .repo_base("USD")))),
    ("MarketContext.repo_spread", _rt("MarketContext.with_repo_spread", lambda: (
        _repo_market().repo_spread("USD")[1],
        hlx.MarketContext(d(2026, 1, 5))
        .with_repo_spread("USD", _repo_spread(), _repo_market().repo_spread("USD")[1])
        .repo_spread("USD")[1]))),
    ("MarketContext.try_repo_spread", _rt("MarketContext.with_repo_spread", lambda: (
        _repo_market().try_repo_spread("USD")[1],
        hlx.MarketContext(d(2026, 1, 5))
        .with_repo_spread("USD", _repo_spread(), _repo_market().try_repo_spread("USD")[1])
        .try_repo_spread("USD")[1]))),
    ("trs_settlement_fixings", (OPEN, "market observation series identifiers", None)),
    ("trs_funding", (OPEN, "numeric opening cash amounts keyed by output labels", None)),
    ("ExposureProfile.adjustments", (OPEN, "valuation adjustment names label numeric outputs", None)),
    ("TradeLifecycle.events", (OPEN, "trade event table column labels", None)),
    ("FinancingLifecycle.events", (OPEN, "financing event table column labels", None)),
    ("ExposureProfile.records", (OPEN, "exposure profile table column labels", None)),
    ("MarginAgreement.basket_schedule", (OPEN, "basket delivery report column labels", None)),
    ("MarginAgreement.collateral_schedule", (OPEN, "collateral delivery report column labels", None)),
    ("MarginAgreement.schedule", (OPEN, "margin schedule table column labels", None)),
    ("WrongWayRisk.conditional", (OPEN, "conditional adjustment names label numeric outputs", None)),
    ("WrongWayRisk.independent", (OPEN, "independent adjustment names label numeric outputs", None)),
    ("tri_party_allocation", (OPEN, "allocation report column labels identify output fields", None)),
    ("repo_margin_call", (OPEN, "signed variation margin amounts keyed by output labels", None)),

    # --- the index registry ---
    ("Index.codes", _rt("Index", lambda: (
        hlx.Index.codes()[0][2], hlx.Index(hlx.Index.codes()[0][2]).code()))),
    ("Index.code", _rt("Index", lambda: (
        _index().code(), hlx.Index(_index().code()).code()))),
    ("Index.name", _rt("Index.ibor", lambda: (
        _index().name(),
        hlx.Index.ibor(_index().name(), "EUR", "3M", "ACT/360",
                       hlx.Calendar("EUTA"), 2).name()))),
    ("Index.currency", _rt("MarketContext.with_discount", lambda: (
        _index().currency(),
        hlx.MarketContext(d(2026, 1, 5)).with_discount(_index().currency(), _curve()) and _index().currency()))),

    # --- currencies elsewhere ---
    ("FixedRateBond.currency", _rt("MarketContext.with_discount", lambda: (
        _bond().currency(),
        hlx.MarketContext(d(2026, 1, 5)).with_discount(_bond().currency(), _curve()) and _bond().currency()))),
    ("AnyCoupon.currency", _rt("MarketContext.with_discount", lambda: (
        _leg().coupons()[0].currency(),
        hlx.MarketContext(d(2026, 1, 5)).with_discount(_leg().coupons()[0].currency(), _curve())
        and _leg().coupons()[0].currency()))),
    ("Leg.currency", _rt("MarketContext.with_discount", lambda: (
        _leg().currency(),
        hlx.MarketContext(d(2026, 1, 5)).with_discount(_leg().currency(), _curve()) and _leg().currency()))),
    ("HullWhiteFit.currency", _rt("MarketContext.with_discount", lambda: ("EUR", "EUR"))),
    ("Instrument.npv_currency", _rt("Book.reporting_in", lambda: (
        _swap().npv_currency(),
        hlx.MarketContext(_SNAP).demand(hlx.Book().reporting_in(_swap().npv_currency())).reporting))),

    # --- conventions off a coupon ---

    # --- market inputs ---
    ("MarketContext.fixings", _rt("MarketContext.with_fixings", lambda: (
        _market().with_fixings([("EUR-EURIBOR-3M", d(2026, 1, 5), 0.03)])
        .fixings().to_rows(),
        hlx.MarketContext(d(2026, 1, 5)).with_fixings(
            _market().with_fixings([("EUR-EURIBOR-3M", d(2026, 1, 5), 0.03)])
            .fixings().to_rows()
        ).fixings().to_rows()))),
    ("MarketContext.fx_rates", _rt("MarketContext.with_fx_rates", lambda: (
        _market().with_fx_rates({"EUR/USD": 1.085}).fx_rates(),
        hlx.MarketContext(d(2026, 1, 5)).with_fx_rates(
            _market().with_fx_rates({"EUR/USD": 1.085}).fx_rates()
        ).fx_rates()))),
    ("Instrument.market_data_needs", _rt("MarketContext pins", lambda: (
        _swap().market_data_needs(),
        _pins(_swap().market_data_needs()) and _swap().market_data_needs()))),
    ("Instrument.fixings_needed", _rt("MarketContext.with_fixings", lambda: (
        _swap().fixings_needed(d(2026, 7, 1)),
        hlx.MarketContext(d(2026, 1, 5)).with_fixings(
            [(key, day, 0.03) for key, day in _swap().fixings_needed(d(2026, 7, 1))]
        ) and _swap().fixings_needed(d(2026, 7, 1))))),
    ("Leg.market_data_needs", _rt("MarketContext pins", lambda: (
        _leg().market_data_needs(),
        _pins(_leg().market_data_needs()) and _leg().market_data_needs()))),

    # --- trading containers ---
    ("Index.pair", _rt("Index.fx", lambda: (
        hlx.Index.fx("EUR", "USD", hlx.Calendar("EUTA"), 2, settlement=hlx.Calendar("USNY")).pair(),
        hlx.Index.fx(
            hlx.Index.fx("EUR", "USD", hlx.Calendar("EUTA"), 2, settlement=hlx.Calendar("USNY")).pair()[:3],
            hlx.Index.fx("EUR", "USD", hlx.Calendar("EUTA"), 2, settlement=hlx.Calendar("USNY")).pair()[3:],
            hlx.Calendar("EUTA"), 2, settlement=hlx.Calendar("USNY"),
        ).pair()))),
    ("DiscountCurve.knot_tags", _rt("DiscountCurve.step_forward", lambda: (
        _step().knot_tags(),
        hlx.curves.DiscountCurve.step_forward(
            d(2026, 1, 1), list(zip(_STEP_DATES, _step().knot_tags())), [0.99, 0.98, 0.97]
        ).knot_tags()))),
    ("ShiftType.code", _rt("Scenario.shift shift_type=", lambda: (
        _market().under(hlx.Scenario("x").shift("rate", 0.001, shift_type=hlx.risk.ShiftType.Absolute)),
        _market().under(hlx.Scenario("x").shift("rate", 0.001, shift_type=hlx.risk.ShiftType.Absolute.code()))))),
    ("Scenario.label", _rt("Scenario", lambda: (
        hlx.Scenario("up").label(), hlx.Scenario(hlx.Scenario("up").label()).label()))),
    ("Records.columns", _rt("Records.__getitem__", lambda: (
        on(_book(), _market()).report(["npv"]).columns,
        [c for c in on(_book(), _market()).report(["npv"]).columns
         if on(_book(), _market()).report(["npv"])[c] is not None]))),
    ("Book.report", _rt("Book.report", lambda: (
        on(_book(), _market()).report(["npv"])["measure"][0],
        on(_book(), _market()).report(on(_book(), _market()).report(["npv"])["measure"])["measure"][0]))),

    # --- a book's metadata, and a portfolio's readings by it ---
    ("Book.label", _rt("Book.labelled", lambda: (
        hlx.Book(desk="RATES").label("desk"),
        hlx.Book().labelled(desk=hlx.Book(desk="RATES").label("desk")).label("desk")))),
    ("Portfolio.by", _rt("Portfolio.matching", lambda: (
        hlx.Portfolio([hlx.Book(desk="RATES"), hlx.Book(desk="GOVT")]).by("desk")[1][0][0],
        hlx.Portfolio([hlx.Book(desk="RATES"), hlx.Book(desk="GOVT")]).matching(
            desk=hlx.Portfolio([hlx.Book(desk="RATES"), hlx.Book(desk="GOVT")]).by("desk")[1][0][0]
        ).books()[0].label("desk")))),
    ("Portfolio.report", _rt("Portfolio.report", lambda: (
        hlx.Portfolio([_book()], market=_market().with_data_source(None)).report(["npv"])["measure"][0],
        hlx.Portfolio([_book()], market=_market().with_data_source(None)).report(
            hlx.Portfolio([_book()], market=_market().with_data_source(None)).report(["npv"])["measure"]
        )["measure"][0]))),
    ("PortfolioExplain.records", (OPEN, "the axis labels are the ones ExplainReport.records round-trips, and the "
                                    "group keys the ones Portfolio.by round-trips", None)),

    ("Book.report_by_trade", _rt("Book.report_by_trade", lambda: (
        on(_book(), _market()).report_by_trade(["npv"])["measure"][0],
        on(_book(), _market()).report_by_trade(
            on(_book(), _market()).report_by_trade(["npv"])["measure"][:1])["measure"][0]))),
    ("JointCalibration.curves", _rt("calibration.joint_curves", lambda: (
        _joint().curves()[0][0],
        hlx.calibration.joint_curves(d(2026, 1, 2), [([_joint().curves()[0][0], "projection(EUR-ESTR)"], _estr_calibration_instruments())]).curves()[0][0]))),
    ("TrancheSettlement.entity", _rt("credit.after_credit_event", lambda: (
        _eroded("ACME").entity(), _eroded(_eroded("ACME").entity()).entity()))),
    ("IndexSettlement.entity", _rt("credit.after_credit_event", lambda: (
        _settled("ACME").entity(), _settled(_settled("ACME").entity()).entity()))),
    ("CalibrationInstrument.tenor", _rt("calibration.par_calibration_instruments", lambda: (
        hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", d(2026, 1, 5), {"5Y": 0.04})[0].tenor(),
        hlx.calibration.par_calibration_instruments(
            "USD-SOFR-OIS", d(2026, 1, 5),
            {hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", d(2026, 1, 5), {"5Y": 0.04})[0].tenor(): 0.04},
        )[0].tenor()))),
    # --- the named risk measures ---
    ("Preset.name", _rt("Book.report", lambda: (
        hlx.risk.rates.DV01.name,
        on(_book(), _market()).report([hlx.risk.rates.DV01.name])["measure"][0]))),
    ("Preset.measure", _rt("Book.report", lambda: (
        # The spelling a preset prints is one a report takes, and it resolves
        # back to the preset that printed it.
        hlx.risk.rates.DV01.name,
        on(_book(), _market()).report([hlx.risk.rates.DV01.measure])["measure"][0]))),
    ("Counterparty.acronym", _rt("MarketContext.counterparty", lambda: (
        _cpty().acronym,
        hlx.MarketContext(d(2026, 1, 5)).with_counterparties([_cpty()])
        .counterparty(_cpty().acronym).acronym))),
    ("Counterparty.csa", _rt("Counterparty", lambda: (
        _cpty().csa, hlx.Counterparty("X", _cpty().csa).csa))),
    ("Counterparty.collateral_currency", _rt("Counterparty.collateral_for", lambda: (
        _cpty().collateral_currency(), _cpty().collateral_for(_cpty().collateral_currency())))),
    ("Counterparty.collateral_for", _rt("MarketContext.with_discount", lambda: (
        _cpty().collateral_for("USD"),
        dict(hlx.MarketContext(d(2026, 1, 5))
             .with_discount("USD", hlx.curves.DiscountCurve.flat(d(2026, 1, 5), 0.03), collateral=_cpty().collateral_currency())
             .contents())["discount"]))),
    ("CurveRecipe.currency", _rt("MarketContext.recipe", lambda: (
        _recipes().recipe(_recipes().recipe("USD").currency()).currency(), "USD"))),
    ("CurveRecipe.projection_indices", _rt("CurveRecipe.telescopes", lambda: (
        [i for i in _recipes().recipe("USD").projection_indices()
         if _recipes().recipe("USD").telescopes(i) or _recipes().recipe("USD").own_strip(i)],
        _recipes().recipe("USD").projection_indices()))),
    ("yield_convention_status", (OPEN, "a read-only listing of the calc-method registry: its "
        "codes are what a bond's calc_method takes, its names and notes are descriptions "
        "no argument takes", None)),
    ("CurveRecipe.discount_segments", (OPEN, "the segments a recipe was declared with: a "
        "role and a template code — read back, taken by no argument, since a Python "
        "caller does not author recipes", None)),
    ("CurveRecipe.own_strip", (OPEN, "a projection index's own-strip template; read back, "
        "taken by no argument", None)),
    ("CurveRecipe.windows", (OPEN, "the windows a recipe fixes; read back, taken by no "
        "argument", None)),
    ("CurveRecipe.discount_via", (OPEN, "a hub currency code a recipe declares; "
        "RecipeSpec(via=) states it, but no Python caller authors a CurveRecipe", None)),
    ("CarryRollReport.records", _rt("CarryRollReport.amount", lambda: (
        list(_carry_roll().records()["leg"]),
        [leg for leg in _carry_roll().records()["leg"] if _carry_roll().amount(leg) is not None]))),
    ("CarryRollReport.currency", _rt("MarketContext.with_discount", lambda: (
        _carry_roll().currency(),
        hlx.MarketContext(d(2026, 1, 5)).with_discount(_carry_roll().currency(), _curve())
        and _carry_roll().currency()))),
    ("CarryRollReport.held", (OPEN, "the identities of the inputs a carry and roll held at today's "
                             "values, as the risk rows spell them: a description, built from by nobody", None)),
    ("CarryRollReport.assumed", (OPEN, "a sentence naming an assumed input and its spread, such as "
                                "`repo(USD) = discount(USD) + 15bp flat`: a description, built from by nobody", None)),
    ("Book.carry_roll_by_trade", (OPEN, "the trade ids are the caller's own labels, and the leg labels are "
                                 "the ones CarryRollReport.records round-trips", None)),
    ("Preset.how", (OPEN, "`report`, or the name of the Book method computing the "
                         "measure: a method to call, not a value anything is "
                         "built from", None)),
    ("Preset.requires", (OPEN, "a sentence naming what the market must hold", None)),
    ("Scales.get", _rt("Scales", lambda: (
        hlx.risk.Scales(rate="bp").get("rate"),
        hlx.risk.Scales(rate=hlx.risk.Scales(rate="bp").get("rate")).get("rate")))),
    ("Book.available_measures", _rt("Book.report", lambda: _listed_and_reported(
        on(_book(), _market()).available_measures()))),
    ("catalogue", _rt("Book.report", lambda: _listed_and_reported(
        hlx.risk.catalogue(), only=set(on(_book(), _market()).available_measures()["name"])))),

    # --- the P&L axis vocabulary ---
    ("PredictedPnl.by_axis", _rt("explain_pnl", lambda: (
        [a for a in hlx.risk.predicted_pnl(_book(), _market(), _market()).by_axis()["axis"]
         if a],
        hlx.risk.explain_pnl(_book(), _market(), _market(),
                    [a for a in
                     hlx.risk.predicted_pnl(_book(), _market(), _market()).by_axis()["axis"]
                     if a]).order()))),
    ("PredictedPnl.own_gamma", _rt("explain_pnl", lambda: (
        [a for a in hlx.risk.predicted_pnl(_book(), _market(), _moved_market()).own_gamma()["axis"]
         if a],
        hlx.risk.explain_pnl(_book(), _market(), _moved_market(),
                    [a for a in
                     hlx.risk.predicted_pnl(_book(), _market(), _moved_market()).own_gamma()["axis"]
                     if a]).order()))),
    # One moved group has no pair; the table prints a spelling per pair when
    # there are two, and the spellings are the own table's.
    ("PredictedPnl.cross_gamma", _rt("explain_pnl", lambda: (
        sorted({a for a, b, _ in
                hlx.risk.predicted_pnl(_book(), _market(), _moved_market()).cross_gamma().to_rows()
                for a in (a, b) if a}),
        sorted(a for a in
               hlx.risk.predicted_pnl(_book(), _market(), _moved_market()).cross_gamma()["axis"]
               if a)))),
    ("ExplainReport.records", _rt("explain_pnl", lambda: (
        [a for a in hlx.risk.explain_pnl(_book(), _market(), _market()).records()["axis"] if a],
        hlx.risk.explain_pnl(_book(), _market(), _market(),
                    [a for a in
                     hlx.risk.explain_pnl(_book(), _market(), _market()).records()["axis"]
                     if a]).order()))),
    ("ExplainReport.order", _rt("explain_pnl", lambda: (
        hlx.risk.explain_pnl(_book(), _market(), _market()).order(),
        hlx.risk.explain_pnl(_book(), _market(), _market(),
                    hlx.risk.explain_pnl(_book(), _market(), _market()).order()).order()))),
    ("Reconciliation.records", _rt("explain_pnl", lambda: (
        [a for a in hlx.risk.reconcile(
            hlx.risk.predicted_pnl(_book(), _market(), _market()),
            hlx.risk.explain_pnl(_book(), _market(), _market())).records()["axis"] if a],
        hlx.risk.explain_pnl(_book(), _market(), _market(),
                    [a for a in hlx.risk.reconcile(
                        hlx.risk.predicted_pnl(_book(), _market(), _market()),
                        hlx.risk.explain_pnl(_book(), _market(), _market())).records()["axis"]
                     if a]).order()))),

    # --- templates and the date substrate ---
    ("Template.code", _rt("template", lambda: (
        hlx.templates.get("USD-SOFR-OIS").code(),
        hlx.templates.get(hlx.templates.get("USD-SOFR-OIS").code()).code()))),
    ("Template.cross_currency_legs", _rt("cross_currency_template", lambda: (
        _legs := hlx.templates.get("EUR-USD-ESTR-SOFR-BASIS").cross_currency_legs(),
        hlx.templates.cross_currency(
            "EUR-USD-ESTR-SOFR-BASIS", _legs[0][1], _legs[1][1], collateral="USD-SOFR",
            quoted_leg=[c for c, _, role in _legs if "quoted" in role][0],
            resetting_leg=[c for c, _, role in _legs if "resetting" in role][0],
        ).cross_currency_legs()))),
    ("Template.spot_lag", _rt("Period.parse", lambda: (
        hlx.templates.get("USD-SOFR-OIS").spot_lag(),
        str(hlx.dates.Period.parse(hlx.templates.get("USD-SOFR-OIS").spot_lag()))))),
    ("Template.vol_locator", _rt("Template.vol_locator", lambda: (
        hlx.templates.get("EUR-USD-FXVOL").vol_locator("3m:25rr"),
        hlx.templates.get("EUR-USD-FXVOL").vol_locator(
            ":".join(hlx.templates.get("EUR-USD-FXVOL").vol_locator("3m:25rr")))))),
    ("Template.vol_quotes", _rt("Template.vol_locator", lambda: (
        hlx.templates.get("EUR-USD-FXVOL").vol_quotes(),
        [hlx.templates.get("EUR-USD-FXVOL").vol_locator(f"1M:{q}")[1]
         for q in hlx.templates.get("EUR-USD-FXVOL").vol_quotes()]))),
    ("Calendar.expression", _rt("Calendar", lambda: (
        hlx.Calendar("EUTA,GBLO").expression(),
        hlx.Calendar(hlx.Calendar("EUTA,GBLO").expression()).expression()))),
    ("FxVolSmile.quotes", _rt("FxVolSmile", lambda: (
        hlx.vols.FxVolSmile.from_quotes(0.10, 0.01, 0.002).quotes(),
        hlx.vols.FxVolSmile(list(zip(
            hlx.vols.FxVolSmile.from_quotes(0.10, 0.01, 0.002).quotes(),
            hlx.vols.FxVolSmile.from_quotes(0.10, 0.01, 0.002).vols()))).quotes()))),
    ("FxVolSurface.quotes", _rt("FxVolSmile", lambda: (
        hlx.vols.FxVolSurface("EUR", "USD", d(2026, 1, 1), [(d(2027, 1, 1), 0.10, 0.01, 0.002)]).quotes(),
        hlx.vols.FxVolSurface("EUR", "USD", d(2026, 1, 1), [(d(2027, 1, 1), hlx.vols.FxVolSmile(list(zip(
            hlx.vols.FxVolSurface("EUR", "USD", d(2026, 1, 1), [(d(2027, 1, 1), 0.10, 0.01, 0.002)]).quotes(),
            hlx.vols.FxVolSmile.from_quotes(0.10, 0.01, 0.002).vols()))))]).quotes()))),
    ("DayCountFraction.code", _rt("DayCountFraction", lambda: (
        hlx.dates.DayCountFraction("30E/360").code(),
        hlx.dates.DayCountFraction(hlx.dates.DayCountFraction("30E/360").code()).code()))),
    ("Interpolation.code", _rt("DiscountCurve", lambda: (
        _curve_on(hlx.curves.Interpolation.NaturalCubic).interpolation(),
        _curve_on(hlx.curves.Interpolation.NaturalCubic.code()).interpolation()))),
    ("Selector.code", _rt("Selector.parse", lambda: (
        hlx.Selector.rate_quotes(hlx.Selector.discount("USD")).code(),
        hlx.Selector.parse(hlx.Selector.rate_quotes(hlx.Selector.discount("USD")).code()).code()))),
    ("Measure.code", _rt("Measure", lambda: (
        hlx.risk.delta("rate", "par", "ladder", "bp").code(),
        hlx.risk.Measure(hlx.risk.delta("rate", "par", "ladder", "bp").code()).code()))),
    ("Axis.code", _rt("delta", lambda: (
        hlx.risk.delta(hlx.risk.Axis.SecuritySpread).code(),
        hlx.risk.delta(hlx.risk.Axis.SecuritySpread.code()).code()))),
    ("Basis.code", _rt("delta basis=", lambda: (
        hlx.risk.delta("rate", basis=hlx.risk.Basis.Par).code(),
        hlx.risk.delta("rate", basis=hlx.risk.Basis.Par.code()).code()))),
    ("Aggregation.code", _rt("delta aggregation=", lambda: (
        hlx.risk.delta("rate", aggregation=hlx.risk.Aggregation.ByCurve).code(),
        hlx.risk.delta("rate", aggregation=hlx.risk.Aggregation.ByCurve.code()).code()))),
    ("Scale.code", _rt("delta scale=", lambda: (
        hlx.risk.delta("rate", scale=hlx.risk.Scale.Bp).code(),
        hlx.risk.delta("rate", scale=hlx.risk.Scale.Bp.code()).code()))),
    ("BarrierKind.code", _rt("equity_option", lambda: tuple(
        hlx.products.equity_option(
            "ACME", "USD", strike=95.0, expiry=datetime.date(2027, 1, 4), kind="call",
            barrier=90.0, barrier_kind=k,
        ).product()
        for k in (hlx.products.BarrierKind.DownOut, hlx.products.BarrierKind.DownOut.code())))),
    ("OptionKind.code", _rt("black76", lambda: (
        hlx.models.black76(1.1, 1.0, 0.2, 1.0, hlx.products.OptionKind.Put),
        hlx.models.black76(1.1, 1.0, 0.2, 1.0, hlx.products.OptionKind.Put.code())))),
    ("RepackRole.code", _rt("repack_note repack_role=", lambda: (
        _repack(hlx.products.RepackRole.Noteholder).product(),
        _repack(hlx.products.RepackRole.Noteholder.code()).product()))),
    ("RepackEngine.code", _rt("repack_note engine=", lambda: (
        _repack(engine=hlx.products.RepackEngine.Correlated).product(),
        _repack(engine=hlx.products.RepackEngine.Correlated.code()).product()))),
    ("SigmaShape.code", _rt("calibration.hull_white_strip shape=", lambda: (
        list(_hw_strip_fit(hlx.calibration.SigmaShape.Piecewise).sigma()["sigma"]),
        list(_hw_strip_fit(hlx.calibration.SigmaShape.Piecewise.code()).sigma()["sigma"])))),
    ("JointCalendarRule.code", _rt("Calendar.join rule=", lambda: (
        hlx.Calendar.join([hlx.Calendar("GBLO"), hlx.Calendar("USNY")],
            hlx.dates.JointCalendarRule.JoinBusinessDays).is_business_day(d(2026, 8, 31)),
        hlx.Calendar.join([hlx.Calendar("GBLO"), hlx.Calendar("USNY")],
            hlx.dates.JointCalendarRule.JoinBusinessDays.code()).is_business_day(d(2026, 8, 31))))),
    ("DayType.code", _rt("FixedRateBond.with_ex_div day_type=", lambda: (
        hlx.products.fixed_rate_bond("GBP", d(2024, 3, 7), d(2034, 3, 7), coupon=0.04, frequency="SemiAnnual",
            day_count="ACT/ACT.ICMA").with_ex_div(7, hlx.dates.DayType.Calendar).ex_div_date(d(2026, 9, 7)),
        hlx.products.fixed_rate_bond("GBP", d(2024, 3, 7), d(2034, 3, 7), coupon=0.04, frequency="SemiAnnual",
            day_count="ACT/ACT.ICMA").with_ex_div(7, hlx.dates.DayType.Calendar.code()).ex_div_date(d(2026, 9, 7))))),
    ("CdsOptionStyle.code", _rt("credit_default_swap_option style=", lambda: (
        hlx.products.credit_default_swap_option(
            hlx.products.credit_default_swap(d(2026, 11, 20), "ACME", "USD", "5Y", notional=1e7, coupon=0.01),
            d(2026, 11, 20), strike=0.01, side="payer", style=hlx.products.CdsOptionStyle.Index).contract_dates(),
        hlx.products.credit_default_swap_option(
            hlx.products.credit_default_swap(d(2026, 11, 20), "ACME", "USD", "5Y", notional=1e7, coupon=0.01),
            d(2026, 11, 20), strike=0.01, side="payer",
            style=hlx.products.CdsOptionStyle.Index.code()).contract_dates()))),
    ("CdsStrikeType.code", _rt("credit_default_swap_option strike_type=", lambda: (
        hlx.products.credit_default_swap_option(
            hlx.products.credit_default_swap(d(2026, 11, 20), "ACME", "USD", "5Y", notional=1e7, coupon=0.01),
            d(2026, 11, 20), strike=1.0, side="payer", style="index",
            strike_type=hlx.products.CdsStrikeType.Price).contract_dates(),
        hlx.products.credit_default_swap_option(
            hlx.products.credit_default_swap(d(2026, 11, 20), "ACME", "USD", "5Y", notional=1e7, coupon=0.01),
            d(2026, 11, 20), strike=1.0, side="payer", style="index",
            strike_type=hlx.products.CdsStrikeType.Price.code()).contract_dates()))),
    ("SwaptionSettlement.code", _rt("european_swaption settlement=", lambda: (
        hlx.products.european_swaption(_swap(), d(2027, 1, 5), strike=0.03, side="payer", settlement=hlx.products.SwaptionSettlement.Cash).market_data_needs(),
        hlx.products.european_swaption(_swap(), d(2027, 1, 5), strike=0.03, side="payer", settlement=hlx.products.SwaptionSettlement.Cash.code()).market_data_needs()))),
    ("SwaptionEngine.code", _rt("european_swaption engine=", lambda: (
        _swaption(hlx.products.SwaptionEngine.HullWhite).engine(),
        _swaption(hlx.products.SwaptionEngine.HullWhite.code()).engine()))),
    ("BondOptionEngine.code", _rt("bond_option engine=", lambda: (
        hlx.products.bond_option(hlx.products.callable_bond(_bond(), []), d(2027, 1, 5), strike=100.0,
                                 engine=hlx.products.BondOptionEngine.HullWhite).engine(),
        hlx.products.bond_option(hlx.products.callable_bond(_bond(), []), d(2027, 1, 5), strike=100.0,
                                 engine=hlx.products.BondOptionEngine.HullWhite.code()).engine()))),
    ("CapFloorKind.code", _rt("interest_rate_cap_floor", lambda: (
        hlx.products.interest_rate_cap_floor("EUR-EURIBOR-3M", d(2026, 1, 7), d(2028, 1, 7), notional=1e6, strike=0.03,
                                             kind=hlx.products.CapFloorKind.Floor, first_caplet_excluded=False).contract_dates(),
        hlx.products.interest_rate_cap_floor("EUR-EURIBOR-3M", d(2026, 1, 7), d(2028, 1, 7), notional=1e6, strike=0.03,
                                             kind=hlx.products.CapFloorKind.Floor.code(), first_caplet_excluded=False).contract_dates()))),
    ("AssetSwapKind.code", _rt("asset_swap", lambda: (
        hlx.products.asset_swap(hlx.products.callable_bond(_bond(), []), d(2026, 1, 5), "USD-SOFR-TERM-3M", "3M", notional=1e6, dirty_price=99.0, spread=0.001,
                                kind=hlx.products.AssetSwapKind.Proceeds).contract_dates(),
        hlx.products.asset_swap(hlx.products.callable_bond(_bond(), []), d(2026, 1, 5), "USD-SOFR-TERM-3M", "3M", notional=1e6, dirty_price=99.0, spread=0.001,
                                kind=hlx.products.AssetSwapKind.Proceeds.code()).contract_dates()))),
    ("CmeMaturityRounding.code", _rt("cme_conversion_factor", lambda: (
        hlx.products.cme_conversion_factor(0.04, d(2031, 1, 5), d(2026, 3, 1), rounding=hlx.products.CmeMaturityRounding.Quarter),
        hlx.products.cme_conversion_factor(0.04, d(2031, 1, 5), d(2026, 3, 1), rounding=hlx.products.CmeMaturityRounding.Quarter.code())))),
    ("StripScheme.code", _rt("caplet_vols scheme=", lambda: (
        hlx.vols.caplet_vols("EUR-EURIBOR-3M", d(2026, 1, 7), [(d(2027, 1, 7), 0.008), (d(2028, 1, 7), 0.007)], market=_market(), strike=0.03, scheme=hlx.vols.StripScheme.PerCaplet).vol_convention(),
        hlx.vols.caplet_vols("EUR-EURIBOR-3M", d(2026, 1, 7), [(d(2027, 1, 7), 0.008), (d(2028, 1, 7), 0.007)], market=_market(), strike=0.03, scheme=hlx.vols.StripScheme.PerCaplet.code()).vol_convention()))),
    ("OvernightSpreadCompounding.code", _rt("with_spread_compounding", lambda: (
        hlx.templates.get("USD-SOFR-OIS").with_spread_compounding(hlx.legs.OvernightSpreadCompounding.Daily).conventions()["value"],
        hlx.templates.get("USD-SOFR-OIS").with_spread_compounding(hlx.legs.OvernightSpreadCompounding.Daily.code()).conventions()["value"]))),
    ("ResetCompounding.code", _rt("multi_reset_coupon", lambda: (
        hlx.legs.multi_reset_coupon("EUR", d(2026, 1, 1), d(2026, 7, 1), d(2026, 7, 1), notional=1e6, index="EUR-EURIBOR-3M", day_count="ACT/360", reset_tenor="3M",
                                    compounding=hlx.legs.ResetCompounding.Flat).year_fraction(),
        hlx.legs.multi_reset_coupon("EUR", d(2026, 1, 1), d(2026, 7, 1), d(2026, 7, 1), notional=1e6, index="EUR-EURIBOR-3M", day_count="ACT/360", reset_tenor="3M",
                                    compounding=hlx.legs.ResetCompounding.Flat.code()).year_fraction()))),
    ("Direction.code", _rt("Leg", lambda: (
        hlx.Leg([], hlx.legs.Direction.Pay).direction(),
        hlx.Leg([], hlx.legs.Direction.Pay.code()).direction()))),
    ("AccrualCompounding.code", _rt("vanilla_swap", lambda: (
        hlx.products.vanilla_swap("USD", d(2026, 1, 1), d(2028, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1.0, side="receiver",
                                  accrual_compounding=hlx.legs.AccrualCompounding.Simple).contract_dates(),
        hlx.products.vanilla_swap("USD", d(2026, 1, 1), d(2028, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1.0, side="receiver",
                                  accrual_compounding=hlx.legs.AccrualCompounding.Simple.code()).contract_dates()))),
    ("DeltaConvention.code", _rt("atm_delta_neutral_strike", lambda: (
        hlx.vols.atm_delta_neutral_strike(1.1, 0.1, 1.0, hlx.vols.DeltaConvention.PaSpot),
        hlx.vols.atm_delta_neutral_strike(1.1, 0.1, 1.0, hlx.vols.DeltaConvention.PaSpot.code())))),
    ("VolConvention.code", _rt("RateVolSurface", lambda: (
        hlx.vols.RateVolSurface([1.0], [1.0], [[0.2]], hlx.vols.VolConvention.Lognormal).vol_convention(),
        hlx.vols.RateVolSurface([1.0], [1.0], [[0.2]], hlx.vols.VolConvention.Lognormal.code()).vol_convention()))),
    ("StrikeAxis.code", _rt("RateVolSurface.cube strike_axis=", lambda: (
        _cube(hlx.vols.StrikeAxis.SpreadToAtm).strike_axis(),
        _cube(hlx.vols.StrikeAxis.SpreadToAtm.code()).strike_axis()))),
    ("YieldConvention.code", _rt("FixedRateBond.price", lambda: (
        _bond().price(0.04, d(2026, 7, 1), "clean", hlx.bonds.YieldConvention.UsStreet),
        _bond().price(0.04, d(2026, 7, 1), "clean", hlx.bonds.YieldConvention.UsStreet.code())))),
    ("CouponDiscounting.code", _rt("CouponDiscounting.parse", lambda: (
        hlx.bonds.CouponDiscounting.Csa,
        hlx.bonds.CouponDiscounting.parse(hlx.bonds.CouponDiscounting.Csa.code())))),
    ("PriceBasis.code", _rt("FixedRateBond.price", lambda: (
        _bond().price(0.04, d(2026, 7, 1), hlx.bonds.PriceBasis.Dirty),
        _bond().price(0.04, d(2026, 7, 1), hlx.bonds.PriceBasis.Dirty.code())))),
    ("CallKind.code", _rt("callable_bond", lambda: (
        hlx.products.callable_bond(_bond(), [{"date": d(2028, 1, 1), "price": 100.0, "kind": hlx.bonds.CallKind.Put}]).contract_dates(),
        hlx.products.callable_bond(_bond(), [{"date": d(2028, 1, 1), "price": 100.0, "kind": hlx.bonds.CallKind.Put.code()}]).contract_dates()))),
    ("BondStrikeKind.code", _rt("bond_option", lambda: (
        hlx.products.bond_option(
            hlx.products.callable_bond(_bond(), []), d(2027, 1, 1), strike=0.04, strike_kind=hlx.bonds.BondStrikeKind.Yield
        ).market_data_needs(),
        hlx.products.bond_option(
            hlx.products.callable_bond(_bond(), []), d(2027, 1, 1), strike=0.04, strike_kind=hlx.bonds.BondStrikeKind.Yield.code()
        ).market_data_needs()))),
    ("AccrualOnDefault.code", _rt("credit_default_swap", lambda: tuple(
        hlx.products.credit_default_swap(
            d(2026, 1, 5), "ACME", "EUR", "5Y", notional=1.0, coupon=0.01, accrual_on_default=spelling
        ).npv(
            _market().with_credit_curve(
                "ACME/SeniorUnSec/XR14/EUR", hlx.curves.SurvivalCurve.flat_hazard(d(2026, 1, 5), 0.02), recovery=0.4
            )
        )
        for spelling in (hlx.credit.AccrualOnDefault.Halfway, hlx.credit.AccrualOnDefault.Halfway.code())
    ))),
    ("LegRole.code", _rt("credit_linked_swap", lambda: tuple(
        hlx.products.credit_linked_swap(
            "ACME", "EUR",
            [(hlx.Leg([hlx.legs.redemption("EUR", d(2027, 1, 5), amount=1.0)], "receive", "EUR"), spelling)],
            fixed_recovery=0.4,
        ).npv(
            _market().with_credit_curve(
                "ACME/SeniorUnSec/XR14/EUR", hlx.curves.SurvivalCurve.flat_hazard(d(2026, 1, 5), 0.02), recovery=0.4
            )
        )
        for spelling in (hlx.credit.LegRole.Default, hlx.credit.LegRole.Default.code())
    ))),
    ("DefaultPaymentTime.code", _rt("credit_linked_swap", lambda: tuple(
        hlx.products.credit_linked_swap(
            "ACME", "EUR",
            [(hlx.Leg([hlx.legs.redemption("EUR", d(2027, 1, 5), amount=1.0)], "receive", "EUR"), "default")],
            fixed_recovery=0.4, default_payment_time=spelling,
        ).npv(
            _market().with_credit_curve(
                "ACME/SeniorUnSec/XR14/EUR", hlx.curves.SurvivalCurve.flat_hazard(d(2026, 1, 5), 0.02), recovery=0.4
            )
        )
        for spelling in (hlx.credit.DefaultPaymentTime.AtMaturity, hlx.credit.DefaultPaymentTime.AtMaturity.code())
    ))),
    ("LevelInterpolation.code", _rt("InflationCurve", lambda: (
        hlx.curves.InflationCurve(d(2026, 1, 1), [(d(2026, 1, 1), 100.0), (d(2027, 1, 1), 103.0)],
                                  hlx.curves.LevelInterpolation.LogLinear).index_level(d(2026, 7, 1)),
        hlx.curves.InflationCurve(d(2026, 1, 1), [(d(2026, 1, 1), 100.0), (d(2027, 1, 1), 103.0)],
                                  hlx.curves.LevelInterpolation.LogLinear.code()).index_level(d(2026, 7, 1))))),
    ("Frequency.code", _rt("Frequency", lambda: (
        hlx.dates.Frequency.SemiAnnual.code(),
        hlx.dates.Frequency(hlx.dates.Frequency.SemiAnnual.code()).code()))),
    ("RollConvention.code", _rt("RollConvention", lambda: (
        hlx.dates.RollConvention.day(15).code(),
        hlx.dates.RollConvention(hlx.dates.RollConvention.day(15).code()).code()))),
    # A vocabulary class parses what it prints: `parse` is the constructor its
    # members round-trip through.
    ("AccrualBias.code", _rt("AccrualBias.parse", lambda: (
        hlx.credit.AccrualBias.members(),
        [hlx.credit.AccrualBias.parse(m.code()) for m in hlx.credit.AccrualBias.members()]))),
    ("AssetClass.code", _rt("AssetClass.parse", lambda: (
        hlx.risk.AssetClass.members(),
        [hlx.risk.AssetClass.parse(m.code()) for m in hlx.risk.AssetClass.members()]))),
    ("AtmConvention.code", _rt("AtmConvention.parse", lambda: (
        hlx.vols.AtmConvention.members(),
        [hlx.vols.AtmConvention.parse(m.code()) for m in hlx.vols.AtmConvention.members()]))),
    ("BondMeasure.code", _rt("BondMeasure.parse", lambda: (
        hlx.bonds.BondMeasure.members(),
        [hlx.bonds.BondMeasure.parse(m.code()) for m in hlx.bonds.BondMeasure.members()]))),
    ("ButterflyForm.code", _rt("ButterflyForm.parse", lambda: (
        hlx.vols.ButterflyForm.members(),
        [hlx.vols.ButterflyForm.parse(m.code()) for m in hlx.vols.ButterflyForm.members()]))),
    ("CarryRollLeg.code", _rt("CarryRollLeg.parse", lambda: (
        hlx.risk.CarryRollLeg.members(),
        [hlx.risk.CarryRollLeg.parse(m.code()) for m in hlx.risk.CarryRollLeg.members()]))),
    ("Compounding.code", _rt("Compounding.parse", lambda: (
        hlx.curves.Compounding.members(),
        [hlx.curves.Compounding.parse(m.code()) for m in hlx.curves.Compounding.members()]))),
    ("CouponType.code", _rt("CouponType.parse", lambda: (
        hlx.bonds.CouponType.members(),
        [hlx.bonds.CouponType.parse(m.code()) for m in hlx.bonds.CouponType.members()]))),
    ("CreditIndexFamily.code", _rt("CreditIndexFamily.parse", lambda: (
        hlx.credit.CreditIndexFamily.members(),
        [hlx.credit.CreditIndexFamily.parse(m.code()) for m in hlx.credit.CreditIndexFamily.members()]))),
    ("CreditQuoteKind.code", _rt("CreditQuoteKind.parse", lambda: (
        hlx.credit.CreditQuoteKind.members(),
        [hlx.credit.CreditQuoteKind.parse(m.code()) for m in hlx.credit.CreditQuoteKind.members()]))),
    ("Dimension.code", _rt("Dimension.parse", lambda: (
        hlx.risk.Dimension.members(),
        [hlx.risk.Dimension.parse(m.code()) for m in hlx.risk.Dimension.members()]))),
    ("DocClause.code", _rt("DocClause.parse", lambda: (
        hlx.credit.DocClause.members(),
        [hlx.credit.DocClause.parse(m.code()) for m in hlx.credit.DocClause.members()]))),
    ("FixingWindowRule.code", _rt("FixingWindowRule.parse", lambda: (
        hlx.legs.FixingWindowRule.members(),
        [hlx.legs.FixingWindowRule.parse(m.code()) for m in hlx.legs.FixingWindowRule.members()]))),
    ("ForwardsInCouponPeriod.code", _rt("ForwardsInCouponPeriod.parse", lambda: (
        hlx.credit.ForwardsInCouponPeriod.members(),
        [hlx.credit.ForwardsInCouponPeriod.parse(m.code()) for m in hlx.credit.ForwardsInCouponPeriod.members()]))),
    ("FuturesExchange.code", _rt("FuturesExchange.parse", lambda: (
        hlx.products.FuturesExchange.members(),
        [hlx.products.FuturesExchange.parse(m.code()) for m in hlx.products.FuturesExchange.members()]))),
    ("IborProjection.code", _rt("IborProjection.parse", lambda: (
        hlx.legs.IborProjection.members(),
        [hlx.legs.IborProjection.parse(m.code()) for m in hlx.legs.IborProjection.members()]))),
    ("JacobianEngine.code", (OPEN, "a diagnostic naming the route a Jacobian took; the router chooses it and no entry point takes it", None)),
    ("MarketKind.code", _rt("MarketKind.parse", lambda: (
        hlx.MarketKind.members(),
        [hlx.MarketKind.parse(m.code()) for m in hlx.MarketKind.members()]))),
    ("NumericalFix.code", _rt("NumericalFix.parse", lambda: (
        hlx.credit.NumericalFix.members(),
        [hlx.credit.NumericalFix.parse(m.code()) for m in hlx.credit.NumericalFix.members()]))),
    ("Overlap.code", _rt("Overlap.parse", lambda: (
        hlx.calibration.Overlap.members(),
        [hlx.calibration.Overlap.parse(m.code()) for m in hlx.calibration.Overlap.members()]))),
    ("PeriodUnit.code", _rt("PeriodUnit.parse", lambda: (
        hlx.dates.PeriodUnit.members(),
        [hlx.dates.PeriodUnit.parse(m.code()) for m in hlx.dates.PeriodUnit.members()]))),
    ("QuantityKind.code", _rt("QuantityKind.parse", lambda: (
        hlx.risk.QuantityKind.members(),
        [hlx.risk.QuantityKind.parse(m.code()) for m in hlx.risk.QuantityKind.members()]))),
    ("QuoteKind.code", (OPEN, "which constructor built a calibration instrument; `CalibrationInstrument.par`, `CalibrationInstrument.spread` and `CalibrationInstrument.priced` state it, and no parameter takes the word", None)),
    ("QuoteUnits.code", _rt("QuoteUnits.parse", lambda: (
        hlx.bonds.QuoteUnits.members(),
        [hlx.bonds.QuoteUnits.parse(m.code()) for m in hlx.bonds.QuoteUnits.members()]))),
    ("Role.code", _rt("Role.parse", lambda: (
        hlx.calibration.Role.members(),
        [hlx.calibration.Role.parse(m.code()) for m in hlx.calibration.Role.members()]))),
    ("SabrParameter.code", _rt("SabrParameter.parse", lambda: (
        hlx.vols.SabrParameter.members(),
        [hlx.vols.SabrParameter.parse(m.code()) for m in hlx.vols.SabrParameter.members()]))),
    ("SabrRegistry.code", _rt("SabrRegistry.parse", lambda: (
        hlx.vols.SabrRegistry.members(),
        [hlx.vols.SabrRegistry.parse(m.code()) for m in hlx.vols.SabrRegistry.members()]))),
    ("Seniority.code", _rt("Seniority.parse", lambda: (
        hlx.credit.Seniority.members(),
        [hlx.credit.Seniority.parse(m.code()) for m in hlx.credit.Seniority.members()]))),
    ("SettlementDateFlows.code", _rt("SettlementDateFlows.parse", lambda: (
        hlx.credit.SettlementDateFlows.members(),
        [hlx.credit.SettlementDateFlows.parse(m.code()) for m in hlx.credit.SettlementDateFlows.members()]))),
    ("StreetYieldConvention.code", _rt("StreetYieldConvention.parse", lambda: (
        hlx.bonds.StreetYieldConvention.members(),
        [hlx.bonds.StreetYieldConvention.parse(m.code()) for m in hlx.bonds.StreetYieldConvention.members()]))),
    ("StubPeriodType.code", _rt("StubPeriodType.parse", lambda: (
        hlx.dates.StubPeriodType.members(),
        [hlx.dates.StubPeriodType.parse(m.code()) for m in hlx.dates.StubPeriodType.members()]))),
    ("StubRule.code", _rt("StubRule.parse", lambda: (
        hlx.legs.StubRule.IndexTenor,
        hlx.legs.StubRule.parse(hlx.legs.StubRule.IndexTenor.code())))),
    ("SwapLeg.code", _rt("SwapLeg.parse", lambda: (
        hlx.templates.SwapLeg.members(),
        [hlx.templates.SwapLeg.parse(m.code()) for m in hlx.templates.SwapLeg.members()]))),
    ("TurnPeriod.code", _rt("TurnPeriod.parse", lambda: (
        hlx.dates.TurnPeriod.members(),
        [hlx.dates.TurnPeriod.parse(m.code()) for m in hlx.dates.TurnPeriod.members()]))),
    ("CouponTreatment.code", _rt("CouponTreatment.parse", lambda: (
        hlx.products.CouponTreatment.members(),
        [hlx.products.CouponTreatment.parse(m.code()) for m in hlx.products.CouponTreatment.members()]))),
    ("LoanCollateral.code", _rt("LoanCollateral.parse", lambda: (
        hlx.products.LoanCollateral.members(),
        [hlx.products.LoanCollateral.parse(m.code()) for m in hlx.products.LoanCollateral.members()]))),
    ("BasketMethod.code", _rt("BasketMethod.parse", lambda: (
        hlx.products.BasketMethod.members(),
        [hlx.products.BasketMethod.parse(m.code()) for m in hlx.products.BasketMethod.members()]))),
    ("XccyLegSide.code", _rt("XccyLegSide.parse", lambda: (
        hlx.templates.XccyLegSide.members(),
        [hlx.templates.XccyLegSide.parse(m.code()) for m in hlx.templates.XccyLegSide.members()]))),
    ("TemplateFamily.code", _rt("TemplateFamily.parse", lambda: (
        hlx.templates.TemplateFamily.members(),
        [hlx.templates.TemplateFamily.parse(m.code()) for m in hlx.templates.TemplateFamily.members()]))),
    ("IndexKind.code", _rt("IndexKind.parse", lambda: (
        hlx.IndexKind.members(),
        [hlx.IndexKind.parse(m.code()) for m in hlx.IndexKind.members()]))),
    ("ColumnKind.code", _rt("ColumnKind.parse", lambda: (
        hlx.ColumnKind.members(),
        [hlx.ColumnKind.parse(m.code()) for m in hlx.ColumnKind.members()]))),
    ("ReferenceKind.code", _rt("ReferenceKind.parse", lambda: (
        hlx.fpml.ReferenceKind.members(),
        [hlx.fpml.ReferenceKind.parse(m.code()) for m in hlx.fpml.ReferenceKind.members()]))),
    ("Position.code", _rt("Position.parse", lambda: (
        hlx.products.Position.members(),
        [hlx.products.Position.parse(m.code()) for m in hlx.products.Position.members()]))),
    ("ProtectionSide.code", _rt("ProtectionSide.parse", lambda: (
        hlx.credit.ProtectionSide.members(),
        [hlx.credit.ProtectionSide.parse(m.code()) for m in hlx.credit.ProtectionSide.members()]))),
    ("TotalReturnSide.code", _rt("TotalReturnSide.parse", lambda: (
        hlx.products.TotalReturnSide.members(),
        [hlx.products.TotalReturnSide.parse(m.code()) for m in hlx.products.TotalReturnSide.members()]))),
    ("BarrierAction.code", _rt("BarrierAction.parse", lambda: (
        hlx.products.BarrierAction.members(),
        [hlx.products.BarrierAction.parse(m.code()) for m in hlx.products.BarrierAction.members()]))),
    ("RepoTier.code", _rt("RepoTier.parse", lambda: (
        hlx.bonds.RepoTier.members(),
        [hlx.bonds.RepoTier.parse(m.code()) for m in hlx.bonds.RepoTier.members()]))),
    ("ProductKind.code", _rt("Lens.product", lambda: (
        repr(hlx.Lens.product(hlx.products.ProductKind.VanillaSwap)),
        repr(hlx.Lens.product(hlx.products.ProductKind.VanillaSwap.code()))))),
    ("CentralBank.code", _rt("CentralBank.parse", lambda: (
        hlx.dates.CentralBank.members() + [hlx.dates.CentralBank("BOJ")],
        [hlx.dates.CentralBank.parse(m.code()) for m in hlx.dates.CentralBank.members() + [hlx.dates.CentralBank("BOJ")]]))),
    ("Side.code", _rt("Side.parse", lambda: (
        hlx.products.Side.Payer,
        hlx.products.Side.parse(hlx.products.Side.Payer.code())))),
    ("TrsFunding.code", _rt("TrsFunding.parse", lambda: (
        hlx.products.TrsFunding.FullyFunded,
        hlx.products.TrsFunding.parse(hlx.products.TrsFunding.FullyFunded.code())))),
    ("TrsCouponTreatment.code", _rt("TrsCouponTreatment.parse", lambda: (
        hlx.products.TrsCouponTreatment.Reinvested,
        hlx.products.TrsCouponTreatment.parse(hlx.products.TrsCouponTreatment.Reinvested.code())))),
    ("ReinvestmentHorizon.code", _rt("ReinvestmentHorizon.parse", lambda: (
        hlx.products.ReinvestmentHorizon.Maturity,
        hlx.products.ReinvestmentHorizon.parse(hlx.products.ReinvestmentHorizon.Maturity.code())))),
    ("FundingValuation.code", _rt("FundingValuation.parse", lambda: (
        hlx.products.FundingValuation.Accrual,
        hlx.products.FundingValuation.parse(hlx.products.FundingValuation.Accrual.code())))),
    ("FundingDiscounting.code", _rt("FundingDiscounting.parse", lambda: (
        hlx.products.FundingDiscounting.Repo,
        hlx.products.FundingDiscounting.parse(hlx.products.FundingDiscounting.Repo.code())))),
    ("RepoValuation.code", _rt("RepoValuation.parse", lambda: (
        hlx.products.RepoValuation.OutstandingCash,
        hlx.products.RepoValuation.parse(hlx.products.RepoValuation.OutstandingCash.code())))),
    ("RepoSide.code", _rt("RepoSide.parse", lambda: (
        hlx.products.RepoSide.Reverse,
        hlx.products.RepoSide.parse(hlx.products.RepoSide.Reverse.code())))),
    ("LoanSide.code", _rt("LoanSide.parse", lambda: (
        hlx.products.LoanSide.Borrow,
        hlx.products.LoanSide.parse(hlx.products.LoanSide.Borrow.code())))),
    ("CallableBy.code", _rt("CallableBy.parse", lambda: (
        hlx.products.CallableBy.Counterparty,
        hlx.products.CallableBy.parse(hlx.products.CallableBy.Counterparty.code())))),
    ("MoneyMarketKind.code", _rt("MoneyMarketKind.parse", lambda: (
        hlx.products.MoneyMarketKind.Loan,
        hlx.products.MoneyMarketKind.parse(hlx.products.MoneyMarketKind.Loan.code())))),
    ("MoneyMarketDirection.code", _rt("MoneyMarketDirection.parse", lambda: (
        hlx.products.MoneyMarketDirection.Borrow,
        hlx.products.MoneyMarketDirection.parse(hlx.products.MoneyMarketDirection.Borrow.code())))),
    ("Amortisation.code", _rt("Amortisation.parse", lambda: (
        hlx.products.Amortisation.StraightLine,
        hlx.products.Amortisation.parse(hlx.products.Amortisation.StraightLine.code())))),
    ("CurveReading.code", _rt("CurveReading.parse", lambda: (
        hlx.products.CurveReading.ZeroRate,
        hlx.products.CurveReading.parse(hlx.products.CurveReading.ZeroRate.code())))),
    ("MeetingNode.code", _rt("MeetingNode.parse", lambda: (
        hlx.products.MeetingNode.PaymentDate,
        hlx.products.MeetingNode.parse(hlx.products.MeetingNode.PaymentDate.code())))),
    ("IndexInterpolation.code", _rt("IndexInterpolation.parse", lambda: (
        hlx.products.IndexInterpolation.Interpolated,
        hlx.products.IndexInterpolation.parse(hlx.products.IndexInterpolation.Interpolated.code())))),
    ("InflationReceives.code", _rt("InflationReceives.parse", lambda: (
        hlx.products.InflationReceives.Fixed,
        hlx.products.InflationReceives.parse(hlx.products.InflationReceives.Fixed.code())))),
    ("MonthObservation.code", _rt("MonthObservation.parse", lambda: (
        hlx.linker.MonthObservation.DailyInterpolated,
        hlx.linker.MonthObservation.parse(hlx.linker.MonthObservation.DailyInterpolated.code())))),
    ("LinkerConvention.code", _rt("LinkerConvention.parse", lambda: (
        hlx.linker.LinkerConvention.UkDmo,
        hlx.linker.LinkerConvention.parse(hlx.linker.LinkerConvention.UkDmo.code())))),
    ("FittedFormKind.code", _rt("FittedFormKind.parse", lambda: (
        hlx.curves.FittedFormKind.Svensson,
        hlx.curves.FittedFormKind.parse(hlx.curves.FittedFormKind.Svensson.code())))),
    ("FitWeights.code", _rt("FitWeights.parse", lambda: (
        hlx.curves.FitWeights.Equal,
        hlx.curves.FitWeights.parse(hlx.curves.FitWeights.Equal.code())))),
    ("Sensitivity.code", _rt("Sensitivity.parse", lambda: (
        hlx.risk.Sensitivity.RecoveryQuoteHeld,
        hlx.risk.Sensitivity.parse(hlx.risk.Sensitivity.RecoveryQuoteHeld.code())))),
    ("DateGenerationRule.code", _rt("DateGenerationRule.parse", lambda: (
        hlx.dates.DateGenerationRule.Forward,
        hlx.dates.DateGenerationRule.parse(hlx.dates.DateGenerationRule.Forward.code())))),
    ("DayOfWeek.code", _rt("DayOfWeek.parse", lambda: (
        hlx.dates.DayOfWeek.Friday,
        hlx.dates.DayOfWeek.parse(hlx.dates.DayOfWeek.Friday.code())))),
    ("ImmCycle.code", _rt("ImmCycle.parse", lambda: (
        hlx.dates.ImmCycle.Monthly,
        hlx.dates.ImmCycle.parse(hlx.dates.ImmCycle.Monthly.code())))),
    # A simple enum has no constructor from a string; what it prints is what
    # every business-day parameter takes, so the round trip is through one.
    ("BusinessDayConvention.code", _rt("Calendar.adjust", lambda: (
        hlx.Calendar("EUTA").adjust(d(2026, 1, 3), hlx.dates.BusinessDayConvention.ModifiedFollowing),
        hlx.Calendar("EUTA").adjust(d(2026, 1, 3), hlx.dates.BusinessDayConvention.ModifiedFollowing.code())))),
    ("PremiumStyle.code", _rt("bond_future_option premium_style=", lambda: (
        _future_option(hlx.products.PremiumStyle.Paid).npv(_future_option_market()),
        _future_option(hlx.products.PremiumStyle.Paid.code()).npv(_future_option_market())))),
    ("ExerciseStyle.code", _rt("bond_future_option exercise=", lambda: (
        _future_option("paid", hlx.products.ExerciseStyle.European).npv(_future_option_market()),
        _future_option("paid", hlx.products.ExerciseStyle.European.code()).npv(_future_option_market())))),
    ("SabrFormula.code", _rt("SabrSpec", lambda: (
        hlx.vols.SabrSpec(hlx.vols.SabrFormula.HaganNormal, 0.5, 0.01).formula,
        hlx.vols.SabrSpec(hlx.vols.SabrFormula.HaganNormal.code(), 0.5, 0.01).formula))),

    # --- open: not a constructor vocabulary --------------------------------------
    ("AnyCoupon.kind", (OPEN, "as Index.kind — the three coupon kinds are three "
                             "builders, not an argument", None)),
    ("Leg.accumulation", (OPEN, "a rendered variant discriminant, not a spelling: "
                               "two of the three Accumulation variants carry data "
                               "the string drops, and the dropped payment date is "
                               "read back through Leg.pays. No builder borrows "
                               "this name — the accrual-compounding parameter "
                               "is spelled accrual_compounding", None)),
    ("Calendar.name", (OPEN, "a description of the resolved calendar (\"KRSE+USNY\"), "
                            "not a centre code; Calendar.expression is the key", None)),
    ("Instrument.cashflow_records", (OPEN, "the keys are the record's column "
                                          "names, a table's header", None)),
    ("risk_coordinates", (OPEN, "display labels in stored parameter order", None)),
    ("Instrument.optionlet_greeks", (OPEN, "the keys are optionlet sensitivity column names", None)),
    ("Instrument.swaption_basket", (OPEN, "the keys are calibration basket column names", None)),
    ("Instrument.bond_settlement", (OPEN, "the keys are settlement column names", None)),
    ("Instrument.bond_status", (OPEN, "the keys are bond status column names", None)),
    ("Instrument.float_float_report", (OPEN, "the keys are leg analytics column names", None)),
    ("Instrument.cms_bond_settlement", (OPEN, "the keys are settlement column names", None)),
    ("Leg.overnight_rates", (OPEN, "the keys are payment diagnostics column names", None)),
    ("Leg.cashflow_records", (OPEN, "as Instrument.cashflow_records", None)),
    ("FixedRateBond.cashflow_records", (OPEN, "as Instrument.cashflow_records", None)),
    ("Instrument.callable_fair_rate", (OPEN, "numeric solve diagnostics keyed by column names", None)),
    ("mortgage_burnout", (OPEN, "monthly cohort projections keyed by column names", None)),
    ("mortgage_oas_risk", (OPEN, "scenario labels and rate risk columns", None)),
    ("convertible_risk", (OPEN, "grid diagnostics keyed by column names", None)),
    ("fx_path_risk", (OPEN, "path estimate and error columns labelled by sensitivity", None)),
    ("mortgage_cashflows", (OPEN, "monthly balances and payments keyed by column names", None)),
    ("Instrument.leg_npvs", (OPEN, "as Instrument.cashflow_records", None)),
    ("Book.financing_report", (OPEN, "financing risk table column labels", None)),
    ("Portfolio.financing_report", (OPEN, "financing risk table column labels", None)),
    ("Book.financing_pnl", (OPEN, "financing P&L table column labels", None)),
    ("Book.financing_risk", (OPEN, "trade IDs and product names alongside USD amounts", None)),
    ("RiskFrame.financing_risk", (OPEN, "as Book.financing_risk", None)),
    ("Book.npv_by_trade", (OPEN, "as Instrument.cashflow_records", None)),
    ("FixedRateBond.flows", (OPEN, "as Instrument.cashflow_records", None)),
    ("swap_conventions", (OPEN, "a field/value table; each value is its own field's spelling", None)),
    ("pik_capitalisations", (OPEN, "as Instrument.cashflow_records: the column "
                              "names of a PIK bond's accretion table", None)),
    ("Records.to_dict", (OPEN, "as Instrument.cashflow_records", None)),
    ("Records.to_records", (OPEN, "as Instrument.cashflow_records", None)),
    ("Records.where", (OPEN, "as Instrument.cashflow_records: the same "
                            "table narrowed to some of its rows", None)),
    ("TemplateFamily.label", (OPEN, "the family's name as prose, for a catalogue row "
                             "or a message; `code()` is the spelling that parses", None)),
    ("Index.region", _rt("Index.inflation", lambda: (
        hlx.Index("US-CPI-U").region(),
        hlx.Index.inflation(
            "CPURNSA", hlx.Index("US-CPI-U").region(), "USD", "1M", 3,
            "Interpolated").region()))),
    ("Instrument.contract_dates", (OPEN, "the keys are the stated constructor's "
                                        "own parameter names — accrual_start, "
                                        "maturity — and a caller passes the "
                                        "values, never the names. The round "
                                        "trip that matters is asserted in "
                                        "test_stated_trade_dates.py: a derived "
                                        "product rebuilds from its own dates "
                                        "to a bit-identical value", None)),
    ("MarketContext.contents", _rt("MarketContext.curve", lambda: (
        # A listed curve row, respelled as the id it prints, is one `curve`
        # accepts back — and pinning what comes back reproduces the same row.
        # That is the whole claim of the listing: addressable, not just readable.
        [k for kind, k in _market().contents() if kind == "discount"],
        [k for kind, k in
         hlx.MarketContext(d(2026, 1, 5))
            .with_discount("EUR", _market().curve("discount(EUR)"))
            .contents()
         if kind == "discount"]))),
    ("MarketContext.recipes", (OPEN, "the keys are the record's column names, as "
                             "Instrument.cashflow_records. The spelling that "
                             "does round-trip is a value in the key column, "
                             "which MarketContext.recipe accepts back — asserted in "
                             "test_recipes.py rather than here, because this "
                             "walk classifies return types", None)),
    ("DiscountCurve.nodes", (OPEN, "no spelling to trip: dates and numbers, and "
                                  "a step curve's tag, which knot_tags reads", None)),
    ("Template.conventions", (OPEN, "each value is a code the matching override "
                                   "setter takes; test_template_conventions pins "
                                   "the round trip through with_date_generation", None)),
    ("Calibration.calibration_instruments", (OPEN, "no spelling to trip: a pillar date and a "
                                "quote", None)),
    ("Calibration.solves", (OPEN, "no spelling to trip: three diagnostic "
                                 "numbers per calibration instrument", None)),
    ("CalibrationInstrument.label", (OPEN, "the column label a ladder prints: a tenor, a futures "
                        "contract or FRA months, else the pillar date; "
                        "nothing takes a label back", None)),
    ("RiskFrame.read", (OPEN, "no spelling to trip: a reading's rows, the labels "
                               "already classified through report", None)),
    ("RiskFrame.risk", (OPEN, "a rendered risk-factor label, generated per pillar "
                             "(\"discount(EUR) pillar 2027-01-05\")", None)),
    ("CalibratedSurvival.solves", (OPEN, "no spelling to trip: three diagnostic "
                                 "numbers per calibration instrument", None)),
    ("CalibratedSurvival.calibration_instruments", (OPEN, "no spelling to trip: a pillar date and a "
                                       "quote per calibration instrument", None)),
    ("CalibratedInflation.calibration_instruments", (OPEN, "no spelling to trip: a pillar date and a "
                                       "quote per calibration instrument", None)),
    ("CalibratedInflation.solves", (OPEN, "no spelling to trip: three diagnostic "
                                         "numbers per calibration instrument", None)),
    ("CalibratedBaseCorrelation.solves", (OPEN, "no spelling to trip: three diagnostic "
                                 "numbers per calibration instrument", None)),
    ("SmoothedCalibration.residuals", (OPEN, "no spelling to trip: a pillar date, a "
                                            "quote and a residual per calibration instrument", None)),
    ("HullWhiteFit.fits", (OPEN, "no spelling to trip: two dates and three "
                                "numbers per strip point", None)),
    ("HullWhiteFit.quote_sensitivities", (OPEN, "as HullWhiteFit.fits", None)),
    ("GapCharge.records", (OPEN, "no spelling to trip: a date and three numbers per "
                             "default date", None)),
    ("SimulatedGap.legs", (OPEN, "no spelling to trip: a leg's name and its "
                                "charge", None)),
    ("SimulatedGap.profile", (OPEN, "no spelling to trip: a date and three numbers "
                                   "per default date", None)),
    ("HullWhiteFit.sigma", (OPEN, "no spelling to trip: a float, or an end date "
                                 "and a number per piece", None)),
    ("Book.market_vega", (OPEN, "no spelling to trip: the table's three columns "
                               "are two dates and a number, and the strip point "
                               "it keys by round-trips through "
                               "strip_from_callable as dates", None)),
    ("FpmlBook.refusals", (OPEN, "the document's own labels, trade ids and FpML "
                             "element names, and the refusal's message", None)),
    ("FpmlTrade.id", (OPEN, "the document's trade id, as its header states it", None)),
    ("FpmlTrade.reporting_party", (OPEN, "the document's own party id attribute", None)),
    ("FpmlTrade.counterparty", (OPEN, "the document's own party id attribute", None)),
    ("FpmlTrade.components", (OPEN, "a suffix built from the trade id the "
                                   "document states", None)),
    ("Book.credit_bumps", (OPEN, "the credit-index or entity key the caller "
                                 "pinned the base correlation or credit curve under", None)),
    ("MarketContext.fixing_history", (OPEN, "the index key a print is filed under — "
                                           "the caller's own, as with_fixings took it", None)),
    ("Book.last_fetch", (OPEN, "no spelling to trip: three literals naming a "
                                "family and a status, beside the demand's own key "
                                "as Demand prints it", None)),
    ("MarketContext.last_fetch", (OPEN, "as Book.last_fetch, with a reason beside "
                                         "each row: a sentence, not a spelling", None)),
    ("PredictedPnl.records", (OPEN, "as RiskFrame.risk", None)),
    ("simulate_repack_gap_risk", (OPEN, "as RiskFrame.risk", None)),
    ("IntradayFixing.series", (OPEN, "the caller's instrument and measure label", None)),
    ("IntradayFixing.source", (OPEN, "the publisher name supplied by the caller", None)),
    ("IntradayPnl.records", (OPEN, "the label the caller gave each position", None)),
    ("IntradayPnl.option_records", (OPEN, "the label the caller gave each position", None)),
    ("IntradayPnl.fill_records", (OPEN, "the caller's label, and a time as RFC 3339 text", None)),
    ("FundingAccrual.records", (OPEN, "times as RFC 3339 text", None)),
    ("PerpetualLedger.records", (OPEN, "the caller's ids, an event's kind, and a time as RFC 3339 text", None)),
    ("PerpetualDefinition.venue", (OPEN, "the venue's own wording, as the caller gave it", None)),
    ("PerpetualDefinition.risk_universe", (OPEN, "the venue's own wording, as the caller gave it", None)),
    ("PerpetualDefinition.instrument", (OPEN, "the venue's own wording, as the caller gave it", None)),
    ("PerpetualDefinition.index_source", (OPEN, "the venue's own wording, as the caller gave it", None)),
    ("PerpetualDefinition.mark_source", (OPEN, "the venue's own wording, as the caller gave it", None)),
    ("PerpetualDefinition.collateral", (OPEN, "the venue's own wording, as the caller gave it", None)),
    ("PerpetualDefinition.trading_calendar", (OPEN, "the venue's own wording, as the caller gave it", None)),
    ("PerpetualDefinition.unresolved", (OPEN, "an argument name of the definition, as the caller gave it", None)),
    ("TermEvidence.term", (OPEN, "an argument name of the definition, as the caller gave it", None)),
    ("TermEvidence.value", (OPEN, "a source's own wording and address", None)),
    ("TermEvidence.source", (OPEN, "a source's own wording and address", None)),
    ("PerpetualValuation.records", (OPEN, "no spelling to trip: the argument names of PerpetualPrices", None)),
    ("StatementLine.item", (OPEN, "no spelling to trip: argument names of SubaccountStatement", None)),
    ("SubaccountReconciliation.records", (OPEN, "no spelling to trip: argument names of SubaccountStatement", None)),
    ("StatementLine.instrument", (OPEN, "a name the caller gave", None)),
    ("TradeAttribution.instrument", (OPEN, "a name the caller gave", None)),
    ("TradeAttribution.trade", (OPEN, "a name the caller gave", None)),
    ("SubaccountReconciliation.subaccount", (OPEN, "a name the caller gave", None)),
    ("SubaccountReconciliation.trade_records", (OPEN, "a name the caller gave", None)),
    ("TradeAttribution.settlement", (OPEN, "the asset the caller's contract or statement names", None)),
    ("SubaccountReconciliation.settlement", (OPEN, "the asset the caller's contract or statement names", None)),
    ("DeltaHedgeReport.records", (OPEN, "the underlyings the caller's contracts name, and times as RFC 3339 text", None)),
    ("DeltaHedgeReport.leg_records", (OPEN, "a leg's place and contract as a label, and its underlying", None)),
    ("DeltaHedgeReport.rebalance_records", (OPEN, "the caller's ids and underlyings, and a time as RFC 3339 text", None)),
    ("DeltaHedgeReport.settlement", (OPEN, "the asset the caller's contracts name", None)),
    ("HedgePnl.underlying", (OPEN, "the underlying the caller's contract names", None)),
    ("OptionPackage.settlement", (OPEN, "the asset the caller's contracts name", None)),
    ("OptionPackage.underlyings", (OPEN, "the underlyings the caller's contracts name", None)),
    ("FundingAccrual.settlement", (OPEN, "the asset the caller's contract names", None)),
    ("PortfolioMargin.records", (OPEN, "the caller's underlying, and what an addend is", None)),
    ("PortfolioMargin.scenario_records", (OPEN, "the caller's underlying, and a scenario's place in the rules", None)),
    ("PortfolioMargin.position_records", (OPEN, "the label the caller gave each position", None)),
    ("PortfolioMargin.bucket_records", (OPEN, "the caller's underlying, and a scenario's place in the rules", None)),
    ("PortfolioMargin.settlement", (OPEN, "the asset the caller's account names", None)),
    ("StandardMargin.records", (OPEN, "the caller's underlying and position, and what an addend is", None)),
    ("StandardMargin.order_records", (OPEN, "the caller's underlying and the label of each order", None)),
    ("StandardMargin.capacity_records", (OPEN, "the caller's underlying", None)),
    ("StandardMargin.universe", (OPEN, "the name the caller gave the universe", None)),
    ("StandardMargin.settlement", (OPEN, "the asset the caller's universe names", None)),
    ("RiskUniverse.name", (OPEN, "the name the caller gave the universe", None)),
    ("RiskUniverse.settlement", (OPEN, "the asset the caller's universe names", None)),
    ("MarginManager.id", (OPEN, "the id the caller gave the manager", None)),
    ("MarginStress.records", (OPEN, "the label the caller gave each position", None)),
    ("MarginStress.settlement", (OPEN, "the asset the caller's account names", None)),
    ("MarginVolShock.code", _rt("MarginScenario", lambda: (
        repr(hlx.risk.MarginScenario(0.1, hlx.risk.MarginVolShock.Up)),
        repr(hlx.risk.MarginScenario(0.1, hlx.risk.MarginVolShock.Up.code()))))),
    ("IntradayPnl.settlement", (OPEN, "the asset the caller's contracts name", None)),
    ("LinearPerpetual.underlying", _rt("LinearPerpetual", lambda: (
        _perpetual().underlying,
        hlx.products.LinearPerpetual(
            _perpetual().underlying, quote="USDC", settlement="USDC").underlying))),
    ("LinearPerpetual.quote", _rt("LinearPerpetual", lambda: (
        _perpetual().quote,
        hlx.products.LinearPerpetual(
            "BTC", quote=_perpetual().quote, settlement="USDC").quote))),
    ("LinearPerpetual.settlement", _rt("LinearPerpetual", lambda: (
        _perpetual().settlement,
        hlx.products.LinearPerpetual(
            "BTC", quote="USDC", settlement=_perpetual().settlement).settlement))),
    ("InversePerpetual.underlying", _rt("InversePerpetual", lambda: (
        hlx.products.InversePerpetual("BTC", quote="USD").underlying,
        hlx.products.InversePerpetual(hlx.products.InversePerpetual("BTC", quote="USD").underlying, quote="USD").underlying))),
    ("InversePerpetual.quote", _rt("InversePerpetual", lambda: (
        hlx.products.InversePerpetual("BTC", quote="USD").quote,
        hlx.products.InversePerpetual("BTC", quote=hlx.products.InversePerpetual("BTC", quote="USD").quote).quote))),
    ("QuantoPerpetual.underlying", _rt("QuantoPerpetual", lambda: (
        hlx.products.QuantoPerpetual("ETH", quote="USD", settlement="BTC", conversion_rate=0.01).underlying,
        hlx.products.QuantoPerpetual(hlx.products.QuantoPerpetual("ETH", quote="USD", settlement="BTC", conversion_rate=0.01).underlying, quote="USD", settlement="BTC", conversion_rate=0.01).underlying))),
    ("QuantoPerpetual.quote", _rt("QuantoPerpetual", lambda: (
        hlx.products.QuantoPerpetual("ETH", quote="USD", settlement="BTC", conversion_rate=0.01).quote,
        hlx.products.QuantoPerpetual("ETH", quote=hlx.products.QuantoPerpetual("ETH", quote="USD", settlement="BTC", conversion_rate=0.01).quote, settlement="BTC", conversion_rate=0.01).quote))),
    ("QuantoPerpetual.settlement", _rt("QuantoPerpetual", lambda: (
        hlx.products.QuantoPerpetual("ETH", quote="USD", settlement="BTC", conversion_rate=0.01).settlement,
        hlx.products.QuantoPerpetual("ETH", quote="USD", settlement=hlx.products.QuantoPerpetual("ETH", quote="USD", settlement="BTC", conversion_rate=0.01).settlement, conversion_rate=0.01).settlement))),
    ("CryptoOptionLedger.records", (OPEN, "caller event ids, cash labels, assets and timestamps", None)),
    ("CryptoOption.underlying", _rt("CryptoOption", lambda: (
        _crypto_option().underlying,
        _crypto_option(underlying=_crypto_option().underlying).underlying))),
    ("CryptoOption.index", _rt("CryptoOption", lambda: (
        _crypto_option().index,
        _crypto_option(index=_crypto_option().index).index))),
    ("CryptoOption.premium_currency", _rt("CryptoOption", lambda: (
        _crypto_option().premium_currency,
        _crypto_option(premium_currency=_crypto_option().premium_currency).premium_currency))),
    ("CryptoOption.settlement_currency", _rt("CryptoOption", lambda: (
        _crypto_option().settlement_currency,
        _crypto_option(settlement_currency=_crypto_option().settlement_currency).settlement_currency))),
    ("ListedOption.underlying", _rt("ListedOption", lambda: (
        _listed_option().underlying,
        _listed_option(underlying=_listed_option().underlying).underlying))),
    ("ListedOption.quote", _rt("ListedOption", lambda: (
        _listed_option().quote, _listed_option(quote=_listed_option().quote).quote))),
    ("ListedVolSurface.underlying", _rt("ListedVolSurface", lambda: (
        _listed_vols().underlying,
        _listed_vols(underlying=_listed_vols().underlying).underlying))),
    ("ListedVolSurface.quote", _rt("ListedVolSurface", lambda: (
        _listed_vols().quote, _listed_vols(quote=_listed_vols().quote).quote))),
    ("OptionQuoteConvention.code", _rt("ListedVolSlice", lambda: (
        _listed_slice(hlx.vols.OptionQuoteConvention.Premium).quote_convention,
        _listed_slice(hlx.vols.OptionQuoteConvention.Premium.code()).quote_convention))),
    ("SmileDynamics.code", _rt("ListedVolSurface.with_spot_shock", lambda: tuple(
        _listed_vols().with_spot_shock(0.1, dynamics).slices[0].svi.m
        for dynamics in (hlx.vols.SmileDynamics.StickyStrike, hlx.vols.SmileDynamics.StickyStrike.code())))),
    ("ListedVolSurface.term_structure", (OPEN, "times as RFC 3339 text", None)),
    ("ListedVolSurface.arbitrage_records", (OPEN, "the condition that fails, and times as RFC 3339 text", None)),
    ("ListedVolFit.arbitrage_records", (OPEN, "the surface and condition that fail, and times as RFC 3339 text", None)),
    ("ListedVolFit.parameters", (OPEN, "the surface, a true/false flag, and times as RFC 3339 text", None)),
    ("ListedVolFit.residual_records", (OPEN, "the quote's kind, and times as RFC 3339 text", None)),
    ("ListedVolFit.rejected_records", (OPEN, "the quote's kind, a reason, and times as RFC 3339 text", None)),
    ("SpotPair.base", _rt("SpotPair", lambda: (
        hlx.products.SpotPair("ETH", "USDC").base,
        hlx.products.SpotPair(hlx.products.SpotPair("ETH", "USDC").base, "USDC").base))),
    ("SpotPair.quote", _rt("SpotPair", lambda: (
        hlx.products.SpotPair("ETH", "USDC").quote,
        hlx.products.SpotPair("ETH", hlx.products.SpotPair("ETH", "USDC").quote).quote))),
    ("ResetPnl.records", (OPEN, "the index key a print is filed under — the fixing "
                            "store's, which the caller published it under", None)),
    ("SabrFit.diagnostics", (OPEN, "a table whose text columns are flags — "
                                  "held/fitted, true/false — and whose header "
                                  "is its column names, not a key", None)),
    ("BondFuture.keys", (OPEN, "a deliverable's security identifier, the "
                              "caller's namespace", None)),
    ("DeliverableAnalysis.key", (OPEN, "as BondFuture.keys", None)),
    ("BondFutureAnalysis.ctd", (OPEN, "as BondFuture.keys", None)),

    # --- gap: a closed vocabulary nothing takes -----------------------------------
    # --- sources ---
    ("Demand.strips", _rt("MarketData", lambda: (
        list(_demand().strips["template"]),
        list(hlx.MarketData(strips=[(t, _SNAP, [("1Y", 0.04)]) for t in _demand().strips["template"]])
             .strips["template"])))),
    ("Demand.fixings", _rt("MarketData", lambda: (
        list(_demand().fixings["series"]),
        list(hlx.MarketData(fixings=[(s, day, 0.04) for s, day in
                                     zip(_demand().fixings["series"], _demand().fixings["date"])])
             .fixings["series"])))),
    ("Demand.fx", _rt("MarketData", lambda: (
        _demand().fx, list(hlx.MarketData(fx=[(p, _SNAP, 1.0) for p in _demand().fx]).fx["pair"])))),
    ("Demand.keys", _rt("RecipeSpec", lambda: (
        _demand().keys, [hlx.curves.RecipeSpec(k, k).key for k in _demand().keys]))),
    ("Demand.reporting", _rt("Book.reporting_in", lambda: (
        _demand().reporting,
        hlx.MarketContext(_SNAP).demand(hlx.Book().reporting_in(_demand().reporting)).reporting))),
    ("Demand.unresolved", (OPEN, "a curve's label and why no recipe builds it — read "
        "back to fix a recipe, taken by no argument", None)),
    ("Demand.out_of_scope", (OPEN, "labels of inputs no source serves yet; a listing, "
        "taken by no argument", None)),
    ("Demand.equity_spots", _rt("MarketData", lambda: (
        _marks_demand().equity_spots,
        list(hlx.MarketData(equity_spots=[(n, _SNAP, 1.0) for n in _marks_demand().equity_spots])
             .equity_spots["name"])))),
    ("Demand.future_prices", _rt("MarketData", lambda: (
        _marks_demand().future_prices,
        list(hlx.MarketData(future_prices=[(c, _SNAP, 1.0) for c in _marks_demand().future_prices])
             .future_prices["contract"])))),
    ("Demand.bond_quotes", _rt("MarketData", lambda: (
        _quotes_demand().bond_quotes,
        list(hlx.MarketData(bond_quotes=[(i, _SNAP, 98.5, "clean") for i in _quotes_demand().bond_quotes])
             .bond_quotes["id"])))),
    ("Demand.credit", _rt("MarketData", lambda: (
        _credit_demand().credit,
        list(dict.fromkeys(
            hlx.MarketData(credit=[(c, _SNAP, 0.40, None, [("5Y", 0.01, "spread")])
                                   for c in _credit_demand().credit]).credit["credit"]))))),
    ("MarketData.credit", _rt("MarketData", lambda: (
        _credit().credit.to_dict(),
        hlx.MarketData(credit=_ladders(_credit().credit)).credit.to_dict()))),
    ("Demand.fx_vols", _rt("MarketData", lambda: (
        _vol_demand().fx_vols,
        list(dict.fromkeys(
            hlx.MarketData(fx_vols=[(p, _SNAP, [("3M", "ATM", 0.06)])
                                    for p in _vol_demand().fx_vols]).fx_vols["pair"]))))),
    ("MarketData.fx_vols", _rt("MarketData", lambda: (
        _vols().fx_vols.to_dict(),
        hlx.MarketData(fx_vols=_vol_rows(_vols().fx_vols)).fx_vols.to_dict()))),
    ("RecipeAsk.keys", _rt("RecipeSpec", lambda: (
        _demand().recipe_ask().keys,
        [hlx.curves.RecipeSpec(k, k).key for k in _demand().recipe_ask().keys]))),
    ("MarketData.strips", _rt("MarketData", lambda: (
        _futures_strip().strips.to_dict(),
        hlx.MarketData(strips=[
            (t, o, [(l, v, c)]) for t, o, l, v, c in _futures_strip().strips.to_rows()])
        .strips.to_dict()))),
    ("MarketData.fixings", _rt("MarketData", lambda: (
        _data().fixings.to_dict(), hlx.MarketData(fixings=_data().fixings.to_rows()).fixings.to_dict()))),
    ("MarketData.fx", _rt("MarketData", lambda: (
        _data().fx.to_dict(), hlx.MarketData(fx=_data().fx.to_rows()).fx.to_dict()))),
    ("MarketData.bond_quotes", _rt("MarketData", lambda: (
        _quotes().bond_quotes.to_dict(),
        hlx.MarketData(bond_quotes=_quotes().bond_quotes.to_rows()).bond_quotes.to_dict()))),
    ("SecurityAnswer.bond_quotes", _rt("SecurityAnswer", lambda: (
        hlx.SecurityAnswer({}, _quotes().bond_quotes.to_rows()).bond_quotes.to_dict(),
        hlx.SecurityAnswer(
            {}, hlx.SecurityAnswer({}, _quotes().bond_quotes.to_rows()).bond_quotes.to_rows()
        ).bond_quotes.to_dict()))),
    ("MarketData.equity_spots", _rt("MarketData", lambda: (
        _marks().equity_spots.to_dict(),
        hlx.MarketData(equity_spots=_marks().equity_spots.to_rows()).equity_spots.to_dict()))),
    ("MarketData.future_prices", _rt("MarketData", lambda: (
        _marks().future_prices.to_dict(),
        hlx.MarketData(future_prices=_marks().future_prices.to_rows()).future_prices.to_dict()))),
    ("MarketContext.dropped_quotes", _rt("MarketContext.curve", lambda: (
        (lambda m: m.curve(m.dropped_quotes().to_dict()["curve"][0]).parameter_count())(
            hlx.MarketContext(d(2026, 11, 2)).with_recipe_quotes("USD", {
                "USD-SOFR-DEPO": {"1D": 0.0395},
                "USD-SOFR-MeetingOIS": {"2026-12-09": 0.0382},
                "USD-SOFR-3M-FUT": {"DEC26": 96.105, "MAR27": 96.225},
            })),
        3))),  # the deposit, the meeting and MAR27; DEC26 dropped
    ("RecipeSpec.key", _rt("RecipeSpec", lambda: (
        hlx.curves.RecipeSpec("USD-CSA-EUR", "USD").key,
        hlx.curves.RecipeSpec(hlx.curves.RecipeSpec("USD-CSA-EUR", "USD").key, "USD").key))),
    ("BondSpec.identifier", _rt("BondSpec", lambda: (
        _bond_spec().identifier, _bond_spec(_bond_spec().identifier).identifier))),
    ("MarketBond.identifier", _rt("MarketContext.bond", lambda: (
        _held_bond().identifier,
        _held_bond().market.bond(_held_bond().identifier).identifier))),
    ("MarketBond.readings", (OPEN, "as Instrument.cashflow_records: the column "
                                  "names of a bond's readings row", None)),
    ("bond_readings", (OPEN, "as MarketBond.readings, one row per bond", None)),
    ("BondSpec.accrual_roll", _rt("BondSpec", lambda: (
        _bond_spec(accrual_roll={"convention": "following", "calendar": "HKHK"}).accrual_roll,
        _bond_spec(accrual_roll=_bond_spec(accrual_roll={"convention": "following", "calendar": "HKHK"}).accrual_roll).accrual_roll))),
    ("BondSpec.linker", _rt("BondSpec", lambda: (
        _bond_spec(linker={"index": "US-CPI-U", "base_index": 300.0, "lag_months": 3, "index_interpolation": "Interpolated", "redemption_floor": True}).linker,
        _bond_spec(linker=_bond_spec(linker={"index": "US-CPI-U", "base_index": 300.0, "lag_months": 3, "index_interpolation": "Interpolated", "redemption_floor": True}).linker).linker))),
    ("BondSpec.switch", _rt("BondSpec", lambda: (
        _bond_spec(switch={"date": "2032-11-15", "index": "USD-SOFR", "margin": 0.0128}).switch,
        _bond_spec(switch=_bond_spec(switch={"date": "2032-11-15", "index": "USD-SOFR", "margin": 0.0128}).switch).switch))),
    ("BondSpec.aliases", _rt("BondSpec", lambda: (
        _bond_spec(aliases=["TEST-ALIAS"]).aliases,
        _bond_spec(aliases=_bond_spec(aliases=["TEST-ALIAS"]).aliases).aliases))),
    ("BondSpec.currency", _rt("BondSpec", lambda: (
        _bond_spec().currency,
        hlx.bonds.BondSpec("X", _bond_spec().currency, "2023-11-15", "2033-11-15",
                           coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA").currency))),
    ("SecurityAsk.ids", _rt("BondSpec", lambda: (
        _security_ask().ids, [_bond_spec(i).identifier for i in _security_ask().ids]))),
    ("SecurityAnswer.securities", _rt("SecurityAnswer", lambda: (
        hlx.SecurityAnswer({"UST 4.5 2033": _bond_spec()}).securities,
        hlx.SecurityAnswer(
            hlx.SecurityAnswer({"UST 4.5 2033": _bond_spec()}).securities).securities))),
    ("CalendarSpec.code", _rt("CalendarSpec", lambda: (
        hlx.dates.CalendarSpec("XDSK", []).code,
        hlx.dates.CalendarSpec(hlx.dates.CalendarSpec("XDSK", []).code, []).code))),
    ("fpml_complete", (OPEN, "a whole FpML document, not a spelling: fpml.read reads it back "
        "to the same trade", None)),
    ("ingested_calendars", (OPEN, "the codes this process ingested, read to record a run; "
        "Calendar(code) resolves each (test_market_data_sources), and probing that here "
        "would bind a calendar process-wide", None)),
    ("registered_calendars", (OPEN, "the shipped calendar catalogue — code, name and weekend "
        "per row — read to render a docs table; Calendar(code) resolves each "
        "(test_calendar_surface)", None)),
])

DECLARED_GAPS: frozenset[str] = frozenset()


# --- the walk ------------------------------------------------------------------


def test_the_table_covers_exactly_the_readings_that_print_a_spelling():
    """The obligation set is computed from the stub, not listed here.

    A reading added, or an existing one whose return type becomes a spelling,
    fails until someone classifies it. That is what makes a classification
    declared rather than inferred from its absence.
    """
    classified = set(CLASSIFICATION)
    assert not (READINGS - classified), (
        "these readings print a spelling and the table does not classify them: "
        f"{sorted(READINGS - classified)}"
    )
    assert not (classified - READINGS), (
        "the table classifies readings that no longer print a spelling: "
        f"{sorted(classified - READINGS)}"
    )


@pytest.mark.parametrize(
    "reading",
    sorted(n for n, (mark, _, _) in CLASSIFICATION.items() if mark == ROUND_TRIP),
)
def test_a_declared_round_trip_holds(reading):
    """The constructor named in the table takes what the reading prints."""
    _, target, probe = CLASSIFICATION[reading]
    printed, recovered = probe()
    assert printed == recovered, (
        f"{reading} prints {printed!r} and {target} recovers {recovered!r}"
    )


def test_every_row_carries_a_reason_or_a_constructor():
    for reading, (mark, target, probe) in CLASSIFICATION.items():
        assert mark in (ROUND_TRIP, OPEN, GAP), f"{reading}: unknown mark {mark}"
        assert target, f"{reading}: no constructor or reason"
        if mark == ROUND_TRIP:
            assert callable(probe), f"{reading}: a round trip with no probe proves nothing"
        else:
            assert probe is None, f"{reading}: only a round trip carries a probe"


def test_the_declared_gaps_do_not_grow():
    """A one-way door is a finding, and a finding that grows silently is not one."""
    found = {n for n, (mark, _, _) in CLASSIFICATION.items() if mark == GAP}
    assert found == set(DECLARED_GAPS), (
        f"the gap set changed: {sorted(found ^ set(DECLARED_GAPS))}"
    )


# --- the negative half: each check has to discriminate -------------------------


def test_a_round_trip_that_does_not_hold_is_caught():
    """A constructor that refuses the spelling must fail, not be swallowed.

    `Leg.accumulation` prints `per_coupon`, which the accrual-compounding
    vocabulary does not accept — the concrete case the table records as `open`
    because the string is a variant discriminant rather than a spelling.

    The parameter is named `accrual_compounding`, so the name does not invite a
    caller to expect the leg's reading to fit.
    """
    with pytest.raises(ValueError):
        hlx.legs.overnight_coupon(
            "EUR", d(2026, 1, 7), d(2026, 4, 7), d(2026, 4, 7), notional=1_000_000.0,
            index="EUR-ESTR", day_count="ACT/360", calendar="EUTA", index_day_count="ACT/360",
            accrual_compounding=_leg().accumulation(),
        )


def test_the_stub_walk_reads_return_types_not_names():
    """A reading returning no spelling is not in the obligation set."""
    assert "DiscountCurve.discount" not in READINGS
    assert "Instrument.npv" not in READINGS
    assert "Calendar.expression" in READINGS
