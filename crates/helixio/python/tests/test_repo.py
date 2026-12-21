"""A repo through the package: drafted from a template, marked on a spread
chain, read for its margin and package, and risked onto the base and the
spreads.

Python == Rust is held in the binding's
own parity suite (`a_repo_crosses_identically`).
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve, on

D = datetime.date
VALUATION = D(2026, 7, 1)
DATES = [D(2028, 7, 1), D(2038, 7, 1)]
ISIN = "US0000000003"


def bond() -> hlx.products.FixedRateBond:
    return hlx.products.fixed_rate_bond(
        "USD", D(2025, 5, 15), D(2033, 8, 15), coupon=0.04, frequency="SemiAnnual",
        day_count="ACT/ACT.ICMA",
    )


def gc() -> hlx.curves.RepoSpreadCurve:
    return hlx.curves.RepoSpreadCurve(VALUATION, [(D(2026, 8, 1), 0.0003), (D(2026, 10, 1), 0.0005)])


def special() -> hlx.curves.RepoSpreadCurve:
    return hlx.curves.RepoSpreadCurve(
        VALUATION, [(D(2026, 8, 1), -0.0220), (D(2026, 10, 1), -0.0150)]
    )


def market() -> hlx.MarketContext:
    sofr = flat_curve(VALUATION, 0.042, DATES)
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", sofr)
        .with_projection("USD-SOFR", sofr)
        .with_repo_spread("USD", gc(), "discount(USD)")
        .with_repo_spread(ISIN, special(), "repo(USD)")
    )


def reverse(**overrides) -> hlx.Instrument:
    terms = dict(
        side="reverse",
        collateral=bond(),
        price=99.5,
        rate=0.02,
        face=10_000_000.0,
        isin=ISIN,
    )
    terms.update(overrides)
    return hlx.templates.get("USD-GC-REPO").repo(D(2026, 7, 2), D(2026, 9, 30), **terms)


def test_a_repo_and_its_reverse_value_opposite():
    m = market()
    lend = reverse()
    borrow = reverse(side="repo")
    assert lend.npv(m) == -borrow.npv(m)
    assert lend.product().code() == "Repo"


def test_the_spellings_are_closed():
    with pytest.raises(ValueError, match="side"):
        reverse(side="lend")
    with pytest.raises(ValueError, match="coupon treatment"):
        reverse(coupons="bsb")
    with pytest.raises(ValueError, match="exactly one of rate"):
        reverse(spread=0.0004)
    with pytest.raises(ValueError, match="exactly one of face"):
        reverse(cash=1_000_000.0)
    with pytest.raises(ValueError, match="price basis"):
        reverse(margin_basis="mid")


def test_a_template_drafts_with_a_tenor_and_its_conventions():
    gbp_bond = hlx.products.fixed_rate_bond(
        "GBP", D(2025, 1, 22), D(2034, 1, 22), coupon=0.0425, frequency="SemiAnnual",
        day_count="ACT/ACT.ICMA",
    )
    repo = hlx.templates.get("GBP-GC-REPO").repo(
        VALUATION, "1M", side="repo", collateral=gbp_bond, price=98.0, spread=0.0005, cash=1e6
    )
    assert ("end", D(2026, 8, 3)) in repo.contract_dates()
    assert ("projection", "GBP-SONIA") in repo.market_data_needs()


def test_a_floating_repo_at_the_curve_spread_is_at_par():
    sofr = flat_curve(VALUATION, 0.042, DATES)
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", sofr)
        .with_projection("USD-SOFR", sofr)
        .with_repo_spread("USD", hlx.curves.RepoSpreadCurve(VALUATION, [(D(2026, 8, 1), 0.0004)]), "discount(USD)")
    )
    repo = hlx.templates.get("USD-GC-REPO").repo(VALUATION, "3M", side="reverse", collateral=bond(), price=100.0,
        spread=0.0004, cash=1e6,
    )
    assert abs(repo.npv(m)) < 1e-10 * 1e6
    assert abs(repo.par_spread(m) - 0.0004) < 1e-14


def test_a_spread_from_term_repo_rates_reprices_each_repo_at_par():
    sofr = flat_curve(VALUATION, 0.042, DATES)
    rates = {"1M": 0.0431, "3M": 0.0438, "6M": 0.0441}

    def term(tenor: str, rate: float) -> hlx.Instrument:
        return hlx.templates.get("USD-GC-REPO").repo(
            VALUATION, tenor, side="reverse", collateral=bond(), price=100.0, rate=rate, cash=1e6
        )

    quotes = [(dict(term(t, r).contract_dates())["end"], r) for t, r in rates.items()]
    gc = hlx.curves.RepoSpreadCurve.from_term_rates(sofr, quotes)
    assert gc.reference_date() == VALUATION
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", sofr)
        .with_projection("USD-SOFR", sofr)
        .with_repo_spread("USD", gc, "discount(USD)")
    )
    for tenor, rate in rates.items():
        assert abs(term(tenor, rate).npv(m)) < 1e-9 * 1e6, tenor


def test_an_open_repo_is_the_repo_ending_the_next_business_day():
    m = market()
    held = hlx.templates.get("USD-GC-REPO").repo(
        D(2026, 6, 1), "open", side="reverse", collateral=bond(), price=99.5, rate=0.02,
        face=10_000_000.0, isin=ISIN,
    )
    assert held.product().code() == "OpenRepo"
    assert dict(held.contract_dates()) == {"start": D(2026, 6, 1)}
    # Valued on Wednesday 1 July 2026, it ends Thursday 2 July.
    dated = hlx.templates.get("USD-GC-REPO").repo(
        D(2026, 6, 1), D(2026, 7, 2), side="reverse", collateral=bond(), price=99.5, rate=0.02,
        face=10_000_000.0, isin=ISIN,
    )
    assert held.npv(m) == dated.npv(m)
    agreed = hlx.bonds.terminate_repo(held, D(2026, 7, 2))
    assert agreed.product() == hlx.products.ProductKind.Repo
    assert agreed.npv(m) == dated.npv(m)
    assert dict(held.contract_dates()) == {"start": D(2026, 6, 1)}
    assert hlx.bonds.repo_margin(held, m) == hlx.bonds.repo_margin(dated, m)
    assert hlx.bonds.package_value(held, m) == hlx.bonds.package_value(dated, m)
    with pytest.raises(ValueError, match="OpenRepo"):
        hlx.bonds.terminate_repo(agreed, "2026-07-06")
    for invalid in ["2026-06-01", "2026-07-03", "2026-07-04", "2033-08-16"]:
        with pytest.raises(ValueError):
            hlx.bonds.terminate_repo(held, invalid)
    rows = held.cashflow_records(m).to_dict()
    assert sum(rows["pv"]) == pytest.approx(held.npv(m), rel=1e-12)
    with pytest.raises(ValueError, match="interim"):
        hlx.templates.get("USD-GC-REPO").repo(
            D(2026, 6, 1), "open", side="reverse", collateral=bond(), price=99.5, rate=0.02,
            face=1e6, interest_dates=[D(2026, 6, 15)],
        )


def test_open_repo_par_rate_uses_the_rolled_end():
    trade = hlx.templates.get("USD-GC-REPO").repo(
        VALUATION, "open", side="reverse", collateral=bond(), price=100, cash=1e6,
        rate=0.036, haircut=0.10, isin=ISIN,
    )
    dated = hlx.bonds.terminate_repo(trade, "2026-07-02")
    m = market()
    assert hlx.bonds.package_par_rate(trade, m) == hlx.bonds.package_par_rate(dated, m)
    assert hlx.bonds.repo_margin(trade, m).haircut == pytest.approx(0.10)


def test_open_repo_requests_fixings_since_start_until_termination():
    start, second = D(2026, 6, 29), D(2026, 6, 30)
    trade = hlx.templates.get("USD-GC-REPO").repo(
        start, "open", side="reverse", collateral=bond(), price=100, cash=1e6,
        spread=0.001, valuation="accrual",
    )
    end = D(2026, 7, 6)
    dated = hlx.bonds.terminate_repo(trade, end)
    m = market().with_fixings([("USD-SOFR", start, 0.04), ("USD-SOFR", second, 0.041)])
    expected = 1e6 * ((1 + 0.04 / 360) * (1 + 0.041 / 360) + 0.001 * 2 / 360)
    for position in (trade, dated):
        assert position.fixings_needed(VALUATION) == [("USD-SOFR", start), ("USD-SOFR", second)]
        assert position.npv(m) == pytest.approx(expected, abs=1e-6)
    assert dated.fixings_needed(end) == []


def test_a_cross_currency_repo_values_its_cash_and_margins_at_spot():
    estr = flat_curve(VALUATION, 0.021, DATES)
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, 0.042, DATES))
        .with_discount("EUR", estr)
        .with_repo_spread("EUR", hlx.curves.RepoSpreadCurve(VALUATION, [(D(2026, 10, 1), 0.0002)]), "discount(EUR)")
        .with_fx_rates([("EUR", "USD", 1.08)])
    )

    def eur_repo(collateral, **kw):
        return hlx.templates.get("EUR-GC-REPO").repo(
            D(2026, 7, 2), D(2026, 9, 30), side="reverse", collateral=collateral, price=99.5,
            rate=0.02, cash=1e6, margin_ratio=1.02, **kw
        )

    xccy = eur_repo(bond(), fx_rate=1.10)
    euro_bond = hlx.products.fixed_rate_bond(
        "EUR", D(2025, 5, 15), D(2033, 8, 15), coupon=0.04, frequency="SemiAnnual",
        day_count="ACT/ACT.ICMA",
    )
    assert xccy.npv(m) == eur_repo(euro_bond).npv(m)
    foreign = hlx.templates.get("EUR-GC-REPO").repo(
        D(2026, 7, 2), D(2026, 9, 30), side="reverse", collateral=bond(), price=99.5,
        rate=.02, face=1e6, fx_rate=1.10, haircut=.10,
    )
    expected = 1e6 * .995 * 1.10 * .90
    assert foreign.cashflow_records(m).to_dict()["amount"][0] == pytest.approx(expected, abs=1e-7)
    assert hlx.bonds.repo_margin(foreign, m, price=99.5).haircut == pytest.approx(.10)
    margin = hlx.bonds.repo_margin(xccy, m, price=99.5)
    nominal = 1e6 * 1.02 * 100.0 / (99.5 * 1.10)
    assert margin.collateral_value == pytest.approx(nominal * 99.5 / 100.0 / 1.08, rel=1e-12)
    live = hlx.templates.get("EUR-GC-REPO").repo(
        VALUATION, D(2026, 9, 30), side="reverse", collateral=bond(), price=100,
        face=1e6, rate=.02, fx_rate=0.92, haircut=.10,
    )
    replaced = hlx.bonds.substitute_repo_collateral(live, collateral=bond(), face=900_000)
    assert replaced.npv(m) == live.npv(m)
    call = hlx.bonds.repo_margin_call(replaced, m, price=100)
    assert call["transfer"] == pytest.approx(920_000 - 900_000 / 1.08, abs=1e-6)
    with pytest.raises(ValueError, match="currency"):
        hlx.bonds.substitute_repo_collateral(live, collateral=euro_bond, face=900_000)
    # On its own curve the bond's legs net out: the package is the cash leg.
    assert hlx.bonds.package_value(xccy, m) == pytest.approx(xccy.npv(m), abs=1e-6)
    with pytest.raises(ValueError, match="FX rate"):
        eur_repo(bond())


def test_a_securities_loan_earns_its_fee_and_against_cash_is_the_repo_too():
    m = market()
    t = hlx.templates.get("USD-GC-REPO")

    def loan(side, **kw):
        return t.securities_loan(
            D(2026, 7, 2), D(2026, 9, 30), side=side, security=bond(), price=99.5,
            face=10_000_000.0, fee=0.004, isin=ISIN, **kw
        )

    lent = loan("lend")
    assert lent.product().code() == "SecuritiesLoan"
    assert lent.npv(m) > 0.0
    assert lent.npv(m) == pytest.approx(-loan("borrow").npv(m), abs=1e-9)
    repo = t.repo(
        D(2026, 7, 2), D(2026, 9, 30), side="repo", collateral=bond(), price=99.5, rate=0.01,
        face=10_000_000.0, isin=ISIN,
    )
    assert loan("lend", rebate=0.01).npv(m) == pytest.approx(repo.npv(m) + lent.npv(m), abs=1e-6)
    with pytest.raises(ValueError, match="lend"):
        loan("repo")
    monthly = loan("lend", interest_dates=[D(2026, 7, 31), D(2026, 8, 31)])
    assert monthly.npv(m) > lent.npv(m), "the fee paid monthly is paid sooner"


def test_a_tri_party_repo_values_its_cash_leg_and_margins_its_basket():
    m = market()
    t = hlx.templates.get("USD-GC-REPO")
    tri = t.tri_party_repo(
        D(2026, 7, 2), D(2026, 9, 30), side="reverse", cash=1e7, repo_key="TRIPARTY-UST",
        allocation=[(bond(), 6e6, 0.02), (bond(), 5e6, 0.05)], rate=0.02,
    )
    assert tri.product().code() == "TriPartyRepo"
    plain = t.repo(
        D(2026, 7, 2), D(2026, 9, 30), side="reverse", collateral=bond(), price=100.0, rate=0.02,
        cash=1e7,
    )
    assert tri.npv(m) == plain.npv(m)
    margin = hlx.bonds.repo_margin(tri, m)
    assert margin.collateral_value - margin.required == pytest.approx(margin.excess, abs=1e-6)
    with pytest.raises(hlx.PricingError):
        hlx.bonds.repo_margin(tri, m, price=99.0)
    with pytest.raises(ValueError, match="allocation"):
        t.tri_party_repo(D(2026, 7, 2), D(2026, 9, 30), side="reverse", cash=1e7,
                         repo_key="TRIPARTY-UST", allocation=[], rate=0.02)


def test_margin_and_package_read_beside_the_value():
    m = market()
    repo = reverse(margin_ratio=1.02, coupons="classic")
    margin = hlx.bonds.repo_margin(repo, m)
    assert "excess=" in repr(margin) and margin == hlx.bonds.repo_margin(repo, m)
    assert margin.haircut == pytest.approx(1 - 1 / 1.02, abs=1e-16)
    screen = hlx.bonds.repo_margin(repo, m, price=99.5)
    assert screen.collateral_value == pytest.approx(10_000_000.0 * 99.5 / 100.0)
    # A classic package is its cash leg: the collateral leg nets to nothing.
    assert hlx.bonds.package_value(repo, m) == pytest.approx(repo.npv(m), rel=1e-10)
    with pytest.raises(ValueError, match="Repo"):
        hlx.bonds.repo_margin(hlx.templates.get("USD-SOFR-DEPO").money_market(VALUATION, D(2026, 8, 3), kind="deposit", direction="lend", rate=0.04, notional=1e6), m)


def test_records_show_the_manufactured_coupon_outside_the_value():
    m = market()
    repo = reverse()
    rows = repo.cashflow_records(m).to_dict()
    assert rows["kind"] == ["Principal", "Repayment", "ManufacturedCoupon"]
    valued = [pv for pv, d in zip(rows["pv"], rows["direction"]) if d != "Informational"]
    assert sum(valued) == pytest.approx(repo.npv(m), rel=1e-12)


def test_risk_lands_on_the_base_and_on_each_spread():
    m = market()
    book = hlx.Book().add("REPO-1", reverse(), 1.0)
    table = on(book, m).report([hlx.risk.rates.DV01_BY_CURVE, hlx.risk.rates.REPO01]).to_dict()
    by_measure = {}
    for measure, curve, value in zip(table["measure"], table["curve"], table["value"]):
        by_measure.setdefault(measure, {})[curve] = value
    assert by_measure["DV01_BY_CURVE"].get("discount(USD)", 0.0) != 0.0
    assert by_measure["REPO01"] != {}


def test_a_spread_chain_reads_back_and_repins_to_an_equal_market():
    m = market()
    assert ("repo", "USD") in m.contents()
    assert ("repo", ISIN) in m.contents()
    assert m.repo_base(ISIN) == "repo(USD)"
    assert m.repo_base("USD") == "discount(USD)"
    rebuilt = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", m.curve("discount(USD)"))
        .with_projection("USD-SOFR", m.curve("projection(USD-SOFR)"))
        .with_repo_spread("USD", m.curve("repo(USD)"), m.repo_base("USD"))
        .with_repo_spread(ISIN, m.curve(f"repo({ISIN})"), m.repo_base(ISIN))
    )
    assert rebuilt == m
    with pytest.raises(ValueError, match="with_repo_curve"):
        m.with_repo_spread("X", m.curve("discount(USD)"), "discount(USD)")
    with pytest.raises(ValueError, match="discount"):
        m.with_repo_spread("X", gc(), "projection(USD-SOFR)")
    # The spread read back is not a rate curve: as one it would discount off
    # the spread alone, so every pin refuses it.
    spread = m.curve("repo(USD)")
    for pin in (
        lambda: m.with_discount("EUR", spread),
        lambda: m.with_projection("USD-SOFR", spread),
        lambda: m.with_repo_curve("X", spread),
    ):
        with pytest.raises(ValueError, match="with_repo_spread"):
            pin()


def test_an_interest_schedule_pays_each_period_fixed_or_floating():
    m = market()
    repo = reverse(interest_dates=[D(2026, 8, 14)])
    rows = repo.cashflow_records(m).to_dict()
    assert rows["kind"].count("Interest") == 1
    valued = [pv for pv, d in zip(rows["pv"], rows["direction"]) if d != "Informational"]
    assert sum(valued) == pytest.approx(repo.npv(m), rel=1e-12)
    assert repo.npv(m) != reverse().npv(m)
    with pytest.raises(ValueError):
        reverse(interest_dates=[D(2026, 9, 30)])
    # A floating repo compounds each period on its own strip.
    floating = reverse(rate=None, spread=0.0004, interest_dates=[D(2026, 8, 14)])
    rows = floating.cashflow_records(m).to_dict()
    assert rows["kind"].count("Interest") == 1
    valued = [pv for pv, d in zip(rows["pv"], rows["direction"]) if d != "Informational"]
    assert sum(valued) == pytest.approx(floating.npv(m), rel=1e-12)


def test_repo_balance_modes_and_marks():
    import math
    import pickle

    m = market()
    modes = hlx.products.RepoValuation
    n = 9_950_000
    expected = {
        modes.NetCash: reverse().npv(m),
        modes.OutstandingCash: reverse().npv(m) + n * m.repo_discount(ISIN, D(2026, 7, 2)),
        modes.Accrual: n,
    }
    assert reverse(valuation="net_cash").npv(m) == expected[modes.NetCash]
    dirty = hlx.bonds.repo_margin(reverse(margin_basis="dirty"), m).collateral_value
    for mode in modes.members():
        assert reverse(valuation=mode).npv(m) == reverse(valuation=mode.code()).npv(m)
        for security in (False, True):
            if security and mode == modes.NetCash:
                with pytest.raises(ValueError, match="include_security_leg"):
                    reverse(valuation=mode, include_security_leg=True)
                continue
            trade = reverse(valuation=mode, include_security_leg=security, margin_basis="clean")
            value = expected[mode] - (dirty if security else 0)
            assert abs(trade.npv(m) - value) < 1e-6
            assert pickle.loads(pickle.dumps(trade)).npv(m) == trade.npv(m)
            rows = trade.cashflow_records(m).to_dict()
            assert abs(sum(v for v in rows["pv"] if math.isfinite(v)) - value) < 1e-6
            assert ("SecurityMark" in rows["kind"]) == security
            assert abs(hlx.bonds.package_value(trade, m) - expected[modes.NetCash]) < 1e-6
    with pytest.raises(ValueError, match="classic"):
        reverse(valuation="accrual", coupons="buy_sell_back")
    with pytest.raises(ValueError, match="accrual"):
        reverse(valuation="unknown")


def test_book_repo_valuation_overrides_only_unset_trades():
    import pickle

    m = market()
    other = m.with_repo_spread(ISIN, hlx.curves.RepoSpreadCurve(
        VALUATION, [(D(2026, 8, 1), -0.01), (D(2026, 10, 1), -0.01)]
    ), "repo(USD)")
    trade = reverse()
    mtm = hlx.Book([("held", trade, 1.0)], market=m)
    accrual = hlx.Book([("held", trade, 1.0)], market=m, repo_valuation=hlx.products.RepoValuation.Accrual)
    assert mtm.npv() == trade.npv(m)
    assert accrual.npv() == 9_950_000
    move = trade.npv(other) - trade.npv(m)
    assert abs(move) > 1
    assert hlx.risk.explain_pnl(mtm, m, other).actual() == pytest.approx(move)
    assert hlx.risk.explain_pnl(accrual, m, other).actual() == 0
    assert hlx.risk.predicted_pnl(accrual, m, other).actual() == 0
    restored = pickle.loads(pickle.dumps(accrual))
    restored.add("another", trade)
    restored.extend([("explicit", reverse(valuation="net_cash"), 1.0)])
    assert restored.npv() == pytest.approx(2 * accrual.npv() + mtm.npv(), abs=1e-6)
    assert hlx.risk.explain_pnl(restored, m, other).actual() == pytest.approx(move, abs=1e-6)
    assert hlx.Book(repo_valuation="outstanding_cash", market=m).add("held", trade).npv() == reverse(
        valuation="outstanding_cash"
    ).npv(m)


def test_accrual_book_pnl_includes_paid_interest_and_final_principal_once():
    from test_market_data_sources import Desk

    start, interim, end = D(2026, 6, 1), D(2026, 7, 10), D(2026, 9, 30)
    trade = hlx.templates.get("USD-GC-REPO").repo(
        start, end, side="reverse", collateral=bond(), price=100, cash=1e6, rate=0.036,
        interest_dates=[interim],
    )
    m = hlx.MarketContext(VALUATION).with_data_source(Desk())
    book = hlx.Book([("reverse", trade, 1.0)], repo_valuation="accrual", market=m)
    assert book.npv() == pytest.approx(1_003_000, abs=1e-6)
    first = book.explain_pnl(VALUATION, interim)
    assert first.cash() == pytest.approx(3900, abs=1e-6)
    assert first.actual() == pytest.approx(900, abs=1e-6)
    last = book.explain_pnl(interim, end)
    assert last.after() == 0
    assert last.cash() == pytest.approx(1_008_200, abs=1e-6)
    assert last.actual() == pytest.approx(8200, abs=1e-6)


def test_accrual_uses_overnight_prints_since_the_last_payment():
    start = D(2026, 6, 26)
    paid = D(2026, 6, 29)
    trade = hlx.templates.get("USD-GC-REPO").repo(
        start, D(2026, 9, 30), side="reverse", collateral=bond(), price=100, cash=1e6,
        spread=0.001, interest_dates=[paid], valuation="accrual",
    )
    assert trade.fixings_needed(paid) == []
    assert trade.fixings_needed(VALUATION) == [("USD-SOFR", paid), ("USD-SOFR", D(2026, 6, 30))]
    m = market().with_fixings([("USD-SOFR", paid, 0.04), ("USD-SOFR", D(2026, 6, 30), 0.041)])
    expected = 1e6 * ((1 + 0.04 / 360) * (1 + 0.041 / 360) + 0.001 * 2 / 360)
    assert abs(trade.npv(m) - expected) < 1e-6


@pytest.mark.parametrize("end", [VALUATION, D(2026, 6, 30)])
@pytest.mark.parametrize("side", ["repo", "reverse"])
def test_settled_repo_releases_margin_without_curves_or_fixings(end, side):
    t = hlx.templates.get("USD-GC-REPO")
    start = D(2026, 6, 1)
    m = hlx.MarketContext(VALUATION)
    trade = t.repo(
        start, end, side=side, collateral=bond(), price=100, cash=1e6, haircut=0.1,
        spread=0.001, interest_dates=[D(2026, 6, 15)],
    )
    assert trade.fixings_needed(VALUATION) == []
    expected = dict(exposure=0, required=0, collateral_value=0, excess=0, haircut=0.1)
    for margin in (hlx.bonds.repo_margin(trade, m), hlx.bonds.repo_margin(trade, m, price=101)):
        for key, value in expected.items():
            assert getattr(margin, key) == pytest.approx(value)
    tri = t.tri_party_repo(
        start, end, side=side, cash=1e6, repo_key="TRIPARTY-UST",
        allocation=[(bond(), 1.1e6, 0.05)], spread=0.001,
    )
    assert tri.fixings_needed(D(2026, 6, 2)) == [("USD-SOFR", start)]
    assert tri.fixings_needed(VALUATION) == []
    margin = hlx.bonds.repo_margin(tri, m)
    assert all(getattr(margin, key) == 0 for key in ("exposure", "required", "collateral_value", "excess"))


def test_open_repo_accrues_through_today_without_a_synthetic_repayment():
    from test_market_data_sources import Desk

    trade = hlx.templates.get("USD-GC-REPO").repo(
        D(2026, 6, 1), "open", side="reverse", collateral=bond(), price=100, cash=1e6, rate=0.036
    )
    m = hlx.MarketContext(VALUATION).with_data_source(Desk())
    book = hlx.Book([("open", trade, 1.0)], repo_valuation="accrual", market=m)
    result = book.explain_pnl(VALUATION, D(2026, 7, 6))
    assert result.cash() == 0.0
    assert result.actual() == pytest.approx(500, abs=1e-6)

    end = D(2026, 7, 6)
    closed = hlx.bonds.terminate_repo(trade, end)
    settled = hlx.Book([("closed", closed, 1.0)], repo_valuation="accrual", market=m)
    last = settled.explain_pnl(VALUATION, end)
    assert last.cash() == pytest.approx(1_003_500, abs=1e-6)
    assert last.actual() == pytest.approx(500, abs=1e-6)
    assert settled.explain_pnl(end, D(2026, 7, 7)).cash() == 0


@pytest.mark.parametrize("side", ["repo", "reverse"])
def test_buy_sell_back_package_rate_reprices_full_exchange(side):
    m = market()
    terms = dict(side=side, coupons="buy_sell_back")
    trade = reverse(**terms)
    quote = hlx.bonds.package_par_rate(trade, m)
    assert quote < trade.par_rate(m)
    assert abs(hlx.bonds.package_value(reverse(rate=quote, **terms), m)) < 1e-6
    assert abs(reverse(rate=trade.par_rate(m), **terms).npv(m)) < 1e-6


def test_classic_package_rate_uses_complete_exchanges():
    m = market()
    for mode in hlx.products.RepoValuation.members():
        assert hlx.bonds.package_par_rate(reverse(valuation=mode), m) == pytest.approx(
            reverse().par_rate(m), abs=1e-12
        )
    dates = [D(2026, 8, 14)]
    quote = hlx.bonds.package_par_rate(reverse(interest_dates=dates), m)
    assert abs(hlx.bonds.package_value(reverse(rate=quote, interest_dates=dates), m)) < 1e-6


def test_package_rate_requires_an_unsettled_fixed_opening():
    m = market()
    with pytest.raises(hlx.PricingError, match="package_par_rate"):
        hlx.bonds.package_par_rate(reverse(rate=None, spread=0.0004), m)
    started = hlx.templates.get("USD-GC-REPO").repo(
        D(2026, 6, 30), D(2026, 9, 30), side="repo", collateral=bond(), price=99.5,
        face=1e6, rate=0.02, isin=ISIN,
    )
    with pytest.raises(hlx.PricingError, match="after opening"):
        hlx.bonds.package_par_rate(started, m)


@pytest.mark.parametrize("side", ["repo", "reverse"])
@pytest.mark.parametrize("basis", ["dirty", "clean"])
def test_haircut_sizes_one_cash_exchange_on_the_quoted_basis(side, basis):
    import pickle

    m = market()
    quote = 99.5
    gross = 10_000_000 * quote / 100
    terms = dict(side=side, margin_basis=basis, price=quote)
    trade = reverse(**terms, haircut=.10)
    ratio = reverse(**terms, margin_ratio=1/.90)
    from_cash = reverse(**terms, haircut=.10, cash=gross*.90, face=None)
    assert trade.npv(m) == ratio.npv(m)
    assert pickle.loads(pickle.dumps(trade)).npv(m) == trade.npv(m)
    for t in (trade, from_cash):
        rows = t.cashflow_records(m).to_dict()
        assert rows["kind"].count("Principal") == 1
        assert rows["amount"][0] == pytest.approx(gross*.90, abs=1e-7)
        assert rows["direction"][0] == ("pay" if side == "reverse" else "receive")
        margin = hlx.bonds.repo_margin(t, m, price=quote)
        assert margin.haircut == pytest.approx(.10)
        assert margin.collateral_value == pytest.approx(gross, abs=1e-7)
        assert margin.required == pytest.approx(gross, abs=1e-7)
    assert reverse(**terms, haircut=.10, valuation="accrual").npv(m) == pytest.approx(
        gross*.90*(1 if side == "reverse" else -1), abs=1e-7
    )


def test_haircut_and_margin_ratio_have_distinct_meanings():
    m = market()
    assert reverse(haircut=0).npv(m) == reverse().npv(m)
    assert reverse(haircut=.02).npv(m) != reverse(margin_ratio=1.02).npv(m)
    with pytest.raises(ValueError, match="margin_ratio.*haircut"):
        reverse(margin_ratio=1., haircut=0.)
    for invalid in [-.1, 1., 1.01, float("nan"), float("inf")]:
        with pytest.raises(ValueError, match="haircut"):
            reverse(haircut=invalid)


@pytest.mark.parametrize("options", [{"spread": .001, "rate": None}, {"coupons": "buy_sell_back"}])
def test_haircut_preserves_floating_and_buy_sell_back_pricing(options):
    m = market()
    trade = reverse(haircut=.05, **options)
    equivalent = reverse(margin_ratio=1/.95, **options)
    assert trade.npv(m) == equivalent.npv(m)
    assert hlx.bonds.package_value(trade, m) == hlx.bonds.package_value(equivalent, m)


def test_open_repo_haircut_applies_at_booking():
    template = hlx.templates.get("USD-GC-REPO")
    terms = dict(side="reverse", collateral=bond(), price=99.5, rate=.02, face=1e6, isin=ISIN)
    start = D(2026, 6, 1)
    assert template.repo(start, "open", haircut=.10, **terms).npv(market()) == (
        template.repo(start, "open", margin_ratio=1/.90, **terms).npv(market())
    )


def test_fpml_repo_uses_the_same_haircut_as_the_template():
    def read(quote):
        doc = f"""<dataDocument xmlns="http://www.fpml.org/FpML-5/confirmation" fpmlVersion="5-14">
          <trade><tradeHeader><tradeDate>2026-07-01</tradeDate></tradeHeader><repo>
            <fixedRateSchedule><initialValue>0.02</initialValue></fixedRateSchedule>
            <dayCountFraction>ACT/360</dayCountFraction>
            <initialMargin><margin>{quote}</margin></initialMargin>
            <nearLeg><buyerPartyReference href="p1"/><sellerPartyReference href="p2"/>
              <settlementDate>2026-07-02</settlementDate>
              <settlementAmount><currency>USD</currency><amount>8955000</amount></settlementAmount>
              <collateral><dirtyPrice>99.5</dirtyPrice></collateral>
            </nearLeg>
            <farLeg><settlementDate>2026-09-30</settlementDate></farLeg>
            <bond><instrumentId>{ISIN}</instrumentId></bond>
          </repo></trade>
          <party id="p1"><partyId>Buyer</partyId></party>
          <party id="p2"><partyId>Seller</partyId></party>
        </dataDocument>"""
        return hlx.fpml.read_all(doc, securities={ISIN: bond()})[0]

    parsed = read("<haircut>0.10</haircut>")
    assert not isinstance(parsed, ValueError), str(parsed)
    imported = parsed.instrument()
    expected = reverse(haircut=.1, isin=None)
    m = market()
    assert imported.npv(m) == pytest.approx(expected.npv(m), abs=1e-6)
    got, want = (hlx.bonds.repo_margin(t, m, price=99.5) for t in (imported, expected))
    for key in ("exposure", "collateral_value", "required", "excess", "haircut"):
        assert getattr(got, key) == pytest.approx(getattr(want, key), abs=1e-6)
    assert isinstance(read("<haircut>-0.01</haircut>"), ValueError)
    assert isinstance(read("<marginRatio>1</marginRatio><haircut>0</haircut>"), ValueError)


def test_repo_and_partial_trs_advance_the_same_dirty_value_after_haircut():
    start, end = D(2026, 7, 2), D(2026, 9, 30)
    asset = bond()
    clean = 99.5
    dirty = clean + asset.accrued(asset.settlement_date(start))
    assert dirty > clean
    trs = hlx.products.bond_total_return_swap(
        asset, notional=10e6, initial_price=clean, reset_schedule=[start, end],
        repo_key=ISIN, funding_rate=.02, haircut=.10,
    )
    cash = hlx.bonds.trs_funding(trs)["financed_amount"]
    repo = reverse(price=dirty, haircut=.10)
    assert repo.cashflow_records(market()).to_dict()["amount"][0] == pytest.approx(cash, abs=1e-7)


@pytest.mark.parametrize("side,sign", [("reverse", 1), ("repo", -1)])
def test_cash_margin_call_lifecycle(side, sign):
    start, end = VALUATION, D(2026, 7, 6)
    trade = hlx.templates.get("USD-GC-REPO").repo(
        start, end, side=side, collateral=bond(), price=100, face=1e6, rate=0.036,
    )
    m = market()
    call = hlx.bonds.repo_margin_call
    first = call(trade, m, price=98, threshold=1000, minimum_transfer=500)
    assert first == pytest.approx(dict(target=sign*19000, transfer=sign*19000,
                                      projected_balance=sign*19000, residual=sign*1000))
    # A pending partial settlement already covers the call.
    same = call(trade, m, price=98, balance=sign*15000, pending=sign*4000, threshold=1000)
    assert same["transfer"] == 0
    small = call(trade, m, price=98, balance=sign*19501, minimum_transfer=500)
    assert small["transfer"] == 0
    assert small["residual"] == sign*499
    assert call(trade, m, price=98, balance=sign*19500, minimum_transfer=500)["transfer"] == sign*500
    reversal = call(trade, m, price=101, balance=first["projected_balance"])
    assert reversal["transfer"] == pytest.approx(-sign*29000)
    assert reversal["projected_balance"] == pytest.approx(-sign*10000)
    last = call(trade, hlx.MarketContext(end), balance=-sign*10000, pending=sign*5,
                threshold=50000, minimum_transfer=50000)
    assert last["transfer"] == sign*9995
    assert last["projected_balance"] == 0
    assert call(trade, hlx.MarketContext(end))["transfer"] == 0
    assert call(reverse(), m)["transfer"] == 0


def test_open_repo_substitution_preserves_funding_and_rolls_cash_margin():
    trade = hlx.templates.get("USD-GC-REPO").repo(
        D(2026, 6, 1), "open", side="reverse", collateral=bond(), price=100,
        face=1e6, rate=0.036, valuation="accrual",
    )
    m = market()
    other = hlx.products.fixed_rate_bond(
        "USD", D(2026, 1, 15), D(2031, 1, 15), coupon=0.06, frequency="SemiAnnual",
        day_count="ACT/ACT.ICMA",
    )
    changed = hlx.bonds.substitute_repo_collateral(trade, collateral=other, face=1_020_000)
    assert changed.product() == hlx.products.ProductKind.OpenRepo
    assert trade.npv(m) == changed.npv(m) == pytest.approx(1_003_000)
    first = hlx.bonds.repo_margin_call(trade, m, price=100)
    assert first["transfer"] == pytest.approx(3000)
    next_call = hlx.bonds.repo_margin_call(changed, m, price=100, balance=first["transfer"])
    assert next_call["transfer"] == pytest.approx(-20000)
    assert hlx.bonds.repo_margin(changed, m) != hlx.bonds.repo_margin(trade, m)
    closed = hlx.bonds.terminate_repo(changed, "2026-07-06")
    assert hlx.bonds.repo_margin(closed, m, price=100).collateral_value == 1_020_000
    for amount in [0, -1, float("nan")]:
        with pytest.raises(ValueError, match="nominal"):
            hlx.bonds.substitute_repo_collateral(trade, collateral=other, face=amount)
    with pytest.raises(ValueError, match="classic"):
        hlx.bonds.substitute_repo_collateral(reverse(coupons="buy_sell_back"), collateral=other, face=1e6)
    for kwargs in [dict(minimum_transfer=-1), dict(threshold=-1), dict(pending=float("inf")),
                   dict(balance=float("nan")), dict(price=-1)]:
        with pytest.raises((ValueError, hlx.PricingError)):
            hlx.bonds.repo_margin_call(trade, m, **kwargs)


def test_reallocate_tri_party_repo_and_call_net_of_basket_haircuts():
    m = market()
    tri = hlx.templates.get("USD-GC-REPO").tri_party_repo(
        VALUATION, D(2026, 9, 30), side="reverse", cash=1e6, repo_key="USD",
        allocation=[(bond(), 1e6, 0.02)], rate=0.02,
    )
    changed = hlx.bonds.reallocate_repo(tri, [(bond(), 5e5, 0.05), (bond(), 5e5, 0.15)])
    assert changed.npv(m) == tri.npv(m)
    value = hlx.bonds.repo_margin(tri, m).collateral_value
    first = hlx.bonds.repo_margin_call(tri, m)
    assert first["target"] == pytest.approx(1e6 - value * .98, abs=1e-6)
    second = hlx.bonds.repo_margin_call(changed, m, balance=first["target"])
    assert second["transfer"] == pytest.approx(value * .08, abs=1e-6)
    with pytest.raises(ValueError, match="allocation"):
        hlx.bonds.reallocate_repo(tri, [])
    with pytest.raises(ValueError, match="haircut"):
        hlx.bonds.reallocate_repo(tri, [(bond(), 1e6, 1.)])


@pytest.mark.parametrize("side,sign", [("lend", 1), ("borrow", -1)])
@pytest.mark.parametrize("rebate", [None, 0.018])
@pytest.mark.parametrize("fee", [0.0036, -0.0036, 0.0])
def test_securities_loan_records_reconcile_daily_fees_and_cash(side, sign, rebate, fee):
    # A zero-coupon bond at zero rates is worth par on every accrual day.
    security = hlx.products.fixed_rate_bond(
        "USD", D(2025, 1, 1), D(2030, 1, 1), coupon=0.0, frequency="SemiAnnual",
        day_count="ACT/365.FIXED",
    )
    interim, end = D(2026, 7, 6), D(2026, 7, 16)
    trade = hlx.templates.get("USD-GC-REPO").securities_loan(
        VALUATION, end, side=side, security=security, price=100, face=1e6, fee=fee,
        interest_dates=[interim], rebate=rebate,
    )
    for d, days in [(VALUATION, [5, 10]), (interim, [10]), (end, [])]:
        zero = hlx.curves.DiscountCurve.flat(d, 0.)
        m = hlx.MarketContext(d).with_discount("USD", zero).with_repo_curve("USD", zero)
        rows = trade.cashflow_records(m).to_dict()
        assert rows["payment_date"] == sorted(rows["payment_date"])
        fees = [i for i, kind in enumerate(rows["kind"]) if kind == "Fee"]
        assert len(fees) == (len(days) if fee else 0)
        for i, n in zip(fees, days):
            expected = sign * 1e6 * fee * n / 360
            assert rows["direction"][i] == ("receive" if expected > 0 else "pay")
            assert rows["amount"][i] == pytest.approx(abs(expected), abs=1e-9)
            assert rows["pv"][i] == pytest.approx(expected, abs=1e-9)
        pv = sign * 1e6 * (fee - (rebate or 0)) * sum(days) / 360
        if rebate is not None and d == interim:
            pv -= sign * 1e6
        assert sum(rows["pv"]) == pytest.approx(pv, abs=1e-7)
        assert trade.npv(m) == pytest.approx(pv, abs=1e-7)


def test_loan_fee_discounting_and_accrual_leave_cash_rebate_intact():
    import math
    import pickle

    start, interim, end = D(2026, 6, 1), D(2026, 6, 29), D(2026, 7, 16)
    security = hlx.products.fixed_rate_bond(
        "USD", D(2025, 1, 1), D(2030, 1, 1), coupon=0., frequency="SemiAnnual",
        day_count="ACT/365.FIXED",
    )

    def loan(**terms):
        return hlx.templates.get("USD-GC-REPO").securities_loan(
            start, end, side="lend", security=security, price=100, face=1e6,
            fee=.0036, interest_dates=[interim], **terms,
        )

    flat = hlx.curves.DiscountCurve.flat
    disc = hlx.MarketContext(VALUATION).with_discount("USD", flat(VALUATION, 0.))
    m = disc.with_repo_curve("USD", flat(VALUATION, .05))
    accrual = loan(fee_valuation=hlx.products.FundingValuation.Accrual)
    assert accrual.npv(disc) == pytest.approx(20.)
    assert pickle.loads(pickle.dumps(accrual)).npv(disc) == pytest.approx(20.)
    rows = accrual.cashflow_records(disc).to_dict()
    assert rows["kind"] == ["AccruedFee"]
    assert rows["payment_date"] == [None]
    assert rows["pv"] == pytest.approx([20.])
    for day in [start, interim, end]:
        assert accrual.npv(hlx.MarketContext(day).with_discount("USD", flat(day, 0.))) == 0.
    assert loan(fee_valuation="accrual", fee_discounting="repo").npv(disc) == pytest.approx(20.)
    csa = loan().npv(m)
    assert csa == loan(fee_valuation="mtm", fee_discounting="csa").npv(m)
    repo = loan(fee_discounting=hlx.products.FundingDiscounting.Repo)
    assert repo.npv(m) == pytest.approx(csa * math.exp(-.05 * 15 / 365), abs=1e-8)
    assert repo.cashflow_records(m).to_dict()["pv"] == pytest.approx([repo.npv(m)])
    cash = dict(rebate=.02, haircut=.10)
    assert loan(**cash).npv(m) - loan(**cash, fee_valuation="accrual").npv(m) == pytest.approx(
        csa - 20., abs=1e-7
    )


@pytest.mark.parametrize("side,sign", [("reverse", 1), ("repo", -1)])
def test_tri_party_allocation_and_scheduled_funding(side, sign):
    t = hlx.templates.get("USD-GC-REPO")
    start, paid, end = D(2026, 6, 1), D(2026, 6, 29), D(2026, 9, 30)
    holdings = [(bond(), 700000., .02), (bond(), 400000., .1)]
    options = dict(side=side, cash=1e6, repo_key="USD", allocation=holdings, rate=.036)
    tri = t.tri_party_repo(start, end, interest_dates=[paid], **options)
    m = market()
    margin = hlx.bonds.repo_margin(tri, m)
    rows = hlx.bonds.tri_party_allocation(tri, m).to_dict()
    assert rows["nominal"] == [700000., 400000.]
    assert rows["haircut"] == [.02, .1]
    assert rows["currency"] == ["USD", "USD"]
    assert rows["maturity"] == [D(2033, 8, 15)] * 2
    for i, (security, face, haircut) in enumerate(holdings):
        assert rows["dirty_price"][i] == pytest.approx(security.npv(m))
        worth = security.npv(m) * face / 100
        assert rows["collateral_value"][i] == pytest.approx(worth)
        assert rows["eligible_value"][i] == pytest.approx(worth * (1 - haircut))
    assert sum(rows["collateral_value"]) == pytest.approx(margin.collateral_value)
    assert sum(rows["eligible_value"]) == pytest.approx(margin.excess + margin.exposure)
    assert margin.exposure == pytest.approx(1_000_200.)
    assert hlx.bonds.tri_party_allocation(tri, hlx.MarketContext(end)).to_dict()["nominal"] == []
    accrued = t.tri_party_repo(start, end, interest_dates=[paid], valuation="accrual", **options)
    assert accrued.npv(m) == pytest.approx(sign * 1_000_200.)
    assert hlx.Book([("tri", tri, 1.)], market=m, repo_valuation="accrual").npv() == accrued.npv(m)
    updated = hlx.bonds.reallocate_repo(accrued, holdings[:1])
    assert hlx.Book([("tri", updated, 1.)], market=m, repo_valuation="net_cash").npv() == accrued.npv(m)
    assert hlx.bonds.tri_party_allocation(updated, m).to_dict()["nominal"] == [700000.]
    with pytest.raises(ValueError, match="interest dates"):
        t.tri_party_repo(start, end, interest_dates=[end], **options)


def test_tri_party_sofr_uses_only_unpaid_fixings():
    t = hlx.templates.get("USD-GC-REPO")
    start, paid, end = D(2026, 6, 1), D(2026, 6, 29), D(2026, 9, 30)
    terms = dict(side="reverse", cash=1e6, spread=.001, interest_dates=[paid],
                 valuation=hlx.products.RepoValuation.OutstandingCash)
    tri = t.tri_party_repo(start, end, repo_key="USD", allocation=[(bond(), 1.1e6, .05)], **terms)
    plain = t.repo(start, end, collateral=bond(), price=100., **terms)
    expected = [("USD-SOFR", paid), ("USD-SOFR", D(2026, 6, 30))]
    assert tri.fixings_needed(VALUATION) == expected
    m = market().with_fixings([(name, day, .04) for name, day in expected])
    assert tri.npv(m) == pytest.approx(plain.npv(m), abs=1e-7)
    assert sum(tri.cashflow_records(m).to_dict()["pv"]) == pytest.approx(tri.npv(m), abs=1e-7)


@pytest.mark.parametrize("contract", ["classic", "buy_sell_back", "cash", "noncash", "accrual"])
def test_returned_security_keeps_only_pending_manufactured_coupon(contract):
    import math

    start, end, pay = D(2027, 3, 1), D(2027, 3, 12), D(2027, 3, 17)
    bond = hlx.products.fixed_rate_bond(
        "USD", D(2025, 3, 17), D(2029, 3, 17), coupon=.036, frequency="SemiAnnual",
        day_count="ACT/ACT.ICMA",
    ).with_ex_div(6, "Calendar")
    t = hlx.templates.get("USD-GC-REPO")
    if contract in ("classic", "buy_sell_back"):
        trade = t.repo(start, end, side="repo", collateral=bond, face=200_000,
                       price=100., rate=.031, coupons=contract)
    else:
        trade = t.securities_loan(
            start, end, side="lend", security=bond, face=200_000, price=100., fee=.003,
            rebate=.031 if contract == "cash" else None,
            fee_valuation="accrual" if contract == "accrual" else "mtm",
        )
    for day in (end, D(2027, 3, 16), pay):
        curve = hlx.curves.DiscountCurve.flat(day, .03)
        m = hlx.MarketContext(day).with_discount("USD", curve)
        if contract != "accrual":
            m = m.with_repo_curve("USD", curve)
        assert trade.npv(m) == 0.
        rows = trade.cashflow_records(m).to_dict()
        if day == pay or contract == "buy_sell_back":
            assert not rows["kind"]
        else:
            assert rows["kind"] == ["ManufacturedCoupon"]
            assert rows["payment_date"] == [pay]
            assert rows["direction"] == ["Informational"]
            assert rows["amount"] == pytest.approx([3600.])
            assert math.isnan(rows["pv"][0])
