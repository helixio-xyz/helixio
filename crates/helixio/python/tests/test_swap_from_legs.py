"""A swap assembled from two legs, from Python.

A leg built coupon by coupon books as one trade. The gate
is reproduction — a standard swap's own legs reassemble into a swap worth
exactly what it was — and past it, an amortising swap nobody's template
generates prices, reports and sits in a `Book` like any other.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve, on

D = datetime.date
VALUATION = D(2026, 1, 1)
DATES = [D(2027, 1, 1), D(2031, 1, 1), D(2036, 1, 1)]
INDEX = "EUR-EURIBOR-6M"


@pytest.fixture(scope="module")
def market():
    curve = flat_curve(VALUATION, 0.025, DATES)
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", curve)
        .with_projection(INDEX, curve)
    )


def standard() -> hlx.Instrument:
    return hlx.products.vanilla_swap(
        "EUR", D(2026, 7, 1), D(2031, 7, 1), fixed_rate=0.026, index=INDEX, notional=1_000_000.0, side="receiver"
    )


def amortising_legs(fixed_rate=lambda year: 0.026):
    """A five-year EUR swap whose notional falls by a fifth each year: annual
    fixed coupons paid, semi-annual EURIBOR coupons received, both on the same
    notional schedule."""
    fixed, floating = [], []
    for year in range(5):
        notional = 1_000_000.0 * (5 - year) / 5
        start, end = D(2026 + year, 7, 1), D(2027 + year, 7, 1)
        fixed.append(
            hlx.legs.fixed_rate_coupon(
                "EUR", start, end, end, notional=notional, fixed_rate=fixed_rate(year), day_count="30/360"
            )
        )
        middle = D(2027 + year, 1, 1)
        for s, e in [(start, middle), (middle, end)]:
            floating.append(
                hlx.legs.ibor_coupon("EUR", s, e, e, notional=notional, index=INDEX, day_count="ACT/360")
            )
    return (
        hlx.Leg(fixed, "pay", "EUR"),
        hlx.Leg(floating, "receive", "EUR"),
    )


# --- reproduction -------------------------------------------------------------


def test_a_standard_swaps_own_legs_are_the_same_swap(market):
    original = standard()
    fixed, floating = original.legs()
    rebuilt = hlx.products.swap_from_legs(fixed, floating)
    assert rebuilt.npv(market) == original.npv(market)
    assert rebuilt.par_rate(market) == original.par_rate(market)


# --- a swap no template builds ------------------------------------------------


def test_an_amortising_swap_books_as_the_sum_of_its_legs(market):
    fixed, floating = amortising_legs()
    swap = hlx.products.swap_from_legs(fixed, floating)
    assert swap.npv(market) == pytest.approx(
        fixed.npv(market) + floating.npv(market), rel=1e-12, abs=1e-6
    )
    book = hlx.Book().add("AMORT-1", swap, 1.0)
    assert on(book, market).npv() == pytest.approx(swap.npv(market), rel=1e-12, abs=1e-6)
    # Amortising is different money from the bullet swap on the same terms.
    assert abs(swap.npv(market) - standard().npv(market)) > 1.0


def test_a_stepped_swaps_par_rate_is_the_level_rate(market):
    stepped = hlx.products.swap_from_legs(
        *amortising_legs(lambda year: 0.02 + 0.002 * year)
    )
    par = stepped.par_rate(market)
    level = hlx.products.swap_from_legs(*amortising_legs(lambda year: par))
    assert level.npv(market) == pytest.approx(0.0, abs=1e-6)


# --- refusals -----------------------------------------------------------------


def test_legs_on_one_side_are_refused_naming_it():
    fixed, floating = amortising_legs()
    same_side = hlx.Leg(floating.coupons(), "pay", "EUR")
    with pytest.raises(ValueError, match="pay"):
        hlx.products.swap_from_legs(fixed, same_side)


def test_a_fixed_leg_carrying_a_floating_coupon_is_refused():
    fixed, floating = amortising_legs()
    with pytest.raises(ValueError, match=INDEX):
        hlx.products.swap_from_legs(hlx.Leg(floating.coupons(), "pay", "EUR"), floating)


def test_legs_on_two_discount_keys_are_refused():
    fixed, floating = amortising_legs()
    elsewhere = hlx.Leg(floating.coupons(), "receive", "USD")
    with pytest.raises(ValueError, match="collateralised once"):
        hlx.products.swap_from_legs(fixed, elsewhere)
