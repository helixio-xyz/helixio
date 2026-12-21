"""The date vocabularies as typed values: one named member per core variant,
accepted wherever the string is, and worth exactly the string.

A member is a spelling of the core value, not a
second vocabulary. Its `code()` is the string the parser takes, the entry
points that take one take either, and the two give the same result.
"""

import ast
import datetime
import re

import pytest

import helixio as hlx

from support import on
from helixio.bonds import BondStrikeKind, CallKind, CouponDiscounting, PriceBasis, YieldConvention
from helixio.curves import Interpolation, LevelInterpolation
from helixio.legs import AccrualCompounding, Direction, OvernightSpreadCompounding, ResetCompounding
from helixio.products import (
    CdsOptionStyle,
    AssetSwapKind, BarrierKind, BondOptionEngine, CapFloorKind, CmeMaturityRounding, OptionKind, SwaptionEngine, Side,
    SwaptionSettlement,
)
from helixio.risk import Aggregation, Axis, Basis, Measure, Scale, delta
from helixio.vols import DeltaConvention, StrikeAxis, StripScheme, VolConvention
from helixio.dates import BusinessDayConvention, DayCountFraction, Frequency, RollConvention

import source_seam
import support

D = datetime.date

CLASSES = {
    "Frequency": Frequency,
    "BusinessDayConvention": BusinessDayConvention,
    "RollConvention": RollConvention,
    "DayCountFraction": DayCountFraction,
    "PriceBasis": PriceBasis,
    "CouponDiscounting": CouponDiscounting,
    "CallKind": CallKind,
    "BondStrikeKind": BondStrikeKind,
    "LevelInterpolation": LevelInterpolation,
    "YieldConvention": YieldConvention,
    "AccrualCompounding": AccrualCompounding,
    "OvernightSpreadCompounding": OvernightSpreadCompounding,
    "ResetCompounding": ResetCompounding,
    "Direction": Direction,
    "DeltaConvention": DeltaConvention,
    "VolConvention": VolConvention,
    "StrikeAxis": StrikeAxis,
    "OptionKind": OptionKind,
    "BarrierKind": BarrierKind,
    "Side": Side,
    "SwaptionSettlement": SwaptionSettlement,
    "SwaptionEngine": SwaptionEngine,
    "BondOptionEngine": BondOptionEngine,
    "CapFloorKind": CapFloorKind,
    "AssetSwapKind": AssetSwapKind,
    "CmeMaturityRounding": CmeMaturityRounding,
    "StripScheme": StripScheme,
    "Axis": Axis,
    "Basis": Basis,
    "Aggregation": Aggregation,
    "Scale": Scale,
    "Interpolation": Interpolation,
}

#: Simple enums: no constructor from a string, so a code round-trips through
#: the entry point that takes it rather than through the class.
SIMPLE = {
    BusinessDayConvention, PriceBasis, CouponDiscounting, CallKind, BondStrikeKind, LevelInterpolation, YieldConvention,
    AccrualCompounding, OvernightSpreadCompounding, ResetCompounding, Direction, DeltaConvention, VolConvention, StrikeAxis,
    OptionKind, BarrierKind, Side, SwaptionSettlement, SwaptionEngine, BondOptionEngine, CapFloorKind, AssetSwapKind, CmeMaturityRounding, StripScheme,
    Axis, Basis, Aggregation, Scale,
}

def members(cls) -> dict[str, object]:
    return {
        name: value
        for name, value in vars(cls).items()
        if not name.startswith("_") and isinstance(value, cls)
    }


# --- the members ---------------------------------------------------------------


