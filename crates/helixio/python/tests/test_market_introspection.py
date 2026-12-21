"""What a market says it holds.

A market is filled through ``with_*`` builders, and every store a builder
fills reads back. These are the readers,
and the property that matters is not that the listing can be *read* but that
every row can be *acted on* — the keys are the spellings a risk row prints and
``curve`` accepts back.

The names are placeholders or public index family names; the figures here are
made up, not a market record.
"""

import datetime

import pytest

import helixio as hlx

from support import IDX, PILLARS, REFERENCE, on, risk_pair


def test_every_pinned_identifier_is_listed_once(curve, market):
    """Build a market touching several verbs; each identifier appears once.

    Asserting a **subset** of the kinds here could not fail for a kind that is
    missing. The coverage claim lives in
    `test_a_new_store_cannot_hide_from_the_listing`, which asserts equality;
    this test carries the claim that a row does not repeat.
    """
    m = (
        market
        .with_repo_curve("UST-5Y", curve)
        .with_fx_rates([("EUR", "USD", 1.10)])
        .with_hull_white("USD", 0.03, 0.012)
    )
    rows = m.contents()

    assert len(set(rows)) == len(rows), f"a row repeats in {rows}"
    assert ("discount", "USD") in rows
    assert ("repo", "UST-5Y") in rows


def test_an_empty_market_lists_nothing_but_still_has_a_date():
    """The date is a property of the listing, not an entry in it."""
    m = hlx.MarketContext(REFERENCE)
    assert m.contents() == []
    assert m.as_of() == REFERENCE


def test_the_repr_leads_with_the_date_and_counts_the_fixings(curve):
    """A market carrying a year of observations must not print a page."""
    m = (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", curve)
        .with_projection(IDX, curve)
        .with_fixings([(IDX, datetime.date(2025, 12, 1), 0.031),
                       (IDX, datetime.date(2025, 12, 31), 0.0315)])
    )
    text = repr(m)
    assert text.startswith("MarketContext(2026-01-01;"), text
    assert "discount: USD" in text
    assert "projection: USD-SOFR" in text
    assert "fixings: 2" in text, text
    # The observations themselves are not spelled out.
    assert "2025-12-01" not in text

    assert repr(hlx.MarketContext(REFERENCE)) == "MarketContext(2026-01-01)"


def test_a_read_back_curve_carries_its_ladder(curve):
    """Read-back is lossless: the ladder survives, so par risk still reads.

    A curve that came back as a bare copy would price identically and report no
    par sensitivity — right value, silently absent risk.
    """
    calibration_instruments = [
        (datetime.date(2027, 1, 1), hlx.products.vanilla_swap(
            "USD", REFERENCE, datetime.date(2027, 1, 1), fixed_rate=0.031, index=IDX, notional=1_000_000.0, side="receiver"), 0.031),
        (datetime.date(2031, 1, 1), hlx.products.vanilla_swap(
            "USD", REFERENCE, datetime.date(2031, 1, 1), fixed_rate=0.032, index=IDX, notional=1_000_000.0, side="receiver"), 0.032),
    ]
    solved = hlx.calibration.curve(REFERENCE, calibration_instruments).curve()
    pinned = hlx.MarketContext(REFERENCE).with_discount("USD", solved).with_projection(IDX, solved)

    read_back = pinned.curve("discount(USD)")
    rebuilt = hlx.MarketContext(REFERENCE).with_discount("USD", read_back).with_projection(IDX, solved)

    book = hlx.Book().add("t1", hlx.products.vanilla_swap(
        "USD", REFERENCE, datetime.date(2031, 1, 1), fixed_rate=0.032, index=IDX, notional=1_000_000.0, side="receiver"), 1.0)
    assert on(book, rebuilt).npv() == on(book, pinned).npv()

    # The ladder is what a par-basis measure reads; both markets report it.
    _, risk_a = risk_pair(book, pinned)
    _, risk_b = risk_pair(book, rebuilt)
    assert risk_a["input"] == risk_b["input"]
    assert risk_a["value"] == risk_b["value"]


