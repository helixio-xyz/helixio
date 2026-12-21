"""The cross-currency swap through the package, on its registry template:
the no-basis identity, affinity and par, the mirror, the MTM flag, the
foreign-discount need round-tripping into `with_discount(..., collateral=)`, and the
shapes the core refuses.

The cross-currency swap on its template; a
foreign-discount need round-trips into a pin.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

VALUATION = datetime.date(2026, 1, 1)
DATES = [datetime.date(2028, 1, 1), datetime.date(2033, 1, 1)]
EFFECTIVE, TERMINATION = datetime.date(2026, 1, 6), datetime.date(2030, 6, 6)
EUR_NOTIONAL = 90_000_000.0
FX_RATE = 1.0 / 0.9  # USD per EUR
TEMPLATE = "EUR-USD-ESTR-SOFR-BASIS"


def market(usd_disc, usd_proj, eur_disc, eur_proj) -> hlx.MarketContext:
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, usd_disc, DATES))
        .with_discount("EUR", flat_curve(VALUATION, eur_disc, DATES), collateral="USD")
        .with_projection("USD-SOFR", flat_curve(VALUATION, usd_proj, DATES))
        .with_projection("EUR-ESTR", flat_curve(VALUATION, eur_proj, DATES))
        .with_fx_rates([("EUR", "USD", FX_RATE)])
    )


def swap(spread: float, **kwargs) -> hlx.Instrument:
    return hlx.templates.get(TEMPLATE).cross_currency_swap(EFFECTIVE, TERMINATION, notional=EUR_NOTIONAL, fx_rate=FX_RATE, spread=spread, **kwargs
    )


def test_the_declaration_round_trips_into_the_pins():
    s = swap(0.0)
    assert s.product().code() == "CrossCurrencySwap"
    needs = dict(s.market_data_needs())
    assert needs == {
        "discount": "USD",
        "foreign_discount": "EUR-CSA-USD",
        "projection": "USD-SOFR",
        "second_projection": "EUR-ESTR",
    }
    assert s.final_payment_date() >= TERMINATION
    # Pinned under the currency alone, the foreign leg does not resolve.
    wrong_key = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, 0.04, DATES))
        .with_discount("EUR", flat_curve(VALUATION, 0.025, DATES))
        .with_projection("USD-SOFR", flat_curve(VALUATION, 0.04, DATES))
        .with_projection("EUR-ESTR", flat_curve(VALUATION, 0.025, DATES))
        .with_fx_rates([("EUR", "USD", FX_RATE)])
    )
    with pytest.raises(hlx.PricingError, match="EUR-CSA-USD"):
        s.npv(wrong_key)


def test_without_a_basis_the_swap_is_worthless_up_to_the_payment_lag():
    """The template legs pay two business days after accrual, so each side is
    par up to the lag's carry — far below one basis point of spread."""
    for usd_z, eur_z in [(0.04, 0.025), (0.01, 0.06)]:
        m = market(usd_z, usd_z, eur_z, eur_z)
        value = swap(0.0).npv(m)
        # Each coupon discounted two business days (≤ four calendar days) late.
        z = max(usd_z, eur_z)
        assert abs(value) < 1e8 * z * z * (4 / 365) * 4.5
        assert abs(value) < abs(swap(0.0001).npv(m) - value)


def test_affine_in_the_spread_and_worthless_at_par():
    m = market(0.04, 0.04, 0.025, 0.028)
    lo, mid, hi = (swap(s).npv(m) for s in (-0.003, -0.0015, 0.0))
    assert abs(hi - 2 * mid + lo) < 1e-6
    assert hi > mid > lo
    fair = swap(0.0).par_spread(m)
    assert fair < 0.0
    assert abs(swap(fair).npv(m)) < 1e-6 * 1e8


def test_paying_the_quoted_leg_is_the_mirror_in_the_same_currency():
    m = market(0.04, 0.04, 0.025, 0.028)
    receiving, paying = swap(-0.0015), swap(-0.0015, direction="pay")
    # Both value in the quoted leg's currency, whichever side is paid.
    assert receiving.npv_currency() == paying.npv_currency() == "EUR"
    assert abs(receiving.npv(m) + paying.npv(m)) < 1e-10 * EUR_NOTIONAL