@pytest.mark.parametrize(
    ("cls", "codes"),
    [
        (
            BusinessDayConvention,
            {"FOLLOWING", "MODFOLLOWING", "PRECEDING", "MODPRECEDING", "NONE", "NEAREST", "HALFMONTHMODFOLLOWING"},
        ),
        (Frequency, {"12M", "6M", "3M", "2M", "1M", "1W", "1D", "ONCE"}),
        (RollConvention, {"EOM", "IMM", "IMM20", "FRN", "NONE"}),
        (
            DayCountFraction,
            {
                "ACT/360", "ACT/365.FIXED", "NL/365", "30/360", "30U/360", "30E/360", "30E/360.ISDA",
                "ACT/ACT.ISDA", "ACT/ACT.ICMA", "ACT/ACT.AFB", "BUS/252", "1/1",
                "ACT/364", "ACT/365.25", "ACT/366", "ACT/360.INC", "ACT/365.25.INC", "ACT/366.INC",
                "30/360.ITALIAN", "30/365", "SIMPLE", "1/1.INCLUSIVE",
            },
        ),
        (PriceBasis, {"clean", "dirty"}),
        (CouponDiscounting, {"repo", "csa"}),
        (CallKind, {"call", "put"}),
        (BondStrikeKind, {"clean", "dirty", "yield"}),
        (LevelInterpolation, {"linear", "log_linear"}),
        (
            YieldConvention,
            {
                "Default", "UsStreet", "UkGilt", "DeGovt", "Annual", "SemiAnnual", "Quarterly",
                "Monthly", "Continuous", "Simple", "Ise", "JapaneseSimple",
            },
        ),
        (AccrualCompounding, {"simple", "compounded", "continuous"}),
        (OvernightSpreadCompounding, {"simple", "daily"}),
        (ResetCompounding, {"straight", "flat", "spread_exclusive", "averaged"}),
        (Direction, {"receive", "pay"}),
        (DeltaConvention, {"spot", "forward", "spot_premium", "forward_premium"}),
        (VolConvention, {"normal", "lognormal"}),
        (StrikeAxis, {"absolute", "spread_to_atm"}),
        (OptionKind, {"call", "put"}),
        (BarrierKind, {"down_in", "down_out", "up_in", "up_out"}),
        (Side, {"payer", "receiver"}),
        (CdsOptionStyle, {"single_name", "front_end_protection", "index"}),
        (SwaptionSettlement, {"physical", "cash"}),
        (SwaptionEngine, {"surface", "hull_white"}),
        (BondOptionEngine, {"yield_vol", "hull_white"}),
        (CapFloorKind, {"cap", "floor"}),
        (AssetSwapKind, {"par_par", "proceeds"}),
        (CmeMaturityRounding, {"month", "quarter"}),
        (StripScheme, {"constant", "per_caplet"}),
        (
            Axis,
            {"rate", "credit", "fx", "inflation", "security_spread", "repo", "fx_vol", "rate_vol", "correlation", "recovery", "credit_vol", "inflation_vol", "future_price", "equity", "equity_vol"},
        ),
        (Basis, {"zero", "par"}),
        (Aggregation, {"total", "bucketed", "by_curve", "ladder"}),
        (Scale, {"unit", "bp", "pct", "volpt"}),
        (
            Interpolation,
            {
                "loglinear", "backwardflat", "forwardflat", "linearzero", "naturalcubic", "notaknotcubic",
                "monotoneconvex", "monotonecubic", "akima", "kruger", "monotonicnaturalcubic",
                "krugerzero",
            },
        ),
    ],
)
def test_the_members_enumerate_the_vocabulary(cls, codes):
    """One member per core variant, and the members' codes are exactly the
    canonical codes — no member the parser would refuse, no variant unnamed."""
    found = members(cls)
    assert {m.code() for m in found.values()} == codes, found
    assert len(found) == len(codes), "two members share a code"


@pytest.mark.parametrize("cls", list(CLASSES.values()))
def test_a_member_reprs_as_its_address_and_round_trips_through_its_code(cls):
    for name, member in members(cls).items():
        assert repr(member) == f"{cls.__name__}.{name}"
        assert str(member) == member.code()
        if cls not in SIMPLE:
            assert cls(member.code()) == member, name


def test_the_none_conventions_are_spelled_unadjusted():
    assert BusinessDayConvention.Unadjusted.code() == "NONE"
    assert RollConvention.Unadjusted.code() == "NONE"
    assert RollConvention("None") == RollConvention.Unadjusted
    assert not hasattr(BusinessDayConvention, "None")


