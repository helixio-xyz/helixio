"""Credit curves through the data-source port, from Python: a demand lists
them, a source answers a ladder of CDS quotes, and the fetch builds the curve.

The sovereign and index family names are public market names; the quotes and
every other figure here are made up, not a market record.
"""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
AS_OF = D(2026, 10, 2)
TURKEY = "TURKEY/SeniorUnSec/CR14/USD"
CDX_45 = "CDX.NA.IG.45v1"
NOTIONAL = 10_000_000.0
SPREADS = [("1Y", 0.0090), ("2Y", 0.0128), ("3Y", 0.0167), ("5Y", 0.0237), ("7Y", 0.0281),
           ("10Y", 0.0319)]
USD_SWAPS = [hlx.curves.RecipeSpec("USD", "USD", [("swaps", "USD-SOFR-OIS")],
                                   {"SOFR": "telescoping"})]
USD_STRIP = ("USD-SOFR-OIS", AS_OF,
             [(t, 0.040 + 0.0005 * i) for i, t in enumerate(["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"])])


def turkey(years=5, coupon=0.01, upfront=None):
    return hlx.products.credit_default_swap(
        AS_OF, "TURKEY/SeniorUnSec/CR14", "USD", f"{years}Y", notional=NOTIONAL, coupon=coupon,
        upfront=upfront)


def book(*trades):
    b = hlx.Book()
    for i, trade in enumerate(trades):
        b = b.add(f"T{i}", trade, 1.0)
    return b


def spread_ladder(identity=TURKEY, recovery=0.25):
    return (identity, AS_OF, recovery, None, [(t, q, "spread") for t, q in SPREADS])


class Desk:
    """A plain class answering the USD strip and the credit ladders it holds."""

    def __init__(self, *ladders):
        self.ladders = {ladder[0]: ladder for ladder in ladders}
        self.asked = []

    def recipes(self, ask):
        return USD_SWAPS

    def fetch(self, demand, as_of):
        self.asked.append(demand)
        wanted = set(demand.strips["template"])
        return hlx.MarketData(
            strips=[USD_STRIP] if USD_STRIP[0] in wanted else [],
            # The identity is passed back exactly as the demand spelled it.
            credit=[self.ladders[c] for c in demand.credit if c in self.ladders],
        )


def demand_of(*trades):
    return hlx.MarketContext(AS_OF).demand(book(*trades))


# --- the demand -------------------------------------------------------------------


def test_a_demand_lists_its_credit_curves_as_strings():
    index = hlx.products.index_credit_default_swap("CDX.NA.IG", AS_OF, 45, "5Y", notional=NOTIONAL)
    demand = demand_of(turkey(), index)
    assert demand.credit == [TURKEY, CDX_45]
    assert not any("TURKEY" in label or "CDX" in label for label in demand.out_of_scope)
    assert "USD" in demand.keys and demand.asks()


def test_a_demands_credit_round_trips_into_an_answer_and_the_fetch_builds_it():
    desk = Desk(spread_ladder())
    hlx.set_data_source(desk)
    held = book(turkey())
    value = held.npv(as_of=AS_OF)
    assert value > 0.0, "protection bought at 100bp where the market pays 237bp"
    (asked,) = desk.asked
    assert asked.credit == [TURKEY]
    market = held.market_context()
    _, recovery = market.credit_curve(TURKEY)
    assert recovery == 0.25
    report = held.last_fetch().to_dict()
    assert ("credit", TURKEY, "answered") in set(
        zip(report["family"], report["key"], report["status"], strict=True))
    # Units and contracts line up: each quoted tenor reprices to par.
    for tenor, spread in SPREADS:
        par = turkey(int(tenor[:-1]), spread).npv(market)
        assert abs(par) < 1e-6 * NOTIONAL, tenor


def test_an_upfront_ladder_reprices_its_upfronts():
    ladder = (TURKEY, AS_OF, 0.25, 0.01, [("3Y", 0.012, "upfront"), ("5Y", 0.058, "upfront")])
    hlx.set_data_source(Desk(ladder))
    held = book(turkey())
    held.npv(as_of=AS_OF)
    market = held.market_context()
    for years, upfront in ((3, 0.012), (5, 0.058)):
        assert abs(turkey(years, upfront=upfront).npv(market)) < 1e-6 * NOTIONAL, years


def quoted_ladder(coupon=0.01):
    return (TURKEY, AS_OF, 0.25, coupon, [(t, q, "quoted") for t, q in SPREADS])


def upfront_on(market, years, coupon):
    """The upfront at which the standard contract is worth nothing on
    `market`: its value is linear in the upfront."""
    bare = turkey(years, coupon).npv(market)
    paid = turkey(years, coupon, upfront=1.0).npv(market)
    return bare / (bare - paid)


