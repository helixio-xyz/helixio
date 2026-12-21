"""Curve helpers through the package: template-dated calibration instruments for the pillar
kinds a desk quotes, one market verb that solves a list of them, and a recipe
that resolves to calibration instruments.

Curve helpers are constructible from Python and a
market pins them in one verb. The helper
writers are classified and served by the identity scheme.

The fixture is a helper ladder on this API: cash at the front, a future in
the belly, swaps behind — three families, one curve, every helper repricing
its own quote.
"""

import datetime

import pytest

import helixio as hlx

from support import on
from helixio.calibration import helpers

D = datetime.date
VAL = D(2026, 10, 1)
SWAPS = [("2Y", 0.0410), ("5Y", 0.0430), ("10Y", 0.0440)]
DEPOSIT = 0.0380
PRICE = 96.10


def sofr_helpers(convexity=None):
    return [
        helpers.deposit("USD-SOFR-DEPO", VAL, "1M", DEPOSIT),
        helpers.future("USD-SOFR-3M-FUT", "DEC26", PRICE, convexity=convexity),
        *[helpers.swap("USD-SOFR-OIS", VAL, t, r) for t, r in SWAPS],
    ]


def reprices(market, calibration_instrument):
    assert abs(calibration_instrument.instrument().npv(market)) < 1e-7, calibration_instrument.label()


def test_three_families_one_curve_every_helper_reprices():
    calibration_instruments = sofr_helpers()
    assert all(isinstance(r, hlx.calibration.CalibrationInstrument) for r in calibration_instruments)
    assert [r.label() for r in calibration_instruments] == ["1M", "DEC26", "2Y", "5Y", "10Y"]
    assert calibration_instruments[1].quote() == (100.0 - PRICE) / 100.0
    market = hlx.MarketContext(VAL).with_curve_helpers(calibration_instruments)
    assert sorted(market.contents()) == [("discount", "USD"), ("projection", "USD-SOFR")]
    for calibration_instrument in calibration_instruments:
        reprices(market, calibration_instrument)
    book = hlx.Book().add("SWAP", calibration_instruments[2].instrument(), 1.0)
    rows = on(book, market).report([hlx.risk.rates.PAR_LADDER]).to_dict()
    assert rows["label"] == ["1M", "DEC26", "2Y", "5Y", "10Y"]


def test_the_convexity_is_a_choice():
    def forward(market):
        curve = market.curve("discount(USD)")
        start, end = D(2026, 12, 16), D(2027, 3, 17)
        tau = hlx.dates.DayCountFraction("ACT/360").year_fraction(start, end)
        return (curve.discount(start) / curve.discount(end) - 1.0) / tau

    rate = (100.0 - PRICE) / 100.0
    flat = hlx.MarketContext(VAL).with_curve_helpers(sofr_helpers())
    adjusted = hlx.MarketContext(VAL).with_curve_helpers(sofr_helpers(convexity=0.0005))
    assert abs(forward(flat) - rate) < 1e-9
    assert abs(forward(adjusted) - (rate - 0.0005)) < 1e-9
    with pytest.raises(ValueError, match="model"):
        helpers.future("USD-SOFR-3M-FUT", "DEC26", PRICE, convexity="later")


def test_a_contract_is_spelled_as_a_desk_spells_it():
    by_code = helpers.future("USD-SOFR-3M-FUT", "DEC26", PRICE)
    by_month = helpers.future("USD-SOFR-3M-FUT", "2026-12", PRICE)
    by_window = helpers.future("USD-SOFR-3M-FUT", (D(2026, 12, 16), D(2027, 3, 17)), PRICE)
    assert by_code.pillar() == by_month.pillar() == by_window.pillar() == D(2027, 3, 17)
    assert by_code.label() == by_month.label() == "DEC26"
    with pytest.raises(ValueError, match="DEC26"):
        helpers.future("USD-SOFR-3M-FUT", "Z6", PRICE)
    with pytest.raises(ValueError, match="11"):
        helpers.future("USD-SOFR-3M-FUT", "2026-11", PRICE)


def test_a_fra_and_a_tenor_basis_calibration_instrument_label_themselves():
    fra = helpers.fra("EUR-EURIBOR-3M-FRA", VAL, "3M", 0.021)
    assert fra.label() == "3x6"
    assert fra.kind() == hlx.calibration.QuoteKind.Par
    basis = helpers.tenor_basis("EUR-ESTR-EURIBOR-BASIS", VAL, "5Y", 0.0015)
    assert basis.kind() == hlx.calibration.QuoteKind.Spread and basis.label() == "5Y"
    xccy = helpers.xccy_basis("EUR-USD-ESTR-SOFR-BASIS", VAL, "5Y", -0.0015, fx_rate=1.08)
    assert xccy.kind() == hlx.calibration.QuoteKind.Spread and xccy.tenor() == "5Y"


