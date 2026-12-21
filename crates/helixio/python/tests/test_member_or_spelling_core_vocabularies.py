"""Parameters that read a core vocabulary take its member or its spelling.

Each of these was a string alone. The class now exists, so the parameter
reads a member too; for every member of the vocabulary the member and its
code build the same thing, and an object that is neither is refused naming
the class.
"""

import datetime

import pytest

import helixio as hlx
from helixio.bonds import BondMeasure
from helixio.calibration import Overlap, Role
from helixio.credit import (
    AccrualBias,
    CreditIndexFamily,
    CreditQuoteKind,
    ForwardsInCouponPeriod,
    NumericalFix,
    Seniority,
    SettlementDateFlows,
)
from helixio.dates import DayType, Period, PeriodUnit, StubPeriodType, TurnPeriod
from helixio.legs import FixingWindowRule, IborProjection, StubRule
from helixio.risk import CarryRollLeg, Dimension, QuantityKind
from helixio.templates import SwapLeg

from portfolio_desk import FIELDS, portfolio, swaps
from test_bond_quotes import UST, market as bond_market, ust
from test_carry_roll import market as roll_market, swap as roll_swap
from test_credit_quotes import SPREADS, TURKEY, usd_only

D = datetime.date
EUTA = hlx.Calendar("EUTA")
SIX = "EUR-EURIBOR-6M"
XCCY = "EUR-USD-ESTR-SOFR-BASIS"


def each(cls):
    """Every `(member, code)` of a vocabulary class."""
    members = cls.members()
    assert members, f"{cls.__name__} lists no member"
    return [(member, member.code()) for member in members]


def refuses(call, cls):
    with pytest.raises(ValueError, match=cls.__name__):
        call(object())


# --- dates -------------------------------------------------------------------


def test_a_settlement_lag_counts_a_day_type():
    trade = D(2026, 5, 28)
    for member, code in each(DayType):
        assert EUTA.settle(trade, 3, day_type=member) == EUTA.settle(trade, 3, day_type=code)
    # Three business days from a Thursday reach Tuesday; three calendar days
    # reach Sunday, settled on the Monday.
    assert EUTA.settle(trade, 3, day_type=DayType.Business) != EUTA.settle(trade, 3, day_type=DayType.Calendar)
    refuses(lambda x: EUTA.settle(trade, 3, day_type=x), DayType)


def test_a_schedule_reads_its_stub():
    def dates(stub):
        return hlx.dates.schedule(D(2026, 1, 15), D(2027, 3, 31), "6M", EUTA, stub=stub).dates()

    for member, code in each(StubPeriodType):
        assert dates(member) == dates(code)
    assert dates(StubPeriodType.ShortInitial) != dates(StubPeriodType.ShortFinal)
    refuses(dates, StubPeriodType)


def test_turn_dates_read_a_turn_period():
    def turns(period):
        return hlx.dates.turn_dates(period, D(2026, 1, 1), D(2027, 12, 31))

    for member, code in each(TurnPeriod):
        assert turns(member) == turns(code)
    assert len(turns(TurnPeriod.QuarterEnd)) > len(turns(TurnPeriod.YearEnd))
    refuses(turns, TurnPeriod)


def test_a_period_takes_a_count_and_a_unit():
    for member, code in each(PeriodUnit):
        assert Period(3, member) == Period(3, code) == Period(f"3{code}")
    refuses(lambda x: Period(3, x), PeriodUnit)


# --- legs --------------------------------------------------------------------


def strip(**kw):
    sch = hlx.dates.schedule(D(2026, 7, 31), D(2027, 7, 31), "6M", EUTA, "Following")
    pays = sch.payment_dates(0, EUTA)
    return hlx.legs.ibor_leg(sch, pays, "EUR", notional=1e6, index=SIX, day_count="ACT/360", **kw)


def test_an_ibor_strip_reads_its_projection():
    for member, code in each(IborProjection):
        assert repr(strip(projection=member)) == repr(strip(projection=code))
    refuses(lambda x: strip(projection=x), IborProjection)


def test_an_ibor_strip_reads_its_stub_rule():
    for member, code in each(StubRule):
        assert repr(strip(stub_rate=member)) == repr(strip(stub_rate=code))
        assert StubRule(code) == member and hash(StubRule(code)) == hash(member)
    with pytest.raises(ValueError, match="StubRule"):
        strip(stub_rate=3)


