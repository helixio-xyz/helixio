"""Single-bond and basket TRS conventions on independent flat curves."""
from datetime import date
from math import exp
import pickle

import pytest

import helixio as h

P = h.products
START = date(2026, 6, 15)
COUPON = date(2026, 7, 15)
RESET = date(2026, 9, 15)
END = date(2027, 3, 15)
FACE = 1_000_000
AMOUNT = FACE * .045 * 181 / 365
BOND = P.fixed_rate_bond("USD", date(2026, 1, 15), date(2030, 1, 15), coupon=.045,
                         frequency="Semiannual", day_count="ACT/365.FIXED")


def market(day=START):
    flat = h.curves.DiscountCurve.flat
    return (h.MarketContext(day).with_discount("USD", flat(day, .04))
            .with_repo_curve("GC", flat(day, .03)))


def swap(basket=False, **terms):
    terms.setdefault("reset_schedule", [START, RESET, END])
    terms.setdefault("funding_gearing", 0.)
    terms.setdefault("funding_margin", .036)
    if basket:
        return P.bond_basket_total_return_swap([{"bond": BOND, "weight": 1., "initial_price": 100.}], notional=FACE, repo_key="GC", **terms)
    return P.bond_total_return_swap(BOND, notional=FACE, initial_price=100., repo_key="GC", **terms)


def rows(t, m):
    data = t.cashflow_records(m).to_dict()
    assert sum(data["pv"]) == pytest.approx(t.npv(m), abs=1e-6)
    return [dict(zip(data, values)) for values in zip(*data.values())]


@pytest.mark.parametrize("basket", [False, True])
@pytest.mark.parametrize("horizon,paid", [("next_reset", RESET), ("maturity", END)])
def test_reinvestment_grows_each_coupon_once(basket, horizon, paid):
    m = market()
    t = swap(basket, coupon_treatment="reinvested", reinvestment_horizon=horizon)
    other = swap(basket, coupon_treatment=P.TrsCouponTreatment.Reinvested,
                 reinvestment_horizon=P.ReinvestmentHorizon.parse(horizon))
    assert t.npv(m) == other.npv(m) == pickle.loads(pickle.dumps(t)).npv(m)
    if paid == RESET:
        assert t.npv(m) == swap(basket, coupon_treatment="reinvested").npv(m)
    coupons = [r for r in rows(t, m) if r["kind"] == "ReinvestedCoupon"]
    assert len(coupons) == 2
    for row, day, amount, payment in zip(coupons, [COUPON, date(2027, 1, 15)],
                                          [AMOUNT, FACE*.045*184/365], [paid, END]):
        assert row["payment_date"] == payment
        assert row["fixing_date"] == day
        grown = amount * exp(.03 * (payment-day).days/365)
        assert row["amount"] == pytest.approx(grown, abs=1e-7)
        assert row["pv"] == pytest.approx(grown * exp(-.04*(payment-START).days/365), abs=1e-7)
    payer = swap(basket, side="payer", coupon_treatment="reinvested",
                 reinvestment_horizon=horizon)
    assert payer.npv(m) == -t.npv(m)


def test_coupon_gap_survives_receipt_and_expires_on_payment():
    immediate = swap(coupon_treatment=P.TrsCouponTreatment.Paid)
    assert rows(immediate, market())[1]["payment_date"] == COUPON
    lagged = swap(coupon_treatment="paid", coupon_payment_gap=3, coupon_payment_calendar="USNY")
    for day in [COUPON, date(2026, 7, 17)]:
        m = market(day)
        payment = next(r for r in rows(lagged, m) if r["kind"] == "Coupon")
        assert payment["payment_date"] == date(2026, 7, 20)
        assert payment["amount"] == pytest.approx(AMOUNT, abs=1e-7)
    assert not any(r["fixing_date"] == COUPON for r in rows(lagged, market(date(2026, 7, 20))))
    with pytest.raises(ValueError, match="paid"):
        swap(coupon_payment_gap=1)
    with pytest.raises(ValueError, match="reinvested"):
        swap(coupon_treatment="paid", reinvestment_horizon="maturity")