def test_a_payload_value_constructs_from_its_spelling():
    assert Frequency("28D").code() == "28D"
    assert repr(Frequency("28D")) == 'Frequency("28D")'
    assert Frequency("6M") == Frequency.SemiAnnual
    assert Frequency("1Y") == Frequency.Annual
    assert RollConvention.day(15).code() == "15"
    assert repr(RollConvention.day(15)) == "RollConvention.day(15)"
    assert RollConvention.day(15) == RollConvention("15")
    with pytest.raises(ValueError, match="1 to 30"):
        RollConvention.day(31)
    with pytest.raises(ValueError, match="frequency"):
        Frequency("sideways")


def test_a_member_is_not_its_string_and_is_hashable():
    assert Frequency.SemiAnnual != "SemiAnnual"
    assert Frequency.SemiAnnual != "6M"
    assert BusinessDayConvention.Following != "FOLLOWING"
    assert DayCountFraction.Act360 != "ACT/360"
    assert PriceBasis.Clean != "clean"
    assert repr(BondStrikeKind.Yield) == "BondStrikeKind.Yield"
    assert {PriceBasis.Clean: 1, CallKind.Put: 2, LevelInterpolation.LogLinear: 3}[CallKind.Put] == 2
    assert Frequency.SemiAnnual == Frequency("6M")
    table = {Frequency.SemiAnnual: 2, BusinessDayConvention.Following: "f", RollConvention.Eom: 31, DayCountFraction.Act360: 360}
    assert table[Frequency("6M")] == 2
    assert table[DayCountFraction("ACT/360")] == 360


# --- the parameters ------------------------------------------------------------


def test_a_schedule_from_members_equals_one_from_strings():
    cal = hlx.Calendar("GBLO")
    a = hlx.dates.schedule(
        D(2026, 1, 31), D(2028, 1, 31), Frequency.Quarterly, cal,
        BusinessDayConvention.ModifiedFollowing, RollConvention.Eom,
    )
    b = hlx.dates.schedule(D(2026, 1, 31), D(2028, 1, 31), "3M", cal, "ModFollowing", "EOM")
    assert a.dates() == b.dates()
    # a tenor with no named member still spells a schedule
    c = hlx.dates.schedule(D(2026, 1, 1), D(2027, 1, 1), Frequency("28D"), cal, BusinessDayConvention.Following)
    d = hlx.dates.schedule(D(2026, 1, 1), D(2027, 1, 1), "28D", cal, "Following")
    assert c.dates() == d.dates()
    assert hlx.dates.roll(D(2026, 2, 10), RollConvention.Eom) == hlx.dates.roll(D(2026, 2, 10), "EOM")
    assert cal.adjust(D(2026, 1, 31), BusinessDayConvention.Preceding) == cal.adjust(D(2026, 1, 31), "Preceding")


def test_a_bond_from_members_prices_as_one_from_strings():
    typed = hlx.products.fixed_rate_bond(
        "USD", D(2025, 5, 15), D(2033, 8, 15), coupon=0.04, frequency=Frequency.SemiAnnual, day_count=DayCountFraction.ActActIcma
    )
    spelled = hlx.products.fixed_rate_bond("USD", D(2025, 5, 15), D(2033, 8, 15), coupon=0.04, frequency="SemiAnnual", day_count="ACT/ACT.ICMA")
    settle = D(2026, 7, 1)
    assert typed.accrued(settle) == spelled.accrued(settle)
    assert typed.price(0.042, settle, "clean") == spelled.price(0.042, settle, "clean")


def _bullet() -> hlx.products.FixedRateBond:
    return hlx.products.fixed_rate_bond("USD", D(2026, 1, 1), D(2031, 1, 1), coupon=0.05, frequency="Annual", day_count="30/360")


def _flat_market(rate: float = 0.04) -> hlx.MarketContext:
    return hlx.MarketContext(D(2026, 1, 1)).with_discount(
        "USD", support.flat_curve(D(2026, 1, 1), rate, [D(2028, 1, 1), D(2033, 1, 1)])
    )


