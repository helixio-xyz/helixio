"""A missing-curve refusal says what the market holds.

One core constructor words the refusal, so a valuation and
`MarketContext.curve` say the same thing — and a market missing only one kind
of curve does not read as an empty one.
"""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
R = D(2026, 1, 2)


def _curve() -> hlx.curves.DiscountCurve:
    return hlx.curves.DiscountCurve(R, [(D(2031, 1, 2), math.exp(-0.03 * 5))])


def test_a_missing_projection_names_the_discount_curve_held():
    m = hlx.MarketContext(R).with_discount("USD", _curve())
    swap = hlx.products.vanilla_swap("USD", R, D(2031, 1, 2), fixed_rate=0.03, index="USD-SOFR", notional=1e6, side="receiver")
    with pytest.raises(hlx.PricingError) as valuation:
        swap.npv(m)
    with pytest.raises(hlx.PricingError) as lookup:
        m.curve("projection(USD-SOFR)")
    for message in (str(valuation.value), str(lookup.value)):
        assert "projection(USD-SOFR)" in message, message
        assert "holds no curve of that kind" in message, message
        assert "discount(USD)" in message, message
    # The lookup's refusal is the core's own text, word for word.
    assert str(lookup.value).startswith("no curve resolved under the key projection(USD-SOFR)")


def test_an_empty_market_says_so():
    with pytest.raises(hlx.PricingError, match="holds no curve at all"):
        hlx.MarketContext(R).curve("discount(USD)")


def test_a_credit_lookup_names_the_rate_curves_held():
    m = hlx.MarketContext(R).with_discount("USD", _curve())
    with pytest.raises(hlx.PricingError) as caught:
        m.credit_curve("ACME/SeniorUnSec/XR14/USD")
    message = str(caught.value)
    assert "credit(ACME/SeniorUnSec/XR14/USD)" in message and "discount(USD)" in message, message