def test_past_coupon_needs_known_reinvestment():
    m = market(date(2026, 7, 16))
    with pytest.raises(h.PricingError, match="historical coupon"):
        swap(coupon_treatment="reinvested").npv(m)
    t = swap(coupon_treatment="reinvested", reinvestment_rate=.05)
    coupon = next(r for r in rows(t, m) if r["kind"] == "ReinvestedCoupon")
    assert coupon["amount"] == pytest.approx(AMOUNT*(1+.05*62/360), abs=1e-7)


def test_accrued_funding_leaves_return_and_fair_margin_unchanged():
    terms = dict(reset_schedule=[START, RESET], funding_notional=FACE, funding_discounting=P.FundingDiscounting.Repo)
    mtm = swap(**terms)
    accrual = swap(**terms, funding_valuation=P.FundingValuation.Accrual)
    for day in [START, COUPON, date(2026, 7, 16), RESET]:
        m = market(day)
        signed_return = sum(r["pv"] for r in rows(mtm, m) if r["kind"] == "Return")
        days = (day-START).days if day < RESET else 0
        assert accrual.npv(m) == pytest.approx(signed_return-100*days, abs=1e-6)
        assert sum(r["amount"] for r in rows(accrual, m) if r["kind"] == "FundingAccrued") == pytest.approx(100*days)
        if day < RESET:
            assert mtm.npv(m) == pytest.approx(signed_return-9200*exp(-.03*(RESET-day).days/365), abs=1e-6)
            assert mtm.par_spread(m) == accrual.par_spread(m)
            assert abs(swap(**terms, funding_margin=mtm.par_spread(m)).npv(m)) < 1e-6


def test_book_default_and_trade_override():
    m = market(COUPON)
    t = swap()
    book = h.Book([("a", t, 1.)], market=m, trs_funding_valuation="accrual")
    assert book.npv() == swap(funding_valuation="accrual").npv(m)
    book = pickle.loads(pickle.dumps(book))
    book.add("b", swap(funding_valuation="mtm"))
    assert book.npv() == pytest.approx(swap(funding_valuation="accrual").npv(m)+t.npv(m), abs=1e-6)


def test_named_funding_uses_period_fixing_for_elapsed_days():
    m = (market(COUPON).with_projection("USD-SOFR", h.curves.DiscountCurve.flat(COUPON, .07))
         .with_fixings([("USD-SOFR", START, .035)]))
    t = swap(funding_valuation="accrual", funding_notional=FACE, funding_index="USD-SOFR", funding_gearing=1., funding_margin=.001)
    assert rows(t, m)[-1]["pv"] == pytest.approx(-3000, abs=1e-6)


def test_coupon_on_reset_reinvested_until_maturity_or_paid_after_last_reset():
    reset_dates = [START, COUPON, RESET]
    for horizon, payment in [("next_reset", COUPON), ("maturity", RESET)]:
        trade = swap(reset_schedule=reset_dates, coupon_treatment="reinvested",
                     reinvestment_horizon=horizon)
        coupons = [r for r in rows(trade, market()) if r["kind"] == "ReinvestedCoupon"]
        assert len(coupons) == 1
        assert coupons[0]["payment_date"] == payment
        assert coupons[0]["amount"] == pytest.approx(AMOUNT*exp(.03*(payment-COUPON).days/365), abs=1e-7)
    lagged = swap(reset_schedule=[START, COUPON], coupon_treatment="paid", coupon_payment_gap=2)
    unpaid = rows(lagged, market(COUPON))
    assert len(unpaid) == 1 and unpaid[0]["payment_date"] == date(2026, 7, 17)
    assert lagged.npv(market(date(2026, 7, 17))) == 0.


def test_forward_income_selection_is_independent_of_coupon_timing():
    m = market()
    for mode in ["paid", "deferred", "reinvested"]:
        terms = dict(coupon_treatment=mode, reset_schedule=[START, RESET])
        repo = swap(**terms)
        csa = swap(**terms, coupon_discounting=h.bonds.CouponDiscounting.Csa)
        expected = AMOUNT * (exp(-.03*30/365)-exp(-.04*30/365)) * exp(-.01*92/365)
        assert csa.npv(m)-repo.npv(m) == pytest.approx(expected, abs=1e-6)
        rows(csa, m)


