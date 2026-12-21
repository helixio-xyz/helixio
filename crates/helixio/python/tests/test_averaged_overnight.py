"""The two overnight accumulations through the package.

An overnight leg turns a strip of daily prints into one coupon rate, and two
conventions do it: SOFR and ESTR compound the prints, Fed Funds and Prime
average them. Everything else about the leg is shared — the same strip, the
same calendar, the same fixings-first rule — so the accumulation is the whole
of the difference, and the difference is small enough that only a pinned test
sees it.

The averaged swap builds and prices from Python; an unserved
accumulation raises naming the spellings that are served.
"""

import datetime

import pytest

import helixio as hlx

from support import NOTIONAL

VALUATION = datetime.date(2026, 1, 2)
SPOT = datetime.date(2026, 1, 6)
TERMINATION = datetime.date(2031, 1, 6)
EFFR = "USD-EFFR"
# A steep-enough USD curve that the accumulation has something to bite on.
PILLARS = [
    (datetime.date(2028, 1, 4), 0.9200),
    (datetime.date(2031, 1, 2), 0.8000),
    (datetime.date(2036, 1, 2), 0.6300),
]


@pytest.fixture(scope="module")
def market() -> hlx.MarketContext:
    curve = hlx.curves.DiscountCurve(VALUATION, PILLARS)
    return hlx.MarketContext(VALUATION).with_discount("USD", curve).with_projection(EFFR, curve)


def swap(accrual_compounding=None) -> hlx.Instrument:
    return hlx.products.vanilla_swap(
        "USD",
        SPOT,
        TERMINATION,
        fixed_rate=0.0425,
        index=EFFR,
        notional=NOTIONAL,
        accrual_compounding=accrual_compounding,
        side="receiver",
    )


def test_averaging_yields_less_than_compounding(market):
    """Averaging a positive strip gives less than compounding it, every day, so
    the par fixed rate against an averaged leg must be lower. The direction is
    asserted, not merely the inequality: a wiring mistake that swapped the two
    branches would still produce 'a difference'."""
    par_averaged = swap("averaged").par_rate(market)
    par_compounded = swap("compounded").par_rate(market)

    assert par_averaged < par_compounded
    gap = par_compounded - par_averaged
    # Five years at ~4%: tens of basis points, not fractions of one.
    assert 1e-4 < gap < 1e-2, gap


def test_the_default_is_the_registered_template(market):
    """No accumulation named takes the index's registered template at its word,
    rather than guessing — and `USD-EFFR-OIS` compounds."""
    assert swap().par_rate(market) == swap("compounded").par_rate(market)


def test_the_spellings_the_market_uses_are_accepted(market):
    """`averaged` is the desk's word and `simple` is the vocabulary's; they are
    the same accrual and both parse. Case and separators are ignored, as
    everywhere else in the package."""
    reference = swap("averaged").par_rate(market)
    for spelling in ["Averaged", "average", "simple", "SIMPLE", "Simple"]:
        assert swap(spelling).par_rate(market) == reference, spelling


def test_an_unserved_accumulation_raises_naming_what_is_served():
    with pytest.raises(ValueError) as excinfo:
        swap("geometric-ish")
    message = str(excinfo.value)
    assert "compounded" in message
    assert "simple" in message


def test_continuous_accrual_is_refused_by_name():
    """The vocabulary carries three compoundings and an overnight leg admits
    two. The third parses and is then turned away, so the message can say why
    rather than merely listing spellings."""
    with pytest.raises(ValueError) as excinfo:
        swap("continuous")
    message = str(excinfo.value)
    assert "continuously" in message
    assert "averaged" in message


def test_a_term_index_refuses_an_accumulation():
    """A term coupon fixes once. There is no daily strip to accumulate, so
    naming one is a mistake worth reporting rather than ignoring."""
    with pytest.raises(ValueError) as excinfo:
        hlx.products.vanilla_swap(
            "EUR",
            SPOT,
            TERMINATION,
            fixed_rate=0.0270,
            index="EUR-EURIBOR-3M",
            notional=NOTIONAL,
            accrual_compounding="averaged",
            side="receiver",
        )
    assert "term index" in str(excinfo.value)
