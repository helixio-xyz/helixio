"""The standalone swap CVA and DVA report as Python sees it."""

import datetime

import pytest

import helixio as hlx

DAY = datetime.date(2026, 3, 2)
BANK, CLIENT = "BANK/SeniorUnSec/XR14/USD", "CLIENT/SeniorUnSec/XR14/USD"
PARTIES = dict(reporting_party=BANK, counterparty=CLIENT)
ALONE = dict(margin=None, netted_with=[])


def curves():
    curve = hlx.curves.DiscountCurve.flat(DAY, 0.04)
    return hlx.MarketContext(DAY).with_discount("USD", curve).with_projection("USD-SOFR", curve)


def with_vols(market):
    surface = hlx.vols.RateVolSurface([1.0, 5.0], [1.0, 5.0], [[0.01] * 2] * 2, "normal")
    return market.with_swaption_vols("USD", surface)


def with_credit(market, recovery=0.4):
    for name, hazard in ((BANK, 0.02), (CLIENT, 0.03)):
        market = market.with_credit_curve(name, hlx.curves.SurvivalCurve.flat_hazard(DAY, hazard), recovery)
    return market


def swap(side="payer", csa=None):
    draft = (
        hlx.templates.get("USD-SOFR-OIS").swap(DAY).with_maturity("5Y")
        .with_notional(10e6).with_fixed_rate(0.045).with_side(side)
    )
    return (draft.with_csa(csa) if csa else draft).build()


MARKET = with_credit(with_vols(curves()))


def test_rows_reconcile_and_the_report_states_its_terms():
    trade = swap()
    report = hlx.risk.swap_credit_adjustments(trade, MARKET, **PARTIES, **ALONE)
    rows = report.records().to_dict()
    assert report.clean_npv == trade.npv(MARKET)
    assert report.cva == pytest.approx(sum(rows["cva"])) and report.cva > 0
    assert report.dva == pytest.approx(sum(rows["dva"])) and report.dva > 0
    assert report.adjusted_npv == pytest.approx(report.clean_npv - report.cva + report.dva)
    assert rows["start"][0] == report.as_of == DAY
    assert rows["start"][1:] == rows["end"][:-1]
    for ee, pd, cva in zip(rows["positive_exposure"], rows["counterparty_default"], rows["cva"]):
        assert cva == pytest.approx(0.6 * ee * pd)
    assert (report.reporting_party, report.counterparty) == (BANK, CLIENT)
    assert (report.own_recovery, report.counterparty_recovery) == (0.4, 0.4)
    assert (report.currency, report.discount_curve, report.fixed_rate) == ("USD", "USD", 0.045)
    assert "start" in report.default_convention
    stated = " ".join(report.limitations)
    assert "Simultaneous default" in stated and "First-to-default" in stated
    assert repr(report).startswith("SwapCreditAdjustments(USD, clean_npv=")


def test_reversed_parties_see_the_opposite_value():
    ours = hlx.risk.swap_credit_adjustments(swap(), MARKET, **PARTIES, **ALONE)
    theirs = hlx.risk.swap_credit_adjustments(
        swap("receiver"), MARKET, reporting_party=CLIENT, counterparty=BANK, **ALONE)
    assert (theirs.cva, theirs.dva) == pytest.approx((ours.dva, ours.cva))
    assert theirs.adjusted_npv == pytest.approx(-ours.adjusted_npv)


def test_a_stated_recovery_replaces_the_pinned_one():
    report = hlx.risk.swap_credit_adjustments(
        swap(), MARKET, **PARTIES, **ALONE, counterparty_recovery=1.0)
    assert report.cva == 0 and report.dva > 0
    with pytest.raises(ValueError, match=r"must be in \[0, 1\]"):
        hlx.risk.swap_credit_adjustments(swap(), MARKET, **PARTIES, **ALONE, own_recovery=1.5)


def test_the_unsecured_model_must_be_asked_for():
    def ask(trade, **terms):
        return hlx.risk.swap_credit_adjustments(trade, MARKET, **PARTIES, **terms)

    with pytest.raises(TypeError, match="margin"):
        ask(swap(), netted_with=[])
    with pytest.raises(TypeError, match="netted_with"):
        ask(swap(), margin=None)
    with pytest.raises(ValueError, match="uncollateralised"):
        ask(swap(), margin=hlx.MarginAgreement(), netted_with=[])
    with pytest.raises(ValueError, match="standalone"):
        ask(swap(), margin=None, netted_with=[swap("receiver")])
    with pytest.raises(ValueError, match="USD-CSA-EUR"):
        ask(swap(csa="EUR"), **ALONE)


@pytest.mark.parametrize("market, kind, key", [
    (with_credit(curves()), "swaption_vol", "USD"),
    (with_vols(curves()), "credit", BANK),
    (with_credit(with_vols(hlx.MarketContext(DAY))), "discount", "USD"),
    (with_credit(with_vols(curves()), recovery=None), "recovery", BANK),
])
def test_a_missing_input_is_named(market, kind, key):
    with pytest.raises(hlx.MissingMarketInputError) as refused:
        hlx.risk.swap_credit_adjustments(swap(), market, **PARTIES, **ALONE)
    assert (refused.value.kind, refused.value.key) == (kind, key)


def test_the_book_keeps_its_clean_value():
    trade = swap()
    book = hlx.Book([hlx.Trade("swap", trade, 1.0)], market=MARKET)
    before = book.npv(as_of=DAY)
    report = hlx.risk.swap_credit_adjustments(trade, MARKET, **PARTIES, **ALONE)
    assert book.npv(as_of=DAY) == before == report.clean_npv != report.adjusted_npv