def test_the_value_by_leg_sums_to_the_value_in_each_currency():
    m = market(0.04, 0.04, 0.025, 0.028)
    s = swap(-0.0015)  # the template's USD leg resets to the forward
    rows = s.leg_npvs(m, "USD")
    assert list(rows["side"]) == ["pay", "receive"]
    assert list(rows["ccy"]) == ["USD", "EUR"]
    assert set(rows["npv_ccy"]) == {"EUR"} and set(rows["pnl_ccy"]) == {"USD"}
    value = s.npv(m)
    assert sum(rows["npv"]) == pytest.approx(value, abs=1e-10 * EUR_NOTIONAL)
    # The quote settles at spot: the euro value converts at today's rate
    # under the swap's dollar collateral.
    today = m.fx_rate_today("EUR", "USD", collateral="USD")
    assert sum(rows["npv_pnl"]) == pytest.approx(value * today, abs=1e-10 * EUR_NOTIONAL)
    # A leg already in a column's currency reads the same there.
    assert rows["npv_local"][0] == pytest.approx(rows["npv_pnl"][0], rel=1e-12)
    assert rows["npv_local"][1] == pytest.approx(rows["npv"][1], rel=1e-12)
    assert list(s.leg_npvs(m)["pnl_ccy"]) == ["EUR", "EUR"]
    with pytest.raises(hlx.PricingError, match="leg_npvs"):
        hlx.products.vanilla_swap("USD", VALUATION, TERMINATION, fixed_rate=0.03, index="USD-SOFR", notional=1e6, side="receiver").leg_npvs(m)


def test_a_book_reports_each_trade_in_its_currency_and_the_pnl_currency():
    m = market(0.04, 0.04, 0.025, 0.028)
    usd_swap = hlx.products.vanilla_swap("USD", VALUATION, TERMINATION, fixed_rate=0.03, index="USD-SOFR", notional=1e6, side="receiver")
    book = hlx.Book().add("XCCY", swap(-0.0015), 2.0).add("IRS", usd_swap, 1.0)
    book.attach_market(m)
    with pytest.raises(hlx.PricingError):
        book.npv_by_trade()
    usd = book.reporting_in("USD")
    rows = usd.npv_by_trade()
    assert list(rows["trade"]) == ["XCCY", "IRS"]
    assert list(rows["npv_ccy"]) == ["EUR", "USD"]
    assert list(rows["pnl_ccy"]) == ["USD", "USD"]
    assert rows["npv_local"][0] == pytest.approx(2.0 * swap(-0.0015).npv(m), rel=1e-12)
    today = m.fx_rate_today("EUR", "USD", collateral="USD")
    assert rows["npv_pnl"][0] == pytest.approx(rows["npv_local"][0] * today, rel=1e-12)
    assert sum(rows["npv_pnl"]) == pytest.approx(usd.npv(), rel=1e-10)


def test_the_template_is_a_cross_currency_template_and_builds_what_it_can():
    with pytest.raises(ValueError, match="cross-currency swap"):
        hlx.templates.get("EUR-EURIBOR-3M-FRA").cross_currency_swap(EFFECTIVE, TERMINATION, notional=1.0, fx_rate=1.0, spread=0.0)
    # A fixed quoted leg takes fixed_rate=, and refuses spread= by name.
    with pytest.raises(ValueError, match="fixed_rate"):
        hlx.templates.get("TRY-USD-CCS").cross_currency_swap(EFFECTIVE, TERMINATION, notional=1.0, fx_rate=1.0, spread=0.0)
    with pytest.raises(ValueError, match="spread="):
        hlx.templates.get(TEMPLATE).cross_currency_swap(EFFECTIVE, TERMINATION, notional=1.0, fx_rate=1.0, fixed_rate=0.03)
    assert hlx.templates.get("TRY-USD-CCS").cross_currency_swap(EFFECTIVE, TERMINATION, notional=1.0, fx_rate=1.0, fixed_rate=0.35).product().code() == "CrossCurrencySwap"
    with pytest.raises(ValueError, match="USD-BRL-ZERO"):
        hlx.templates.get("USD-BRL-ZERO").cross_currency_swap(EFFECTIVE, TERMINATION, notional=1.0, fx_rate=1.0, spread=0.0)
    with pytest.raises(ValueError, match="currency"):
        hlx.MarketContext(VALUATION).with_discount("EUR", flat_curve(VALUATION, 0.04, DATES), collateral="DOLLARS")
    # A quoted leg the market does not project against is the seam's refusal.
    dkk = hlx.templates.get("DKK-USD-CIBOR-SOFR-BASIS").cross_currency_swap(EFFECTIVE, TERMINATION, notional=1e8, fx_rate=1 / 6.9, spread=0.0
    )
    assert dict(dkk.market_data_needs())["second_projection"] == "DKK-CIBOR-3M"
    with pytest.raises(hlx.PricingError):
        dkk.npv(market(0.04, 0.04, 0.025, 0.028))


def test_the_value_reads_in_a_currency_of_the_callers_choosing():
    """The swap's value read in a stated currency: `npv(currency=)`
    converts at the rate `leg_npvs` uses, from the same valuation."""
    m = market(0.04, 0.04, 0.025, 0.028)
    s = swap(-0.0015)
    in_usd = s.npv(m, currency="USD")
    assert in_usd == pytest.approx(sum(s.leg_npvs(m, "USD")["npv_pnl"]), rel=1e-12)
    today = m.fx_rate_today("EUR", "USD", collateral="USD")
    assert in_usd == pytest.approx(s.npv(m) * today, abs=1e-10 * EUR_NOTIONAL)
    assert s.npv(m, currency="EUR") == s.npv(m)
    with pytest.raises(Exception):
        s.npv(m, currency="JPY")
