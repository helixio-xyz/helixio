"""The rates linear family through the package, on curves the package
calibrated: the FRA strip, the STIR future, the zero-coupon swap and the
tenor basis swap at the figures the Rust tie-outs hold.

A rates product by template code; a template of the
wrong family is refused by name; a discount curve calibrates from calibration instruments.
"""

import datetime

import pytest

import helixio as hlx

from support import NOTIONAL

VALUATION = datetime.date(2026, 1, 2)
# T+2 on both calendars, and each swap's termination: spot + n years, stated
# unadjusted so the schedule measures back from the 6th and rolls 2036-01-06,
# a Sunday, to the 7th itself.
SPOT = datetime.date(2026, 1, 6)
TERMINATIONS = [
    datetime.date(2027, 1, 6),
    datetime.date(2028, 1, 6),
    datetime.date(2031, 1, 6),
    datetime.date(2036, 1, 6),
]
ESTR = [0.0230, 0.0245, 0.0262, 0.0280]
EURIBOR_3M = [0.0255, 0.0272, 0.0291, 0.0311]
EURIBOR_6M = [0.0268, 0.0285, 0.0304, 0.0324]
SOFR = [0.0412, 0.0425, 0.0448, 0.0471]


def ladder(
    currency: str, index: str, quotes
) -> list[tuple[datetime.date, hlx.Instrument, float]]:
    calibration_instruments = []
    for termination, quote in zip(TERMINATIONS, quotes):
        swap = hlx.products.vanilla_swap(currency, SPOT, termination, fixed_rate=quote, index=index, notional=NOTIONAL, side="receiver")
        calibration_instruments.append((swap.final_payment_date(), swap, quote))
    return calibration_instruments


@pytest.fixture(scope="module")
def eur_market() -> hlx.MarketContext:
    disc = hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-ESTR", ESTR)).curve()
    e3m = hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-EURIBOR-3M", EURIBOR_3M), discount=disc).curve()
    e6m = hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-EURIBOR-6M", EURIBOR_6M), discount=disc).curve()
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", disc)
        .with_projection("EUR-EURIBOR-3M", e3m)
        .with_projection("EUR-EURIBOR-6M", e6m)
    )


@pytest.fixture(scope="module")
def usd_market() -> hlx.MarketContext:
    sofr = hlx.calibration.curve(VALUATION, ladder("USD", "USD-SOFR", SOFR)).curve()
    return hlx.MarketContext(VALUATION).with_discount("USD", sofr).with_projection("USD-SOFR", sofr)


def test_the_fra_strip_reproduces(eur_market):
    for start, par, value in [
        (None, 0.02493326332824058, -5_190.219692247352),
        ("3M", 0.02493326332824058, -5_160.476343538884),
        ("6M", 0.024934124967087534, -5_185.09385552545),
        ("9M", 0.024934124967087534, -5_155.054301699466),
    ]:
        fra = hlx.templates.get("EUR-EURIBOR-3M-FRA").forward_rate_agreement(VALUATION, start, notional=NOTIONAL, struck_rate=0.0270, side="payer")
        assert fra.product().code() == "ForwardRateAgreement"
        assert abs(fra.par_rate(eur_market) - par) < 1e-12, start
        assert abs(fra.npv(eur_market) - value) < 1e-6, start
    receiver = hlx.templates.get("EUR-EURIBOR-3M-FRA").forward_rate_agreement(VALUATION, "6M", notional=NOTIONAL, struck_rate=0.0270, side="receiver"
    )
    assert receiver.npv(eur_market) == -fra_at("6M").npv(eur_market)


def fra_at(start: str | None) -> hlx.Instrument:
    return hlx.templates.get("EUR-EURIBOR-3M-FRA").forward_rate_agreement(VALUATION, start, notional=NOTIONAL, struck_rate=0.0270, side="payer")


def test_the_futures_position_reproduces(usd_market):
    future = hlx.templates.get("USD-SOFR-3M-FUT").rate_future(VALUATION, contracts=10.0, traded_price=95.94, position="short")
    assert future.product().code() == "RateFuture"
    assert abs(future.npv(usd_market) + 82.35075880875797) < 1e-6
    assert abs(future.par_rate(usd_market) - 0.04056705969647645) < 1e-12
    long = hlx.templates.get("USD-SOFR-3M-FUT").rate_future(VALUATION, contracts=10.0, traded_price=95.94)
    assert long.npv(usd_market) == -future.npv(usd_market)


