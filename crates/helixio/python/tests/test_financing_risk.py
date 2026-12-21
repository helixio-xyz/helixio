"""USD opening balances and changes in the position mark."""
from datetime import date
from math import exp

import pytest

import helixio as h


START = date(2026, 1, 15)
END = date(2026, 7, 15)


def market(fx=1.1, rate=.04, day=START):
    flat = h.curves.DiscountCurve.flat
    m = (h.MarketContext(day).with_discount("USD", flat(day, rate))
         .with_discount("EUR", flat(day, rate)).with_repo_curve("USD", flat(day, .03))
         .with_repo_curve("EUR", flat(day, .03)))
    return m.with_fx_rates([("EUR", "USD", fx)]) if fx else m


def bond(ccy="USD"):
    return h.products.fixed_rate_bond(ccy, START, date(2030, 1, 15), coupon=.04,
        frequency="Semiannual", day_count="ACT/365.FIXED")


@pytest.mark.parametrize("basket", [True, False])
def test_frame_converts_each_mark_and_keeps_initial_cash_at_opening_fx(basket):
    terms = dict(notional=100., reset_schedule=[START, END], repo_key="EUR", independent_amount=.2)
    b = bond("EUR")
    trade = (h.products.bond_basket_total_return_swap([{"bond": b, "weight": 1., "initial_price": 100.}], **terms) if basket
             else h.products.bond_total_return_swap(b, initial_price=100., **terms))
    opening, now = market(), market(1.2, .05)
    book = h.Book([("same", trade, 2.), ("same", trade, -1.)], market=now, reporting_currency="EUR")
    expected = trade.npv(now)*1.2 - trade.npv(opening)*1.1
    rows = book.financing_risk(opening=opening).to_dict()
    assert rows == book.risk().financing_risk(opening=opening).to_dict()
    assert rows == h.RiskPool(book, workers=1).risk_on(now).financing_risk(opening=opening).to_dict()
    assert rows["currency"] == ["USD", "USD"]
    assert rows["trade"] == ["same", "same"]
    for name, amount in dict(funding_amount=110., dirty_value=110., collateral_received=22.,
                             cash_out=88., mtm_move=expected, exposure=88.+expected).items():
        assert rows[name] == pytest.approx([2*amount, -amount])
    assert book.financing_risk().to_dict()["cash_out"] == pytest.approx([192., -96.])


def test_repo_sides_open_repo_and_balance_do_not_double_count_cash():
    t = h.templates.get("USD-GC-REPO")
    terms = dict(collateral=bond(), price=100., face=100., haircut=.1, rate=.04)
    trades = [t.repo(START, END, side=side, **terms) for side in ("reverse", "repo")]
    trades += [t.repo(START, "open", side="reverse", **terms),
               t.repo(START, END, side="reverse", valuation="accrual", **terms)]
    now = market(day=date(2026, 2, 15))
    book = h.Book([(str(i), trade, 1.) for i, trade in enumerate(trades)], market=now)
    rows = book.financing_risk().to_dict()
    assert rows["cash_out"] == pytest.approx([90., -90., 90., 90.])
    assert rows["dirty_value"] == pytest.approx([100., -100., 100., 100.])
    assert rows["exposure"] == pytest.approx([t.npv(now) for t in trades])
    assert rows["collateral_received"] == [0.]*4


def test_forward_has_no_initial_cash_and_loan_has_signed_principal():
    m = market()
    fwd = h.products.bond_forward(bond(), notional=100., strike=99., forward_date=END,
                                  settlement_date=END, repo_key="USD")
    schedule = h.dates.Schedule.from_dates([START, END])
    loan = h.products.money_market(schedule, "USD", kind="loan", direction="borrow",
                                    notional=100., rate=.04, day_count="ACT/360")
    book = h.Book([("F", fwd, 1.), ("L", loan, 1.)], market=m)
    rows = book.risk().financing_risk().to_dict()
    assert rows["cash_out"] == [0., -100.]
    assert rows["exposure"] == pytest.approx([fwd.npv(m), -100.+loan.npv(m)])
    assert book.financing_risk(opening=m).to_dict()["mtm_move"] == [0., 0.]


def test_missing_usd_rate_fails_only_when_requesting_financing():
    swap = h.products.bond_total_return_swap(bond("EUR"), initial_price=100., repo_key="EUR",
        reset_schedule=[START, END], notional=100.)
    frame = h.Book([("euro", swap, 1.)], market=market(None)).risk()
    with pytest.raises(h.PricingError, match="euro"):
        frame.financing_risk()


