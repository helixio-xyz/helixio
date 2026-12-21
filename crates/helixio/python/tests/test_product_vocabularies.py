"""Every product parameter that names a closed vocabulary takes the class or the
string, and the two reach the same instrument.

Fixtures are borrowed from the product tests that already book each
instrument, so this file states nothing about markets of its own.
"""

import datetime

import pytest

import helixio as hlx
from support import TRADE, credit_market, on
from test_linker_street_conventions import bond as linker, market as linker_market  # noqa: F401
from test_parametric_fit import REFERENCE as FIT_REFERENCE, _universe
from test_products_inflation import market as inflation_market, zcis  # noqa: F401
from test_products_options import market as options_market, underlying
from test_repo import bond as repo_bond, market as repo_market, reverse

D = datetime.date
P = hlx.products


def test_a_repo_side_takes_its_class_or_its_string():
    m = repo_market()
    by_string = reverse(side="reverse").npv(m)
    by_member = reverse(side=P.RepoSide.Reverse).npv(m)
    assert by_string == by_member
    assert by_member == -reverse(side=P.RepoSide.Repo).npv(m)
    with pytest.raises(ValueError, match="reverse"):
        reverse(side="sideways")


def test_a_callable_bond_exercise_takes_its_class_or_its_string():
    m = options_market(hull_white=True)
    bond = P.fixed_rate_bond("USD", D(2026, 1, 5), D(2031, 1, 5), coupon=0.03, frequency="6M", day_count="30/360", face=100.0)
    dates = [{"date": D(2028, 1, 5), "price": 100.0, "kind": "call"}, {"date": D(2029, 1, 5), "price": 100.0, "kind": "call"}]
    by_string = P.callable_bond(bond, dates, exercise="american").npv(m)
    by_member = P.callable_bond(bond, dates, exercise=P.ExerciseStyle.American).npv(m)
    assert by_string == by_member
    with pytest.raises(ValueError, match="bermudan.*american|american.*bermudan"):
        P.callable_bond(bond, dates, exercise="sideways")
    # One exercise vocabulary: each product refuses the style it cannot price
    # and names the ones it can.
    with pytest.raises(ValueError, match="a callable bond has no european exercise; supported styles: bermudan, american"):
        P.callable_bond(bond, dates, exercise=P.ExerciseStyle.European)
    with pytest.raises(ValueError, match="an FX option has no bermudan exercise; supported styles: european, american"):
        P.fx_option("EUR", "USD", base_amount=1e6, kind="call", expiry=D(2027, 1, 5), value_date=D(2027, 1, 7),
                    strike=1.1, exercise="bermudan")
    with pytest.raises(ValueError, match="an equity option has no bermudan exercise"):
        P.equity_option("ACME", "USD", strike=100.0, expiry=D(2027, 1, 5), kind="call", exercise=P.ExerciseStyle.Bermudan)


def test_a_bond_forward_strike_basis_takes_its_class_or_its_string():
    assert "strike_basis" in P.bond_forward.__text_signature__ and "dirty_strike" not in P.bond_forward.__text_signature__
    assert hlx.bonds.PriceBasis.parse("dirty") == hlx.bonds.PriceBasis.Dirty


def test_a_callable_swap_side_takes_its_class_or_its_string():
    m = options_market(hull_white=True)
    dates = [D(2028, 1, 5), D(2029, 1, 5), D(2030, 1, 5)]
    by_string = P.callable_swap(underlying(), dates, callable_by="counterparty").npv(m)
    by_member = P.callable_swap(underlying(), dates, callable_by=P.CallableBy.Counterparty).npv(m)
    assert by_string == by_member


def test_a_curve_reading_takes_its_class_or_its_string():
    v = D(2026, 1, 2)
    node = D(2027, 1, 4)
    m = hlx.MarketContext(v).with_discount("USD", hlx.curves.DiscountCurve.flat(v, 0.03))
    by_string = P.curve_pin("USD", node, "zero_rate").npv(m)
    by_member = P.curve_pin("USD", node, P.CurveReading.ZeroRate).npv(m)
    assert by_string == by_member
    assert by_string != P.curve_pin("USD", node, P.CurveReading.DiscountFactor).npv(m)


