"""The curve recipes a market carries, read back from Python.

A recipe says how a curve the market does *not* hold would be built. This
seam is how the registry of reference data behind it reaches a pricing call.
"""

import datetime

import pytest

import helixio as hlx

from support import REFERENCE, on, risk_pair


def test_a_bare_market_carries_the_shipped_base():
    """Recipes are carried by default.

    A topology-only base claims how a currency's curves are built, which the
    template registry knows, and nothing about their grid, which the quotes
    supply — so a bare market may carry it without claiming pillars it lacks.
    """
    bare = hlx.MarketContext(REFERENCE)
    usd = bare.recipe("USD")
    assert usd is not None and usd.currency() == "USD"
    assert bare.recipe("GBP") is not None

    table = bare.recipes().to_dict()
    assert set(table) == {"key", "curve", "role", "template", "window"}
    assert len(table["key"]) > 0
    usd_rows = [
        (role, template)
        for key, curve, role, template, _ in bare.recipes().to_rows()
        if key == "USD" and curve == "discount"
    ]
    assert usd_rows == [
        ("deposit", "USD-SOFR-DEPO"),
        ("policy", "USD-SOFR-MeetingOIS"),
        ("futures", "USD-SOFR-3M-FUT"),
        ("swaps", "USD-SOFR-OIS"),
    ]


def test_every_listed_key_resolves_through_the_same_accessor():
    """The listing is addressable, not merely readable.

    Every spelling in the `key` column is one `recipe` accepts back — which is
    what makes a listed row something a caller can act on.
    """
    market = hlx.MarketContext(REFERENCE)
    table = market.recipes().to_dict()

    assert len(table["key"]) > 0
    for key in set(table["key"]):
        assert market.recipe(key) is not None, key


def test_a_key_naming_no_currency_pair_has_no_recipe():
    """A caller may pin a curve under any label; the registry is keyed by pairs.

    Absence is the answer rather than a failure, and the key still parses.
    """
    market = hlx.MarketContext(REFERENCE)
    assert market.try_recipe("CSA-ACME-2026") is None
    assert market.try_recipe("TRY-implied") is None


def test_a_telescoping_projection_is_listed():
    """A segment-only listing would hide a topology fact.

    A self-discounting RFR resolves onto the discount curve rather than onto a
    forward curve of its own. With no row for it, a reader could not tell that
    from the index being absent from the recipe entirely.
    """
    market = hlx.MarketContext(REFERENCE)
    table = market.recipes().to_dict()
    rows = list(zip(table["key"], table["curve"], table["role"], table["template"]))

    telescoping = [r for r in rows if r[2] == "telescoping"]
    assert telescoping, f"no telescoping projection listed among {rows}"
    assert all(curve.startswith("projection(") for _, curve, _, _ in telescoping)
    own = [r for r in rows if r[2] == "own_strip"]
    assert ("EUR", "projection(EURIBOR)", "own_strip", "EUR-EURIBOR-3M-IRS") in own


def test_reference_data_does_not_change_what_a_market_values(market, book):
    """Carrying construction instructions a valuation never reads costs nothing.

    The base recipes ride on every market; a bank's schedule is pinned beside
    them as the same kind of reference data. Bit-identical, not merely close:
    neither contributes a lifted parameter, so the two markets hand the same
    numbers to the same arithmetic. The Rust side pins the allocation count
    and the span layout as well.
    """
    with_schedule = market.with_meetings(hlx.dates.MeetingSchedule.seeded("FED"))
    assert with_schedule == market
    assert on(book, with_schedule).npv() == on(book, market).npv()

    plain_value, plain_risk = risk_pair(book, market)
    other_value, other_risk = risk_pair(book, with_schedule)
    assert (other_value, other_risk.to_dict()) == (plain_value, plain_risk.to_dict())