def test_paid_upfront_does_not_reappear_in_the_mtm_move():
    opening = market()
    now = market(day=date(2026, 2, 15))
    trade = h.products.bond_total_return_swap(bond(), initial_price=100., notional=100.,
        reset_schedule=[START, END], subproduct="fully_funded", independent_amount=.2)
    book = h.Book([("pass-through", trade, 1.)], market=now)
    report = book.financing_risk(opening=opening).to_dict()
    assert report["cash_out"] == [80.]
    assert report["independent_amount"] == [20.]
    assert report["exposure"] == pytest.approx([80. + trade.npv(now) - 100. - trade.npv(opening)])
    assert h.Book([("end", trade, 1.)], market=market(day=END)).financing_risk().to_dict()["exposure"] == [0.]
    with pytest.raises(h.PricingError, match="later"):
        book.financing_risk(opening=market(day=END))


def test_cache_and_pool_keep_financing_positions():
    now = market()
    t = h.templates.get("USD-GC-REPO")
    loan = t.securities_loan(START, END, side="lend", security=bond(), price=100.,
                              face=100., fee=.004)
    tri = t.tri_party_repo(START, END, side="reverse", cash=90., repo_key="TRIPARTY-UST",
                            allocation=[(bond(), 100., .05)], rate=.02)
    book = h.Book([("loan", loan, 1.), ("tri", tri, 1.)], market=now)
    expected = book.financing_risk().to_dict()
    assert expected["cash_out"] == [0., 90.]
    assert expected["product"] == ["SecuritiesLoan", "TriPartyRepo"]
    cached, _ = h.BookCache(book, now, workers=1).risk_on(now)
    assert cached.financing_risk().to_dict() == expected
    assert h.RiskPool(book, workers=1).risk_on(now).financing_risk().to_dict() == expected


@pytest.mark.parametrize("basis", ["clean", "dirty"])
@pytest.mark.parametrize("contract_fx", [.85, .92])
def test_cross_currency_repo_values_each_leg_in_its_own_currency(basis, contract_fx):
    start = date(2026, 3, 16)
    end = date(2026, 9, 15)
    opening = market(1.08, day=start)
    now = market(1.18, day=date(2026, 6, 15))
    trade = h.templates.get("EUR-GC-REPO").repo(
        start, end, side="reverse", collateral=bond(), face=1e6, price=99.5,
        margin_basis=basis, fx_rate=contract_fx, haircut=.10, rate=.035)
    book = h.Book([("cross", trade, 1.)], market=now, reporting_currency="USD")
    report = book.risk().financing_risk(opening=opening).to_dict()
    accrued = 1e6 * .04 * (start-START).days / 365 if basis == "clean" else 0.
    assert report["dirty_value"] == pytest.approx([995000. + accrued])
    assert report["cash_out"] == pytest.approx([995000. * contract_fx * .90 * 1.08])
    rows = trade.cashflow_records(now).to_dict()
    j = rows["kind"].index("ManufacturedCoupon")
    assert rows["currency"][j] == "USD"
    assert rows["discount_factor"][j] == pytest.approx(
        exp(-.04 * (END-date(2026, 6, 15)).days / 365))


@pytest.mark.parametrize("side,sign", [("lend", 1), ("borrow", -1)])
def test_loan_cash_collateral_haircut_and_usd_risk(side, sign):
    t = h.templates.get("EUR-GC-REPO")
    terms = dict(side=side, security=bond("EUR"), price=100., face=100., fee=.004)
    trade = t.securities_loan(START, END, rebate=0., haircut=.10, **terms)
    equivalent = t.securities_loan(START, END, rebate=0., margin_ratio=1 / .9, **terms)
    m = market()
    assert trade.npv(m) == equivalent.npv(m)
    assert h.bonds.repo_margin(trade, m, price=100.).haircut == pytest.approx(.1)
    assert h.bonds.repo_margin_call(trade, m, price=98.)["transfer"] == pytest.approx(-2 * sign)
    book = h.Book([("loan", trade, 2.)], market=m)
    rows = book.financing_risk(opening=m).to_dict()
    assert rows["collateral_received"] == pytest.approx([sign * 198.])
    assert rows["independent_amount"] == [0.]
    assert rows["cash_out"] == pytest.approx([-sign * 198.])
    assert rows["exposure"] == pytest.approx(rows["cash_out"])
    assert rows["dirty_value"] == pytest.approx([-sign * 220.])
    settled = h.Book([("loan", trade, 2.)], market=market(day=END))
    assert settled.financing_risk(opening=m).to_dict()["exposure"] == [0.]
    with pytest.raises(ValueError, match="mutually exclusive"):
        t.securities_loan(START, END, rebate=.01, margin_ratio=1., haircut=.1, **terms)
    with pytest.raises(ValueError, match="rebate"):
        t.securities_loan(START, END, haircut=.1, **terms)