def test_an_interpolated_stub_is_a_stub_rule_or_a_pair():
    rule = StubRule.interpolated("EUR-EURIBOR-1M", "EUR-EURIBOR-3M")
    assert rule.code() == "interpolated"
    assert rule == StubRule.interpolated("EUR-EURIBOR-1M", "EUR-EURIBOR-3M")
    assert rule != StubRule.interpolated("EUR-EURIBOR-3M", "EUR-EURIBOR-6M")
    assert rule not in StubRule.members()
    assert repr(rule) == 'StubRule.interpolated("EUR-EURIBOR-1M", "EUR-EURIBOR-3M")'
    with pytest.raises(ValueError):
        StubRule("interpolated")

    def coupon(stub_rate):
        return hlx.legs.multi_reset_coupon(
            "EUR", D(2026, 1, 15), D(2026, 6, 15), D(2026, 6, 15),
            notional=1e6, index="EUR-EURIBOR-3M", day_count="ACT/360", reset_tenor="3M", stub_rate=stub_rate,
        )

    assert repr(coupon(rule)) == repr(coupon(("EUR-EURIBOR-1M", "EUR-EURIBOR-3M")))


def test_an_ibor_coupon_reads_a_named_fixing_window():
    def coupon(window):
        return hlx.legs.ibor_coupon(
            "EUR", D(2026, 7, 31), D(2027, 2, 1), D(2027, 2, 1),
            notional=1e6, index=SIX, day_count="ACT/360", fixing_window=window,
        )

    for member, code in each(FixingWindowRule):
        assert repr(coupon(member)) == repr(coupon(code))
    with pytest.raises(ValueError, match="FixingWindowRule"):
        coupon(3)


def test_a_bonds_floating_coupons_read_their_projection():
    def frn(projection):
        return hlx.products.floating_rate_note(
            SIX, D(2026, 1, 15), D(2028, 1, 15), quoted_margin=0.001, face=1e6, projection=projection
        )

    for member, code in each(IborProjection):
        assert repr(frn(member)) == repr(frn(code))
    refuses(frn, IborProjection)


# --- templates ---------------------------------------------------------------


def test_a_templates_leg_is_a_swap_leg_or_its_spelling():
    template = hlx.templates.get("EUR-EURIBOR-6M-IRS")
    for member, code in each(SwapLeg):
        assert repr(template.with_leg_conventions(member, frequency="12M")) == repr(
            template.with_leg_conventions(code, frequency="12M")
        )
    assert repr(template.with_leg_conventions(SwapLeg.Float, projection=IborProjection.AccrualPeriod)) == repr(
        template.with_leg_conventions("float", projection="accrual_period")
    )
    with pytest.raises(ValueError, match="SwapLeg"):
        template.with_leg_conventions(3, day_count="ACT/365.FIXED")
    with pytest.raises(ValueError, match="IborProjection"):
        template.with_leg_conventions("float", projection=3)


# --- credit ------------------------------------------------------------------


@pytest.mark.parametrize(
    "setting, cls",
    [
        ("accrual_bias", AccrualBias),
        ("forwards_in_coupon_period", ForwardsInCouponPeriod),
        ("numerical_fix", NumericalFix),
        ("settlement_date_flows", SettlementDateFlows),
    ],
)
def test_an_isda_cds_setting_is_a_member_or_its_spelling(setting, cls):
    for member, code in each(cls):
        assert repr(hlx.credit.IsdaCdsConfig(**{setting: member})) == repr(hlx.credit.IsdaCdsConfig(**{setting: code}))
    refuses(lambda x: hlx.credit.IsdaCdsConfig(**{setting: x}), cls)


def test_the_index_series_functions_read_a_family():
    on = D(2026, 10, 2)
    for member, code in each(CreditIndexFamily):
        series = hlx.credit.on_the_run(member, on)
        assert series == hlx.credit.on_the_run(code, on)
        assert hlx.credit.series_roll(member, series) == hlx.credit.series_roll(code, series)
        assert hlx.credit.series_maturity(member, series, "5Y") == hlx.credit.series_maturity(code, series, Period("5Y"))
    refuses(lambda x: hlx.credit.on_the_run(x, on), CreditIndexFamily)


def test_a_credit_ladder_reads_tenors_and_kinds():
    def survival(rows):
        built = usd_only().with_credit_quotes(TURKEY, rows, recovery=0.25, coupon=0.01)
        return built.credit_curve(TURKEY)[0].survival(D(2031, 12, 20))

    for member, code in each(CreditQuoteKind):
        if code not in ("quoted", "par"):
            continue
        spelled = survival([(t, q, code) for t, q in SPREADS])
        typed = survival([(Period(t), q, member) for t, q in SPREADS])
        assert typed == spelled
    with pytest.raises(ValueError, match="CreditQuoteKind"):
        survival([(t, q, 3) for t, q in SPREADS])