def test_a_bond_read_on_a_typed_basis_equals_the_string():
    bond, m, settle = _bullet(), _flat_market(), D(2026, 7, 1)
    assert bond.price(0.045, settle, PriceBasis.Dirty) == bond.price(0.045, settle, "dirty")
    assert bond.yield_(101.0, settle, PriceBasis.Clean) == bond.yield_(101.0, settle, "clean")
    assert hlx.bonds.z_spread(bond, m, 99.0, PriceBasis.Dirty) == hlx.bonds.z_spread(bond, m, 99.0, "dirty")
    assert hlx.bonds.forward_price(bond, m, settle, PriceBasis.Clean) == hlx.bonds.forward_price(bond, m, settle, "clean")


def test_a_callable_schedule_and_a_bond_option_take_typed_kinds():
    bond = _bullet()
    m = _flat_market().with_hull_white("USD", 0.03, 0.012)
    typed = hlx.products.callable_bond(bond, [{"date": D(2028, 1, 1), "price": 100.0, "kind": CallKind.Call}, {"date": D(2029, 1, 1), "price": 101.0, "kind": "put"}])
    spelled = hlx.products.callable_bond(bond, [{"date": D(2028, 1, 1), "price": 100.0, "kind": "call"}, {"date": D(2029, 1, 1), "price": 101.0, "kind": CallKind.Put}])
    assert typed.contract_dates() == spelled.contract_dates()
    assert typed.npv(m) == spelled.npv(m)
    bullet = hlx.products.callable_bond(bond, [])
    a = hlx.products.bond_option(bullet, D(2027, 1, 1), strike=0.04, strike_kind=BondStrikeKind.Yield)
    b = hlx.products.bond_option(bullet, D(2027, 1, 1), strike=0.04, strike_kind="yield")
    assert a.market_data_needs() == b.market_data_needs()


def test_an_inflation_curve_interpolated_by_member_equals_the_string():
    nodes = [(D(2026, 1, 1), 100.0), (D(2027, 1, 1), 103.0)]
    a = hlx.curves.InflationCurve(D(2026, 1, 1), nodes, LevelInterpolation.LogLinear)
    b = hlx.curves.InflationCurve(D(2026, 1, 1), nodes, "log_linear")
    assert a.index_level(D(2026, 7, 1)) == b.index_level(D(2026, 7, 1))
    assert a.index_level(D(2026, 7, 1)) != hlx.curves.InflationCurve(D(2026, 1, 1), nodes, LevelInterpolation.Linear).index_level(D(2026, 7, 1))


def test_a_bond_quoted_under_a_typed_yield_convention_equals_the_string():
    bond, settle = _bullet(), D(2026, 7, 1)
    for member, spelling in [
        (YieldConvention.UsStreet, "ust"),
        (YieldConvention.DeGovt, "bund"),
        (YieldConvention.SemiAnnual, "semiannual"),
        (YieldConvention.Continuous, "continuous"),
        (YieldConvention.Default, "default"),
    ]:
        assert bond.price(0.045, settle, "clean", member) == bond.price(0.045, settle, "clean", spelling), spelling
        assert bond.yield_(101.0, settle, "clean", member) == bond.yield_(101.0, settle, "clean", spelling), spelling
        assert bond.modified_duration(0.045, settle, member) == bond.modified_duration(0.045, settle, spelling), spelling
        assert bond.dv01(0.045, settle, member) == bond.dv01(0.045, settle, spelling), spelling
    # the two conventions that are not a discounting relationship
    assert bond.price(0.045, settle, "clean", YieldConvention.JapaneseSimple) == bond.price(0.045, settle, "clean", "jgb")
    assert bond.yield_(101.0, settle, "clean", YieldConvention.Ise) == bond.yield_(101.0, settle, "clean", "ise")
    with pytest.raises(ValueError, match="JapaneseSimple") as e:
        bond.modified_duration(0.045, settle, YieldConvention.JapaneseSimple)
    assert "basis" in str(e.value)
    # aliases the vocabulary carries, and the canonical code a member prints
    assert YieldConvention.UsStreet.code() == "UsStreet"
    with pytest.raises(ValueError, match="jgb"):
        bond.price(0.045, settle, "clean", "sideways")