def test_the_wrong_family_is_refused_by_name():
    with pytest.raises(ValueError, match="deposit"):
        helpers.deposit("USD-SOFR-OIS", VAL, "1M", 0.04)
    with pytest.raises(ValueError, match="FRA"):
        helpers.fra("USD-SOFR-OIS", VAL, "3M", 0.04)
    with pytest.raises(ValueError, match="rate future"):
        helpers.future("USD-SOFR-OIS", "DEC26", 96.0)


def test_an_overlap_is_refused_by_name():
    deposit = helpers.deposit("USD-SOFR-DEPO", VAL, "6M", 0.04)
    future = helpers.future("USD-SOFR-3M-FUT", (D(2027, 1, 4), deposit.pillar()), 96.0)
    with pytest.raises(ValueError) as refused:
        hlx.MarketContext(VAL).with_curve_helpers([deposit, future])
    text = str(refused.value)
    assert "6M" in text and future.label() in text and str(deposit.pillar()) in text


def test_a_term_index_solves_against_the_held_discount_or_jointly():
    estr = [helpers.swap("EUR-ESTR-OIS", VAL, t, r) for t, r in [("1Y", 0.0205), ("2Y", 0.0218), ("5Y", 0.0238), ("10Y", 0.0252)]]
    euribor = [helpers.swap("EUR-EURIBOR-3M-IRS", VAL, t, r) for t, r in [("1Y", 0.0225), ("2Y", 0.0238), ("5Y", 0.0258), ("10Y", 0.0272)]]
    with pytest.raises(hlx.MissingMarketInputError, match=r"discount\(EUR\)"):
        hlx.MarketContext(VAL).with_curve_helpers(euribor)
    with_estr = hlx.MarketContext(VAL).with_curve_helpers(estr)
    both = with_estr.with_curve_helpers(euribor)
    assert sorted(both.contents()) == [("discount", "EUR"), ("projection", "EUR-ESTR"), ("projection", "EUR-EURIBOR-3M")]
    assert both.curve("discount(EUR)").discount(D(2031, 10, 6)) == with_estr.curve("discount(EUR)").discount(D(2031, 10, 6))
    together = hlx.MarketContext(VAL).with_curve_helpers(estr + euribor)
    for calibration_instrument in estr + euribor:
        reprices(together, calibration_instrument)


