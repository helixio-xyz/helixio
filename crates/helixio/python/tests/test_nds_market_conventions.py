"""NDS templates through the package: a local swap settled in USD at its NDF's
fixings, drafted by tenor.

Each template's terms are pinned, the swap is drafted and priced, and its rows
convert to records.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

TRADE = datetime.date(2026, 10, 6)
DATES = [datetime.date(2028, 1, 1), datetime.date(2036, 1, 1)]


def market(local: str, index: str, spot: float) -> hlx.MarketContext:
    return (
        hlx.MarketContext(TRADE)
        .with_discount("USD", flat_curve(TRADE, 0.042, DATES))
        .with_discount(local, flat_curve(TRADE, 0.031, DATES), collateral="USD")
        .with_projection(index, flat_curve(TRADE, 0.029, DATES))
        .with_fx_rates([("USD", local, spot)])
    )


def test_a_krw_nds_fixes_two_seoul_days_before_each_payment():
    template = hlx.templates.get("KRW-CD-NDS")
    assert template.spot_lag() == "1D"
    swap = template.nds(TRADE, "1Y", notional=1e10, fixed_rate=0.028, side="receiver")
    # On 6 January 2027 the first payment (7 January) is still to come and
    # its FX fixing, two Seoul business days before, has passed.
    needed = swap.fixings_needed(datetime.date(2027, 1, 6))
    assert ("FX-USDKRW", datetime.date(2027, 1, 5)) in needed


def test_a_brl_nds_fixes_on_brazil_and_new_york_days():
    swap = hlx.templates.get("BRL-CDI-NDS").nds(
        TRADE, "1Y", notional=1e7, fixed_rate=0.14, side="receiver"
    )
    # Pays 13 October 2027 (termination 8 October, plus one business day past
    # Columbus Day and Nossa Senhora Aparecida); fixes two days before.
    needed = swap.fixings_needed(datetime.date(2027, 10, 12))
    assert ("FX-USDBRL", datetime.date(2027, 10, 7)) in needed


def test_the_family_is_listed():
    table = hlx.templates.catalogue()
    codes = [code for code, group in zip(table["code"], table["group"]) if group == "nds"]
    assert len(codes) == 9
    assert {"KRW-CD-NDS", "BRL-CDI-NDS", "MYR-KLIBOR-NDS"} <= set(codes)


@pytest.mark.parametrize("code", ["IDR-JIBOR-NDS", "PHP-BVAL-NDS"])
def test_a_swap_whose_terms_no_public_source_states_is_not_registered(code):
    """No clearing house or published template states the floating index of
    an offshore IDR or PHP swap, so the registry carries no row to price one
    on. The NDF templates for both currencies stand."""
    with pytest.raises(ValueError, match=f"{code} is not a registered template"):
        hlx.templates.get(code)
    assert hlx.templates.get(code.split("-")[0] + "-USD-NDF") is not None


def test_an_inr_nds_at_par_is_worth_nothing():
    m = market("INR", "INR-MIBOR", 88.25)
    template = hlx.templates.get("INR-MIBOR-NDS")
    swap = template.nds(TRADE, "2Y", notional=1e9, fixed_rate=0.06, side="receiver")
    par = swap.par_rate(m)
    at_par = template.nds(TRADE, "2Y", notional=1e9, fixed_rate=par, side="receiver")
    assert abs(at_par.npv(m)) < 1e-6 * 1e9 / 88.25


def test_an_nds_table_converts_its_rows():
    m = market("KRW", "KRW-CD-3M", 1385.0)
    swap = hlx.templates.get("KRW-CD-NDS").nds(
        TRADE, "1Y", notional=1e10, fixed_rate=0.028, side="payer"
    )
    table = swap.cashflow_records(m)
    assert set(table["currency"]) == {"KRW"}
    assert set(table["settlement_currency"]) == {"USD"}
    assert all(date is not None for date in table["fx_fixing_date"])
    assert sum(table["pv"]) == pytest.approx(swap.npv(m), abs=1e-6)


def test_an_ois_template_drafts_no_nds():
    with pytest.raises(ValueError, match="USD-SOFR-OIS.*NDS"):
        hlx.templates.get("USD-SOFR-OIS").nds(
            TRADE, "1Y", notional=1.0, fixed_rate=0.01, side="receiver"
        )


def test_the_krw_recipe_marks_the_cd_projection_from_nds_par_rates():
    t = datetime.date(2026, 10, 6)
    flat = lambda r: hlx.curves.DiscountCurve.flat(t, r)  # noqa: E731
    base = (
        hlx.MarketContext(t)
        .with_discount("USD", flat(0.042))
        .with_discount("KRW", flat(0.031), collateral="USD")
        .with_fx_rates([("USD", "KRW", 1385.0)])
    )
    kofr = {"1Y": 0.0255, "2Y": 0.0262, "5Y": 0.0275}
    cd = {"2Y": 0.0290, "3Y": 0.0292, "5Y": 0.0295, "10Y": 0.0300}
    kofr_only = base.with_recipe_quotes("KRW", {"KRW-KOFR-OIS": kofr})
    assert ("projection", "KRW-CD-3M") not in kofr_only.contents()
    both = base.with_recipe_quotes("KRW", {"KRW-KOFR-OIS": kofr, "KRW-CD-NDS": cd})
    assert ("projection", "KRW-CD-3M") in both.contents()
    template = hlx.templates.get("KRW-CD-NDS")
    for tenor, quote in cd.items():
        swap = template.nds(t, tenor, notional=1e9, fixed_rate=quote, side="receiver")
        assert swap.par_rate(both) == pytest.approx(quote, abs=1e-12)


def test_nds_helpers_mark_the_projection_as_the_recipe_does():
    t = datetime.date(2026, 10, 6)
    flat = lambda r: hlx.curves.DiscountCurve.flat(t, r)  # noqa: E731
    base = (
        hlx.MarketContext(t)
        .with_discount("USD", flat(0.042))
        .with_discount("KRW", flat(0.031), collateral="USD")
        .with_fx_rates([("USD", "KRW", 1385.0)])
    )
    cd = {"2Y": 0.0290, "3Y": 0.0292, "5Y": 0.0295, "10Y": 0.0300}
    helpers = hlx.calibration.helpers
    marked = base.with_curve_helpers([helpers.swap("KRW-CD-NDS", t, tenor, q) for tenor, q in cd.items()])
    assert ("projection", "KRW-CD-3M") in marked.contents()
    template = hlx.templates.get("KRW-CD-NDS")
    for tenor, quote in cd.items():
        swap = template.nds(t, tenor, notional=1e9, fixed_rate=quote, side="receiver")
        assert swap.par_rate(marked) == pytest.approx(quote, abs=1e-12)
    with pytest.raises(TypeError, match="tenor"):
        helpers.swap("KRW-CD-NDS", t, (datetime.date(2027, 1, 6), datetime.date(2027, 4, 6)), 0.03)


def test_every_cd_nds_calibration_instrument_reprices_on_the_ndf_marked_won_market():
    """KOFR swaps and NDS par rates on an offshore won curve marked from NDF
    outrights: every calibration instrument, the 3Y valued in dollars per won included,
    reprices to its quote within 1e-12."""
    as_of = datetime.date(2026, 10, 2)
    dates = [datetime.date(2028, 1, 1), datetime.date(2040, 1, 1)]
    market = (
        hlx.MarketContext(as_of)
        .with_discount("USD", flat_curve(as_of, 0.042, dates))
        .with_fx_rates([("USD", "KRW", 1390.0)])
        .with_recipe_quotes("KRW-CSA-USD", {"KRW-USD-NDF": {"1M": 1388.5, "3M": 1385.0, "6M": 1380.0, "1Y": 1371.0, "2Y": 1355.0}})
    )
    cd_nds = {"2Y": 0.0290, "3Y": 0.0292, "5Y": 0.0295, "10Y": 0.0300}
    won = market.with_recipe_quotes("KRW", {"KRW-KOFR-OIS": {"1Y": 0.0255, "2Y": 0.0262, "5Y": 0.0275}, "KRW-CD-NDS": cd_nds})
    template = hlx.templates.get("KRW-CD-NDS")
    for tenor, quote in cd_nds.items():
        calibration_instrument = template.nds(as_of, tenor, notional=10_000_000_000.0, fixed_rate=quote, side="receiver")
        assert abs(calibration_instrument.par_rate(won) - quote) < 1e-12, tenor
