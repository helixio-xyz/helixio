"""The bond future's basket through the package, and the bond option's
diagnostics — at the figures the Rust tie-outs hold.

The bond future is constructible as a handle.
The basket analysis runs through the package, and
the bond option explains itself.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import on

D = datetime.date
VALUATION = D(2026, 7, 1)
DELIVERY = D(2026, 9, 30)
FUTURES_PRICE = 110.0
ISSUE = D(2025, 5, 15)

# (key, conversion factor, coupon, maturity) — the deliverable basket.
BASKET = [
    ("US0000000001", 0.8123, 0.030, D(2035, 5, 15)),
    ("US0000000002", 0.8567, 0.035, D(2034, 11, 15)),
    ("US0000000003", 0.9011, 0.040, D(2033, 8, 15)),
]


def zero_curve(level: float, valuation: datetime.date = VALUATION) -> hlx.curves.DiscountCurve:
    """A flat-zero curve, built as the Rust suite builds it."""
    pillars = [D(2027, 1, 1), D(2036, 1, 1)]
    return hlx.curves.DiscountCurve(
        valuation,
        [
            (p, math.exp(-level * (p - valuation).days / 365.0))
            for p in pillars
        ],
    )


def deliverable(coupon: float, maturity: datetime.date) -> hlx.products.FixedRateBond:
    return hlx.products.fixed_rate_bond(
        "USD", ISSUE, maturity, coupon=coupon, frequency="SemiAnnual", day_count="ACT/ACT.ICMA"
    )


def future(keyed: bool = True) -> hlx.products.BondFuture:
    return hlx.products.bond_future(
        DELIVERY,
        [
            {"bond": deliverable(c, m), "conversion_factor": cf, "key": key if keyed else None}
            for key, cf, c, m in BASKET
        ],
    )


def market(level: float = 0.042) -> hlx.MarketContext:
    return hlx.MarketContext(VALUATION).with_discount("USD", zero_curve(level))


def test_the_basket_analysis_ties_out():
    """Every row, the CTD and the theoretical price reproduce the recorded figures."""
    a = hlx.bonds.future_analysis(future(), market(), FUTURES_PRICE)
    want = [
        (90.8596584091, 91.078255044, 1.50665840908, 1.72525504396, -0.033160139029282),
        (94.7673672492, 94.904128285, 0.530367249219, 0.667128284953, 0.013923914842652),
        (98.4894575381, 98.5341485156, -0.631542461907, -0.586851484444, 0.065098456898019),
    ]
    rows = a.rows()
    assert len(rows) == 3
    for row, (spot, fwd, gross, net, repo) in zip(rows, want):
        assert row.spot_clean() == pytest.approx(spot, rel=1e-9)
        assert row.forward_clean() == pytest.approx(fwd, rel=1e-9)
        assert row.basis() == pytest.approx(gross, rel=1e-8)
        assert row.net_basis() == pytest.approx(net, rel=1e-8)
        assert row.implied_repo() == pytest.approx(repo, rel=1e-8)
        # No repo curve pinned: the documented discount-curve fallback.
        assert row.carry_tier() is None
        assert row.repo_day_count() == hlx.dates.DayCountFraction("ACT/360")
        # The definitions, from the row's own prices.
        cf = row.conversion_factor()
        assert row.basis() == pytest.approx(row.spot_clean() - FUTURES_PRICE * cf, abs=1e-12)
        assert row.net_basis() == pytest.approx(row.forward_clean() - FUTURES_PRICE * cf, abs=1e-12)
    assert [r.key() for r in rows] == [k for k, _, _, _ in BASKET]
    assert a.ctd() == "US0000000003"
    # The typed twin: the index names the same row the label does, so a
    # cross-language check compares an integer rather than a string.
    assert rows[a.ctd_index()].key() == a.ctd()
    assert a.theoretical_price() == pytest.approx(109.348738780996, rel=1e-10)
    # Re-quoted at its theoretical price, the CTD's net basis is zero.
    fair = hlx.bonds.future_analysis(future(), market(), a.theoretical_price())
    for row in fair.rows():
        if row.key() == fair.ctd():
            assert abs(row.net_basis()) < 1e-12
        else:
            assert row.net_basis() > 0.0


def test_the_implied_repo_carries_the_coupon_to_delivery():
    """Only the August-coupon deliverable pays inside the window; a stated
    day count wins and rescales every rate by the basis ratio."""
    a = hlx.bonds.future_analysis(future(), market(), FUTURES_PRICE)
    assert [r.interim_coupons() for r in a.rows()] == pytest.approx([0.0, 0.0, 2.0], abs=1e-12)
    stated = hlx.bonds.future_analysis(
        hlx.products.bond_future(
            DELIVERY,
            [{"bond": deliverable(c, m), "conversion_factor": cf, "key": key} for key, cf, c, m in BASKET],
            repo_day_count="ACT/365.FIXED",
        ),
        market(),
        FUTURES_PRICE,
    )
    for on_365, on_360 in zip(stated.rows(), a.rows()):
        assert on_365.repo_day_count() == hlx.dates.DayCountFraction("ACT/365.FIXED")
        assert on_365.implied_repo() == pytest.approx(on_360.implied_repo() * 365 / 360, rel=1e-12)
    assert "ACT/365.FIXED" in repr(stated.rows()[0])


def test_the_handle_carries_its_terms():
    f = future()
    assert f.delivery() == DELIVERY
    assert f.keys() == [k for k, _, _, _ in BASKET]
    # An entry with no key names itself by its position.
    assert future(keyed=False).keys() == ["0", "1", "2"]


def test_the_carry_tier_reports_which_calibration_instrument_answered():
    """A repo curve under an entry's own key carries its forward and is
    named; a row with no key falls through to the currency calibration_instrument."""
    m = market().with_repo_curve("US0000000003", zero_curve(0.020))
    a = hlx.bonds.future_analysis(future(), m, FUTURES_PRICE)
    assert a.rows()[2].carry_tier().code() == "security"
    assert a.rows()[2].forward_clean() == pytest.approx(97.987008990070, rel=1e-9)
    # Implied repo reads only spot, invoice and the interim coupon: unchanged
    # by the carry.
    assert a.rows()[2].implied_repo() == pytest.approx(0.065098456898019, rel=1e-8)
    assert a.rows()[0].carry_tier() is None
    by_currency = market().with_repo_curve("USD", zero_curve(0.020))
    unkeyed = hlx.bonds.future_analysis(future(keyed=False), by_currency, FUTURES_PRICE)
    assert [r.carry_tier() for r in unkeyed.rows()] == [hlx.bonds.RepoTier.Currency] * 3


def test_the_cores_refusals_carry_through():
    bond = deliverable(0.03, D(2035, 5, 15))
    with pytest.raises(ValueError, match="empty"):
        hlx.products.bond_future(DELIVERY, [])
    with pytest.raises(ValueError, match="conversion factor"):
        hlx.products.bond_future(DELIVERY, [{"bond": bond, "conversion_factor": 0.0, "key": "US0000000001"}])
    with pytest.raises(ValueError, match="conversion factor"):
        hlx.products.bond_future(DELIVERY, [{"bond": bond, "conversion_factor": float("nan"), "key": "US0000000001"}])
    # A delivery on or before the valuation date is an analysis-time refusal.
    past = hlx.products.bond_future(D(2026, 6, 30), [{"bond": bond, "conversion_factor": 0.8123, "key": "US0000000001"}])
    with pytest.raises(ValueError):
        hlx.bonds.future_analysis(past, market(), FUTURES_PRICE)


# --- the bookable position ------------------------------------------------------


def test_a_future_books_and_reports_risk():
    """`bond_future_position` is an `Instrument`: it joins a book, values, and
    its risk reaches the report.

    `bond_future` is a handle and joins nothing — that split is deliberate, and
    this is the half that closes it.
    """
    m = market()
    a = hlx.bonds.future_analysis(future(), m, FUTURES_PRICE)
    model = a.theoretical_price()

    # Struck at the price its own basket implies, the position is worth nothing.
    at_model = hlx.products.bond_future_position(future(), contracts=10.0, contract_size=100_000.0, traded_price=model)
    book = hlx.Book().add("FUT-001", at_model, 1.0)
    assert on(book, m).npv() == pytest.approx(0.0, abs=1e-6)

    # A price point is worth contracts × contract_size / 100, undiscounted:
    # a margined future settles variation margin.
    cheap = hlx.products.bond_future_position(future(), contracts=10.0, contract_size=100_000.0, traded_price=model - 1.0)
    long_value = on(hlx.Book().add("FUT-002", cheap, 1.0), m).npv()
    assert long_value == pytest.approx(10.0 * 100_000.0 / 100.0, rel=1e-9)

    # And the sides mirror exactly.
    short = hlx.products.bond_future_position(future(), contracts=10.0, contract_size=100_000.0, traded_price=model - 1.0, position="short")
    assert on(hlx.Book().add("FUT-003", short, 1.0), m).npv() == pytest.approx(
        -long_value, rel=1e-12
    )


def test_a_booked_future_hedges_the_bonds_it_is_held_against():
    """A book of bonds hedged with a future reports the *hedged* risk.

    The futures position is bookable, so the hedge is part of the book and
    the report is not the unhedged number.
    The hedge is sized from the measured deltas rather than guessed: a test that
    only asserted the number *moved* would pass just as well for a future that
    added risk instead of removing it, which is the failure worth catching.
    """
    m = market()
    held = hlx.products.callable_bond(deliverable(0.030, D(2035, 5, 15)), [])
    bonds = hlx.Book().add("BOND-001", held, 100.0)

    def rate_delta(book: hlx.Book) -> float:
        return on(book, m).report(["delta:rate"])["value"][0]

    def with_hedge(contracts: float) -> hlx.Book:
        hedge = hlx.products.bond_future_position(
            future(), contracts=contracts, contract_size=100_000.0, traded_price=FUTURES_PRICE, position="short"
        )
        return hlx.Book().add("BOND-001", held, 100.0).add("FUT-001", hedge, 1.0)

    unhedged = rate_delta(bonds)
    assert unhedged != 0.0, "the bond carries rate risk"

    # The future's own delta, per contract — linear in `contracts`, so one
    # probe sizes the hedge exactly.
    per_contract = (rate_delta(with_hedge(1.0)) - unhedged) / 1.0
    assert per_contract != 0.0, "the future contributed nothing to the report"

    hedged = rate_delta(with_hedge(-unhedged / per_contract))
    assert abs(hedged) < abs(unhedged) * 1e-9, (
        f"the hedge left {hedged} against an unhedged {unhedged}"
    )


def test_the_existing_future_names_keep_their_behaviour():
    """`bond_future` stays a handle that joins no book, and
    `bond_future_analysis` stays passive over it — the position is an addition,
    not a replacement."""
    handle = future()
    assert isinstance(handle, hlx.products.BondFuture)
    with pytest.raises(TypeError):
        hlx.Book().add("NOT-A-TRADE", handle, 1.0)
    a = hlx.bonds.future_analysis(handle, market(), FUTURES_PRICE)
    assert a.ctd() == "US0000000003"
    assert a.theoretical_price() == pytest.approx(109.348738780996, rel=1e-12)


# --- the bond option's diagnostics ---------------------------------------------

OPT_VALUATION = D(2026, 1, 1)


def flat(zero: float) -> hlx.curves.DiscountCurve:
    dates = [D(2028, 1, 1), D(2033, 1, 1)]
    return hlx.curves.DiscountCurve(
        OPT_VALUATION,
        [(d, math.exp(-zero * (d - OPT_VALUATION).days / 365.0)) for d in dates],
    )


def bullet() -> hlx.Instrument:
    bond = hlx.products.fixed_rate_bond("USD", OPT_VALUATION, D(2031, 1, 1), coupon=0.05, frequency="Annual", day_count="30/360")
    return hlx.products.callable_bond(bond, [])


def option_market() -> hlx.MarketContext:
    vols = hlx.vols.RateVolSurface([0.5, 5.0], [1.0, 12.0], [[0.0080, 0.0080], [0.0080, 0.0080]])
    return hlx.MarketContext(OPT_VALUATION).with_discount("USD", flat(0.04)).with_bond_yield_vols("USD", vols)


def test_the_bond_option_explains_itself():
    m = option_market()
    call = hlx.products.bond_option(bullet(), D(2028, 1, 1), strike=98.0, kind="call")
    dg = call.diagnostics(m)
    # Two years out, Act/365F from valuation.
    assert dg.expiry_years == pytest.approx((D(2028, 1, 1) - OPT_VALUATION).days / 365.0)
    assert dg.yield_vol == pytest.approx(0.0080)
    # The bridge the engine crosses: an absolute price vol is sigma_y * D * F.
    assert dg.price_vol == pytest.approx(
        dg.yield_vol * dg.forward_duration * dg.forward_dirty, rel=1e-12
    )
    # A clean strike is dirty by its accrued at exercise settlement.
    assert dg.dirty_strike == pytest.approx(98.0 + dg.accrued_at_exercise, rel=1e-12)
    assert dg.forward_duration > 0.0
    # Reapplying Bachelier to the diagnostics reproduces the premium.
    sd = dg.price_vol * math.sqrt(dg.expiry_years)
    d1 = (dg.forward_dirty - dg.dirty_strike) / sd
    undiscounted = (dg.forward_dirty - dg.dirty_strike) * 0.5 * (
        1.0 + math.erf(d1 / math.sqrt(2.0))
    ) + sd * math.exp(-0.5 * d1 * d1) / math.sqrt(2.0 * math.pi)
    assert call.npv(m) == pytest.approx(undiscounted * flat(0.04).discount(D(2028, 1, 1)), rel=1e-9)


def test_diagnostics_refuse_what_they_cannot_decompose():
    hw = option_market().with_hull_white("USD", 0.03, 0.010)
    lattice = hlx.products.bond_option(bullet(), D(2028, 1, 1), strike=98.0, kind="call", engine="hull_white")
    with pytest.raises(hlx.PricingError):
        lattice.diagnostics(hw)
    with pytest.raises(ValueError, match="diagnostics takes .* not a CallableBond"):
        bullet().diagnostics(option_market())


def test_an_option_on_an_amortiser_is_struck_on_the_face_alive():
    """A price strike is per 100 of the face alive at exercise settlement and
    `dirty_strike` reports it per 100 of the original face, so a call less a
    put is the discounted forward less that strike."""
    bond = hlx.products.fixed_rate_bond(
        "USD", OPT_VALUATION, D(2031, 1, 1), coupon=0.05, frequency="Annual", day_count="30/360"
    ).with_amortisation([1.0, 0.8, 0.6, 0.4, 0.2])
    sinker = hlx.products.callable_bond(bond, [])
    expiry = D(2028, 7, 1)
    m = option_market()
    call = hlx.products.bond_option(sinker, expiry, strike=98.0, kind="call")
    put = hlx.products.bond_option(sinker, expiry, strike=98.0, kind="put")
    dg = call.diagnostics(m)
    assert dg.dirty_strike == pytest.approx(98.0 * 0.6 + dg.accrued_at_exercise, rel=1e-12)
    parity = (dg.forward_dirty - dg.dirty_strike) * flat(0.04).discount(expiry)  # face 100
    assert call.npv(m) - put.npv(m) == pytest.approx(parity, rel=1e-9)
    hw = m.with_hull_white("USD", 0.03, 0.010)
    lattice_call = hlx.products.bond_option(sinker, expiry, strike=98.0, kind="call", engine="hull_white")
    assert lattice_call.npv(hw) > 0.0


def test_a_bond_values_and_options_without_a_detour():
    """`FixedRateBond.npv` and `cashflow_records` read through the bond's own
    instrument, and `bond_option` takes the bond itself."""
    bond = hlx.products.fixed_rate_bond("USD", OPT_VALUATION, D(2031, 1, 1), coupon=0.05, frequency="Annual", day_count="30/360")
    m = option_market()
    assert bond.npv(m) == bullet().npv(m)
    assert bond.cashflow_records(m)["pv"] == bullet().cashflow_records(m)["pv"]
    on_bond = hlx.products.bond_option(bond, D(2028, 1, 1), strike=98.0, kind="call")
    on_instrument = hlx.products.bond_option(bond.instrument(), D(2028, 1, 1), strike=98.0, kind="call")
    assert on_bond.npv(m) == on_instrument.npv(m)
