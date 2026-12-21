"""The inflation ladder calibrates from Python.

`calibrate_inflation` takes zero-coupon inflation
swap calibration instruments pillared at their lagged observation, returns a curve carrying its
ladder, and the base observation comes from the market's fixings.
"""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
VALUATION = D(2026, 7, 1)
INDEX = "US-CPI-U"
NOTIONAL = 10_000_000.0
LAG = 3
QUOTES = [(D(2028, 7, 1), 0.0210), (D(2029, 7, 1), 0.0225), (D(2031, 7, 1), 0.0240), (D(2034, 7, 1), 0.0250)]


def discount() -> hlx.curves.DiscountCurve:
    dates = [D(2026 + i, 7, 1) for i in range(1, 13)]
    return hlx.curves.DiscountCurve(VALUATION, [(d, math.exp(-0.04 * (d - VALUATION).days / 365.0)) for d in dates])


def with_fixings(market: hlx.MarketContext) -> hlx.MarketContext:
    return market.with_fixings([(INDEX, hlx.dates.lagged_observation(VALUATION, LAG), 250.0)])


def zcis(maturity: datetime.date, rate: float) -> hlx.Instrument:
    return hlx.products.zero_coupon_inflation_swap("USD", INDEX, VALUATION, maturity, notional=NOTIONAL, fixed_rate=rate, lag_months=LAG)


def test_a_zero_coupon_ladder_reprices_from_python():
    calibration_instruments = [(hlx.dates.lagged_observation(maturity, LAG), zcis(maturity, rate), rate) for maturity, rate in QUOTES]
    assert hlx.dates.lagged_observation(D(2031, 7, 1), 3) == D(2031, 4, 1)
    base = with_fixings(hlx.MarketContext(VALUATION).with_discount("USD", discount()))
    calibrated = hlx.calibration.inflation(VALUATION, calibration_instruments, discount=discount(), market=base)
    pinned = base.with_inflation_curve(INDEX, calibrated.curve())
    for _, instrument, _ in calibration_instruments:
        assert abs(instrument.npv(pinned)) < 1e-4
    table = calibrated.calibration_instruments()
    assert table["pillar"] == [pillar for pillar, _, _ in calibration_instruments]
    assert table["quote"] == [rate for _, rate in QUOTES]
    jacobian = calibrated.jacobian()
    assert len(jacobian) == 4 and all(len(row) == 4 for row in jacobian)
    solves = calibrated.solves()
    assert solves["pillar"] == [0.0, 1.0, 2.0, 3.0]
    back = pinned.inflation_curve(INDEX)
    assert back.index_level(calibration_instruments[-1][0]) == calibrated.curve().index_level(calibration_instruments[-1][0])


def test_a_zero_coupon_ladder_needs_no_nominal_curve():
    """Each zero-coupon swap pays once, so its discount factor cancels in the fair rate:
    the ladder solves the same levels with no nominal curve at all."""
    calibration_instruments = [(hlx.dates.lagged_observation(maturity, LAG), zcis(maturity, rate), rate) for maturity, rate in QUOTES]
    base = with_fixings(hlx.MarketContext(VALUATION))
    nominal = hlx.calibration.inflation(VALUATION, calibration_instruments, discount=discount(), market=base).curve()
    alone = hlx.calibration.inflation(VALUATION, calibration_instruments, discount=None, market=base).curve()
    for pillar, _, _ in calibration_instruments:
        assert alone.index_level(pillar) == pytest.approx(nominal.index_level(pillar), rel=1e-10)


def test_a_year_on_year_calibration_instrument_still_needs_one():
    maturity = D(2029, 7, 1)
    yoy = hlx.products.yoy_inflation_swap(
        "USD", INDEX, VALUATION, maturity, notional=NOTIONAL, fixed_rate=0.02, lag_months=LAG
    )
    with pytest.raises(ValueError, match="nominal curve"):
        hlx.calibration.inflation(VALUATION, [(hlx.dates.lagged_observation(maturity, LAG), yoy, 0.02)], discount=None)


def test_seasonality_runs_from_its_base_month():
    """Seasonality factors may run from a base date's month; the same factors
    rotated to January-first are the same curve."""
    nodes = [(D(2026, 1, 1), 250.0), (D(2030, 1, 1), 270.0)]
    from_april = [1.01, 1.0, 0.99, 1.0, 1.005, 0.995, 1.0, 1.0, 1.002, 0.998, 1.0, 1.0]
    january_first = from_april[-3:] + from_april[:-3]
    a = hlx.curves.InflationCurve(D(2026, 1, 1), nodes, seasonality=from_april, seasonality_base_month=4)
    b = hlx.curves.InflationCurve(D(2026, 1, 1), nodes, seasonality=january_first)
    for month in range(1, 13):
        at = D(2027, month, 15)
        assert a.index_level(at) == b.index_level(at)
    with pytest.raises(ValueError, match="1 to 12"):
        hlx.curves.InflationCurve(D(2026, 1, 1), nodes, seasonality=from_april, seasonality_base_month=13)