def test_equality_is_state_not_history(curve):
    """Two markets holding the same curves are the same market.

    Provenance and recipes record how a market was or would be built; `as_of` is
    state a valuation reads.
    """
    a = hlx.MarketContext(REFERENCE).with_discount("USD", curve)
    b = hlx.MarketContext(REFERENCE).with_discount("USD", a.curve("discount(USD)"))
    assert a == b

    assert a == a.with_meetings(hlx.dates.MeetingSchedule.seeded("FED")), "a schedule made two equal markets unequal"

    other_day = hlx.MarketContext(datetime.date(2026, 1, 2)).with_discount(
        "USD", hlx.curves.DiscountCurve(datetime.date(2026, 1, 2), PILLARS))
    assert a != other_day, "two markets as of different dates compared equal"


def test_a_miss_names_what_is_held(curve):
    m = hlx.MarketContext(REFERENCE).with_discount("USD", curve)
    with pytest.raises(Exception) as caught:
        m.curve("discount(EUR)")
    message = str(caught.value)
    assert "discount(EUR)" in message and "USD" in message, message


def test_a_credit_id_names_the_reader_that_serves_it(curve):
    """The four rate roles cross as one class; credit and inflation do not."""
    m = hlx.MarketContext(REFERENCE).with_discount("USD", curve)
    with pytest.raises(ValueError) as caught:
        m.curve("credit(ACME/SeniorUnSec/XR14/USD)")
    assert "credit_curve" in str(caught.value), str(caught.value)

    with pytest.raises(ValueError) as caught:
        m.curve("inflation(USCPI)")
    assert "inflation_curve" in str(caught.value), str(caught.value)


def test_a_watched_label_is_discoverable_then_readable(curve):
    """`pinned_input` answers a label already known; the listing is how you learn it."""
    m = hlx.MarketContext(REFERENCE).with_discount("USD", curve).with_hull_white("USD", 0.03, 0.012)
    labels = [key for kind, key in m.contents() if kind == "watched"]
    assert labels, "the Hull-White pins are invisible to the listing"
    for label in labels:
        assert m.pinned_input(label) is not None, f"{label} is listed but unreadable"


def test_a_listed_row_drives_a_scenario_that_selects_it(curve, book):
    """Addressability, end to end: a listed key is one a scenario leg parses."""
    m = hlx.MarketContext(REFERENCE).with_discount("USD", curve).with_projection(IDX, curve)
    listed = [key for kind, key in m.contents() if kind == "discount"]
    assert listed == ["USD"]

    shifted = m.under(hlx.Scenario("up").shift("rate", 0.0025))
    assert on(book, shifted).npv() != on(book, m).npv()
    # The shocked market lists exactly what the base did: a shock moves values,
    # not identities.
    assert shifted.contents() == m.contents()


def test_a_parallel_scenario_is_the_rate_axis_shifted(curve, book):
    """`Scenario.parallel` is the one-leg rates scenario, to the bit."""
    m = hlx.MarketContext(REFERENCE).with_discount("USD", curve).with_projection(IDX, curve)
    parallel = hlx.Scenario.parallel("up", 0.0025)
    assert len(parallel) == 1
    by_axis = on(book, m.under(hlx.Scenario("up").shift("rate", 0.0025))).npv()
    assert on(book, m.under(parallel)).npv() == by_axis != on(book, m).npv()


def test_the_point_pin_and_the_surface_pin_are_distinguishable_by_name():
    """A `with_swaption_vol` one letter from `with_swaption_vols`, taking
    different data, is a pair a caller cannot tell apart by reading. The point
    pin says that it is flat."""
    members = {m for m in dir(hlx.MarketContext) if not m.startswith("_")}
    assert "with_flat_swaption_vol" in members
    assert "with_swaption_vols" in members
    assert "with_swaption_vol" not in members, (
        "`with_swaption_vol` is one letter from `with_swaption_vols`; the point pin is `with_flat_swaption_vol`"
    )


# --- reading back every kind the market holds -------------------------------


def _vol_grid(v: float) -> hlx.vols.RateVolSurface:
    return hlx.vols.RateVolSurface([1.0, 5.0], [1.0, 10.0], [[v, v], [v, v]])