def test_a_missing_curve_names_the_recipe_that_would_build_it(curve):
    """The failure tells a misspelling from an uncalibrated curve.

    The held keys have always answered "did I spell it wrong?". A recipe
    answers "no — the key is right and the curve was never calibrated".
    """
    eur_trade = hlx.Book().add(
        "EUR-001",
        hlx.products.vanilla_swap(
            "EUR",
            REFERENCE,
            datetime.date(2031, 1, 1),
            fixed_rate=0.0320,
            index="EUR-ESTR",
            notional=1_000_000.0,
            side="receiver",
        ),
        1.0,
    )
    market = hlx.MarketContext(REFERENCE).with_discount("USD", curve)

    with pytest.raises(Exception) as caught:
        on(eur_trade, market).npv()
    assert "a recipe for it is" in str(caught.value), str(caught.value)


def test_a_recipe_is_read_back_as_a_value():
    """`recipe(key)` is the core `CurveRecipe`, not a string: its currency, its
    discount segments in declaration order, which index telescopes onto the
    discount curve and which has its own strip, and `str()` the core's line."""
    market = hlx.MarketContext(REFERENCE)
    usd = market.recipe("USD")
    assert isinstance(usd, hlx.curves.CurveRecipe)
    assert usd.currency() == "USD"
    segments = usd.discount_segments()
    assert segments.columns == ["role", "template", "window"]
    assert len(segments) == 4
    listed = [
        (role, template)
        for key, curve, role, template, _ in market.recipes().to_rows()
        if key == "USD" and curve == "discount"
    ]
    assert [(r, t) for r, t, _ in segments.to_rows()] == listed, "the value and the listing say the same segments"
    indices = usd.projection_indices()
    assert indices == ["SOFR"]
    assert usd.telescopes("SOFR") and usd.own_strip("SOFR") is None
    assert usd.own_strip("NOT-AN-INDEX") is None
    assert len(usd.windows()) == 0 and usd.windows().columns == ["template", "start", "end"]
    assert not usd.is_fx_implied() and usd.discount_via() is None
    assert str(usd).startswith("USD discount [deposit USD-SOFR-DEPO, policy USD-SOFR-MeetingOIS")
    eur = market.recipe("EUR")
    assert eur.own_strip("EURIBOR") == "EUR-EURIBOR-3M-IRS" and eur.telescopes("ESTR")


_SHEET = {
    "USD-SOFR-DEPO": {"1D": 0.036500},
    "USD-SOFR-MeetingOIS": {"2026-10-29 - 2026-12-10": 0.037200, "2026-12-10 - 2027-01-28": 0.039100},
    "USD-SOFR-3M-FUT": {"SEP27": 95.5200, "DEC27": 95.5000},
    "USD-SOFR-OIS": {"4Y": 0.044750, "10Y": 0.046500, "30Y": 0.047300},
}


def test_the_recipe_verb_is_the_helper_verb_on_the_bound_calibration_instruments():
    """`with_recipe_quotes(key, sheet)` is `with_curve_helpers(recipe_calibration_instruments(key, sheet))`."""
    base = hlx.MarketContext(datetime.date(2026, 10, 5))
    calibration_instruments = base.recipe_calibration_instruments("USD", _SHEET)
    assert len(calibration_instruments) == sum(len(entries) for entries in _SHEET.values())
    marked = base.with_recipe_quotes("USD", _SHEET)
    assert marked == base.with_curve_helpers(calibration_instruments)
    for calibration_instrument in calibration_instruments:
        assert abs(calibration_instrument.instrument().npv(marked)) < 1e-6, calibration_instrument.label()


@pytest.mark.parametrize(
    "sheet",
    [{"USD-EFFR-OIS": {"5Y": 0.04}}, {"USD-SOFR-3M-FUT": {"3M": 95.0}}],
    ids=["unlisted template", "tenor on a future"],
)
def test_the_binder_refuses_as_the_verb_does(sheet):
    base = hlx.MarketContext(datetime.date(2026, 10, 5))
    with pytest.raises(ValueError) as by_binder:
        base.recipe_calibration_instruments("USD", sheet)
    with pytest.raises(ValueError) as by_verb:
        base.with_recipe_quotes("USD", sheet)
    assert str(by_binder.value) == str(by_verb.value)
