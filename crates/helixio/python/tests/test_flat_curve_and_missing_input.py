"""A flat discount curve in one call, and a missing market input that names
what the instrument needed.
"""

import datetime
import math

import pytest

import helixio as hlx
from helixio.curves import DiscountCurve

from support import flat_curve

D = datetime.date
V = D(2026, 1, 1)


def test_the_flat_curve_equals_the_hand_built_one():
    dates = [D(2026, 7, 1), D(2027, 1, 1), D(2031, 1, 1), D(2046, 1, 1)]
    flat = DiscountCurve.flat(V, 0.04)
    by_hand = flat_curve(V, 0.04, dates)
    for d in dates:
        assert abs(flat.discount(d) - by_hand.discount(d)) < 1e-15
        assert abs(flat.discount(d) - math.exp(-0.04 * (d - V).days / 365.0)) < 1e-15
    # declared data, like SpreadCurve.flat: no free parameter, so no risk row
    assert flat.parameter_count() == 0
    assert flat.rate_day_count().code() == "ACT/365.FIXED"
    assert repr(flat) == "DiscountCurve(2026-01-01, flat 0.04, ACT/365.FIXED)"
    # another day count measures t differently
    on_360 = DiscountCurve.flat(V, 0.04, "ACT/360")
    assert on_360.discount(D(2027, 1, 1)) == pytest.approx(math.exp(-0.04 * 365 / 360), abs=1e-15)
    assert on_360.discount(D(2027, 1, 1)) != flat.discount(D(2027, 1, 1))
    # it binds and prices like any curve
    m = hlx.MarketContext(V).with_discount("USD", flat).with_projection("USD-SOFR", flat)
    swap = hlx.products.vanilla_swap("USD", V, D(2031, 1, 1), fixed_rate=0.04, index="USD-SOFR", notional=1e7, side="receiver")
    assert abs(swap.par_rate(m) - 0.04) < 1e-3
    # a curve that cannot be built is the curve's own refusal, as for the pillar constructor
    with pytest.raises(ValueError, match="finite"):
        DiscountCurve.flat(V, float("nan"))


def test_a_missing_input_names_what_the_instrument_needs():
    only_discount = hlx.MarketContext(V).with_discount("USD", DiscountCurve.flat(V, 0.04))
    swap = hlx.products.vanilla_swap("USD", V, D(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver")
    with pytest.raises(hlx.PricingError) as e:
        swap.npv(only_discount)
    message = str(e.value)
    # the core's own text, whole: the key, what the market holds, and what
    # the valuation needs — the same words a Rust caller reads
    assert message.startswith("no curve resolved under the key projection(USD-SOFR)")
    assert "the market holds" in message
    assert message.endswith("the valuation needs discount(USD), projection(USD-SOFR)")
    for reading in (swap.par_rate, swap.cashflow_records):
        with pytest.raises(hlx.PricingError, match="needs discount\\(USD\\), projection\\(USD-SOFR\\)"):
            reading(only_discount)
    # a market built from the needs prices
    curve = DiscountCurve.flat(V, 0.04)
    complete = only_discount
    for kind, key in swap.market_data_needs():
        complete = complete.with_projection(key, curve) if kind == "projection" else complete
    assert isinstance(swap.npv(complete), float)
    # a refusal that is not a missing curve carries no needs
    with pytest.raises(ValueError) as bad:
        hlx.MarketContext(D(2026, 1, 2)).with_discount("USD", curve)
    assert "needs" not in str(bad.value)