def test_every_kind_the_market_holds_reads_back():
    """A caller who pins a correlation, a rate or a surface reads each back,
    so a market of vols can be rebuilt from its own contents."""
    m = (
        hlx.MarketContext(REFERENCE)
        .with_base_correlation("ITRAXX.MAIN.46v1", hlx.curves.BaseCorrelation.flat(0.31))
        .with_basket_correlation("ABC", 0.30)
        .with_cms_spread_correlation("EUR-EURIBOR-6M-IRS-2Y", "EUR-EURIBOR-6M-IRS-10Y", 0.72)
        .with_recovery_floor("ITRAXX.MAIN.46v1", 0.1)
        .with_copula_dof("ITRAXX.MAIN.46v1", 4.0, 6.0)
        .with_fx_rates([("EUR", "USD", 1.081)])
        .with_swaption_vols("USD", _vol_grid(0.0081))
        .with_bond_yield_vols("USD", _vol_grid(0.0072))
        .with_cap_vols("EUR", _vol_grid(0.0093))
        .with_credit_vols("ACME/SeniorUnSec/XR14/USD", hlx.vols.CreditVolSurface.flat(0.45))
        .with_yoy_vols("US-CPI-U", hlx.vols.YoyVolSurface.flat(0.011))
        .with_cpi_vols("US-CPI-U", hlx.vols.CpiVolSurface.flat(0.021))
    )
    assert m.base_correlation("ITRAXX.MAIN.46v1").correlation(0.09) == pytest.approx(0.31)
    assert m.yoy_vols("US-CPI-U").vol(2.0, 0.03) == pytest.approx(0.011)
    assert m.cpi_vols("US-CPI-U").vol(2.0, 0.03) == pytest.approx(0.021)
    assert m.cms_spread_correlation("EUR-EURIBOR-6M-IRS-10Y", "EUR-EURIBOR-6M-IRS-2Y").parameters() == [0.72]
    assert m.recovery_floor("ITRAXX.MAIN.46v1") == 0.1
    assert m.copula_dof("ITRAXX.MAIN.46v1") == (4.0, 6.0)
    assert m.fx_rate("EUR", "USD") == pytest.approx(1.081)
    assert m.swaption_vols("USD").vol(1.0, 1.0) == pytest.approx(0.0081)
    assert m.bond_yield_vols("USD").vol(1.0, 1.0) == pytest.approx(0.0072)
    assert m.cap_vols("EUR").vol(1.0, 1.0) == pytest.approx(0.0093)


def test_a_reader_refuses_a_key_the_market_does_not_hold():
    """A miss raises naming the key, the way `curve(id)` already does — it does
    not return None, which would make a typo indistinguishable from an empty
    market at the call site."""
    m = hlx.MarketContext(REFERENCE).with_cap_vols("USD", _vol_grid(0.008))
    with pytest.raises(hlx.PricingError) as excinfo:
        m.cap_vols("EUR")
    assert "EUR" in str(excinfo.value)

    with pytest.raises(hlx.MarketDataError) as excinfo:
        m.fx_rate("GBP", "JPY")
    assert "GBP" in str(excinfo.value) and "JPY" in str(excinfo.value)


def test_the_fx_reader_reports_what_was_pinned_not_a_derived_cross():
    """`fx_rate` states the input. A cross the market reaches only by
    triangulating through a pivot is a valuation-time derivation, and a market
    rebuilt from a derived cross would carry a quote it never held."""
    m = hlx.MarketContext(REFERENCE).with_fx_rates([("EUR", "USD", 1.08), ("GBP", "USD", 1.27)])
    assert m.fx_rate("EUR", "USD") == pytest.approx(1.08)
    # EURGBP is reachable through USD at valuation, but was never pinned.
    with pytest.raises(hlx.MarketDataError):
        m.fx_rate("EUR", "GBP")
    # Nor is the inverse of a pinned pair a pinned input.
    with pytest.raises(hlx.MarketDataError):
        m.fx_rate("USD", "EUR")


