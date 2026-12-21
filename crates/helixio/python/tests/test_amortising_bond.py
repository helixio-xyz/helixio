"""A fixed-rate bond with a notional profile, through the package.

`FixedRateBond.with_amortisation`, and the two
accessors that turn a per-100-of-original-face price into the market's
per-current-face quote.
"""

import datetime

import pytest

import helixio as hlx

ISSUE = datetime.date(2026, 1, 1)
MATURITY = datetime.date(2028, 1, 1)
PROFILE = [1.0, 0.75, 0.5, 0.25]


def bond() -> hlx.products.FixedRateBond:
    return hlx.products.fixed_rate_bond("USD", ISSUE, MATURITY, coupon=0.05, frequency="6M", day_count="30/360", face=1_000_000.0)


def test_an_amortiser_prices_and_quotes_per_current_face():
    amortiser = bond().with_amortisation(PROFILE)
    assert amortiser.is_amortising() and not bond().is_amortising()
    second_coupon = datetime.date(2027, 1, 1)
    # On the second coupon date the second repayment has happened, so half the
    # face is alive. Per 100 of the original face, at the coupon yield, par is
    # par of what is left: 50. Divided by the fraction alive, that is the
    # market's 100.
    dirty = amortiser.price(0.05, second_coupon, "dirty")
    assert abs(dirty - 50.0) < 1e-9
    assert amortiser.outstanding_fraction(second_coupon) == 0.5
    assert abs(dirty / amortiser.outstanding_fraction(second_coupon) - 100.0) < 1e-9
    assert amortiser.current_face(second_coupon) == 500_000.0
    assert abs(amortiser.yield_(dirty, second_coupon, "dirty") - 0.05) < 1e-12
    # The bullet is untouched by a profile of ones.
    assert bond().with_amortisation([1.0] * 4).price(0.05, second_coupon, "dirty") == bond().price(0.05, second_coupon, "dirty")


def test_a_rising_profile_is_refused():
    with pytest.raises(ValueError, match="rise"):
        bond().with_amortisation([1.0, 1.1, 0.5, 0.25])
    with pytest.raises(ValueError, match="per coupon period"):
        bond().with_amortisation([1.0, 0.5])


def test_the_converters_are_the_step_to_the_screen():
    amortiser = bond().with_amortisation(PROFILE)
    settle = datetime.date(2027, 4, 1)
    reported = amortiser.price(0.05, settle, "dirty")
    quoted = amortiser.per_current_face(reported, settle)
    assert quoted == pytest.approx(reported / 0.5, rel=1e-15)
    assert amortiser.per_original_face(quoted, settle) == pytest.approx(reported, rel=1e-15)
    # The yield is one number however the price is stated.
    assert amortiser.yield_(amortiser.per_original_face(quoted, settle), settle, "dirty") == pytest.approx(0.05, abs=1e-12)
    # A bullet's screen price is its reported price.
    assert bond().per_current_face(101.25, settle) == 101.25
    with pytest.raises(ValueError, match="outstanding"):
        amortiser.per_current_face(100.0, MATURITY)
    assert amortiser.per_original_face(100.0, MATURITY) == 0.0


def test_an_amortiser_calibration_instrument_is_quoted_per_current_face():
    """The calibration instrument takes the screen's number and buys the face that is alive."""
    amortiser = bond().with_amortisation(PROFILE)
    second_coupon = datetime.date(2027, 1, 1)
    calibration_instrument = hlx.calibration.bond_calibration_instrument(amortiser, 100.0, "dirty_price", second_coupon)
    assert calibration_instrument.quote() == 100.0
    as_yield = hlx.calibration.bond_calibration_instrument(amortiser, 0.05, "yield", second_coupon)
    assert as_yield.quote() == pytest.approx(100.0, abs=1e-9)
    as_clean = hlx.calibration.bond_calibration_instrument(amortiser, 100.0 - amortiser.per_current_face(amortiser.accrued(second_coupon), second_coupon), "clean_price", second_coupon)
    assert as_clean.quote() == pytest.approx(100.0, abs=1e-12)
    # Solved alone, the curve values the instrument at the quote times the
    # current face per 100 — half the original face here.
    calibration = hlx.calibration.curve(second_coupon, [calibration_instrument])
    market = hlx.MarketContext(second_coupon).with_discount("USD", calibration.curve())
    value = calibration_instrument.instrument().npv(market)
    assert value == pytest.approx(100.0 * amortiser.current_face(second_coupon) / 100.0, abs=1e-4)
    with pytest.raises(ValueError, match="outstanding"):
        hlx.calibration.bond_calibration_instrument(amortiser, 100.0, "dirty_price", MATURITY)


