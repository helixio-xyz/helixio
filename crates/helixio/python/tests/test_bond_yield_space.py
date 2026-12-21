"""Yield space and the spread measures, through the package.

A bond is quoted in yield space, so the package quotes one as well as pricing
it. These check that every measure is reachable, that the
conventions dispatch, and that a solve which finds nothing raises rather than
handing back a NaN.
"""

import datetime
import math

import pytest

import helixio as hlx

REFERENCE = datetime.date(2026, 1, 1)


@pytest.fixture(scope="module")
def bond() -> hlx.products.FixedRateBond:
    return hlx.products.fixed_rate_bond(
        "USD", REFERENCE, datetime.date(2031, 1, 1), coupon=0.05, frequency="6M", day_count="30/360", face=100.0
    )


# --- the basis --------------------------------------------------------------


def test_the_quoting_basis_is_a_named_convention(bond):
    """A caller states a convention by name, not by assembling a frequency and
    a compounding by hand."""
    y = 0.045
    annual = bond.price(y, REFERENCE, "dirty", "annual")
    semi = bond.price(y, REFERENCE, "dirty", "semiannual")
    assert annual != semi

    # The bond pays semiannually, so its own basis is the semiannual one.
    assert bond.price(y, REFERENCE, "dirty", "default") == semi

    # A street convention fixes the frequency regardless of what the bond pays.
    assert bond.price(y, REFERENCE, "dirty", "ust") == semi
    assert bond.price(y, REFERENCE, "dirty", "bund") == annual


def test_an_unknown_convention_names_the_accepted_spellings(bond):
    with pytest.raises(ValueError) as excinfo:
        bond.yield_(97.0, REFERENCE, "dirty", "no-such-basis")
    message = str(excinfo.value)
    assert "no-such-basis" in message
    # The set is advertised in its canonical CamelCase with the aliases beside;
    # the parser folds case, so the check does too.
    for spelling in ("default", "ust", "annual", "continuous", "simple", "ise", "jgb"):
        assert spelling in message.lower()


def test_price_and_yield_invert(bond):
    for basis in ("default", "annual", "semiannual", "continuous", "simple", "ust"):
        dirty = bond.price(0.047, REFERENCE, "dirty", basis)
        back = bond.yield_(dirty, REFERENCE, "dirty", basis)
        assert back == pytest.approx(0.047, abs=1e-10), basis


# --- the risk readings ------------------------------------------------------


def test_the_bond_reads_its_risk(bond):
    y = 0.047
    md = bond.modified_duration(y, REFERENCE)
    mac = bond.macaulay_duration(y, REFERENCE)
    cx = bond.convexity(y, REFERENCE)
    dv = bond.dv01(y, REFERENCE)

    assert 4.0 < md < 4.6
    # Macaulay exceeds modified under periodic compounding, by exactly the
    # textbook factor.
    assert mac == pytest.approx(md * (1.0 + y / 2.0), abs=1e-9)
    assert cx > 0.0
    assert dv == pytest.approx(md * bond.price(y, REFERENCE, "dirty") / 10_000.0, rel=1e-9)


def test_macaulay_is_defined_where_the_textbook_conversion_is_not(bond):
    """Simple interest has no compounding factor to convert through, and the
    measure is still there."""
    mac = bond.macaulay_duration(0.047, REFERENCE, "simple")
    assert math.isfinite(mac)
    assert 0.0 < mac < 5.0


def test_money_readings_scale_by_face():
    small = hlx.products.fixed_rate_bond(
        "USD", REFERENCE, datetime.date(2031, 1, 1), coupon=0.05, frequency="6M", day_count="30/360", face=100.0
    )
    large = hlx.products.fixed_rate_bond(
        "USD", REFERENCE, datetime.date(2031, 1, 1), coupon=0.05, frequency="6M", day_count="30/360", face=10_000_000.0
    )
    y = 0.047
    assert large.money_dv01(y, REFERENCE) == pytest.approx(
        small.dv01(y, REFERENCE) * 100_000.0, rel=1e-12
    )


# --- the quote conventions that are not the pricing body --------------------


def test_the_japanese_simple_yield_inverts_exactly(bond):
    settle = datetime.date(2027, 6, 30)
    for clean in (92.0, 100.0, 107.5):
        y = bond.yield_(clean, settle, "clean", "jgb")
        assert bond.price(y, settle, "clean", "jgb") == pytest.approx(clean, abs=1e-12)


def test_the_japanese_simple_yield_at_par_is_the_coupon(bond):
    y = bond.yield_(100.0, datetime.date(2028, 1, 1), "clean", "jgb")
    assert y == pytest.approx(bond.coupon(), abs=1e-14)


def test_the_ise_convention_inverts_in_both_periods(bond):
    for settle in (datetime.date(2028, 3, 10), datetime.date(2030, 9, 20)):
        y = bond.yield_(98.5, settle, "clean", "ise")
        assert bond.price(y, settle, "clean", "ise") == pytest.approx(98.5, abs=1e-9)