def funded(basket=False, **terms):
    terms.setdefault("reset_schedule", [START, RESET, END])
    terms.setdefault("subproduct", P.TrsFunding.FullyFunded)
    if basket:
        return P.bond_basket_total_return_swap([{"bond": BOND, "weight": .4, "initial_price": 98.}, {"bond": BOND, "weight": .6, "initial_price": 103.}], notional=FACE, **terms)
    return P.bond_total_return_swap(BOND, notional=FACE, initial_price=101., **terms)


@pytest.mark.parametrize("basket", [False, True])
def test_fully_funded_tracks_bond_through_resets_without_repo(basket):
    dirty = FACE * (1.01 + .045*151/365)
    trade = funded(basket)
    assert h.bonds.trs_funding(trade) == pytest.approx(dict(
        dirty_value=dirty, upfront_amount=dirty, financed_amount=0., funding_amount=dirty,
        independent_amount=0., collateral_received=0., cash_out=dirty, exposure=dirty))
    for day in [START, COUPON, date(2026, 10, 1)]:
        m = h.MarketContext(day).with_discount("USD", h.curves.DiscountCurve.flat(day, .04))
        bond_dirty = h.bonds.forward_price(BOND, m, day, "dirty")
        expected = FACE*bond_dirty/100 - (dirty if day == START else 0.)
        assert trade.npv(m) == pytest.approx(expected, abs=1e-6)
        assert funded(basket, subproduct="fully_funded", side="payer").npv(m) == -trade.npv(m)
        flows = rows(trade, m)
        assert not any(r["kind"].startswith("Funding") for r in flows)
        assert sum(r["kind"] == "Upfront" for r in flows) == int(day == START)
        assert sum(r["kind"] == "TerminalValue" for r in flows) == 1
        with pytest.raises(h.PricingError, match="fair_margin"):
            trade.par_spread(m)


def test_full_bond_maturity_has_one_principal_and_no_residual():
    trade = funded(reset_schedule=[START, date(2030, 1, 15)])
    flows = rows(trade, market())
    assert [r["amount"] for r in flows if r["kind"] == "Principal"] == [FACE]
    assert not any(r["kind"] in ("TerminalValue", "Return", "Funding") for r in flows)
    assert len([r for r in flows if r["kind"] == "Coupon"]) == 8
    assert pickle.loads(pickle.dumps(trade)).npv(market()) == trade.npv(market())


@pytest.mark.parametrize("basket", [False, True])
def test_default_partial_haircut_changes_financing_and_capital_only(basket):
    dirty = FACE * (1 + .045*151/365)
    t = swap(basket, haircut=.1)
    expected = dict(dirty_value=dirty, upfront_amount=.1*dirty,
                    financed_amount=.9*dirty, funding_amount=.9*dirty,
                    independent_amount=0., collateral_received=0., cash_out=.9*dirty, exposure=.9*dirty)
    assert h.bonds.trs_funding(t) == pytest.approx(expected)
    assert h.bonds.trs_funding(swap(basket))["funding_amount"] == pytest.approx(dirty)
    assert swap(basket, subproduct="partially_funded", haircut=.1).npv(market()) == t.npv(market())
    flows = rows(t, market())
    assert [r["notional"] for r in flows if r["kind"] == "Funding"] == pytest.approx([.9*dirty]*2)
    assert [r["amount"] for r in flows if r["kind"] == "Return"] == [
        r["amount"] for r in rows(swap(basket), market()) if r["kind"] == "Return"]
    assert [(r["kind"], r["direction"]) for r in flows[:2]] == [
        ("Upfront", "pay"), ("HaircutReturn", "receive")]
    assert abs(swap(basket, haircut=.1, funding_margin=t.par_spread(market())).npv(market())) < 1e-6
    accrued = swap(basket, haircut=.1, funding_valuation="accrual")
    assert rows(accrued, market(COUPON))[-1]["amount"] == pytest.approx(.9*dirty*.036*30/360)