# --- bonds -------------------------------------------------------------------


def test_a_bond_quote_reads_its_measure():
    values = {
        BondMeasure.CleanPrice: 98.5,
        BondMeasure.DirtyPrice: 99.0,
        BondMeasure.Yield: 0.047,
        BondMeasure.Spread: 0.0125,
    }
    for member, code in each(BondMeasure):
        value = values[member]
        assert bond_market().with_bond_quote(UST, value, member).bond_quote(UST) == bond_market().with_bond_quote(
            UST, value, code
        ).bond_quote(UST)
    refuses(lambda x: bond_market().with_bond_quote(UST, 98.5, x), BondMeasure)


def test_a_bond_spec_reads_its_seniority():
    for member, code in each(Seniority):
        assert ust(seniority=member) == ust(seniority=code)
    refuses(lambda x: ust(seniority=x), Seniority)


# --- market, book and risk -----------------------------------------------------


def test_a_market_is_asked_by_kind():
    m = bond_market()
    for member, code in each(hlx.MarketKind):
        assert m.has(member, UST) == m.has(code, UST)
    assert m.has(hlx.MarketKind.Security, UST)
    refuses(lambda x: m.has(x, UST), hlx.MarketKind)


def test_a_book_is_labelled_by_dimension():
    book = hlx.Book(swaps(), **{field: field.upper() for field in FIELDS})
    for member, code in each(Dimension):
        assert book.label(member) == book.label(code) == code.upper()
    refuses(book.label, Dimension)


def test_a_portfolio_groups_by_dimension():
    p, _ = portfolio()
    typed = [key for key, _ in p.by(Dimension.Desk, Dimension.TradingLocation)]
    assert typed == [key for key, _ in p.by("desk", "trading_location")]
    refuses(p.by, Dimension)


def test_scales_are_read_by_quantity_kind():
    scales = hlx.risk.Scales(rate="bp", vol="volpt")
    for member, code in each(QuantityKind):
        assert scales.get(member) == scales.get(code)
    assert scales.get(QuantityKind.Rate) is not None
    refuses(scales.get, QuantityKind)


def test_a_carry_roll_report_is_read_by_leg():
    m = roll_market()
    report = hlx.Book([("REC-5Y5Y", roll_swap(m, "5Y5Y"), 1.0)], market=m).carry_roll("3M")
    for member, code in each(CarryRollLeg):
        assert report.amount(member) == report.amount(code)
        assert report.bp(member) == report.bp(code)
    refuses(report.amount, CarryRollLeg)
    refuses(report.bp, CarryRollLeg)


def test_a_recipe_reads_its_overlap():
    def spec(overlap):
        return hlx.curves.RecipeSpec("USD", "USD", [("swaps", "USD-SOFR-OIS")], overlap=overlap)

    for member, code in each(Overlap):
        assert spec(member).overlap == spec(code).overlap
    refuses(spec, Overlap)


def test_a_recipe_reads_its_segment_roles():
    def spec(role):
        return hlx.curves.RecipeSpec("USD", "USD", [(role, "USD-SOFR-OIS")])

    for member, code in each(Role):
        assert repr(spec(member)) == repr(spec(code))
    refuses(spec, Role)


def test_the_vocabularies_no_parameter_takes():
    """`SabrParameter`, `AtmConvention`, `ButterflyForm`, `CouponType` and
    `QuoteUnits` have classes and no parameter a caller types them into: each
    is read back from a surface, a calibration or a bond, or is part of a
    longer spelling. They list and parse like every other class."""
    from helixio.bonds import CouponType, QuoteUnits
    from helixio.vols import AtmConvention, ButterflyForm, SabrParameter

    for cls in (SabrParameter, AtmConvention, ButterflyForm, CouponType, QuoteUnits):
        for member, code in each(cls):
            assert cls.parse(code) == member == cls(code)


# --- closed sets that had no core enum ------------------------------------------


def test_a_records_kinds_are_column_kinds():
    spelled = hlx.Records({"when": [None], "what": [""]}, kinds={"when": "date", "what": "text"})
    typed = hlx.Records({"when": [None], "what": [""]}, kinds={"when": hlx.ColumnKind.Date, "what": hlx.ColumnKind.Text})
    assert typed.column_kinds == spelled.column_kinds == [hlx.ColumnKind.Date, hlx.ColumnKind.Text]
    for member, code in each(hlx.ColumnKind):
        assert hlx.Records({"c": []}, kinds={"c": member}).column_kinds == [member]
        assert hlx.Records({"c": []}, kinds={"c": code}).column_kinds == [member]
    with pytest.raises(ValueError, match="ColumnKind"):
        hlx.Records({"c": []}, kinds={"c": 3})