def test_the_quote_conventions_are_distinct(bond):
    settle = datetime.date(2028, 3, 10)
    quotes = {
        name: bond.yield_(97.5, settle, "clean", name)
        for name in ("default", "simple", "jgb")
    }
    assert all(math.isfinite(v) for v in quotes.values())
    assert len(set(round(v, 9) for v in quotes.values())) == len(quotes)


# --- the spread measures ----------------------------------------------------


@pytest.fixture(scope="module")
def flat_market() -> hlx.MarketContext:
    pillars = [
        (datetime.date(2028, 1, 1), math.exp(-0.04 * 2.0)),
        (datetime.date(2036, 1, 1), math.exp(-0.04 * 10.0)),
    ]
    return hlx.MarketContext(REFERENCE).with_discount("USD", hlx.curves.DiscountCurve(REFERENCE, pillars))


def test_solving_a_z_spread_and_pinning_it_are_inverses(bond, flat_market):
    """The property that gives a z-spread a referent."""
    quote = 96.5
    s = hlx.bonds.z_spread(bond, flat_market, quote, "dirty")
    assert math.isfinite(s)

    pinned = flat_market.with_security_spread("TEST", hlx.curves.SpreadCurve.flat(REFERENCE, s))
    # Read back through that key, the bond is exactly on the curve: no spread
    # is left to find.
    assert hlx.bonds.z_spread(bond, pinned, quote, "dirty", "TEST") == pytest.approx(0.0, abs=1e-9)


def test_a_cheaper_bond_trades_wider(bond, flat_market):
    cheap = hlx.bonds.z_spread(bond, flat_market, 92.0, "dirty")
    rich = hlx.bonds.z_spread(bond, flat_market, 106.0, "dirty")
    assert cheap > rich


def test_the_pin_is_not_seen_without_its_key(bond, flat_market):
    """A spread reaches the discounting only through the key the caller names —
    pinning one and not asking for it changes nothing."""
    quote = 96.5
    plain = hlx.bonds.z_spread(bond, flat_market, quote, "dirty")
    pinned = flat_market.with_security_spread("TEST", hlx.curves.SpreadCurve.flat(REFERENCE, plain))
    assert hlx.bonds.z_spread(bond, pinned, quote, "dirty") == pytest.approx(plain, abs=1e-12)


def test_the_clean_entry_point_only_adds_accrued(bond, flat_market):
    settle = REFERENCE
    clean = 96.5
    assert hlx.bonds.z_spread(bond, flat_market, clean, "clean") == pytest.approx(
        hlx.bonds.z_spread(bond, flat_market, clean + bond.accrued(settle), "dirty"), abs=1e-12
    )


def test_g_and_i_spread_are_one_kernel(bond):
    """The two measures differ by the reference curve, not the arithmetic."""
    pillars = [
        (datetime.date(2028, 1, 1), math.exp(-0.04 * 2.0)),
        (datetime.date(2036, 1, 1), math.exp(-0.04 * 10.0)),
    ]
    reference = hlx.curves.DiscountCurve(REFERENCE, pillars)
    spread = hlx.bonds.spread_over_curve(bond, reference, 96.5, REFERENCE)
    assert math.isfinite(spread)
    # Cheap to a 4% curve: a 5% coupon at 96.5 yields well above 4%.
    assert spread > 0.0


def test_an_unreachable_price_raises(bond, flat_market):
    """No NaN may escape into a quote. A price of 1 per 100 is reachable since
    the bracket was widened; one of 0.001 is not."""
    with pytest.raises(hlx.PricingError):
        hlx.bonds.z_spread(bond, flat_market, 0.001, "dirty")


# --- the moments, and the kernels behind the measures -----------------------


def test_the_yield_moments_are_the_readings_the_measures_take(bond):
    y = 0.045
    m = bond.yield_moments(y, REFERENCE)
    assert m.dirty_price == bond.price(y, REFERENCE, "dirty")
    assert m.modified_duration() == bond.modified_duration(y, REFERENCE)
    assert m.convexity() == bond.convexity(y, REFERENCE)
    assert m.dv01() == bond.dv01(y, REFERENCE)
    assert m.money_dv01(bond.face()) == bond.money_dv01(y, REFERENCE)
    assert m.money_duration(bond.face()) == bond.money_duration(y, REFERENCE)
    assert m.first < 0.0 < m.second
    assert m.yield_sensitivity() == pytest.approx(1.0 / m.first, rel=1e-15)
    assert "YieldMoments" in repr(m)


