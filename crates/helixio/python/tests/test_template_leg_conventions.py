"""An OIS template's float leg can float on another registered overnight index."""

import datetime

import pytest

import helixio as hlx


def test_an_ois_float_leg_floats_on_another_overnight_index():
    """EONIA on the ESTR template: the index alone changes."""
    eonia = hlx.templates.get("EUR-ESTR-OIS").with_leg_index("float", "EUR-EONIA")
    (calibration_instrument,) = hlx.calibration.par_calibration_instruments(eonia, datetime.date(2026, 1, 5), [("2Y", 0.02)])
    assert dict(calibration_instrument.instrument().market_data_needs())["projection"] == "EUR-EONIA"
    with pytest.raises(ValueError, match="overnight index"):
        hlx.templates.get("EUR-ESTR-OIS").with_leg_index("float", "EUR-EURIBOR-6M")
    with pytest.raises(ValueError, match="USD"):
        hlx.templates.get("EUR-ESTR-OIS").with_leg_index("float", "USD-SOFR")
    with pytest.raises(ValueError, match="float"):
        hlx.templates.get("EUR-ESTR-OIS").with_leg_index("fixed", "EUR-EONIA")


def test_a_vanilla_fixed_leg_rolls_on_its_own_convention():
    """A swap fixed unadjusted, floating Following. A fixed boundary
    on a weekend stays there; the floating one rolls to the Monday."""
    start, end = datetime.date(2023, 9, 23), datetime.date(2033, 9, 23)
    template = hlx.templates.get("EUR-EURIBOR-6M-IRS").with_business_day_convention("Following")
    split = template.with_leg_conventions("fixed", business_day_convention="None")
    swap = split.vanilla_swap(effective=start, termination=end, notional=1e6, fixed_rate=0.005, side="receiver")
    fixed, floating = sorted(swap.legs(), key=lambda leg: leg.coupons()[0].kind() != "Fixed")
    saturday = datetime.date(2028, 9, 23)
    assert saturday in [c.accrual_end() for c in fixed.coupons()]
    assert saturday not in [c.accrual_end() for c in floating.coupons()]
    shared = template.vanilla_swap(effective=start, termination=end, notional=1e6, fixed_rate=0.005, side="receiver")
    assert saturday not in [c.accrual_end() for leg in shared.legs() for c in leg.coupons()]
    with pytest.raises(ValueError, match="business_day_convention"):
        template.with_leg_conventions("float", business_day_convention="None")


def test_an_instrument_states_the_latest_date_it_reads():
    """The latest date an instrument reads: on indexed coupons the last fixing's
    six-month window can end past the final payment; on par coupons it is the
    final payment."""
    # A 3Y calibration instrument: its last fixing's window ends two days past maturity.
    start, end = datetime.date(2024, 1, 25), datetime.date(2027, 1, 25)
    template = hlx.templates.get("EUR-EURIBOR-6M-IRS").with_leg_conventions(
        "fixed", business_day_convention="None")
    indexed = template.vanilla_swap(effective=start, termination=end, fixed_rate=0.03, notional=1e6, side="receiver")
    assert indexed.final_payment_date() == datetime.date(2027, 1, 25)
    assert indexed.latest_relevant_date() == datetime.date(2027, 1, 27)
    par = template.with_leg_conventions("float", projection="accrual_period").vanilla_swap(
        effective=start, termination=end, fixed_rate=0.03, notional=1e6, side="receiver")
    assert par.latest_relevant_date() == par.final_payment_date()
