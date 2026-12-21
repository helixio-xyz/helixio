"""A getter that reads a convention returns the member, not its spelling.

`DECLARED` is the review's list: each getter and the class it returns. The
stub is held to it for every row, so a getter that slips back to `str` fails
here. `test_a_built_object_returns_the_member` then reads the getters of the
objects that build without a market, so the declaration is checked against
the extension and not only against the stub.
"""

import ast
import datetime

import pytest

import helixio as hlx

import source_seam

DECLARED = {
    ("Period", "unit"): "PeriodUnit",
    ("HullWhiteFit", "shape"): "SigmaShape",
    ("CurveRecipe", "overlap"): "Overlap",
    ("RecipeSpec", "overlap"): "Overlap",
    ("DiscountCurve", "rate_day_count"): "DayCountFraction",
    ("DiscountCurve", "interpolation"): "Interpolation",
    ("DiscountCurve", "long_interpolation"): "Interpolation",
    ("Calibration", "interpolation"): "Interpolation",
    ("Calibration", "jacobian_engine"): "JacobianEngine",
    ("CalibrationInstrument", "kind"): "QuoteKind",
    ("RepoSpreadCurve", "day_count"): "DayCountFraction",
    ("Index", "kind"): "IndexKind",
    ("Index", "tenor"): "Period",
    ("Index", "day_count"): "DayCountFraction",
    ("Index", "business_day_convention"): "BusinessDayConvention",
    ("Index", "publication_frequency"): "Frequency",
    ("Index", "interpolation"): "IndexInterpolation",
    ("Index", "codes"): "IndexKind",
    ("AnyCoupon", "day_count"): "DayCountFraction",
    ("Leg", "direction"): "Direction",
    ("Preset", "asset_class"): "AssetClass",
    ("Preset", "default_scale"): "Scale",
    ("SabrVolSurface", "formula"): "SabrFormula",
    ("SabrVolSurface", "vol_convention"): "VolConvention",
    ("SabrSpec", "formula"): "SabrFormula",
    ("FxVolSurface", "day_count"): "DayCountFraction",
    ("RateVolSurface", "day_count"): "DayCountFraction",
    ("RateVolSurface", "strike_axis"): "StrikeAxis",
    ("RateVolSurface", "vol_convention"): "VolConvention",
    ("YoyVolSurface", "vol_convention"): "VolConvention",
    ("CpiVolSurface", "vol_convention"): "VolConvention",
    ("FutureOptionVolSurface", "day_count"): "DayCountFraction",
    ("FutureOptionVolSurface", "vol_convention"): "VolConvention",
    ("Template", "family"): "TemplateFamily",
    ("IsdaCdsConfig", "accrual_bias"): "AccrualBias",
    ("IsdaCdsConfig", "forwards_in_coupon_period"): "ForwardsInCouponPeriod",
    ("IsdaCdsConfig", "numerical_fix"): "NumericalFix",
    ("IsdaCdsConfig", "settlement_date_flows"): "SettlementDateFlows",
    ("BondFutureOptionDiagnostics", "vol_convention"): "VolConvention",
    ("DeliverableAnalysis", "carry_tier"): "RepoTier",
    ("Instrument", "engine"): "SwaptionEngine",
    ("Instrument", "product"): "ProductKind",
    ("MarketContext", "bond_quote"): "BondMeasure",
    ("MarketContext", "try_bond_quote"): "BondMeasure",
    ("MeetingSchedule", "bank"): "CentralBank",
    ("Records", "column_kinds"): "ColumnKind",
}


def _stub_returns() -> dict[tuple[str, str], set[str]]:
    found = {}
    for cls in ast.parse(source_seam.stub_text(200_000)).body:
        if isinstance(cls, ast.ClassDef):
            for fn in cls.body:
                if isinstance(fn, ast.FunctionDef) and fn.returns is not None:
                    found[(cls.name, fn.name)] = {n.id for n in ast.walk(fn.returns) if isinstance(n, ast.Name)}
    return found


@pytest.mark.parametrize("where", sorted(DECLARED), ids=lambda w: ".".join(w))
def test_the_stub_declares_the_member(where):
    returns = _stub_returns()
    assert where in returns, f"{'.'.join(where)} is not in the stub"
    assert DECLARED[where] in returns[where], f"{'.'.join(where)} returns {sorted(returns[where])}"
    assert "str" not in returns[where] or where == ("Index", "codes"), f"{'.'.join(where)} still returns a spelling"


def test_a_built_object_returns_the_member():
    ref = datetime.date(2026, 11, 2)
    index = hlx.Index("EUR-EURIBOR-3M")
    assert type(index.kind()) is hlx.IndexKind
    assert type(index.tenor()) is hlx.dates.Period
    assert type(index.day_count()) is hlx.dates.DayCountFraction
    assert type(index.business_day_convention()) is hlx.dates.BusinessDayConvention
    assert all(type(kind) is hlx.IndexKind for kind, _, _ in hlx.Index.codes())
    price = hlx.Index("US-CPI-U")
    assert type(price.interpolation()) is hlx.products.IndexInterpolation
    assert type(price.publication_frequency()) is hlx.dates.Frequency

    curve = hlx.curves.DiscountCurve(ref, [(datetime.date(2027, 11, 2), 0.96), (datetime.date(2031, 11, 2), 0.82)])
    assert type(curve.interpolation()) is hlx.curves.Interpolation
    assert type(curve.rate_day_count()) is hlx.dates.DayCountFraction
    assert curve.long_interpolation() is None

    assert type(hlx.dates.Period.parse("18M").unit) is hlx.dates.PeriodUnit
    assert type(hlx.templates.get("USD-SOFR-OIS").family()) is hlx.templates.TemplateFamily

    config = hlx.credit.IsdaCdsConfig.helixio_default()
    assert type(config.accrual_bias) is hlx.credit.AccrualBias
    assert type(config.forwards_in_coupon_period) is hlx.credit.ForwardsInCouponPeriod
    assert type(config.numerical_fix) is hlx.credit.NumericalFix
    assert type(config.settlement_date_flows) is hlx.credit.SettlementDateFlows

    preset = hlx.risk.rates.DV01
    assert type(preset.asset_class) is hlx.risk.AssetClass
    assert type(preset.default_scale) is hlx.risk.Scale

    spec = hlx.curves.RecipeSpec("USD", "USD", [("swaps", "USD-SOFR-OIS")])
    assert type(spec.overlap) is hlx.calibration.Overlap and type(spec.to_recipe().overlap()) is hlx.calibration.Overlap


def test_a_member_pads_in_an_f_string():
    index = hlx.Index("USD-SOFR")
    assert f"{index.kind():<10}|" == "overnight |"
    assert f"{index.day_count():>9}" == "  ACT/360"
    assert f"{hlx.templates.get('USD-SOFR-OIS').family().label()}" == "OIS"