def test_the_pv_weighted_time_is_the_macaulay_mechanism():
    # One flow: its own time, whatever the yield or basis.
    for basis in ("annual", "continuous", "simple"):
        assert hlx.bonds.pv_weighted_time([(3.0, 100.0)], 0.05, basis) == pytest.approx(3.0, rel=1e-12)
    # Two flows under continuous compounding: the PV-weighted mean by hand.
    flows = [(1.0, 5.0), (2.0, 105.0)]
    y = 0.04
    pvs = [a * math.exp(-y * t) for t, a in flows]
    expected = sum(t * pv for (t, _), pv in zip(flows, pvs)) / sum(pvs)
    assert hlx.bonds.pv_weighted_time(flows, y, "continuous") == pytest.approx(expected, rel=1e-12)
    with pytest.raises(ValueError):
        hlx.bonds.pv_weighted_time(flows, y, "nonesuch")


def test_the_curve_yield_is_the_zero_rate_on_the_named_basis():
    dates = [datetime.date(2028, 1, 1), datetime.date(2036, 1, 1)]
    dfs = [(d, math.exp(-0.04 * (d - REFERENCE).days / 365.0)) for d in dates]
    curve = hlx.curves.DiscountCurve(REFERENCE, dfs)
    at = datetime.date(2031, 1, 1)
    assert hlx.curves.yield_at(curve, at, "continuous") == pytest.approx(0.04, abs=1e-9)
    assert hlx.curves.yield_at(curve, at, "annual") == pytest.approx(math.exp(0.04) - 1.0, abs=1e-9)
    assert hlx.curves.yield_at(curve, REFERENCE, "annual") == 0.0


def test_the_risky_value_is_the_survival_weighted_sum_plus_recovery():
    dates = [datetime.date(2028, 1, 1), datetime.date(2036, 1, 1)]
    curve = hlx.curves.DiscountCurve(REFERENCE, [(d, math.exp(-0.04 * (d - REFERENCE).days / 365.0)) for d in dates])
    flows = [(datetime.date(2027, 1, 1), 5.0), (datetime.date(2028, 1, 1), 105.0)]
    maturity = flows[-1][0]
    certain = hlx.curves.SurvivalCurve.flat_hazard(REFERENCE, 0.0)
    risky = hlx.curves.SurvivalCurve.flat_hazard(REFERENCE, 0.03)
    riskless = sum(a * curve.discount(d) for d, a in flows)
    assert hlx.credit.risky_value(flows, 100.0, maturity, curve, certain, 0.4, REFERENCE) == pytest.approx(riskless, rel=1e-12)
    no_recovery = hlx.credit.risky_value(flows, 100.0, maturity, curve, risky, 0.0, REFERENCE)
    assert no_recovery == pytest.approx(sum(a * curve.discount(d) * risky.survival(d) for d, a in flows), rel=1e-12)
    with_recovery = hlx.credit.risky_value(flows, 100.0, maturity, curve, risky, 0.4, REFERENCE)
    assert no_recovery < with_recovery < riskless


# --- the two quote axes -----------------------------------------------------
#
# The price basis and the yield convention are arguments, not parts of a
# member's name, so no member returns a dirty price while saying only "price".
# These check the properties that justifies.


def test_the_bare_price_is_the_clean_price(bond):
    """`basis` defaults to clean — what a market means by a bond's price — and
    the dirty figure differs from it by exactly the accrued interest."""
    settle = datetime.date(2028, 4, 10)
    accrued = bond.accrued(settle)
    assert accrued > 0.0, "the fixture should settle mid-period"

    bare = bond.price(0.047, settle)
    clean = bond.price(0.047, settle, "clean")
    dirty = bond.price(0.047, settle, "dirty")

    assert bare == clean, "the unnamed basis is clean, not dirty"
    assert dirty - clean == pytest.approx(accrued, abs=1e-12)


def test_the_round_trip_is_exact_on_either_basis(bond):
    """Reading a quote back under the basis it was taken on returns the yield
    that produced it, whichever basis that was."""
    settle = datetime.date(2028, 4, 10)
    for basis in ("clean", "dirty"):
        quote = bond.price(0.047, settle, basis)
        assert bond.yield_(quote, settle, basis) == pytest.approx(0.047, abs=1e-9)


def test_every_convention_serves_both_bases(bond):
    """The two axes are independent: no pairing is refused, including the two
    conventions that are not the ordinary pricing body."""
    settle = datetime.date(2028, 4, 10)
    accrued = bond.accrued(settle)
    for convention in ("default", "ust", "annual", "ise", "jgb"):
        clean = bond.price(0.047, settle, "clean", convention)
        dirty = bond.price(0.047, settle, "dirty", convention)
        assert dirty - clean == pytest.approx(accrued, abs=1e-12), convention
        assert bond.yield_(clean, settle, "clean", convention) == pytest.approx(
            bond.yield_(dirty, settle, "dirty", convention), abs=1e-9
        ), convention


def test_an_unknown_basis_names_the_accepted_spellings(bond):
    with pytest.raises((ValueError, hlx.HelixError)) as excinfo:
        bond.price(0.047, REFERENCE, "ex-accrued")
    message = str(excinfo.value)
    assert "clean" in message and "dirty" in message