def test_a_market_of_vols_rebuilds_from_its_own_readers(curve):
    """`MarketContext.__eq__` is state, not history — and the scenario that
    proves it only holds if every kind can be read back out. Without the
    readers a market carrying vols cannot be rebuilt at all: B cannot be
    constructed, because A cannot be read."""
    a = (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", curve)
        .with_base_correlation("ITRAXX.MAIN.46v1", hlx.curves.BaseCorrelation.flat(0.27))
        .with_fx_rates([("EUR", "USD", 1.0805)])
        .with_swaption_vols("USD", _vol_grid(0.0083))
        .with_cap_vols("EUR", _vol_grid(0.0091))
    )

    # Rebuild B entirely from A's readers — nothing reconstructed from the
    # values A was built from.
    b = (
        hlx.MarketContext(a.as_of())
        .with_discount("USD", a.curve("discount(USD)"))
        .with_base_correlation("ITRAXX.MAIN.46v1", a.base_correlation("ITRAXX.MAIN.46v1"))
        .with_fx_rates([("EUR", "USD", a.fx_rate("EUR", "USD"))])
        .with_swaption_vols("USD", a.swaption_vols("USD"))
        .with_cap_vols("EUR", a.cap_vols("EUR"))
    )
    assert a == b


# --- the guard: a new store cannot hide from the listing ---------------------
#
# A store can have a builder verb, a store field and a reader and still be
# absent from `contents()`. A guard that pins some of the stores and asserts a
# subset cannot fail for a missing kind. This is the equality that can.

#: What each builder verb is supposed to put in the listing.
#:
#: The verbs are **not** written out here: they are read off the class below,
#: and a verb the class grows that this table does not name fails the test.
#: The table says only which kind each verb should produce; the assertion is
#: equality against what a market touching every one of them reports.
BUILDER_KINDS = {
    "with_discount": "discount",
    # Listed under the role it serves, so the row stays an addressable
    # `discount(KEY)`; `discount_via` reads back the hub that declares it.
    "with_discount_via": "discount",
    "with_projection": "projection",
    "with_repo_curve": "repo",
    "with_repo_spread": "repo",
    "with_security_spread": "security-spread",
    # The survival curve and, when one is given, its market recovery — a
    # lifted input of its own, listed so no parameter is held unlisted.
    "with_credit_curve": ("credit", "recovery"),
    # The curve a ladder of CDS quotes solves, and the recovery stated with it.
    "with_credit_quotes": ("credit", "recovery"),
    "with_inflation_curve": "inflation",
    "with_base_correlation": "base_correlation",
    "with_basket_correlation": "basket_correlation",
    "with_cms_spread_correlation": "cms_spread_correlation",
    "with_recovery_floor": "recovery_floor",
    "with_copula_dof": "copula_dof",
    "with_fixings": "fixing",
    "with_fx_rates": "fx",
    "with_fx_vols": "fx_vol",
    "with_swaption_vols": "swaption_vol",
    "with_bond_yield_vols": "bond_yield_vol",
    "with_cap_vols": "cap_vol",
    "with_credit_vols": "credit_vol",
    "with_yoy_vols": "yoy_inflation_vol",
    "with_cpi_vols": "cpi_inflation_vol",
    "with_future_price": "future_price",
    "with_equity_spot": "equity_spot",
    "with_equity_vols": "equity_vol",
    "with_future_option_vols": "future_option_vol",
    "with_hull_white": "watched",
    "with_pinned_input": "watched",
    "with_credit_intensity": "watched",
    "with_fx_rate_correlation": "watched",
    "with_fx_credit_correlation": "watched",
    "with_rate_correlation": "watched",
    "with_credit_crisis": "watched",
    "with_flat_swaption_vol": "watched",
    # A bank's schedule is reference data a window takes its name from; it
    # holds no curve, so it is not contents either.
    "with_meetings": None,
    # A counterparty master is reference data a draft resolves through; it
    # holds no curve, so it is not contents either.
    "with_counterparties": None,
    # Where the market fetches from is reference data; it holds no curve.
    "with_data_source": None,
    # A list of helpers pins every curve their instruments declare; a recipe's
    # pillars likewise. Both reach discount and projection roles.
    "with_curve_helpers": ("discount", "projection"),
    "with_recipe_quotes": ("discount", "projection"),
    # The one binder over every surface: it fills whichever vol store its id
    # names, the stores the nine typed binders above fill.
    "with_vols": (
        "fx_vol", "swaption_vol", "bond_yield_vol", "cap_vol", "credit_vol",
        "yoy_inflation_vol", "cpi_inflation_vol", "future_option_vol", "equity_vol",
    ),
    # A source's answer: spots, prints, and the curves its strips solve.
    "with_market_data": ("discount", "projection", "fixing", "fx"),
    # Recipes are how curves would be built, not contents.
    "with_recipes_from": None,
    # Bond reference data, listed after the lifted inputs under its identifier.
    "with_securities": "security",
    "with_securities_from": "security",
    # The observed quote, and the flat spread it derives under the same key.
    "with_bond_quote": ("bond_quote", "security-spread"),
}