@pytest.mark.parametrize("coupon", [0.01, 0.05])
def test_a_quoted_ladder_values_a_book_and_converts_at_its_coupon(coupon):
    """A Turkey ladder of quoted spreads, answered by a plain Python source:
    the book values, and each tenor's contract at the coupon has the upfront
    its quote converts to on its own flat curve."""
    hlx.set_data_source(Desk(quoted_ladder(coupon)))
    held = book(turkey(coupon=coupon))
    held.npv(as_of=AS_OF)
    market = held.market_context()
    for tenor, spread in SPREADS:
        years = int(tenor[:-1])
        flat = hlx.MarketContext(AS_OF).with_data_source(
            Desk((TURKEY, AS_OF, 0.25, None, [(tenor, spread, "spread")]))
        ).fetch([("credit", TURKEY)])
        assert upfront_on(market, years, coupon) == pytest.approx(
            upfront_on(flat, years, coupon), abs=1e-9), tenor
    sign = 1.0 if coupon < 0.0237 else -1.0
    assert sign * upfront_on(market, 5, coupon) > 0.0


def test_a_quoted_ladder_is_not_a_par_ladder():
    hlx.set_data_source(Desk(quoted_ladder()))
    held = book(turkey())
    held.npv(as_of=AS_OF)
    quoted = held.market_context()
    par = hlx.MarketContext(AS_OF).with_data_source(Desk(spread_ladder())).fetch(
        [("credit", TURKEY)])
    ten = turkey(10, 0.0319)
    assert abs(ten.npv(par)) < 1e-6 * NOTIONAL
    assert abs(ten.npv(quoted)) > 1e-4 * NOTIONAL


def test_a_quoted_ladder_states_its_coupon():
    message = fetch_error((TURKEY, AS_OF, 0.25, None, [("5Y", 0.0237, "quoted")]))
    assert TURKEY in message and "quoted spread" in message and "running coupon" in message


def test_a_quoted_ladder_reads_back_as_stated():
    data = hlx.MarketData(credit=[quoted_ladder(0.05)])
    table = data.credit.to_dict()
    assert table["kind"] == ["quoted"] * len(SPREADS)
    assert table["quote"] == [q for _, q in SPREADS]
    assert table["coupon"] == [0.05] * len(SPREADS)


def test_a_quote_scenario_works_on_a_fetched_curve():
    hlx.set_data_source(Desk(spread_ladder()))
    held = book(turkey())
    base = held.npv(as_of=AS_OF)
    wider = held.under(hlx.Scenario("+10bp").shift(f"credit_quotes({TURKEY})", 0.0010),
                       as_of=AS_OF)
    assert wider.npv() > base


def test_a_market_fetches_a_credit_curve_by_key():
    market = hlx.MarketContext(AS_OF).with_data_source(Desk(spread_ladder()))
    built = market.fetch([("credit", TURKEY)])
    assert ("credit", TURKEY) in built.contents()
    assert built.has("discount", "USD")


# --- the answer -------------------------------------------------------------------


def test_an_answer_reads_back_one_row_a_tenor():
    data = hlx.MarketData(credit=[
        (TURKEY, AS_OF, 0.25, 0.01, [("1Y", -0.001, "upfront"), ("5Y", 0.058, "upfront")]),
        (CDX_45, "2026-10-01", 0.40, None, [("5Y", 0.0060, "spread")]),
    ])
    table = data.credit.to_dict()
    assert list(table) == ["credit", "tenor", "quote", "kind", "recovery", "coupon", "observed"]
    assert table["credit"] == [TURKEY, TURKEY, CDX_45]
    assert table["tenor"] == ["1Y", "5Y", "5Y"]
    assert table["quote"] == [-0.001, 0.058, 0.0060]
    assert table["kind"] == ["upfront", "upfront", "spread"]
    assert table["recovery"] == [0.25, 0.25, 0.40]
    assert table["coupon"][:2] == [0.01, 0.01] and math.isnan(table["coupon"][2])
    assert table["observed"] == [AS_OF, AS_OF, D(2026, 10, 1)]
    assert "credit=2" in repr(data)
    assert len(hlx.MarketData().credit) == 0


@pytest.mark.parametrize("identity", ["TURKEY", "TURKEY/SeniorUnSec/USD", "CDX.NA.IG.45"])
def test_a_malformed_identity_is_refused_naming_both_spellings(identity):
    with pytest.raises(ValueError) as caught:
        hlx.MarketData(credit=[(identity, AS_OF, 0.25, None, [("5Y", 0.02, "spread")])])
    message = str(caught.value)
    assert identity in message
    assert "ENTITY/SENIORITY/DOCCLAUSE/CCY" in message and "FAMILY.SERIESvVERSION" in message


