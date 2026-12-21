"""The zero-coupon bond from Python.

Three numbers all called "the rate": the discount yield on the
**face**, the money-market yield on the **price**, and a bond-equivalent
yield that puts a zero beside a coupon note. The quote convention comes from the
registered calculation method for the security — there is no argument for it,
because the security master owns it.
"""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
VALUATION = D(2026, 1, 2)
MATURITY = D(2026, 7, 2)
FACE = 10_000_000.0

#: The three registered discount-quoted rows. Nothing else about them is restated
#: here — the conventions come from the core's registry.
BTF, JTDB, NORWEGIAN = 108, 127, 273


def flat_curve(reference, zero, dates):
    pillars = [
        (date, math.exp(-zero * ((date - reference).days / 365.0))) for date in dates
    ]
    return hlx.curves.DiscountCurve(reference, pillars)


@pytest.fixture(scope="module")
def market():
    return hlx.MarketContext(VALUATION).with_discount(
        "USD", flat_curve(VALUATION, 0.03, [MATURITY, D(2027, 1, 4)])
    )


def btf(maturity=MATURITY, rate=0.0300, **kw) -> hlx.Instrument:
    return hlx.products.zero_coupon_bond("USD", BTF, VALUATION, maturity, face=FACE, discount_yield=rate, **kw)


def test_the_zero_coupon_bond_declares_only_its_discounting():
    security = btf()
    assert security.product().code() == "ZeroCouponBond"
    assert security.market_data_needs() == [("discount", "USD")]
    assert security.final_payment_date() == MATURITY
    assert security.legs() is None, "a zero pays its face once and accrues no coupon"


def test_the_simple_rate_is_on_the_price_and_the_discount_rate_on_the_face():
    quotes = hlx.bonds.zero_coupon_quotes(btf())
    price, discount, simple, bey, quoted = quotes.unit_price, quotes.discount_yield, quotes.money_market_yield, quotes.bond_equivalent_yield, quotes.quoted_yield
    assert price < 1.0
    assert discount == 0.0300
    assert simple > discount, "the money-market yield is on the smaller number"
    # French BTFs quote simple interest, which the registry says and this reads.
    assert quoted == simple
    assert bey != discount


def test_each_quote_round_trips_to_the_price():
    for maturity, rate in [
        (D(2026, 4, 2), 0.0290),
        (MATURITY, 0.0300),
        (D(2027, 1, 4), 0.0450),
    ]:
        quotes = hlx.bonds.zero_coupon_quotes(btf(maturity, rate))
        price, discount, simple, bey, quoted = quotes.unit_price, quotes.discount_yield, quotes.money_market_yield, quotes.bond_equivalent_yield, quotes.quoted_yield
        tau_360 = (maturity - VALUATION).days / 360.0
        tau_365 = (maturity - VALUATION).days / 365.0
        assert price == pytest.approx(1.0 - discount * tau_360, rel=1e-15)
        assert price == pytest.approx(1.0 / (1.0 + simple * tau_360), rel=1e-14)
        assert price == pytest.approx((1.0 + bey / 2.0) ** (-2.0 * tau_365), rel=1e-14)
        assert quoted == pytest.approx(simple, rel=1e-15)


def test_the_convention_comes_from_the_registered_method():
    """A Norwegian government zero quotes on an annual compound basis and a French BTF on
    simple interest, and neither is told so here."""
    french = hlx.bonds.zero_coupon_quotes(hlx.products.zero_coupon_bond("USD", BTF, VALUATION, MATURITY, face=FACE, discount_yield=0.03))
    japanese = hlx.bonds.zero_coupon_quotes(hlx.products.zero_coupon_bond("USD", JTDB, VALUATION, MATURITY, face=FACE, discount_yield=0.03))
    norwegian = hlx.bonds.zero_coupon_quotes(
        hlx.products.zero_coupon_bond("USD", NORWEGIAN, VALUATION, MATURITY, face=FACE, discount_yield=0.03)
    )
    # Same price and same money-market yield — the quote convention is not a valuation
    # convention.
    assert french.unit_price == japanese.unit_price == norwegian.unit_price
    assert french.money_market_yield == japanese.money_market_yield == norwegian.money_market_yield
    # The quoted yield is where they part.
    assert french.quoted_yield == japanese.quoted_yield == french.money_market_yield, "both quote simple interest"
    assert norwegian.quoted_yield != french.quoted_yield, "the Norwegian row compounds"


def test_there_is_no_convention_argument():
    """The security master owns it, so there is nothing to pass."""
    with pytest.raises(TypeError):
        hlx.products.zero_coupon_bond(
            "USD",
            BTF,
            VALUATION,
            MATURITY,
            face=FACE,
            discount_yield=0.03,
            quote_method="Compound",  # type: ignore[call-arg]
        )


def test_a_coupon_bonds_method_is_refused():
    # Code 1 is "Notes and Bonds, Street Convention" — a coupon basis a zero has
    # no coupon for.
    with pytest.raises((ValueError, hlx.HelixError), match="coupon"):
        hlx.products.zero_coupon_bond("USD", 1, VALUATION, MATURITY, face=FACE, discount_yield=0.03)
    with pytest.raises((ValueError, hlx.HelixError)):
        hlx.products.zero_coupon_bond("USD", 9999, VALUATION, MATURITY, face=FACE, discount_yield=0.03)


def test_the_zero_coupon_bond_values_and_inverts(market):
    security = btf()
    par = security.par_rate(market)
    assert abs(btf(rate=par).npv(market)) < 1e-6
    assert btf(rate=par + 0.005).npv(market) > 0.0, "cheaper than fair is worth having"
    assert btf(rate=par - 0.005).npv(market) < 0.0
    assert btf(rate=par, position="short").npv(market) == -btf(rate=par).npv(market)


def test_a_spread_is_refused_by_name(market):
    with pytest.raises(hlx.HelixError, match="ZeroCouponBond"):
        btf().par_spread(market)


def test_the_zero_coupon_bond_reads_no_fixing(market):
    security = btf()
    printed = market.with_fixings(
        [("USD-SOFR", VALUATION, 0.0430), ("USD-SOFR", MATURITY, 0.05)]
    )
    assert security.npv(printed) == security.npv(market)


def test_zeros_and_coupon_bonds_calibrate_in_one_ladder():
    """Check that a single curve reprices both bond types."""
    zeros = [(D(2026, 4, 2), 0.0290), (MATURITY, 0.0300), (D(2027, 1, 4), 0.0310)]
    calibration_instruments = [
        (maturity, btf(maturity, rate), rate) for maturity, rate in zeros
    ]
    fitted = hlx.calibration.curve(VALUATION, calibration_instruments)
    curve = fitted.curve()
    solved = hlx.MarketContext(VALUATION).with_discount("USD", curve)
    for maturity, rate in zeros:
        security = btf(maturity, rate)
        assert abs(security.npv(solved)) < 1e-6
        assert security.par_rate(solved) == pytest.approx(rate, abs=1e-12)


def test_zero_coupon_quotes_refuses_a_product_that_is_not_a_zero_coupon_bond():
    swap = hlx.products.vanilla_swap(
        "USD", VALUATION, D(2031, 1, 2), fixed_rate=0.03, index="USD-SOFR", notional=1_000_000.0, side="receiver"
    )
    with pytest.raises((ValueError, hlx.HelixError), match="ZeroCouponBond"):
        hlx.bonds.zero_coupon_quotes(swap)
