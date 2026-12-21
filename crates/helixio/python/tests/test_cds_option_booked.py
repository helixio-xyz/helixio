"""A CDS option booked like any product: priced off the name's credit vol
surface, with its vega on the credit vol axis.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import on

D = datetime.date
V = D(2026, 5, 21)
EXPIRY = D(2026, 11, 20)


def _market(surface=None):
    pillars = [D(2032, 6, 20), D(2037, 6, 20)]
    curve = hlx.curves.DiscountCurve(V, [(p, math.exp(-0.03 * (p - V).days / 365)) for p in pillars])
    m = (
        hlx.MarketContext(V)
        .with_discount("USD", curve)
        .with_credit_curve("ACME/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(V, 0.02), 0.4)
    )
    return m.with_credit_vols("ACME/SeniorUnSec/XR14/USD", surface) if surface is not None else m


def _underlying():
    return hlx.products.credit_default_swap(EXPIRY, "ACME", "USD", "5Y", notional=1e7, coupon=0.01)


def test_the_booked_option_is_the_kernel_at_the_surfaces_vol():
    m = _market(hlx.vols.CreditVolSurface.flat(0.45))
    for kind in ("payer", "receiver"):
        option = hlx.products.credit_default_swap_option(_underlying(), EXPIRY, strike=0.011, side=kind)
        kernel = hlx.credit.cds_option_value(_underlying(), EXPIRY, strike=0.011, vol=0.45, side=kind, market=m).npv
        assert option.npv(m) == pytest.approx(kernel, rel=1e-12)
    assert ("credit_vol", "ACME/SeniorUnSec/XR14/USD") in option.market_data_needs()


def test_its_vega_is_on_the_credit_vol_axis_per_expiry():
    surface = hlx.vols.CreditVolSurface([(0.25, 0.40), (1.0, 0.50)])
    m = _market(surface)
    option = hlx.products.credit_default_swap_option(
        _underlying(), EXPIRY, strike=0.011, side="payer", style="front_end_protection"
    )
    book = hlx.Book().add("OPT", option, 1.0)
    assert "CREDIT_VEGA" in on(book, m).available_measures()["name"]
    ladder = on(book, m).report([hlx.risk.credit.CREDIT_VEGA_LADDER])
    assert ladder["label"] == ["credit vol ACME/SeniorUnSec/XR14/USD 0.25y", "credit vol ACME/SeniorUnSec/XR14/USD 1y"]
    assert all(v > 0 for v in ladder["value"])
    assert ladder["scale"] == ["volpt", "volpt"]


def test_mistakes_are_refused():
    with pytest.raises(ValueError, match="after the expiry"):
        hlx.products.credit_default_swap_option(_underlying(), D(2027, 1, 1), strike=0.01, side="payer")
    with pytest.raises(ValueError, match="positive"):
        hlx.vols.CreditVolSurface.flat(0.0)
    with pytest.raises(Exception, match="no credit vol surface carried for ACME"):
        hlx.products.credit_default_swap_option(_underlying(), EXPIRY, strike=0.01, side="payer").npv(_market())
    assert repr(hlx.vols.CreditVolSurface.flat(0.45)) == "CreditVolSurface(flat 0.45)"


def test_an_index_option_prices_with_its_exercise_price():
    m = _market(hlx.vols.CreditVolSurface.flat(0.45))
    at_coupon = {
        kind: hlx.products.credit_default_swap_option(
            _underlying(), EXPIRY, strike=0.01, side=kind, style=hlx.products.CdsOptionStyle.Index
        ).npv(m)
        for kind in ("payer", "receiver")
    }
    # Struck at the coupon: payer less receiver is the forward index value
    # plus the losses to expiry.
    t = (EXPIRY - V).days / 365
    losses = 1e7 * 0.6 * (1 - math.exp(-0.02 * t)) * math.exp(-0.03 * t)
    assert at_coupon["payer"] - at_coupon["receiver"] == pytest.approx(_underlying().npv(m) + losses, rel=1e-6)
    with pytest.raises(ValueError, match="CDS option style"):
        hlx.products.credit_default_swap_option(_underlying(), EXPIRY, strike=0.01, side="payer", style="american")


def test_a_price_strike_is_the_upfront_the_holder_pays():
    m = _market(hlx.vols.CreditVolSurface.flat(0.45))

    def payer(strike, strike_type):
        return hlx.products.credit_default_swap_option(
            _underlying(), EXPIRY, strike=strike, side="payer", style="index", strike_type=strike_type
        ).npv(m)

    # Struck at the coupon the upfront is nothing: par is the same option.
    at_par = payer(1.0, hlx.products.CdsStrikeType.Price)
    assert at_par == pytest.approx(payer(0.01, "spread"), rel=1e-9)
    assert payer(0.98, "price") < at_par < payer(1.02, "price")
    with pytest.raises(ValueError, match="price strike needs the index style"):
        hlx.products.credit_default_swap_option(_underlying(), EXPIRY, strike=1.0, side="payer", strike_type="price")
    with pytest.raises(ValueError, match="CDS option strike type"):
        payer(1.0, "yield")


def test_an_underlying_traded_today_can_protect_from_after_the_expiry():
    """`protection_start=` is a forward start: the option takes a
    contract traded today whose protection starts the day after the expiry,
    where the same contract protecting from trade is refused."""
    spot = hlx.products.credit_default_swap(V, "ACME", "USD", "5Y", notional=1e7, coupon=0.01)
    with pytest.raises(ValueError, match="after the expiry"):
        hlx.products.credit_default_swap_option(spot, EXPIRY, strike=0.01, side="payer")
    forward = hlx.products.credit_default_swap(
        V, "ACME", "USD", "5Y", notional=1e7, coupon=0.01, protection_start=EXPIRY + datetime.timedelta(days=1)
    )
    hlx.products.credit_default_swap_option(forward, EXPIRY, strike=0.01, side="payer")
    index = hlx.products.index_credit_default_swap(
        "CDX.NA.IG", V, 46, "5Y", notional=1e7, protection_start=EXPIRY + datetime.timedelta(days=1)
    )
    hlx.products.credit_default_swap_option(index, EXPIRY, strike=1.0, side="payer", style="index", strike_type="price")
    with pytest.raises(ValueError, match="before its maturity"):
        hlx.products.credit_default_swap(V, "ACME", "USD", "5Y", notional=1e7, coupon=0.01, protection_start=D(2040, 1, 1))