def test_the_zero_coupon_swap_reproduces(eur_market):
    zcs = hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(VALUATION, "5Y", notional=NOTIONAL, fixed_rate=0.0290, side="payer")
    assert zcs.product().code() == "ZeroCouponSwap"
    assert abs(zcs.npv(eur_market) - 9_216.787702726642) < 1e-6
    assert abs(zcs.par_rate(eur_market) - 0.02918748921243952) < 1e-12
    receiver = hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(VALUATION, "5Y", notional=NOTIONAL, fixed_rate=0.0290, side="receiver"
    )
    assert receiver.npv(eur_market) == -zcs.npv(eur_market)


def test_the_basis_swap_reproduces(eur_market):
    """The template's spread leg is the *pinned* one — the 6M curve a basis
    ladder solves — so the package books 6M + spread against 3M. The fixture
    quotes 3s6s the other way round (spread on 3M); its zero-spread value is
    this one with the sign flipped, and its fair spread the negative of this
    one up to the two legs' annuities."""
    basis = hlx.templates.get("EUR-EURIBOR-6M-3M-BASIS").tenor_basis_swap(SPOT, datetime.date(2031, 1, 6), notional=NOTIONAL, spread=0.0
    )
    assert basis.product().code() == "TenorBasisSwap"
    needs = dict(basis.market_data_needs())
    assert needs["projection"] == "EUR-EURIBOR-6M" and needs["second_projection"] == "EUR-EURIBOR-3M"
    assert abs(basis.npv(eur_market) - 60_221.76015076763) < 1e-5
    fair = basis.par_spread(eur_market)
    assert abs(fair + 0.0012689113222153195) < 1e-5
    at_fair = hlx.templates.get("EUR-EURIBOR-6M-3M-BASIS").tenor_basis_swap(SPOT, datetime.date(2031, 1, 6), notional=NOTIONAL, spread=fair
    )
    assert abs(at_fair.npv(eur_market)) < 1e-6
    # Affine in the spread.
    lo, mid, hi = (
        hlx.templates.get("EUR-EURIBOR-6M-3M-BASIS").tenor_basis_swap(SPOT, datetime.date(2031, 1, 6), notional=NOTIONAL, spread=s
        ).npv(eur_market)
        for s in (0.0, 0.001, 0.002)
    )
    assert abs(hi - 2 * mid + lo) < 1e-6


def test_the_basis_swap_spread_moves_to_the_named_leg(eur_market):
    """`spread_leg` names the index that carries the spread and is received:
    the fixture's 3s6s convention, spread on 3M."""
    template = hlx.templates.get("EUR-EURIBOR-6M-3M-BASIS")
    end = datetime.date(2031, 1, 6)
    six = template.tenor_basis_swap(SPOT, end, notional=NOTIONAL, spread=0.0)
    three = template.tenor_basis_swap(SPOT, end, notional=NOTIONAL, spread=0.0, spread_leg="EUR-EURIBOR-3M")
    assert abs(three.npv(eur_market) + six.npv(eur_market)) < 1e-6
    assert dict(three.market_data_needs())["projection"] == "EUR-EURIBOR-3M"
    spread = template.tenor_basis_swap(SPOT, end, notional=NOTIONAL, spread=0.001, spread_leg="EUR-EURIBOR-3M")
    assert spread.npv(eur_market) > three.npv(eur_market)
    with pytest.raises(ValueError, match="EUR-EURIBOR-6M or EUR-EURIBOR-3M"):
        template.tenor_basis_swap(SPOT, end, notional=NOTIONAL, spread=0.0, spread_leg="USD-SOFR")


def test_a_template_of_the_wrong_family_is_refused_by_name():
    with pytest.raises(ValueError, match="FRA template, not a rate future"):
        hlx.templates.get("EUR-EURIBOR-3M-FRA").rate_future(VALUATION, contracts=1.0, traded_price=96.0)
    with pytest.raises(ValueError, match="not a registered template"):
        hlx.templates.get("EUR-NOTHING-ZCS").zero_coupon_swap(VALUATION, "5Y", notional=NOTIONAL, fixed_rate=0.03, side="payer")
    with pytest.raises(ValueError, match="period"):
        hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(VALUATION, "five years", notional=NOTIONAL, fixed_rate=0.03, side="payer")


def test_a_missing_projection_is_the_seams_refusal():
    no_6m = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-ESTR", ESTR)).curve())
        .with_projection(
            "EUR-EURIBOR-3M",
            hlx.calibration.curve(
                VALUATION,
                ladder("EUR", "EUR-EURIBOR-3M", EURIBOR_3M), discount=hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-ESTR", ESTR)).curve()).curve(),
        )
    )
    basis = hlx.templates.get("EUR-EURIBOR-6M-3M-BASIS").tenor_basis_swap(SPOT, datetime.date(2031, 1, 6), notional=NOTIONAL, spread=0.0
    )
    with pytest.raises(hlx.PricingError, match="EUR-EURIBOR-6M"):
        basis.npv(no_6m)