def test_a_swaps_only_sheet_is_the_helper_verb_on_its_par_calibration_instruments():
    quotes = dict(SWAPS)
    one = hlx.MarketContext(VAL).with_recipe_quotes("USD", {"USD-SOFR-OIS": quotes})
    two = hlx.MarketContext(VAL).with_curve_helpers(hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", VAL, quotes))
    assert one == two


def test_a_recipe_binds_a_sheet_and_pins():
    market = hlx.MarketContext(VAL)
    sheet = {"USD-SOFR-OIS": {"2Y": 0.0410, "5Y": 0.0430}}
    pinned = market.with_recipe_quotes("USD", sheet)
    assert sorted(kind for kind, _ in pinned.contents()) == ["discount", "projection"]
    for t, r in [("2Y", 0.0410), ("5Y", 0.0430)]:
        reprices(pinned, helpers.swap("USD-SOFR-OIS", VAL, t, r))
    # The sheet is the grid: fewer rows, fewer pillars, no refusal.
    assert pinned.curve("discount(USD)").parameter_count() == 2
    two = market.with_recipe_quotes("USD", {"USD-SOFR-OIS": {"2Y": 0.0410}})
    assert two.curve("discount(USD)").parameter_count() == 1
    # A template the recipe does not list, and a shape the template cannot take.
    with pytest.raises(ValueError, match="USD-SOFR-DEPO"):
        market.with_recipe_quotes("USD", {"GBP-SONIA-OIS": {"2Y": 0.04}})
    with pytest.raises(ValueError, match="contract code"):
        market.with_recipe_quotes("USD", {"USD-SOFR-3M-FUT": {"3M": 96.0}})
    # A key with no recipe refuses by name.
    with pytest.raises(ValueError, match="RON"):
        market.with_recipe_quotes("RON", sheet)


def test_the_sheet_binds_deposits_windows_futures_and_swaps():
    """A synthetic USD sheet: a deposit, FOMC windows from the
    next decision's effective date, futures by contract, par swaps by tenor."""
    val = D(2026, 10, 5)
    sheet = {
        "USD-SOFR-DEPO": {"1D": 0.036500},
        "USD-SOFR-MeetingOIS": {
            "2026-10-29 - 2026-12-10": 0.037200,
            (D(2026, 12, 10), D(2027, 1, 28)): 0.039100,
        },
        "USD-SOFR-3M-FUT": {"SEP27": 95.5200, "DEC27": 95.5000},
        "USD-SOFR-OIS": {"4Y": 0.044750, "5Y": 0.045000},
    }
    market = hlx.MarketContext(val).with_recipe_quotes("USD", sheet)
    curve = market.curve("discount(USD)")
    assert curve.parameter_count() == 7
    # The first window opens on the October decision's effective date and is
    # named by that decision from the seeded schedule; the par ladder reads it.
    assert curve.knot_tags()[:3] == ["anon", "meeting:FED", "meeting:FED"]
    rows = on(hlx.Book().add("x", helpers.swap("USD-SOFR-OIS", val, "1Y", 0.04).instrument(), 1e6), market).report([hlx.risk.rates.PAR_LADDER]).to_dict()
    assert rows["label"][1] == "FED 2026-10-28" and rows["label"][3] == "SEP27"
    # A window on the plain OIS template is the IMM forward the EUR sheet quotes.
    eur = hlx.MarketContext(val).with_fx_rates([("EUR", "USD", 1.08)]).with_recipe_quotes(
        "EUR",
        {"EUR-ESTR-DEPO": {"1D": 0.0250}, "EUR-ESTR-OIS": {("SEP27", "DEC27"): 0.0305, "4Y": 0.0290}},
    )
    assert eur.curve("discount(EUR)").parameter_count() == 3
    forward = helpers.swap("EUR-ESTR-OIS", val, ("SEP27", "DEC27"), 0.0305)
    assert forward.label() == "2027-09-15..2027-12-15"
    reprices(eur, forward)
    # The GBP sheet binds on its deposit template, its window opening on
    # the decision day as Bank Rate does.
    gbp = hlx.MarketContext(val).with_recipe_quotes(
        "GBP",
        {
            "GBP-SONIA-DEPO": {"1D": 0.0395},
            "GBP-SONIA-MeetingOIS": {"2026-11-05 - 2026-12-17": 0.0380, "2026-12-17 - 2027-02-04": 0.0365},
            "GBP-SONIA-3M-FUT": {"DEC27": 96.40},
            "GBP-SONIA-OIS": {"4Y": 0.0352, "5Y": 0.0350},
        },
    )
    assert sorted(gbp.contents()) == [("discount", "GBP"), ("projection", "GBP-SONIA")]
    assert gbp.curve("discount(GBP)").knot_tags() == ["anon", "meeting:BOE", "meeting:BOE", "anon", "anon", "anon"]
    reprices(gbp, helpers.deposit("GBP-SONIA-DEPO", val, "1D", 0.0395))


def test_a_pinned_schedule_names_a_window_beyond_the_seed():
    val = D(2026, 10, 5)
    # Two made-up 2028 decisions, after the last one the seed carries.
    fomc_2028 = [D(2028, 3, 15), D(2028, 4, 26)]
    schedule = hlx.dates.MeetingSchedule("FED", fomc_2028)
    assert schedule.effective_dates()[0] == D(2028, 3, 16)
    assert hlx.dates.meeting_dates(None, D(2028, 1, 1), D(2028, 12, 31), schedule=schedule) == [
        D(2028, 3, 16), D(2028, 4, 27)]
    window = (D(2028, 3, 16), D(2028, 4, 27))
    unnamed = helpers.meeting("USD-SOFR-MeetingOIS", val, window, 0.04)
    named = helpers.meeting("USD-SOFR-MeetingOIS", val, window, 0.04, schedule=schedule)
    assert unnamed.label() == "2028-03-16..2028-04-27" and named.label() == "FED 2028-03-15"
    calibration_instruments = [unnamed, helpers.swap("USD-SOFR-OIS", val, "3Y", 0.041)]
    bare = hlx.MarketContext(val)
    pinned = bare.with_meetings(schedule)
    assert bare == pinned and pinned.meetings("FED") == schedule
    assert bare.meetings("FED").decisions()[-1] == D(2028, 1, 26), "the seed answers where none is pinned"
    on_bare = bare.with_curve_helpers(calibration_instruments)
    on_pinned = pinned.with_curve_helpers(calibration_instruments)
    assert on_bare.curve("discount(USD)").knot_tags() is None
    assert on_pinned.curve("discount(USD)").knot_tags() == ["meeting:FED", "anon"]
    swap = helpers.swap("USD-SOFR-OIS", val, "1Y", 0.04).instrument()
    assert swap.npv(on_bare) == swap.npv(on_pinned), "a schedule is identity, not value"