def test_a_kind_or_tenor_that_is_not_one_is_refused():
    with pytest.raises(ValueError) as refused:
        hlx.MarketData(credit=[(TURKEY, AS_OF, 0.25, None, [("5Y", 0.02, "par")])])
    message = str(refused.value)
    assert "par" in message
    assert all(kind in message for kind in ("spread", "quoted", "upfront")), message
    with pytest.raises(ValueError, match="banana"):
        hlx.MarketData(credit=[(TURKEY, AS_OF, 0.25, None, [("banana", 0.02, "spread")])])


def fetch_error(ladder):
    hlx.set_data_source(Desk(ladder))
    with pytest.raises(hlx.SnapshotError) as caught:
        book(turkey()).npv(as_of=AS_OF)
    return str(caught.value)


def test_a_ladder_that_states_no_curve_fails_the_fetch_naming_it():
    message = fetch_error((TURKEY, AS_OF, 0.25, None, [("5Y", 0.058, "upfront")]))
    assert TURKEY in message and "running coupon" in message
    message = fetch_error(
        (TURKEY, AS_OF, 0.25, None, [("5Y", 0.02, "spread"), ("3Y", 0.01, "spread")]))
    assert TURKEY in message and "increasing" in message
    message = fetch_error((TURKEY, AS_OF, 1.0, None, [("5Y", 0.02, "spread")]))
    assert TURKEY in message and "recovery" in message


def test_an_unanswered_credit_curve_is_a_gap_naming_its_identity():
    hlx.set_data_source(Desk())
    with pytest.raises(hlx.SnapshotError) as caught:
        book(turkey()).npv(as_of=AS_OF)
    gaps = caught.value.gaps.to_dict()
    assert list(zip(gaps["family"], gaps["key"], strict=True)) == [("credit", TURKEY)]


def test_a_ladder_that_does_not_solve_is_a_calibration_error_naming_the_curve():
    hlx.set_data_source(
        Desk((TURKEY, AS_OF, 0.25, None, [("1Y", 0.05, "spread"), ("2Y", 0.001, "spread")])))
    with pytest.raises(hlx.CalibrationError, match="TURKEY"):
        book(turkey()).npv(as_of=AS_OF)


def test_a_fetched_credit_curve_survives_a_pickle():
    import pickle

    market = hlx.MarketContext(AS_OF).with_data_source(Desk(spread_ladder()))
    built = market.fetch([("credit", TURKEY)]).with_data_source(None)
    back = pickle.loads(pickle.dumps(built))
    assert back.credit_curve(TURKEY)[1] == 0.25
    assert turkey().npv(back) == turkey().npv(built)
    shocked = back.under(hlx.Scenario("+10bp").shift(f"credit_quotes({TURKEY})", 0.0010))
    assert turkey().npv(shocked) > turkey().npv(back)


# --- a ladder stated directly, and the conversions ----------------------------------


def usd_only():
    """A market holding the USD discount curve a fetch builds and no credit."""
    return hlx.MarketContext(AS_OF).with_data_source(Desk()).fetch([("discount", "USD")])


def hazards(market, identity=TURKEY):
    curve, _ = market.credit_curve(identity)
    return [curve.survival(D(2026 + years, 12, 20)) for years in (1, 3, 5, 10)]


@pytest.mark.parametrize("ladder", [
    spread_ladder(),
    (TURKEY, AS_OF, 0.25, 0.01, [(t, q, "quoted") for t, q in SPREADS]),
    (TURKEY, AS_OF, 0.25, 0.05, [(t, q, "quoted") for t, q in SPREADS]),
    (TURKEY, AS_OF, 0.25, 0.01, [("3Y", 0.012, "upfront"), ("5Y", 0.058, "upfront")]),
    (TURKEY, AS_OF, 0.25, 0.01, [("1Y", 0.0090, "spread"), ("5Y", 0.0237, "quoted"),
                                  ("10Y", 0.15, "upfront")]),
], ids=["spread", "quoted-100", "quoted-500", "upfront", "mixed"])
def test_a_ladder_moves_between_a_sources_answer_and_a_direct_call(ladder):
    identity, _, recovery, coupon, entries = ladder
    fetched = hlx.MarketContext(AS_OF).with_data_source(Desk(ladder)).fetch(
        [("credit", identity)])
    stated = usd_only().with_credit_quotes(identity, entries, recovery=recovery, coupon=coupon)
    assert hazards(stated) == pytest.approx(hazards(fetched), abs=1e-10)
    curve, pinned = stated.credit_curve(identity)
    assert pinned == recovery and curve.survival(D(2031, 12, 20)) < 1.0
    assert turkey().npv(stated) == pytest.approx(turkey().npv(fetched), abs=1e-6 * NOTIONAL)