def test_funding_inputs_are_unambiguous():
    for haircut in [-.01, 1., float("nan")]:
        with pytest.raises(ValueError, match="haircut"):
            swap(haircut=haircut)
    with pytest.raises(ValueError, match="haircut"):
        swap(haircut=.2, funding_notional=1000.)
    with pytest.raises(ValueError, match="fully_funded"):
        funded(funding_rate=.02)
    with pytest.raises(ValueError, match="haircut"):
        funded(haircut=.1)


@pytest.mark.parametrize("basket", [False, True])
@pytest.mark.parametrize("build,terms", [(swap, {}), (swap, {"haircut": .1}), (funded, {})])
def test_independent_amount_only_changes_opening_collateral(basket, build, terms):
    plain = build(basket, **terms)
    secured = build(basket, independent_amount=.20, **terms)
    before = h.bonds.trs_funding(plain)
    funding = before["funding_amount"]
    after = h.bonds.trs_funding(pickle.loads(pickle.dumps(secured)))
    assert after == pytest.approx(dict(before, independent_amount=.20,
        collateral_received=.20*funding, cash_out=.80*funding, exposure=.80*funding))
    m = market()
    assert secured.npv(m) == plain.npv(m)
    for field in ("kind", "payment_date", "amount", "pv"):
        assert [r[field] for r in rows(secured, m)] == [r[field] for r in rows(plain, m)]


def test_independent_amount_uses_contractual_funding():
    report = h.bonds.trs_funding(swap(funding_notional=100., independent_amount=.2))
    assert report["funding_amount"] == report["financed_amount"] == 100.
    assert report["collateral_received"] == 20.
    assert report["cash_out"] == report["exposure"] == 80.
    assert h.bonds.trs_funding(swap(independent_amount=1.))["cash_out"] == 0.
    for bad in (-.01, 1.01, float("nan"), float("inf")):
        with pytest.raises(ValueError, match="independent_amount"):
            swap(independent_amount=bad)


@pytest.mark.parametrize("basket", [False, True])
@pytest.mark.parametrize("build", [swap, funded])
def test_exposure_tracks_cumulative_mtm_without_changing_initial_cash_out(basket, build):
    trade = build(basket, independent_amount=.2)
    opening = h.bonds.trs_funding(trade)
    cash = opening["cash_out"]
    for move in (5., -5., -cash - 1., 0.):
        report = h.bonds.trs_funding(trade, mtm_move=move)
        assert report == dict(opening, exposure=cash + move)
    for bad in (float("nan"), float("inf")):
        with pytest.raises(ValueError, match="mtm_move"):
            h.bonds.trs_funding(trade, mtm_move=bad)


def foreign_market(day=START, spot=1.08):
    flat = h.curves.DiscountCurve.flat
    return (market(day).with_discount("EUR", flat(day, .02))
            .with_repo_curve("EUR", flat(day, .025))
            .with_fx_rates([("EUR", "USD", spot)]))


@pytest.mark.parametrize("basket", [False, True])
@pytest.mark.parametrize("build", [swap, funded])
def test_cross_currency_opening_and_usd_risk(basket, build):
    m = foreign_market()
    trade = build(basket, funding_currency="EUR", fx_rate=.9, independent_amount=.2,
                  fx_settlement_days=2, fx_calendar="WEEKDAYS")
    dirty = h.bonds.trs_funding(build(basket))["dirty_value"]
    amounts = h.bonds.trs_funding(trade)
    assert amounts["funding_amount"] == pytest.approx(dirty*.9)
    assert amounts["cash_out"] == pytest.approx(dirty*.9*.8)
    assert all(r["currency"] == "EUR" for r in rows(trade, m))
    assert trade.npv(m) == pickle.loads(pickle.dumps(trade)).npv(m)
    book = h.Book([("cross", trade, 1.)], market=m, reporting_currency="USD")
    r = book.risk().financing_risk(opening=m).to_dict()
    assert r["dirty_value"] == pytest.approx([dirty])
    assert r["cash_out"] == pytest.approx([dirty*.9*.8*m.fx_rate_today("EUR", "USD")])
    assert r["exposure"] == r["cash_out"]
    assert book.npv() == pytest.approx(trade.npv(m)*m.fx_rate_today("EUR", "USD"))