def margin_book(ids=("long", "short"), day=START):
    trade = h.products.bond_total_return_swap(
        bond(), notional=100., initial_price=100., reset_schedule=[START, END],
        repo_key="USD", independent_amount=.2)
    return h.Book([(ids[0], trade, 2.), (ids[1], trade, -1.)], market=market(day=day))


def test_margin_is_position_level_and_pending_only_affects_next_call():
    book = margin_book()
    opening = market()
    base = book.financing_risk(opening=opening).to_dict()
    assert base["net_exposure"] == base["exposure"] == [160., -80.]
    assert base["margin_call"] == [0., 0.]
    terms = dict(opening=opening,
                 margin=h.MarginAgreement(counterparty_threshold=10., own_threshold=5.,
                                          minimum_transfer=20.),
                 variation_margin={"long": 100., "short": -50.},
                 pending_margin={"long": 30., "short": -6.})
    rows = book.financing_risk(**terms).to_dict()
    assert rows == book.risk().financing_risk(**terms).to_dict()
    assert rows == h.RiskPool(book, workers=1).risk_on(opening).financing_risk(**terms).to_dict()
    assert rows["exposure"] == base["exposure"]
    assert rows["independent_amount"] == [40., -20.]
    assert rows["variation_margin"] == [100., -50.]
    assert rows["pending_margin"] == [30., -6.]
    assert rows["net_exposure"] == [60., -30.]
    # Required balances +150 and -75 versus +130 and -56 committed.
    assert rows["margin_call"] == [20., 0.]
    override = {"long": None, "short": h.MarginAgreement(own_threshold=4.)}
    changed = book.financing_risk(**terms, trade_margin=override).to_dict()
    assert changed["margin_call"] == [0., -20.]
    assert changed["net_exposure"] == rows["net_exposure"]
    assert book.financing_risk(opening=opening).to_dict() == base


def test_zero_exposure_releases_remaining_margin():
    rows = margin_book(day=END).financing_risk(
        margin=h.MarginAgreement(), variation_margin={"long": 5., "short": -10.}).to_dict()
    assert rows["exposure"] == [0., 0.]
    assert rows["net_exposure"] == rows["margin_call"] == [-5., 10.]


def test_margin_configuration_rejects_ambiguous_or_invalid_balances():
    book = margin_book(("same", "same"))
    assert len(book.financing_risk(margin=h.MarginAgreement())) == 2
    for name, value in [("variation_margin", 1.), ("pending_margin", 2.), ("trade_margin", None)]:
        with pytest.raises(h.PricingError, match="ambiguous"):
            book.financing_risk(**{name: {"same": value}})
    with pytest.raises(h.PricingError, match="unknown"):
        book.financing_risk(trade_margin={"absent": None})
    with pytest.raises(h.PricingError, match="non-finite"):
        margin_book().financing_risk(variation_margin={"long": float("nan")})
    for key in ["independent_amount", "initial_balance", "settlement_lag", "margin_period"]:
        with pytest.raises(h.PricingError, match="agreement"):
            book.financing_risk(margin=h.MarginAgreement(**{key: 1}))


def test_repo_margin_uses_current_exposure_and_preserves_haircut():
    template = h.templates.get("USD-GC-REPO")
    terms = dict(collateral=bond(), price=100., face=100., haircut=.1, rate=.04)
    trades = [template.repo(START, END, side=side, **terms) for side in ("reverse", "repo")]
    now = market(day=date(2026, 2, 15))
    book = h.Book([("reverse", trades[0], 1.), ("repo", trades[1], 1.)], market=now)
    rows = book.financing_risk(margin=h.MarginAgreement(counterparty_threshold=5., own_threshold=3.),
                               variation_margin={"reverse": 10., "repo": -4.}).to_dict()
    assert rows["cash_out"] == pytest.approx([90., -90.])
    assert rows["independent_amount"] == [0., 0.]
    lent, borrowed = (trade.npv(now) for trade in trades)
    assert rows["net_exposure"] == pytest.approx([lent - 10., borrowed + 4.])
    assert rows["margin_call"] == pytest.approx([lent - 15., borrowed + 7.])