def _builder_verbs() -> set[str]:
    return {m for m in dir(hlx.MarketContext) if m.startswith("with_")}


def _market_touching_every_builder(curve) -> hlx.MarketContext:
    """One market filled through every builder verb the class exposes."""
    expiry = datetime.date(2027, 1, 1)
    levels = [(datetime.date(2026 + i, 1, 1), 250.0 * 1.02**i) for i in range(4)]
    return (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", curve)
        .with_discount("EUR", curve, collateral="USD")
        .with_discount_via("GBP", "USD", collateral="EUR")
        .with_projection(IDX, curve)
        .with_repo_curve("UST-5Y", curve)
        .with_repo_spread(
            "USD", hlx.curves.RepoSpreadCurve(REFERENCE, [(expiry, 0.0003)]), "discount(USD)")
        .with_security_spread("MY-BOND-42", hlx.curves.SpreadCurve.flat(REFERENCE, 0.004))
        .with_credit_curve("ACME/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(REFERENCE, 0.01), 0.40)
        .with_inflation_curve("USCPI", hlx.curves.InflationCurve(REFERENCE, levels))
        .with_base_correlation("ITRAXX.MAIN.46v1", hlx.curves.BaseCorrelation.flat(0.31))
        .with_basket_correlation("ABC", 0.30)
        .with_cms_spread_correlation("EUR-EURIBOR-6M-IRS-10Y", "EUR-EURIBOR-6M-IRS-2Y", 0.72)
        .with_recovery_floor("ITRAXX.MAIN.46v1", 0.1)
        .with_copula_dof("ITRAXX.MAIN.46v1", 4.0, 6.0)
        .with_fixings([(IDX, datetime.date(2025, 12, 31), 0.031)])
        .with_fx_rates([("EUR", "USD", 1.081)])
        .with_fx_vols(hlx.vols.FxVolSurface(
            "EUR", "USD", REFERENCE, [(expiry, 0.10, 0.0, 0.0)], delta_convention="forward"))
        .with_swaption_vols("USD", _vol_grid(0.0081))
        .with_bond_yield_vols("USD", _vol_grid(0.0072))
        .with_cap_vols("EUR", _vol_grid(0.0093))
        .with_credit_vols("ACME/SeniorUnSec/XR14/USD", hlx.vols.CreditVolSurface.flat(0.45))
        .with_yoy_vols("USCPI", hlx.vols.YoyVolSurface.flat(0.01))
        .with_cpi_vols("USCPI", hlx.vols.CpiVolSurface.flat(0.02))
        .with_future_price("CBOT-ZN-2026-06", 111.0)
        .with_equity_spot("ACME", 101.5)
        .with_equity_vols("ACME", hlx.vols.FutureOptionVolSurface.flat(REFERENCE, 0.2))
        .with_future_option_vols(
            "CBOT-ZN-2026-06", hlx.vols.FutureOptionVolSurface.flat(REFERENCE, 0.06))
        .with_hull_white("USD", 0.03, 0.012)
        .with_flat_swaption_vol("GBP", expiry, datetime.date(2032, 1, 1), 0.0065)
        .with_meetings(hlx.dates.MeetingSchedule.seeded("FED"))
        .with_securities([hlx.bonds.BondSpec(
            "US0000000004", "USD", "2023-11-15", "2033-11-15",
            coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA")])
        .with_bond_quote("US0000000004", 0.0035, "spread")
    )


def _claimed_kinds() -> set[str]:
    """Every kind some builder verb claims to fill."""
    kinds: set[str] = set()
    for claimed in BUILDER_KINDS.values():
        if claimed is not None:
            kinds.update((claimed,) if isinstance(claimed, str) else claimed)
    return kinds


def _kinds_without_a_row(reported) -> list[str]:
    """The builder kinds the listing does not report — the guard's diagnosis."""
    return sorted(_claimed_kinds() - set(reported))


def test_a_new_store_cannot_hide_from_the_listing(curve):
    """Every store a builder verb fills reports a kind. Equality, not subset."""
    verbs = _builder_verbs()
    assert len(verbs) >= 15, f"the class scan found only {len(verbs)} verbs"
    unnamed = verbs - set(BUILDER_KINDS)
    assert not unnamed, (
        f"{sorted(unnamed)} fills a market and this table does not say what it lists — "
        "name the kind, or None if the verb writes something contents() is not for"
    )

    reported = {kind for kind, _ in _market_touching_every_builder(curve).contents()}
    expected = _claimed_kinds()
    assert reported == expected, (
        f"listed but unclaimed: {sorted(reported - expected)}; "
        f"held but unlisted: {sorted(expected - reported)}"
    )


def test_the_guard_names_a_kind_that_went_missing(curve):
    """The guard is shown to fail — which is what a subset assertion could not do."""
    reported = {kind for kind, _ in _market_touching_every_builder(curve).contents()}
    assert _kinds_without_a_row(reported) == []
    assert _kinds_without_a_row(reported - {"base_correlation"}) == ["base_correlation"]
    assert _kinds_without_a_row(reported - {"fx", "repo"}) == ["fx", "repo"]


def test_every_row_of_a_full_market_is_distinct(curve):
    """Seventeen rows over fourteen kinds: a kind may repeat, a row may not."""
    rows = _market_touching_every_builder(curve).contents()
    assert len(set(rows)) == len(rows), f"a row repeats in {rows}"
    assert ("discount", "USD") in rows
    # The collateral spec is its own identity, not a second row under "USD".
    assert ("discount", "EUR-CSA-USD") in rows


def test_a_pinned_base_correlation_is_listed_and_reads_back_under_that_key():
    """A pin that is held and readable is also listed."""
    m = hlx.MarketContext(REFERENCE).with_base_correlation("ITRAXX.MAIN.46v1", hlx.curves.BaseCorrelation.flat(0.3)
    )
    assert m.contents() == [("base_correlation", "ITRAXX.MAIN.46v1")]
    _, key = m.contents()[0]
    assert m.base_correlation(key).correlation(0.1) == pytest.approx(0.3)


def test_a_market_rebuilds_from_its_listing_rather_than_from_known_keys(curve):
    """Driven *from* `contents()`: a store missing from the listing is a store
    the rebuild never pins, so the rebuilt market compares unequal. This is
    what makes the listing load-bearing rather than decorative — a round trip
    that names its keys itself passes with a store missing from the listing
    entirely."""
    a = (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", curve)
        .with_base_correlation("ITRAXX.MAIN.46v1", hlx.curves.BaseCorrelation.flat(0.27))
        .with_fx_rates([("EUR", "USD", 1.0805)])
        .with_cap_vols("EUR", _vol_grid(0.0091))
    )

    def rebuild(rows):
        m = hlx.MarketContext(a.as_of())
        for kind, key in rows:
            if kind == "discount":
                m = m.with_discount(key, a.curve(f"discount({key})"))
            elif kind == "base_correlation":
                m = m.with_base_correlation(key, a.base_correlation(key))
            elif kind == "fx":
                base, quote = key.split("/")
                m = m.with_fx_rates([(base, quote, a.fx_rate(base, quote))])
            elif kind == "cap_vol":
                m = m.with_cap_vols(key, a.cap_vols(key))
            else:
                raise AssertionError(f"the listing grew a kind this rebuild cannot pin: {kind}")
        return m

    assert rebuild(a.contents()) == a

    # Drop one row and the rebuild is a different market.
    thinned = [row for row in a.contents() if row[0] != "base_correlation"]
    assert rebuild(thinned) != a


def test_a_basket_and_a_cms_spread_correlation_make_two_markets(curve):
    """Both stores are walked, lifted and listed, and both are part of the
    core's equality: two markets differing only in one of them compare unequal,
    so a listing-driven rebuild that drops either row fails. The equality this
    asserts forwards to the core's."""
    a = (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", curve)
        .with_basket_correlation("ABC", 0.30)
        .with_cms_spread_correlation("EUR-EURIBOR-6M-IRS-2Y", "EUR-EURIBOR-6M-IRS-10Y", 0.72)
    )

    def rebuild(rows):
        m = hlx.MarketContext(a.as_of())
        for kind, key in rows:
            if kind == "discount":
                m = m.with_discount(key, a.curve(f"discount({key})"))
            elif kind == "basket_correlation":
                m = m.with_basket_correlation(key, a.basket_correlation(key))
            elif kind == "cms_spread_correlation":
                first, second = key.split("/")
                m = m.with_cms_spread_correlation(first, second, a.cms_spread_correlation(first, second))
            else:
                raise AssertionError(f"the listing grew a kind this rebuild cannot pin: {kind}")
        return m

    assert rebuild(a.contents()) == a
    for dropped in ("basket_correlation", "cms_spread_correlation"):
        thinned = [row for row in a.contents() if row[0] != dropped]
        assert rebuild(thinned) != a, f"equality ignored the {dropped} store"

    # The same key at another value is another market too.
    assert a.with_basket_correlation("ABC", 0.31) != a
    assert a.with_cms_spread_correlation("EUR-EURIBOR-6M-IRS-2Y", "EUR-EURIBOR-6M-IRS-10Y", 0.71) != a


def test_a_hull_white_term_is_found_by_listing(curve):
    """Dated sigma pieces list under the exogenous kind; the flat label does not."""
    pieces = [(datetime.date(2028, 1, 15), 0.008), (datetime.date(2031, 1, 15), 0.011)]
    m = hlx.MarketContext(REFERENCE).with_discount("USD", curve).with_hull_white("USD", 0.03, pieces)
    labels = [key for kind, key in m.contents() if kind == "watched"]
    assert "HW-USD-MEAN-REVERSION" in labels
    assert "HW-USD-SIGMA" not in labels
    for date, value in pieces:
        assert f"HW-USD-SIGMA-{date.isoformat()}" in labels
        assert m.pinned_input(f"HW-USD-SIGMA-{date.isoformat()}") == value
    # A re-pin flat removes the term.
    back = m.with_hull_white("USD", 0.03, 0.012)
    labels = [key for kind, key in back.contents() if kind == "watched"]
    assert "HW-USD-SIGMA" in labels
    assert not [label for label in labels if label.startswith("HW-USD-SIGMA-")]


def test_the_composed_repo_factor_reads_directly():
    t = datetime.date(2026, 1, 5)
    d = datetime.date(2027, 1, 5)
    usd = hlx.curves.DiscountCurve.flat(t, 0.04)
    gc = hlx.curves.RepoSpreadCurve(t, [(datetime.date(2028, 1, 5), 0.0003)])
    market = hlx.MarketContext(t).with_discount("USD", usd).with_repo_spread("GC", gc, "discount(USD)")
    tau = (d - t).days / 360.0
    expected = 1.0 / (1.0 / usd.discount(d) + 0.0003 * tau)
    assert market.repo_discount("GC", d) == pytest.approx(expected, abs=1e-15)
    # The pinned curve still reads back as the spread over a unit base.
    assert market.curve("repo(GC)").discount(d) == pytest.approx(1.0 / (1.0 + 0.0003 * tau), abs=1e-15)
    with pytest.raises(hlx.PricingError):
        market.repo_discount("SPECIAL", d)