def test_cross_currency_fx_delta_and_separate_funding_curve():
    t = swap(funding_currency="EUR", fx_rate=.9, haircut=.1, funding_discounting="repo")
    m = foreign_market()
    flows = rows(t, m)
    funding = next(r for r in flows if r["kind"] == "Funding")
    assert funding["discount_factor"] == pytest.approx(exp(-.025*(RESET-START).days/365))
    assert funding["notional"] == pytest.approx(.9*.9*FACE*(1+.045*151/365))
    risk = h.Book([("x", t, 1.)], market=m).report([h.risk.fx.FX_DELTA]).to_dict()
    bump = .00001
    fd = (t.npv(foreign_market(spot=1.08+bump))-t.npv(foreign_market(spot=1.08-bump)))/(2*bump)
    assert risk["value"] == pytest.approx([fd], abs=.001)
    assert abs(fd) > 1.


def test_lagged_cross_currency_coupon_uses_historical_fx():
    trade = swap(funding_currency="EUR", fx_rate=.9, fx_index="FX-EURUSD",
                 coupon_treatment="paid", coupon_payment_gap=3)
    m = foreign_market(date(2026, 7, 16))
    with pytest.raises(h.PricingError, match="FX-EURUSD"):
        trade.npv(m)
    assert trade.fixings_needed(date(2026, 7, 16)) == [("FX-EURUSD", COUPON)]
    fixed = m.with_fixings([("FX-EURUSD", COUPON, 1/.89)])
    coupon = next(r for r in rows(trade, fixed) if r["kind"] == "Coupon")
    assert coupon["fx_fixing_date"] == COUPON
    assert coupon["payment_date"] == date(2026, 7, 20)
    assert coupon["amount"] == pytest.approx(AMOUNT*.89)


@pytest.mark.parametrize("kwargs", [
    dict(funding_currency="EUR"), dict(fx_rate=.9), dict(funding_currency="USD", fx_rate=1.),
    dict(funding_currency="EUR", fx_rate=0.), dict(funding_currency="EUR", fx_rate=float("nan")),
    dict(fx_settlement_days=2), dict(fx_index="FX-EURUSD")])
def test_cross_currency_terms_require_a_positive_opening_rate(kwargs):
    with pytest.raises(ValueError, match="fx_|funding"):
        swap(**kwargs)


@pytest.mark.parametrize("day", [RESET, date(2026, 9, 16)])
@pytest.mark.parametrize("basket", [False, True])
@pytest.mark.parametrize("pay", [False, True])
def test_cross_currency_live_reset_uses_only_published_clean_prices_and_fx(day, basket, pay):
    terms = dict(funding_currency="EUR", fx_rate=.9, fx_index="FX-EURUSD",
                 side="payer" if pay else "receiver", coupon_treatment="paid", haircut=.1)
    if basket:
        trade = P.bond_basket_total_return_swap(
            [{"bond": BOND, "weight": .4, "initial_price": 100.}, {"bond": BOND, "weight": .6, "initial_price": 101.}], notional=FACE, repo_key="GC",
            funding_gearing=0., funding_margin=.036, reset_schedule=[START, RESET, END],
            reset_price_indices=["BOND-A", "BOND-B"], **terms,
        )
        price = .4 * 99 + .6 * 102
        prices = [("BOND-A", RESET, 99.), ("BOND-B", RESET, 102.)]
    else:
        trade = swap(reset_price_index="BOND-A", **terms)
        price = 99.
        prices = [("BOND-A", RESET, price)]
    prints = prices + [("FX-EURUSD", RESET, 1/.88)]
    m = foreign_market(day).with_fixings(prints)
    assert trade.fixings_needed(day) == ([(k, d) for k, d, _ in prints] if day > RESET else [])
    assert trade.fixings_needed(END) == []
    if day > RESET:
        with pytest.raises(h.PricingError, match="BOND-A"):
            trade.npv(foreign_market(day))
        with pytest.raises(h.PricingError, match="FX-EURUSD"):
            trade.npv(foreign_market(day).with_fixings(prices))
    # Restating the unpaid return period at the printed clean price and FX
    # gives the same return even though the original funding stays in force.
    restated = P.bond_total_return_swap(
        BOND, notional=FACE, initial_price=price, reset_schedule=[RESET, END],
        repo_key="GC", funding_rate=.036, **dict(terms, fx_rate=.88),
    )
    returned = next(r for r in rows(trade, m) if r["kind"] == "Return")
    expected = next(r for r in rows(restated, m) if r["kind"] == "Return")
    assert returned["pv"] == pytest.approx(expected["pv"], abs=1e-6)
    assert pickle.loads(pickle.dumps(trade)).npv(m) == pytest.approx(trade.npv(m))
    assert h.bonds.trs_funding(trade)["funding_amount"] != h.bonds.trs_funding(restated)["funding_amount"]
    if day == RESET:
        assert trade.npv(foreign_market(day)) != pytest.approx(trade.npv(m))