def test_an_amortising_note_pays_down_its_leg():
    """The floater carries the same profile as the bond: coupons on the
    fraction alive, principal at each drop, a profile of ones bit-identical."""
    from test_products_bonds import flat_curve

    face = 1_000_000.0
    args = ("EUR-EURIBOR-3M", datetime.date(2026, 1, 15), datetime.date(2031, 1, 15))
    terms = {"quoted_margin": 0.0025, "face": face}
    bullet = hlx.products.floating_rate_note(*args, **terms)
    periods = 20
    ones = hlx.products.floating_rate_note(*args, **terms, outstanding=[1.0] * periods)
    profile = [1.0 - 0.04 * k for k in range(periods)]
    amortiser = hlx.products.floating_rate_note(*args, **terms, outstanding=profile)
    valuation = datetime.date(2026, 1, 15)
    curve = flat_curve(valuation, 0.03, [datetime.date(2032, 1, 1)])
    market = (
        hlx.MarketContext(valuation)
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-3M", curve)
        .with_fixings([("EUR-EURIBOR-3M", datetime.date(2026, 1, 13), 0.030)])
    )
    assert ones.npv(market) == bullet.npv(market)
    value = amortiser.npv(market)
    assert 0.0 < value < bullet.npv(market)
    # A floater at zero margin on one curve is par of whatever is alive: the
    # amortiser's value is close to its face, as the bullet's is, to the
    # recorded accrual/compounding mismatch.
    flat = hlx.products.floating_rate_note(*args, quoted_margin=0.0, face=face, outstanding=profile)
    assert abs(flat.npv(market) - face) < 2e-3 * face
    with pytest.raises(ValueError, match="rise"):
        hlx.products.floating_rate_note(*args, **terms, outstanding=[1.0, 1.1] + [0.5] * 18)
    with pytest.raises(ValueError, match="per coupon period"):
        hlx.products.floating_rate_note(*args, **terms, outstanding=[1.0, 0.5])


def test_an_amortiser_is_callable_on_its_outstanding_face():
    """A sinking-fund callable prices on the lattice, its call price per 100 of
    the face alive on the call date: a call out of reach is the amortiser's own
    value, a certain call is worth less, and a profile of ones is the bullet."""
    import math

    reference = ISSUE
    pillars = [
        (d, math.exp(-0.045 * (d - reference).days / 365.0))
        for d in (datetime.date(2028, 1, 1), datetime.date(2040, 1, 1))
    ]
    m = (
        hlx.MarketContext(reference)
        .with_discount("USD", hlx.curves.DiscountCurve(reference, pillars))
        .with_hull_white("USD", 0.03, 0.01)
    )
    call = datetime.date(2027, 1, 1)
    amortiser = bond().with_amortisation(PROFILE)
    own = hlx.products.callable_bond(amortiser, []).npv(m)
    never = hlx.products.callable_bond(amortiser, [{"date": call, "price": 1.0e6, "kind": "call"}]).npv(m)
    assert never == pytest.approx(own, abs=1e-6)
    certain = hlx.products.callable_bond(amortiser, [{"date": call, "price": 50.0, "kind": "call"}]).npv(m)
    assert certain < own
    ones = bond().with_amortisation([1.0] * 4)
    assert hlx.products.callable_bond(ones, [{"date": call, "price": 100.0, "kind": "call"}]).npv(m) == hlx.products.callable_bond(
        bond(), [{"date": call, "price": 100.0, "kind": "call"}]
    ).npv(m)
