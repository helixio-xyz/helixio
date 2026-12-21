"""The shared markets and the helpers that value a book on them."""

import datetime
import math
import re

import helixio as hlx

# --- the rates market: a SOFR curve on four pillars ---------------------------

REFERENCE = datetime.date(2026, 1, 1)
PILLARS = [
    (datetime.date(2027, 1, 1), 0.9700),
    (datetime.date(2029, 1, 1), 0.9000),
    (datetime.date(2031, 1, 1), 0.8400),
    (datetime.date(2036, 1, 1), 0.7000),
]
IDX = "USD-SOFR"


def on(book: hlx.Book, market: hlx.MarketContext) -> hlx.Book:
    """A copy of `book` carrying `market` — attached to the copy, so a shared
    fixture book is never changed by a test valuing it."""
    priced = book.through(hlx.Lens.all())
    priced.attach_market(market)
    return priced


def risk_pair(book: hlx.Book, market: hlx.MarketContext):
    """`book`'s value and risk rows on `market`, from one frame."""
    frame = on(book, market).risk()
    return frame.npv(), frame.risk()


def flat_curve(reference: datetime.date, zero: float, dates) -> hlx.curves.DiscountCurve:
    """A flat continuously-compounded curve, ACT/365F, on the given pillars."""
    pillars = [
        (date, math.exp(-zero * (date - reference).days / 365.0)) for date in dates
    ]
    return hlx.curves.DiscountCurve(reference, pillars)


def two_pillar_curve(valuation: datetime.date, level: float) -> hlx.curves.DiscountCurve:
    return flat_curve(valuation, level, [datetime.date(2027, 3, 1), datetime.date(2033, 1, 1)])


def euribor_market(valuation: datetime.date) -> hlx.MarketContext:
    return (
        hlx.MarketContext(valuation)
        .with_discount("EUR", two_pillar_curve(valuation, 0.020))
        .with_projection("EUR-EURIBOR-6M", two_pillar_curve(valuation, 0.026))
    )


# --- the credit market: trade date 2026-05-21, flat 3% discount, 40% recovery ---

TRADE = datetime.date(2026, 5, 21)
NOTIONAL = 10_000_000.0


def credit_id(name: str) -> str:
    """A bare name spelled as the full credit identity the market is keyed by.

    An index family and series (``CDX.NA.IG.46``) is version 1 of that index;
    a bare entity (``ACME``) is its senior unsecured XR14 curve in USD; a full
    spelling passes through unchanged.
    """
    if "/" in name:
        return name
    if "." in name:
        return name if re.search(r"v\d+$", name) else f"{name}v1"
    return f"{name}/SeniorUnSec/XR14/USD"


def credit_market(entity: str, hazard: float, recovery: float | None = 0.40) -> hlx.MarketContext:
    discount = flat_curve(TRADE, 0.03, [datetime.date(2032, 6, 20), datetime.date(2037, 6, 20)])
    return (
        hlx.MarketContext(TRADE)
        .with_discount("USD", discount)
        .with_credit_curve(credit_id(entity), hlx.curves.SurvivalCurve.flat_hazard(TRADE, hazard), recovery)
    )
