"""A non-deliverable swap settled in a currency other than its source's.

The settlement override reaches the product and
is refused on any other family.
"""

import datetime

import pytest

import helixio as hlx

D = datetime.date


def test_the_settlement_override_reaches_the_product():
    swap = (
        hlx.templates.get("KRW-CD-NDS")
        .with_settlement_currency("EUR")
        .nds(D(2026, 10, 6), "1Y", notional=1e10, fixed_rate=0.03, side="receiver")
    )
    needed = swap.fixings_needed(D(2027, 1, 6))
    assert ("FX-USDKRW", D(2027, 1, 5)) in needed
    assert ("FX-EURUSD", D(2027, 1, 5)) in needed


def test_an_ois_template_takes_no_settlement_currency():
    with pytest.raises(ValueError, match="USD-SOFR-OIS"):
        hlx.templates.get("USD-SOFR-OIS").with_settlement_currency("EUR")


def test_a_custom_non_deliverable_template_converts_one_leg():
    t = hlx.templates.cross_currency(
        "CLP-EUR-TEST", "CLP-ICP", "EUR-ESTR", collateral="EUR-ESTR", settlement="EUR"
    ).with_leg_fx("leg1", "CLP-USD-NDF")
    swap = t.cross_currency_swap(
        D(2026, 10, 8), D(2028, 10, 8), notional=1e9, fx_rate=1 / 1050.0, spread=0.0
    )
    # After the first CLP coupon's fixing, both of the cross's keys are needed.
    needed = {key for key, _ in swap.fixings_needed(D(2027, 1, 8))}
    assert {"FX-USDCLP", "FX-EURUSD"} <= needed
    # Both legs converting is the both-legs-converting form, which is refused.
    both = (
        hlx.templates.cross_currency(
            "CLP-COP-TEST", "CLP-ICP", "COP-IBR", collateral="USD-SOFR", settlement="USD"
        )
        .with_leg_fx("leg1", "CLP-USD-NDF")
        .with_leg_fx("COP", "COP-USD-NDF")
    )
    with pytest.raises(ValueError, match="both legs convert"):
        both.cross_currency_swap(
            D(2026, 10, 8), D(2028, 10, 8), notional=1e9, fx_rate=4.0, spread=0.0
        )


def test_a_leg_fx_source_needs_a_settlement_currency_and_an_ndf():
    deliverable = hlx.templates.cross_currency(
        "CLP-EUR-DELIV", "CLP-ICP", "EUR-ESTR", collateral="EUR-ESTR"
    )
    with pytest.raises(ValueError, match="settlement currency"):
        deliverable.with_leg_fx("leg1", "CLP-USD-NDF")
    nd = hlx.templates.cross_currency(
        "CLP-EUR-ND", "CLP-ICP", "EUR-ESTR", collateral="EUR-ESTR", settlement="EUR"
    )
    with pytest.raises(ValueError, match="not a registered NDF template"):
        nd.with_leg_fx("leg1", "USD-SOFR-OIS")
