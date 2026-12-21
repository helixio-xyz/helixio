"""Independent USD bridges between explicit market snapshots."""
from datetime import date, timedelta
from math import exp

import pytest
import helixio as h
import test_bond_trs_conventions as trs
from test_financing_risk import START, END, market, bond

DAY = date(2026, 2, 10)
NEXT = DAY + timedelta(days=1)
DRIVERS = ("bond_price accrued_coupon coupon_payment coupon_mark reinvestment "
           "funding_accrual funding_revaluation other_carry repo_curve discount_curve "
           "projection_curve fx realized_unwind basis_adjustment residual").split()


def report(book, opening, closing):
    rows = book.financing_pnl(opening, closing).to_dict()
    for k, total in enumerate(rows["total_pnl"]):
        assert rows["currency"][k] == "USD"
        assert total == pytest.approx(sum(rows[name][k] for name in DRIVERS), abs=1e-7)
        assert total == pytest.approx(rows["closing_mtm"][k] - rows["opening_mtm"][k]
                                     + rows["contractual_cash"][k] + rows["unwind_amount"][k], abs=1e-7)
        assert rows["residual"][k] == pytest.approx(0., abs=1e-7)
    return rows


def repo(side="reverse", **kwargs):
    return h.templates.get("USD-GC-REPO").repo(
        START, END, side=side, collateral=bond(), price=100., face=100000., rate=.036, **kwargs)


@pytest.mark.parametrize("mode", ["accrual", "net_cash"])
def test_repo_daily_interest_and_curve_move(mode):
    b = h.Book([(s, repo(s, valuation=mode), 1.) for s in ("reverse", "repo")])
    opening = market(day=DAY)
    closing = market(day=NEXT).with_repo_curve("USD", h.curves.DiscountCurve.flat(NEXT, .05))
    rows = report(b, opening, closing)
    assert rows["funding_accrual"] == pytest.approx([10., -10.])
    far = 100000 * (1 + .036*(END-START).days/360)
    years = (END-NEXT).days/365
    curve = 0. if mode == "accrual" else far*(exp(-.05*years)-exp(-.03*years))
    assert rows["repo_curve"] == pytest.approx([curve, -curve], abs=1e-7)
    assert rows["total_pnl"][0] == pytest.approx(-rows["total_pnl"][1])
    if mode == "accrual":
        assert rows["total_pnl"] == pytest.approx([10., -10.])


def test_unwind_basis_reconciles_daily_gain_and_does_not_repeat_on_settlement():
    t = h.Trade("R", repo(valuation="accrual"), 1.)
    pay = NEXT + timedelta(days=1)
    updated = t.lifecycle.unwind(effective_date=NEXT, settlement_date=pay,
                                 settlement_usd=25100., cost_basis_usd=25000., notional=25000.)
    book = h.Book([updated])
    r = report(book, market(day=DAY), market(day=NEXT))
    assert r["realized_unwind"] == [100.]
    assert r["basis_adjustment"] == pytest.approx([-.25 * 10 * (DAY-START).days])
    assert r["funding_accrual"] == pytest.approx([7.5])
    assert r["total_pnl"] == pytest.approx([7.5 + 100 - .25 * 10 * (DAY-START).days])
    settled = report(book, market(day=NEXT), market(day=pay))
    assert settled["total_pnl"] == pytest.approx([7.5])
    assert settled["unwind_amount"] == [0.]


@pytest.mark.parametrize("mode", ["mtm", "accrual"])
def test_coupon_payment_releases_receivable_and_daily_funding(mode):
    trade = trs.swap(coupon_treatment="paid", funding_valuation=mode, funding_notional=1e6)
    before = trs.market(trs.COUPON - timedelta(days=1))
    after = trs.market(trs.COUPON)
    r = report(h.Book([("T", trade, 1.)]), before, after)
    assert r["coupon_payment"] == pytest.approx([trs.AMOUNT])
    assert r["contractual_cash"] == pytest.approx([trs.AMOUNT])
    assert r["funding_accrual"] == pytest.approx([-100.])
    if mode == "accrual":
        assert r["funding_revaluation"] == pytest.approx([0.], abs=1e-7)
    assert r["total_pnl"] == pytest.approx([trade.npv(after)-trade.npv(before)+trs.AMOUNT])


def test_fx_translation_and_reversed_snapshots():
    t = h.templates.get("EUR-GC-REPO").repo(
        START, END, side="reverse", collateral=bond("EUR"), price=100., face=100000.,
        rate=.036, valuation="accrual")
    b = h.Book([("EUR", t, 1.)], reporting_currency="EUR")
    a, z = market(day=DAY, fx=1.1), market(day=DAY, fx=1.2)
    r = report(b, a, z)
    assert r["fx"] == pytest.approx([.1*(100000+10*(DAY-START).days)])
    assert r["total_pnl"] == pytest.approx(r["fx"])
    with pytest.raises(ValueError):
        b.financing_pnl(a, market(day=START))


def test_receipt_date_accrues_one_day_and_lagged_transfer_releases_the_mark():
    trade = trs.swap(coupon_treatment="paid", coupon_payment_gap=3, coupon_payment_calendar="USNY")
    book = h.Book([("T", trade, 1.)])
    day = trs.COUPON
    receipt = report(book, trs.market(day-timedelta(days=1)), trs.market(day))
    assert receipt["accrued_coupon"] == pytest.approx([trs.FACE*.045/365])
    assert receipt["coupon_payment"] == [0.]
    payment = report(book, trs.market(date(2026, 7, 17)), trs.market(date(2026, 7, 20)))
    assert payment["coupon_payment"] == pytest.approx([trs.AMOUNT])
    assert payment["coupon_mark"][0] < 0.