def test_only_the_active_period_demands_price_fx_and_funding():
    mid = date(2026, 12, 15)
    t = swap(reset_schedule=[START, RESET, mid, END], reset_price_index="BOND-UST",
             funding_gearing=1., funding_index="EUR-ESTR", funding_currency="EUR", fx_rate=.92)
    assert t.fixings_needed(COUPON) == [("EUR-ESTR", START)]
    assert t.fixings_needed(date(2026, 12, 16)) == [
        ("BOND-UST", mid), ("EUR-ESTR", mid), ("FX-EURUSD", mid)]
    assert t.fixings_needed(END) == []
    with pytest.raises(ValueError, match="BOND-"):
        swap(reset_price_index="USD-SOFR")
    with pytest.raises(ValueError, match="BOND-"):
        swap(True, reset_price_indices=["BOND-A", "BOND-B"])
    with pytest.raises(ValueError, match="partially funded"):
        funded(reset_price_index="BOND-A")


def test_unpaid_coupon_survives_final_reset_in_usd_exposure():
    t = swap(funding_currency="EUR", fx_rate=.9, reset_schedule=[START, COUPON],
             coupon_treatment="paid", coupon_payment_gap=3)
    m = foreign_market(date(2026, 7, 16)).with_fixings([("FX-EURUSD", COUPON, 1.1)])
    b = h.Book([("t", t, 2.)], market=m)
    report = b.financing_risk(opening=foreign_market()).to_dict()
    assert report["exposure"] == pytest.approx([2*t.npv(m)*m.fx_rate_today("EUR", "USD")], abs=1e-6)
    paid = h.Book([("t", t, 2.)], market=foreign_market(date(2026, 7, 20)))
    assert paid.financing_risk(opening=foreign_market()).to_dict()["exposure"] == [0.]


@pytest.mark.parametrize("pay,sign", [(False, 1), (True, -1)])
@pytest.mark.parametrize("mode", ["mtm", "accrual"])
@pytest.mark.parametrize("index,quote", [("FX-EURUSD", 1/.9), ("FX-USDEUR", .9)])
def test_printed_reset_and_funding_reconcile_to_cash_on_flat_curves(pay, sign, mode, index, quote):
    # With zero yields the projected clean price is 100 and FX stays at .8.
    bond = P.fixed_rate_bond("USD", date(2026, 1, 1), date(2030, 1, 1), coupon=0.,
                             frequency="Annual", day_count="ACT/365.FIXED")
    t = P.bond_total_return_swap(
        bond, notional=FACE, initial_price=100., reset_schedule=[START, RESET, END],
        repo_key="GC", reset_price_index="BOND-ZERO", funding_currency="EUR",
        fx_rate=.8, fx_index=index, funding_rate=.036, funding_valuation=mode,
        side="payer" if pay else "receiver", haircut=.1, independent_amount=.2,
    )
    for day in [RESET, date(2026, 9, 16), date(2027, 3, 14), END]:
        zero = h.curves.DiscountCurve.flat(day, 0.)
        m = (h.MarketContext(day).with_discount("USD", zero).with_discount("EUR", zero)
             .with_repo_curve("GC", zero).with_fx_rates([("EUR", "USD", 1.25)])
             .with_fixings([("BOND-ZERO", RESET, 102.), (index, RESET, quote)]))
        days = ((END if mode == "mtm" else day) - RESET).days
        # Return EUR 800k - 918k, haircut refund EUR 80k, funding EUR 72/day.
        expected = sign * (-38000 - 72 * days) if day < END else 0
        assert t.npv(m) == pytest.approx(expected, abs=1e-7)
        assert sum(r["pv"] for r in rows(t, m)) == pytest.approx(expected, abs=1e-7)
        funding = h.bonds.trs_funding(t)
        assert funding["cash_out"] == pytest.approx(576000.)


