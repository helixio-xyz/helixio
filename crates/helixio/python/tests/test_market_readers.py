"""The market's readers refuse in the core, and Python forwards the refusal.

Each message below is the core's own `Display` text, asserted to the letter in
`crates/helixrs/tests/market_readers.rs` on the same keys: the binding composes
none of them, so the two surfaces cannot drift apart.
"""

import datetime

import pytest

import helixio as hlx

VAL = datetime.date(2026, 10, 5)
ACME = "ACME/SeniorUnSec/XR14/USD"


@pytest.mark.parametrize(
    ("read", "text"),
    [
        (lambda m: m.swaption_vols("USD"), "no swaption vol surface carried for USD; pin one with with_swaption_vols"),
        (lambda m: m.bond_yield_vols("USD"), "no bond yield vol surface carried for USD; pin one with with_bond_yield_vols"),
        (lambda m: m.cap_vols("USD"), "no cap vol surface carried for USD; pin one with with_cap_vols"),
        (lambda m: m.fx_vols("EUR", "USD"), "no FX vol surface carried for the pair EUR/USD; pin one with with_fx_vols"),
        (lambda m: m.credit_vols(ACME), f"no credit vol surface carried for {ACME}; pin one with with_credit_vols"),
        (lambda m: m.yoy_vols("UKRPI"), "no year-on-year inflation vol surface carried for UKRPI; pin one with with_yoy_vols"),
        (lambda m: m.cpi_vols("UKRPI"), "no zero-coupon CPI inflation vol surface carried for UKRPI; pin one with with_cpi_vols"),
    ],
)
def test_each_reader_raises_the_cores_text(read, text):
    with pytest.raises(hlx.PricingError) as caught:
        read(hlx.MarketContext(VAL))
    assert str(caught.value) == text


def test_absence_is_an_answer_for_try_fixing_and_a_refusal_for_fixing():
    printed, missing = datetime.date(2026, 10, 1), datetime.date(2026, 10, 2)
    market = hlx.MarketContext(VAL).with_fixings([("USD-SOFR", printed, 0.0412)])
    assert market.fixing("USD-SOFR", printed) == 0.0412
    assert market.try_fixing("USD-SOFR", printed) == 0.0412
    assert market.try_fixing("USD-SOFR", missing) is None
    with pytest.raises(hlx.HelixError, match="USD-SOFR"):
        market.fixing("USD-SOFR", missing)


def test_a_cross_discount_pin_refuses_a_curve_dated_off_the_as_of():
    stale = hlx.curves.DiscountCurve(datetime.date(2026, 10, 2), [(datetime.date(2030, 10, 2), 0.85)])
    with pytest.raises(ValueError, match="USD-CSA-EUR"):
        hlx.MarketContext(VAL).with_discount("USD", stale, collateral="EUR")