def test_a_curve_built_directly_takes_a_quote_scenario_on_its_upfronts():
    base = usd_only()
    built = base.with_credit_quotes(TURKEY, [(t, q, "quoted") for t, q in SPREADS],
                                    recovery=0.25, coupon=0.01)
    five_year = base.quoted_to_upfront(TURKEY, "5Y", 0.0237, coupon=0.01, recovery=0.25)
    assert upfront_on(built, 5, 0.01) == pytest.approx(five_year, abs=1e-9)
    dearer = built.under(hlx.Scenario("+1pt").shift(f"credit_quotes({TURKEY})", 0.01))
    assert upfront_on(dearer, 5, 0.01) == pytest.approx(five_year + 0.01, abs=1e-9)


def test_an_index_series_is_built_on_its_own_contract():
    built = usd_only().with_credit_quotes(
        CDX_45, [("3Y", -0.012, "upfront"), ("5Y", 0.0061, "quoted")], recovery=0.40, coupon=0.01)
    index = hlx.products.index_credit_default_swap("CDX.NA.IG", AS_OF, 45, "5Y", notional=NOTIONAL)
    index.npv(built)
    upfront = usd_only().quoted_to_upfront(CDX_45, "5Y", 0.0061, coupon=0.01, recovery=0.40)
    assert upfront < 0.0, "61bp against a 100bp coupon: the buyer is paid"
    paid = hlx.products.index_credit_default_swap(
        "CDX.NA.IG", AS_OF, 45, "5Y", notional=NOTIONAL, upfront=upfront)
    assert abs(paid.npv(built)) < 1e-6 * NOTIONAL


def test_a_malformed_ladder_stated_directly_is_a_value_error():
    base = usd_only()
    with pytest.raises(ValueError, match="spread.*quoted.*upfront"):
        base.with_credit_quotes(TURKEY, [("5Y", 0.02, "par")], recovery=0.25)
    with pytest.raises(ValueError, match="increasing"):
        base.with_credit_quotes(TURKEY, [("5Y", 0.02, "spread"), ("3Y", 0.01, "spread")],
                                recovery=0.25)
    with pytest.raises(ValueError, match="ENTITY/SENIORITY/DOCCLAUSE/CCY"):
        base.with_credit_quotes("TURKEY", [("5Y", 0.02, "spread")], recovery=0.25)
    for kind in ("quoted", "upfront"):
        with pytest.raises(ValueError, match="running coupon") as refused:
            base.with_credit_quotes(TURKEY, [("5Y", 0.02, kind)], recovery=0.25)
        # The words a fetch of that ladder gives.
        assert fetch_error((TURKEY, AS_OF, 0.25, None, [("5Y", 0.02, kind)])) in str(
            refused.value) or TURKEY in str(refused.value)
    with pytest.raises(ValueError, match="USD discount curve"):
        hlx.MarketContext(AS_OF).with_credit_quotes(TURKEY, [("5Y", 0.02, "spread")],
                                                    recovery=0.25)


def test_a_ladder_that_does_not_solve_directly_raises_as_a_fetch_does():
    with pytest.raises(hlx.CalibrationError, match="TURKEY"):
        usd_only().with_credit_quotes(
            TURKEY, [("1Y", 0.0500, "spread"), ("2Y", 0.0010, "spread")], recovery=0.25)


@pytest.mark.parametrize("coupon", [0.01, 0.05])
def test_a_quoted_spread_and_an_upfront_convert_to_each_other(coupon):
    base = usd_only()
    assert base.quoted_to_upfront(TURKEY, "5Y", coupon, coupon=coupon, recovery=0.25) == (
        pytest.approx(0.0, abs=1e-9))
    for tenor, spread in SPREADS:
        upfront = base.quoted_to_upfront(TURKEY, tenor, spread, coupon=coupon, recovery=0.25)
        assert (upfront > 0.0) == (spread > coupon), tenor
        back = base.upfront_to_quoted(TURKEY, tenor, upfront, coupon=coupon, recovery=0.25)
        assert back == pytest.approx(spread, abs=1e-9), tenor
    # A conversion pins nothing.
    assert ("credit", TURKEY) not in base.contents()


def test_a_conversion_refuses_what_is_not_a_quote():
    base = usd_only()
    with pytest.raises(ValueError, match="recovery"):
        base.quoted_to_upfront(TURKEY, "5Y", 0.02, coupon=0.01, recovery=1.0)
    with pytest.raises(ValueError, match="banana"):
        base.upfront_to_quoted(TURKEY, "banana", 0.02, coupon=0.01, recovery=0.25)
    with pytest.raises(ValueError, match="whole years"):
        base.quoted_to_upfront(CDX_45, "18M", 0.006, coupon=0.01, recovery=0.40)
