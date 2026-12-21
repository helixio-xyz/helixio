"""Non-deliverable FX options through the package: drafted from an NDO
template, valued before and after the fixing prints.

The binding observes the branch.
`Template.ndo` and `products.ndo` agree.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

D = datetime.date
DATES = [D(2028, 1, 1), D(2033, 1, 1)]


def market(as_of, fixings=()):
    surface = hlx.vols.FxVolSurface(
        "USD",
        "KRW",
        as_of,
        [(as_of + datetime.timedelta(days=90), 0.12, 0.0, 0.0), (as_of + datetime.timedelta(days=450), 0.12, 0.0, 0.0)],
    )
    m = (
        hlx.MarketContext(as_of)
        .with_discount("USD", flat_curve(as_of, 0.042, DATES))
        .with_discount("KRW", flat_curve(as_of, 0.028, DATES))
        # The same curve offshore: a cash-settled option's won leg reads it.
        .with_discount("KRW", flat_curve(as_of, 0.028, DATES), collateral="USD")
        .with_fx_rates([("USD", "KRW", 1385.0)])
        .with_fx_vols(surface)
    )
    if fixings:
        m = m.with_fixings(list(fixings))
    return m


def draft():
    return hlx.templates.get("KRW-USD-NDO").ndo(
        D(2026, 10, 6), "3M", notional=1e7, strike=1385.0, kind="Call"
    )


def test_the_binding_observes_the_branch():
    option = draft()
    before = option.npv(market(D(2027, 1, 5)))
    after = option.npv(market(D(2027, 1, 7), [("FX-USDKRW", D(2027, 1, 6), 1450.0)]))
    # In dollars, the currency it pays, as the NDF on the same pair values.
    assert option.npv_currency() == "USD"
    assert abs(before - after) > 1e6 / 1450.0
    assert option.fixings_needed(D(2027, 1, 7)) == [("FX-USDKRW", D(2027, 1, 6))]


def test_an_ndf_template_drafts_no_ndo():
    with pytest.raises(ValueError, match="NDF"):
        hlx.templates.get("KRW-USD-NDF").ndo(
            D(2026, 10, 6), "3M", notional=1.0, strike=1385.0, kind="Call"
        )


def test_an_fx_option_takes_a_cash_settlement():
    option = hlx.products.fx_option(
        "USD",
        "KRW",
        base_amount=1e7,
        kind="Call",
        expiry=D(2027, 1, 6),
        value_date=D(2027, 1, 8),
        strike=1385.0,
        settlement_index="FX-USDKRW",
        fixing_date=D(2027, 1, 6),
        settlement_currency="USD",
    )
    assert option.fixings_needed(D(2027, 1, 7)) == [("FX-USDKRW", D(2027, 1, 6))]
    with pytest.raises(ValueError, match="together"):
        hlx.products.fx_option(
            "USD",
            "KRW",
            base_amount=1e7,
            kind="Call",
            expiry=D(2027, 1, 6),
            value_date=D(2027, 1, 8),
            strike=1385.0,
            settlement_index="FX-USDKRW",
        )
