"""A cash settlement on the cross of two FX keys through USD, spelled as a
tuple, and the cross-currency NDF rows.

A cross is a tuple.
"""

import datetime

import pytest

import helixio as hlx

D = datetime.date


def eur_krw(index):
    return hlx.products.fx_forward(
        "EUR",
        "KRW",
        base_amount=1e6,
        contract_rate=1500.0,
        value_date=D(2026, 12, 3),
        settlement_index=index,
        fixing_date=D(2026, 12, 1),
        settlement_currency="EUR",
    )


def test_a_cross_is_a_tuple_and_needs_both_keys():
    forward = eur_krw(("FX-USDKRW", "FX-EURUSD"))
    needed = forward.fixings_needed(D(2026, 12, 2))
    assert ("FX-USDKRW", D(2026, 12, 1)) in needed
    assert ("FX-EURUSD", D(2026, 12, 1)) in needed


def test_a_tuple_with_no_usd_leg_is_refused_naming_its_keys():
    with pytest.raises(ValueError, match="FX-EURKRW"):
        eur_krw(("FX-EURKRW", "FX-EURUSD"))


def test_a_cross_row_drafts_on_the_cross():
    forward = hlx.templates.get("KRW-EUR-NDF").ndf(
        D(2026, 10, 6), "3M", notional=1e7, forward_rate=1540.0
    )
    needed = forward.fixings_needed(D(2027, 1, 7))
    assert ("FX-USDKRW", D(2027, 1, 6)) in needed
    assert ("FX-EURUSD", D(2027, 1, 6)) in needed


def test_the_ndf_family_holds_the_cross_rows():
    table = hlx.templates.catalogue()
    codes = {code for code, group in zip(table["code"], table["group"]) if group == "ndf"}
    assert {"BRL-EUR-NDF", "INR-GBP-NDF", "KRW-JPY-NDF"} <= codes