def test_legs_and_vols_take_typed_conventions():
    v = D(2026, 1, 1)
    curve = support.flat_curve(v, 0.04, [D(2028, 1, 1), D(2033, 1, 1)])
    m = hlx.MarketContext(v).with_discount("USD", curve).with_projection("USD-SOFR", curve)
    typed = hlx.products.vanilla_swap("USD", v, D(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver", accrual_compounding=AccrualCompounding.Simple)
    spelled = hlx.products.vanilla_swap("USD", v, D(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver", accrual_compounding="averaged")
    assert typed.npv(m) == spelled.npv(m)
    legs = typed.legs()
    a = hlx.Leg(legs[0].coupons(), Direction.Pay)
    b = hlx.Leg(legs[0].coupons(), "payer")
    assert a.direction().code() == b.direction().code() == "pay"
    assert a.npv(m) == b.npv(m)
    with pytest.raises(ValueError, match="Direction") as e:
        hlx.Leg([], 1)
    assert "string" in str(e.value)
    # vols
    s1 = hlx.vols.RateVolSurface([1.0], [1.0], [[0.2]], VolConvention.Lognormal)
    s2 = hlx.vols.RateVolSurface([1.0], [1.0], [[0.2]], "lognormal")
    assert s1.vol_convention().code() == s2.vol_convention().code() == "lognormal"
    c1 = hlx.vols.RateVolSurface.cube([1.0, 2.0], [5.0], [-0.01, 0.0, 0.01], [[[0.2, 0.2, 0.2]], [[0.2, 0.2, 0.2]]], strike_axis=StrikeAxis.SpreadToAtm)
    c2 = hlx.vols.RateVolSurface.cube([1.0, 2.0], [5.0], [-0.01, 0.0, 0.01], [[[0.2, 0.2, 0.2]], [[0.2, 0.2, 0.2]]], strike_axis="spread_to_atm")
    assert c1.strike_axis().code() == c2.strike_axis().code() == "spread_to_atm"
    assert hlx.vols.atm_delta_neutral_strike(1.1, 0.1, 1.0, DeltaConvention.PaFwd) == hlx.vols.atm_delta_neutral_strike(1.1, 0.1, 1.0, "forward_premium")
    assert hlx.vols.atm_delta_neutral_strike(1.1, 0.1, 1.0, DeltaConvention.Spot) != hlx.vols.atm_delta_neutral_strike(1.1, 0.1, 1.0, DeltaConvention.PaFwd)


def test_the_product_constructors_take_typed_kinds_and_engines():
    assert hlx.models.black76(1.0, 1.0, 0.2, 1.0, OptionKind.Put) == hlx.models.black76(1.0, 1.0, 0.2, 1.0, "put")
    assert hlx.models.black76(1.0, 1.0, 0.2, 1.0, OptionKind.Call) == hlx.models.black76(1.0, 1.0, 0.2, 1.0, OptionKind.Put)  # ATM forward: call == put
    assert hlx.models.black76(1.1, 1.0, 0.2, 1.0, OptionKind.Call) != hlx.models.black76(1.1, 1.0, 0.2, 1.0, OptionKind.Put)
    with pytest.raises(ValueError, match="OptionKind") as e:
        hlx.models.black76(1.0, 1.0, 0.2, 1.0, 1)
    assert "string" in str(e.value)
    swap = hlx.products.vanilla_swap("EUR", D(2026, 1, 7), D(2031, 1, 7), fixed_rate=0.03, index="EUR-EURIBOR-3M", notional=1e6, side="receiver")
    a = hlx.products.european_swaption(swap, D(2027, 1, 7), strike=0.03, side=Side.Receiver, engine=SwaptionEngine.HullWhite, settlement=SwaptionSettlement.Cash)
    b = hlx.products.european_swaption(swap, D(2027, 1, 7), strike=0.03, side="receiver", engine="hull_white", settlement="cash")
    assert a.engine() == b.engine() and a.market_data_needs() == b.market_data_needs() and a.contract_dates() == b.contract_dates()
    c1 = hlx.products.interest_rate_cap_floor("EUR-EURIBOR-3M", D(2026, 1, 7), D(2028, 1, 7), notional=1e6, strike=0.03, kind=CapFloorKind.Floor, first_caplet_excluded=False)
    c2 = hlx.products.interest_rate_cap_floor("EUR-EURIBOR-3M", D(2026, 1, 7), D(2028, 1, 7), notional=1e6, strike=0.03, kind="floor", first_caplet_excluded=False)
    assert c1.contract_dates() == c2.contract_dates()
    bullet = hlx.products.callable_bond(_bullet(), [])
    o1 = hlx.products.bond_option(bullet, D(2027, 1, 5), strike=100.0, engine=BondOptionEngine.HullWhite)
    o2 = hlx.products.bond_option(bullet, D(2027, 1, 5), strike=100.0, engine="hull_white")
    assert o1.engine().code() == o2.engine().code() == "hull_white"
    s1 = hlx.products.asset_swap(bullet, D(2026, 1, 5), "USD-SOFR-TERM-3M", "3M", notional=1e6, dirty_price=99.0, spread=0.001, kind=AssetSwapKind.Proceeds)
    s2 = hlx.products.asset_swap(bullet, D(2026, 1, 5), "USD-SOFR-TERM-3M", "3M", notional=1e6, dirty_price=99.0, spread=0.001, kind="proceeds")
    assert s1.contract_dates() == s2.contract_dates()
    assert hlx.products.cme_conversion_factor(0.04, D(2031, 1, 5), D(2026, 3, 1), rounding=CmeMaturityRounding.Month) == hlx.products.cme_conversion_factor(0.04, D(2031, 1, 5), D(2026, 3, 1), rounding="month")


def test_a_measure_is_a_value_that_prints_the_grammar():
    m = delta(Axis.Rate, basis=Basis.Par, aggregation=Aggregation.Ladder, scale=Scale.Bp)
    assert m.code() == str(m) == "delta:rate:par:ladder:bp"
    assert m == Measure("delta:rate:par:ladder:bp")
    assert repr(m) == 'Measure("delta:rate:par:ladder:bp")'
    assert (m.axis(), m.basis(), m.aggregation(), m.scale()) == (Axis.Rate, Basis.Par, Aggregation.Ladder, Scale.Bp)
    assert delta("rate").code() == "delta:rate"
    assert delta("rate", scale="bp").code() == "delta:rate:bp"
    assert delta(Axis.Credit, "par").code() == "delta:credit:par"
    assert Measure.Npv.code() == "npv" and repr(Measure.Npv) == "Measure.Npv" and Measure.Npv.axis() is None
    assert Measure("npv") == Measure.Npv and Measure.Npv != "npv"
    assert {Measure.Npv: 0, m: 1}[Measure("delta:rate:par:ladder:bp")] == 1
    with pytest.raises(ValueError, match="delta:<axis>"):
        Measure("gamma:rate")
    with pytest.raises(ValueError, match="Axis"):
        delta(3)


def test_every_axis_a_measure_names_has_a_member():
    assert delta("inflation_vol").axis() == Axis.InflationVol
    assert delta("future_price").axis() == Axis.FuturePrice
    assert Axis.InflationVol.code() == "inflation_vol" and Axis.FuturePrice.code() == "future_price"


def test_a_typed_report_and_frame_reading_equal_the_strings():
    v = D(2026, 1, 1)
    curve = support.flat_curve(v, 0.04, [D(2028, 1, 1), D(2033, 1, 1)])
    m = hlx.MarketContext(v).with_discount("USD", curve).with_projection("USD-SOFR", curve)
    book = hlx.Book().add("S", hlx.products.vanilla_swap("USD", v, D(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver"), 1.0)
    spelled = on(book, m).report(["npv", "delta:rate", "delta:rate:zero:bucketed:bp"]).to_rows()
    typed = on(book, m).report([Measure.Npv, delta(Axis.Rate), delta(Axis.Rate, Basis.Zero, Aggregation.Bucketed, Scale.Bp)]).to_rows()
    assert typed == spelled
    # A spelling naming a preset's point is keyed by the preset.
    assert [r[0] for r in spelled[:2]] == ["NPV", "DV01"]
    frame = on(book, m).risk()
    assert frame.read(Axis.Rate, Basis.Zero, Aggregation.Bucketed).to_rows() == frame.read("rate", "zero", "bucketed").to_rows()
    with pytest.raises(ValueError, match="Measure") as e:
        on(book, m).report([1])
    assert "string" in str(e.value)


def test_a_wrong_typed_basis_is_refused_naming_both_forms():
    with pytest.raises(ValueError, match="PriceBasis") as e:
        hlx.bonds.z_spread(_bullet(), _flat_market(), 99.0, 1)
    assert "string" in str(e.value)


def test_once_is_refused_where_a_period_is_needed():
    with pytest.raises(ValueError, match="Once"):
        hlx.dates.schedule(D(2026, 1, 1), D(2028, 1, 1), Frequency.Once, hlx.Calendar("GBLO"))
    with pytest.raises(ValueError, match="recurring"):
        hlx.dates.schedule(D(2026, 1, 1), D(2028, 1, 1), Frequency.Once, hlx.Calendar("GBLO"))


def test_a_wrong_type_is_refused_naming_both_forms():
    with pytest.raises(ValueError, match="RollConvention") as e:
        hlx.dates.roll(D(2026, 2, 10), 15)
    assert "string" in str(e.value)
    with pytest.raises(ValueError, match="Frequency"):
        hlx.products.fixed_rate_bond("USD", D(2025, 5, 15), D(2033, 8, 15), coupon=0.04, frequency=2, day_count="ACT/360")
    with pytest.raises(ValueError, match="BusinessDayConvention"):
        hlx.dates.schedule(D(2026, 1, 1), D(2028, 1, 1), "6M", hlx.Calendar("GBLO"), RollConvention.Eom)


# --- the stub ------------------------------------------------------------------


def test_the_stub_annotates_every_vocabulary_parameter_with_its_class():
    # Match typed Rust inputs to stub parameters without prescribing their names.
    aliases = {"RiskAxis": "Axis", "YieldQuoteConvention": "YieldConvention", "Period": "Frequency"}
    inputs = {}
    for source in source_seam.binding_files().values():
        source = re.sub(r"#\[pyo3\(from_py_with = [\w:]+\)\]\s*", "", source)
        for fn, args in re.findall(r"\bfn (\w+)\(([^)]*)\)", source):
            for arg, ty in re.findall(r"(\w+):\s*(?:Option<)?(?:\w+::)*Named<(?:\w+::)*(\w+)>", args):
                ty = aliases.get(ty, ty)
                if ty in CLASSES:
                    inputs.setdefault((fn, arg), set()).add(ty)

    checked = 0
    for fn in ast.walk(ast.parse(source_seam.stub_text(50_000))):
        if not isinstance(fn, ast.FunctionDef):
            continue
        for arg in fn.args.args + fn.args.kwonlyargs:
            types = inputs.get((fn.name, arg.arg))
            if not types:
                continue
            annotation = ast.unparse(arg.annotation) if arg.annotation else ""
            assert any(re.search(rf"\b{ty}\b", annotation) for ty in types), (
                fn.name, arg.arg, annotation, types
            )
            checked += 1
    assert checked >= 48, f"only {checked} typed vocabulary inputs matched the stub"


def test_vocabulary_classes_resolve_in_their_declared_modules():
    import importlib

    for cls in CLASSES.values():
        assert getattr(importlib.import_module(cls.__module__), cls.__name__) is cls