def test_reinvestment_and_strict_reset_observations():
    t = trs.swap(coupon_treatment="reinvested", reinvestment_rate=.05,
                 require_settlement_fixings=True, reset_price_index="BOND-X")
    book = h.Book([("T", t, 1.)])
    a = trs.market(trs.RESET-timedelta(days=1))
    z = trs.market(trs.RESET)
    with pytest.raises(h.PricingError, match="BOND-X"):
        book.financing_pnl(a, z)
    clean = z.with_fixings([("BOND-X", trs.RESET, 101.)])
    up = z.with_fixings([("BOND-X", trs.RESET, 102.)])
    r, bumped = report(book, a, clean), report(book, a, up)
    assert r["coupon_payment"] == pytest.approx([trs.AMOUNT])
    assert r["reinvestment"][0] > 0.
    assert bumped["contractual_cash"][0] - r["contractual_cash"][0] == pytest.approx(trs.FACE/100.)
    assert bumped["bond_price"][0] - r["bond_price"][0] == pytest.approx(
        trs.FACE/100. + t.npv(up) - t.npv(clean))


def test_bond_forward_sequential_same_day_curve_moves():
    t = h.products.bond_forward(bond(), notional=100000., strike=99., forward_date=END,
                                settlement_date=END, repo_key="USD")
    a = market(day=DAY)
    repo_close = a.with_repo_curve("USD", h.curves.DiscountCurve.flat(DAY, .06))
    z = repo_close.with_discount("USD", h.curves.DiscountCurve.flat(DAY, .025))
    r = report(h.Book([("F", t, -2.)]), a, z)
    assert r["repo_curve"] == pytest.approx([-2*(t.npv(repo_close)-t.npv(a))])
    assert r["discount_curve"] == pytest.approx([-2*(t.npv(z)-t.npv(repo_close))])
    assert r["contractual_cash"] == [0.]


def test_repo_interim_cash_uses_quantity_before_partial_unwind():
    r = repo(valuation="accrual", interest_dates=[DAY])
    t = h.Trade("R", r, 1.).lifecycle.unwind(effective_date=NEXT, settlement_date=NEXT,
        notional=50000., settlement_usd=50005., cost_basis_usd=50000.)
    a, z = market(day=DAY-timedelta(days=1)), market(day=NEXT)
    rows = report(h.Book([t]), a, z)
    interest = (DAY-START).days*10.
    assert rows["contractual_cash"] == pytest.approx([interest])
    assert rows["funding_accrual"] == pytest.approx([15.])
    assert rows["total_pnl"] == pytest.approx([20.])


def test_fx_spot_unchanged_during_cross_currency_coupon():
    t = trs.swap(coupon_treatment="paid", funding_currency="EUR", fx_rate=.9)
    a, z = (trs.foreign_market(d) for d in (trs.COUPON-timedelta(days=1), trs.COUPON))
    rows = report(h.Book([("X", t, 1.)]), a, z)
    assert rows["fx"] == pytest.approx([0.], abs=1e-7)


def test_repo_spread_holds_dated_pillars_over_the_rolled_base():
    def spread(day, level):
        curve = h.curves.RepoSpreadCurve(day, [(END, level)])
        return market(day=day).with_repo_spread("USD", curve, "discount(USD)")
    trade = repo()
    book = h.Book([("R", trade, 1.)])
    opening, rolled, closing = spread(DAY, -.001), spread(NEXT, -.001), spread(NEXT, -.002)
    row = report(book, opening, closing)
    assert row["repo_curve"] == pytest.approx([trade.npv(closing)-trade.npv(rolled)], abs=1e-7)
    assert row["discount_curve"] == pytest.approx([0.], abs=1e-7)
    switched = market(day=NEXT)
    assert report(book, opening, switched)["repo_curve"] == pytest.approx(
        [trade.npv(switched)-trade.npv(rolled)], abs=1e-7)


def test_full_unwind_preserves_closed_row_until_the_effective_close():
    trade = h.Trade("R", repo(valuation="accrual"), 1.).lifecycle.unwind(
        effective_date=NEXT, settlement_date=END, settlement_usd=100500., cost_basis_usd=100000.)
    book = h.Book([trade])
    row = report(book, market(day=DAY), market(day=NEXT))
    assert row["closing_mtm"] == [0.]
    assert row["total_pnl"] == pytest.approx([500.-10.*(DAY-START).days])
    assert row["realized_unwind"] == [500.]
    assert len(book.financing_pnl(market(day=NEXT), market(day=END))) == 0


def test_buy_sell_back_extracts_coupon_and_reinvestment_from_redemption():
    end = date(2026, 7, 20)
    t = h.templates.get("USD-GC-REPO").repo(
        START, end, side="reverse", collateral=bond(), price=100., face=100000.,
        rate=.036, coupons="buy_sell_back")
    r = report(h.Book([("B", t, 1.)]), market(day=END), market(day=end))
    coupon = 100000*.04*(END-START).days/365
    assert r["coupon_payment"] == pytest.approx([-coupon])
    assert r["reinvestment"] == pytest.approx([-coupon*.036*5/360])
    assert r["funding_accrual"] == pytest.approx([50.])


@pytest.mark.parametrize("treatment", ["deferred", "paid"])
def test_deferred_and_paid_coupons_differ_in_timing(treatment):
    t = trs.swap(coupon_treatment=treatment, funding_valuation="accrual")
    book = h.Book([("T", t, 1.)])
    a = report(book, trs.market(trs.START), trs.market(trs.COUPON))
    z = report(book, trs.market(trs.COUPON), trs.market(trs.RESET))
    assert a["coupon_payment"] == pytest.approx([trs.AMOUNT if treatment == "paid" else 0.])
    assert z["coupon_payment"] == pytest.approx([trs.AMOUNT if treatment == "deferred" else 0.])