def test_an_inflation_swap_receiving_leg_takes_its_class_or_its_string(inflation_market):
    by_string = zcis(0.02, receives="fixed").npv(inflation_market)
    by_member = zcis(0.02, receives=P.InflationReceives.Fixed).npv(inflation_market)
    assert by_string == by_member
    with pytest.raises(ValueError, match="inflation.*fixed|fixed.*inflation"):
        zcis(0.02, receives="sideways")


def test_a_credit_sensitivity_takes_its_class_or_its_string():
    m = credit_market("ACME", 0.02, 0.40)
    cds = P.credit_default_swap(TRADE, "ACME", "USD", "5Y", notional=10_000_000.0, coupon=0.01, side="buyer")
    book = hlx.Book().add("CDS", cds, 1.0)
    by_string = on(book, m).credit_bumps("recovery").to_rows()
    by_member = on(book, m).credit_bumps(hlx.risk.Sensitivity.Recovery).to_rows()
    assert by_string == by_member


def test_a_bond_curve_fit_takes_its_classes_or_its_strings():
    quotes = [(b, 98.0 + 0.1 * i) for i, b in enumerate(_universe())]
    _, by_string = hlx.curves.fit_bond_curve(FIT_REFERENCE, quotes, "svensson", "equal")
    _, by_member = hlx.curves.fit_bond_curve(
        FIT_REFERENCE, quotes, hlx.curves.FittedFormKind.Svensson, hlx.curves.FitWeights.Equal
    )
    assert [r.model_clean for r in by_string] == [r.model_clean for r in by_member]


def test_a_meeting_node_takes_its_class_or_its_string():
    template = hlx.templates.get("USD-SOFR-MeetingOIS")
    assert template.with_meeting_node(P.MeetingNode.PaymentDate).code() == template.with_meeting_node("payment_date").code()
    with pytest.raises(ValueError, match="window_end"):
        template.with_meeting_node("sideways")


def test_a_money_market_amortisation_takes_its_class_or_its_string():
    v = D(2025, 6, 2)
    m = hlx.MarketContext(v).with_discount("USD", hlx.curves.DiscountCurve.flat(v, 0.04))
    sch = hlx.dates.schedule(D(2025, 6, 4), D(2028, 6, 4), "3M", hlx.Calendar("USNY"), "MODFOLLOWING")
    by_string = P.money_market(sch, "USD", kind="loan", direction="borrow", notional=1e6, rate=0.05, day_count="ACT/360", amortisation="Straight-Line").npv(m)
    by_member = P.money_market(sch, "USD", kind="loan", direction="borrow", notional=1e6, rate=0.05, day_count="ACT/360", amortisation=P.Amortisation.StraightLine).npv(m)
    assert by_string == by_member


def test_a_linker_street_convention_takes_its_class_or_its_string(linker, linker_market):
    date = D(2029, 8, 17)
    by_string = hlx.linker.street_index_ratio(linker, linker_market, "tips", date)
    by_member = hlx.linker.street_index_ratio(linker, linker_market, hlx.linker.LinkerConvention.UsTipsReal, date)
    assert by_string == by_member
    assert hlx.linker.reference_index(linker, linker_market, "daily", date) == hlx.linker.reference_index(
        linker, linker_market, hlx.linker.MonthObservation.DailyInterpolated, date
    )


def test_a_swap_draft_side_takes_its_class_or_its_string():
    m = options_market()
    draft = hlx.templates.get("USD-SOFR-OIS").swap(D(2026, 1, 5)).with_fixed_rate(0.03)
    by_string = draft.with_side("payer").build().npv(m)
    by_member = draft.with_side(P.Side.Payer).build().npv(m)
    assert by_string == by_member
    assert by_member == -draft.with_side(P.Side.Receiver).build().npv(m)


def test_a_securities_loan_side_takes_its_class_or_its_string():
    m = repo_market()
    t = hlx.templates.get("USD-GC-REPO")
    terms = dict(security=repo_bond(), price=99.5, face=10_000_000.0, fee=0.005, rebate=0.02)
    by_string = t.securities_loan(D(2026, 7, 2), D(2026, 9, 30), side="lend", **terms).npv(m)
    by_member = t.securities_loan(D(2026, 7, 2), D(2026, 9, 30), side=P.LoanSide.Lend, **terms).npv(m)
    assert by_string == by_member
    with pytest.raises(ValueError, match="lend, borrow"):
        t.securities_loan(D(2026, 7, 2), D(2026, 9, 30), side="short", **terms)