def test_a_cross_currency_templates_leg_is_a_side_a_spelling_or_a_currency():
    from helixio.templates import XccyLegSide

    template = hlx.templates.get(XCCY)
    for member, code in each(XccyLegSide):
        assert repr(template.with_quoted_leg(member)) == repr(template.with_quoted_leg(code))
        assert repr(template.with_resetting_leg(member)) == repr(template.with_resetting_leg(code))
    with pytest.raises(ValueError, match="XccyLegSide"):
        template.with_quoted_leg(3)
    with pytest.raises(ValueError, match="leg1"):
        template.with_quoted_leg("leg3")


def test_a_repos_coupon_treatment():
    from helixio.products import CouponTreatment
    from test_repo import market as repo_market, reverse

    m = repo_market()
    for member, code in each(CouponTreatment):
        assert reverse(coupons=member).npv(m) == reverse(coupons=code).npv(m)
    refuses(lambda x: reverse(coupons=x), CouponTreatment)


def test_the_closed_sets_no_parameter_takes():
    """`TemplateFamily`, `IndexKind`, `ReferenceKind`, `RepoTier` and
    `LoanCollateral` are read back or carried by an error; no parameter takes
    them. `BasketMethod` is covered where the basket is built. Each lists and
    parses like every other class."""
    from helixio.bonds import RepoTier
    from helixio.fpml import ReferenceKind
    from helixio.products import BasketMethod, LoanCollateral
    from helixio.templates import TemplateFamily

    for cls in (TemplateFamily, hlx.IndexKind, ReferenceKind, RepoTier, LoanCollateral, BasketMethod):
        for member, code in each(cls):
            assert cls.parse(code) == member == cls(code)
    assert TemplateFamily.parse("IRS") == TemplateFamily.Vanilla
    assert TemplateFamily.parse("zero-coupon swap") == TemplateFamily.Zcs


def test_every_product_has_a_member_and_a_lens_takes_it():
    from helixio.products import ProductKind
    from test_bond_quotes import ust

    members = ProductKind.members()
    assert len(members) >= 57
    for member in members:
        # The class attribute is the product's name, which is its code.
        assert getattr(ProductKind, member.code()) == member
        assert repr(hlx.Lens.product(member)) == repr(hlx.Lens.product(member.code())) == f'Lens(Product("{member.code()}"))'
    book = hlx.Book(swaps())
    kind = book.trades()[0].instrument.product()
    assert isinstance(kind, ProductKind)
    assert len(book.through(hlx.Lens.product(kind))) == len(book.through(hlx.Lens.product(kind.code())))
    with pytest.raises(ValueError, match="CreditDefaultSwap"):
        hlx.Lens.product("Swaption")
    refuses(hlx.Lens.product, ProductKind)


def test_a_central_bank_is_a_member_or_its_code():
    from helixio.dates import CentralBank, MeetingSchedule

    start, end = D(2026, 1, 1), D(2026, 12, 31)
    for member, code in each(CentralBank):
        assert MeetingSchedule.seeded(member) == MeetingSchedule.seeded(code) == MeetingSchedule.seeded(code.lower())
        assert MeetingSchedule.seeded(member).bank() == member
        assert hlx.dates.meeting_dates(member, start, end) == hlx.dates.meeting_dates(code, start, end)
    # The set is open: any other bank is spelled, and has no seeded schedule.
    boj = CentralBank("boj")
    assert boj == CentralBank.parse("BOJ") and boj.code() == "BOJ" and repr(boj) == 'CentralBank("BOJ")'
    assert boj not in CentralBank.members() and hash(boj) == hash(CentralBank("BOJ"))
    assert CentralBank("fed") == CentralBank.Fed and repr(CentralBank.Fed) == "CentralBank.Fed"
    stated = MeetingSchedule(boj, [D(2026, 3, 19)])
    assert stated.bank() == boj and stated == MeetingSchedule("BOJ", [D(2026, 3, 19)])
    with pytest.raises(ValueError, match="FED"):
        MeetingSchedule.seeded(boj)
    with pytest.raises(ValueError):
        CentralBank("")
    refuses(MeetingSchedule.seeded, CentralBank)
    market = hlx.MarketContext(D(2026, 1, 2)).with_meetings(MeetingSchedule.seeded(CentralBank.Ecb))
    assert market.meetings(CentralBank.Ecb) == market.meetings("ECB") == market.try_meetings("ecb")
