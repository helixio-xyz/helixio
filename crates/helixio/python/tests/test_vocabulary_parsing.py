"""One spelling rule for every closed-set value a caller names.

A spelled value matches without regard to case or to `_`, `-` and spaces,
the same vocabulary accepts the same spellings wherever it is taken, and a
spelling outside the set is refused naming the set.
"""

import datetime

import pytest

import helixio as hlx

import test_carry_roll as carry
import test_cms_spread as cms
import test_ibor_fixing_window as window
import test_interpolation as interp
import test_tranche_model_marks as tranches

D = datetime.date


# --- interpolation -------------------------------------------------------------------


@pytest.mark.parametrize("spelling", ["loglinear", "log_linear", "LogLinear", "LOG-LINEAR"])
def test_an_interpolation_scheme_is_named_with_or_without_separators(spelling):
    named = interp.curve(spelling)
    plain = interp.curve("loglinear")
    probe = D(2027, 7, 1)
    assert named.discount(probe) == plain.discount(probe)
    assert named.interpolation().code() == "loglinear"


def test_a_ladder_calibrates_under_a_separated_spelling():
    calibration_instruments = interp._calibration_instruments()
    separated = hlx.calibration.curve(interp.REFERENCE, calibration_instruments, interpolation="monotone_convex")
    joined = hlx.calibration.curve(interp.REFERENCE, calibration_instruments, interpolation="monotoneconvex")
    probe = D(2029, 7, 1)
    assert separated.curve().discount(probe) == joined.curve().discount(probe)


# --- the market sentinel -------------------------------------------------------------


@pytest.mark.parametrize("spelling", ["market", "MARKET", " Market "])
def test_a_tranche_reads_the_market_mark_in_any_case(spelling):
    m = tranches.market()
    spelled = tranches.tranche(0.03, 0.07, recovery_floor=spelling, factor_dof=spelling, idiosyncratic_dof=spelling)
    canonical = tranches.tranche(0.03, 0.07, **tranches.ON_MARKET)
    assert spelled.npv(m) == canonical.npv(m)


def test_a_spread_coupon_reads_the_market_correlation_in_any_case():
    lower = cms.spread_swap("market")
    upper = cms.spread_swap("Market")
    assert lower.market_data_needs() == upper.market_data_needs()
    with pytest.raises(ValueError, match="mkt"):
        cms.spread_swap("mkt")


# --- stub rule, fixing window, carry-and-roll leg, swap leg ---------------------------


def test_a_fixing_window_is_named_in_any_case():
    assert window._value(window._coupon("Value_Dates")) == window._value(window._coupon("value_dates"))
    assert window._value(window._coupon("INDEX-TENOR")) == window._value(window._coupon("index_tenor"))
    with pytest.raises(ValueError, match="value_dates, index_tenor"):
        window._coupon("value")


def test_a_carry_and_roll_leg_is_named_in_any_case():
    m = carry.market()
    report = hlx.Book([("REC", carry.swap(m, "5Y5Y"), 1.0)], market=m).carry_roll("3M")
    assert report.amount("Carry") == report.amount("carry")
    assert report.bp("ROLL") == report.bp("roll")


def test_a_swap_template_leg_is_named_in_any_case():
    template = hlx.templates.get("EUR-EURIBOR-6M-IRS")
    canonical = template.with_leg_conventions("float", projection="accrual_period")
    for spelling in ["Float", "FLOAT", "floating"]:
        spelled = template.with_leg_conventions(spelling, projection="accrual_period")
        assert spelled.conventions().to_dict() == canonical.conventions().to_dict()
    fixed = template.with_leg_conventions("Fixed", day_count="ACT/365.FIXED")
    assert fixed.conventions().to_dict() == template.with_leg_conventions("fixed", day_count="ACT/365.FIXED").conventions().to_dict()
    with pytest.raises(ValueError, match='"fixed" and "float"'):
        template.with_leg_conventions("pay", day_count="ACT/360")


# --- one vocabulary, the same spellings everywhere ------------------------------------


def test_a_bond_calibration_instrument_takes_the_measures_a_bond_quote_takes():
    reference = D(2026, 1, 2)
    bond = hlx.products.fixed_rate_bond(
        "USD", reference, D(2031, 1, 2), coupon=0.04, frequency="12M", day_count="ACT/365.FIXED", face=100.0
    )
    clean = bond.price(0.04, reference, "clean")
    quotes = {spelling: hlx.calibration.bond_calibration_instrument(bond, clean, spelling, reference).quote()
              for spelling in ["clean", "clean_price", "CleanPrice", "CLEAN"]}
    assert len(set(quotes.values())) == 1
    dirty = hlx.calibration.bond_calibration_instrument(bond, 101.0, "dirty", reference)
    assert dirty.quote() == hlx.calibration.bond_calibration_instrument(bond, 101.0, "dirty_price", reference).quote()
    with pytest.raises(ValueError, match="benchmark"):
        hlx.calibration.bond_calibration_instrument(bond, 0.001, "spread", reference)
    with pytest.raises(ValueError, match="clean"):
        hlx.calibration.bond_calibration_instrument(bond, 0.001, "z_spread", reference)