@pytest.mark.parametrize("basket", [False, True])
def test_settlement_observations_follow_payment_window(basket):
    names = {"reset_price_indices": ["BOND-A"]} if basket else {"reset_price_index": "BOND-A"}
    t = swap(basket, **names, require_settlement_fixings=True,
             funding_currency="EUR", fx_rate=.9, fx_index="FX-EURUSD",
             funding_index="EUR-ESTR", funding_gearing=1.,
             coupon_treatment="paid", coupon_payment_gap=3, coupon_payment_calendar="USNY")
    t = pickle.loads(pickle.dumps(t))
    needed = h.bonds.trs_settlement_fixings
    paid = date(2026, 7, 20)
    assert needed(t, START, COUPON) == []
    assert needed(t, COUPON, paid) == [("FX-EURUSD", COUPON)]
    assert needed(t, paid, RESET) == [
        ("BOND-A", RESET), ("EUR-ESTR", START), ("FX-EURUSD", RESET)]
    assert needed(t, RESET, END) == [
        ("BOND-A", RESET), ("BOND-A", END), ("EUR-ESTR", RESET),
        ("FX-EURUSD", RESET), ("FX-EURUSD", date(2027, 1, 15)), ("FX-EURUSD", END)]
    assert needed(t, END, END) == []
    with pytest.raises(ValueError, match="precedes"):
        needed(t, END, START)
    with pytest.raises(ValueError, match="BOND-"):
        swap(basket, require_settlement_fixings=True)
    with pytest.raises(ValueError, match="funding_index"):
        swap(basket, **names, funding_gearing=1., require_settlement_fixings=True)


def test_required_settlement_fetches_coupon_fx_and_can_retry():
    from test_market_data_sources import Desk

    desk = Desk(fixings=False)
    t = funded(funding_currency="EUR", fx_rate=.9, coupon_treatment="paid",
               require_settlement_fixings=True)
    assert h.bonds.trs_settlement_fixings(t, START, RESET) == [("FX-EURUSD", COUPON)]
    m = h.MarketContext(START).with_data_source(desk)
    book = h.Book([("trs", t, 1.)], market=m)
    opening = date(2026, 6, 16)
    with pytest.raises(h.SnapshotError, match="FX-EURUSD"):
        book.explain_pnl(opening, COUPON)
    desk.with_fixings = True
    report = book.explain_pnl(opening, COUPON)
    assert report.cash() == pytest.approx(AMOUNT / .0431)


def test_default_settlement_keeps_opening_forecast_without_requesting_prints():
    from test_market_data_sources import Desk

    desk = Desk(fixings=False)
    t = funded(funding_currency="EUR", fx_rate=.9, coupon_treatment="paid")
    opening = date(2026, 6, 16)
    m = h.MarketContext(opening).with_data_source(desk)
    book = h.Book([("trs", t, 1.)], market=m)
    book.fetch_market_data(as_of=opening)
    projected = next(r["amount"] for r in rows(t, book.market_context())
                     if r["payment_date"] == COUPON)
    assert book.explain_pnl(opening, COUPON).cash() == pytest.approx(projected)
    assert all(len(request.fixings) == 0 for request in desk.asked)
