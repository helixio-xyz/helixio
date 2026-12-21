"""Non-deliverable cross-currency swaps through the package: an EM fixed leg
against USD SOFR, its coupons and final exchange settling in USD at its NDF's
fixings, drafted on a registered NDCCS template.

The six template rows are pinned; the swap is built, priced, quoted and
tabled; the final-only exchange and `Template.with_initial_exchange` are held.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

D = datetime.date
VAL = D(2026, 10, 6)
EFFECTIVE, TERMINATION = D(2026, 10, 8), D(2028, 10, 8)
DATES = [D(2028, 1, 1), D(2036, 1, 1)]
CODES = [
    "CLP-USD-NDCCS",
    "COP-USD-NDCCS",
    "ARS-USD-NDCCS",
    "PEN-USD-NDCCS",
    "INR-USD-NDCCS",
    "USD-BRL-ZERO",
]


def market(local, spot, index=None, as_of=VAL, fixings=()):
    m = (
        hlx.MarketContext(as_of)
        .with_discount("USD", flat_curve(as_of, 0.042, DATES))
        .with_discount(local, flat_curve(as_of, 0.061, DATES), collateral="USD")
        .with_projection("USD-SOFR", flat_curve(as_of, 0.042, DATES))
        .with_fx_rates([("USD", local, spot)])
    )
    if index is not None:
        m = m.with_projection(index, flat_curve(as_of, 0.105, DATES))
    if fixings:
        m = m.with_fixings(list(fixings))
    return m


def swap(template, notional, fx_rate, fixed_rate, **kwargs):
    return template.cross_currency_swap(
        EFFECTIVE, TERMINATION, notional=notional, fx_rate=fx_rate, fixed_rate=fixed_rate, **kwargs
    )


def test_the_six_rows_are_registered_cross_currency_templates():
    table = hlx.templates.catalogue()
    xccy = {code for code, group in zip(table["code"], table["group"]) if group == "xccy"}
    assert set(CODES) <= xccy


@pytest.mark.parametrize("code", CODES)
def test_each_row_settles_in_usd(code):
    s = hlx.templates.get(code)
    local = next(ccy for ccy, _, _ in s.cross_currency_legs() if ccy != "USD")
    quoted = next(ccy for ccy, _, role in s.cross_currency_legs() if "quoted" in role)
    assert quoted == ("USD" if code == "USD-BRL-ZERO" else local)
    instrument = swap(s, 1e7, 1.0 if code == "USD-BRL-ZERO" else 0.001, 0.05)
    m = market(local, 950.0, index="BRL-CDI" if code == "USD-BRL-ZERO" else None)
    # Every local row converts into USD, and the rows sum to the value.
    table = instrument.cashflow_records(m)
    local_rows = [
        settles for ccy, settles in zip(table["currency"], table["settlement_currency"]) if ccy == local
    ]
    assert local_rows and set(local_rows) == {"USD"}
    assert sum(table["pv"]) == pytest.approx(instrument.npv(m), abs=1e-6)


def test_a_clp_ndccs_at_par_is_worth_nothing_and_quotes_no_spread():
    template = hlx.templates.get("CLP-USD-NDCCS")
    m = market("CLP", 950.0)
    s = swap(template, 9.5e9, 1.0 / 950.0, 0.06)
    par = s.par_rate(m)
    assert abs(swap(template, 9.5e9, 1.0 / 950.0, par).npv(m)) < 1e-6 * 1e7
    with pytest.raises(hlx.PricingError):
        s.par_spread(m)


def test_the_cupom_cambial_is_the_par_rate():
    template = hlx.templates.get("USD-BRL-ZERO")
    m = market("BRL", 5.4, index="BRL-CDI")
    s = swap(template, 1e7, 5.4, 0.055)
    par = s.par_rate(m)
    assert abs(swap(template, 1e7, 5.4, par).npv(m)) < 1e-6 * 1e7


def test_an_opted_in_initial_exchange_nets_to_zero():
    template = hlx.templates.get("COP-USD-NDCCS")
    m = market("COP", 4000.0)
    plain = swap(template, 1e10, 1.0 / 4000.0, 0.09)
    exchanged = swap(template.with_initial_exchange(True), 1e10, 1.0 / 4000.0, 0.09)
    assert exchanged.npv(m) == pytest.approx(plain.npv(m), abs=1e-6)
    # Switching it back off is the market default again.
    off = template.with_initial_exchange(True).with_initial_exchange(False)
    assert swap(off, 1e10, 1.0 / 4000.0, 0.09).npv(m) == pytest.approx(plain.npv(m), abs=1e-9)


def test_a_resetting_ndccs_is_refused():
    template = hlx.templates.get("CLP-USD-NDCCS").with_resetting_leg("USD")
    with pytest.raises(ValueError, match="CLP-USD-NDCCS"):
        swap(template, 9.5e9, 1.0 / 950.0, 0.06)
    with pytest.raises(ValueError, match="reset"):
        template.with_initial_exchange(True)


def test_another_family_switches_no_initial_exchange():
    with pytest.raises(ValueError, match="OIS"):
        hlx.templates.get("USD-SOFR-OIS").with_initial_exchange(True)


def test_a_seasoned_ndccs_tables_in_usd_and_reconciles():
    template = hlx.templates.get("CLP-USD-NDCCS")
    s = swap(template, 9.5e9, 1.0 / 950.0, 0.06)
    as_of = D(2027, 4, 7)
    needed = s.fixings_needed(as_of)
    assert any(index == "FX-USDCLP" for index, _ in needed)
    prints = [(index, date, 975.0 if index == "FX-USDCLP" else 0.043) for index, date in needed]
    m = market("CLP", 950.0, as_of=as_of, fixings=prints)
    table = s.cashflow_records(m)
    assert sum(table["pv"]) == pytest.approx(s.npv(m), abs=1e-6)
    # CLP rows convert into USD; the USD leg's rows are already in it.
    for ccy, settles in zip(table["currency"], table["settlement_currency"]):
        assert settles == "USD" or ccy == "USD"
    assert list(table["kind"]).count("Redemption") == 2
