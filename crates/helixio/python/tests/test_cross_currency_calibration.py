"""A collateral discount curve calibrates from cross-currency basis calibration instruments.

`calibrate_cross_currency` solves the receive leg's
curve under the swap's collateral from `(pillar, instrument, basis)` calibration instruments and
returns the same `Calibration` a rate ladder does.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

VALUATION = datetime.date(2026, 1, 1)
DATES = [datetime.date(2028, 1, 1), datetime.date(2034, 1, 1)]
EFFECTIVE = datetime.date(2026, 1, 6)
EUR_NOTIONAL = 90_000_000.0
FX_RATE = 1.0 / 0.9  # USD per EUR
TEMPLATE = "EUR-USD-ESTR-SOFR-BASIS"


def market(eur_under_usd: hlx.curves.DiscountCurve) -> hlx.MarketContext:
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, 0.04, DATES))
        .with_discount("EUR", eur_under_usd, collateral="USD")
        .with_projection("USD-SOFR", flat_curve(VALUATION, 0.04, DATES))
        .with_projection("EUR-ESTR", flat_curve(VALUATION, 0.028, DATES))
        .with_fx_rates([("EUR", "USD", FX_RATE)])
    )


def swap(years: int, spread: float) -> hlx.Instrument:
    termination = datetime.date(2026 + years, 1, 6)
    return hlx.templates.get(TEMPLATE).cross_currency_swap(EFFECTIVE, termination, notional=EUR_NOTIONAL, fx_rate=FX_RATE, spread=spread)


def ladder() -> list[tuple[datetime.date, hlx.Instrument, float]]:
    known = market(flat_curve(VALUATION, 0.025, DATES))
    calibration_instruments = []
    for years in range(1, 6):
        fair = swap(years, 0.0).par_spread(known)
        instrument = swap(years, fair)
        calibration_instruments.append((instrument.final_payment_date(), instrument, fair))
    return calibration_instruments


def test_a_basis_ladder_reprices_from_python():
    calibration_instruments = ladder()
    known = market(flat_curve(VALUATION, 0.025, DATES))
    calibration = hlx.calibration.cross_currency(
        VALUATION, calibration_instruments, pay_discount=flat_curve(VALUATION, 0.04, DATES), pay_projection=flat_curve(VALUATION, 0.04, DATES), recv_projection=flat_curve(VALUATION, 0.028, DATES), market=known)
    solved = market(calibration.curve())
    for pillar, instrument, _ in calibration_instruments:
        assert abs(instrument.npv(solved)) < 1e-4, pillar
    solves = calibration.solves()
    assert solves["pillar"] == [float(i) for i in range(len(calibration_instruments))]
    # The calibration instruments carry EUR_NOTIONAL, whose f64 money has a last representable
    # digit around 1e-9: the solve runs to that arithmetic floor (the default
    # residual tolerance asks for less), so the bound is the floor with
    # headroom, not the tolerance.
    assert all(abs(r) < 1e-7 for r in solves["residual"])
    quoted = calibration.calibration_instruments()
    assert quoted["quote"] == [basis for _, _, basis in calibration_instruments]
    assert quoted["pillar"] == [pillar for pillar, _, _ in calibration_instruments]


def test_the_fx_spot_comes_from_the_market():
    calibration_instruments = ladder()
    with pytest.raises(hlx.CalibrationError, match="EUR"):
        hlx.calibration.cross_currency(
            VALUATION, calibration_instruments, pay_discount=flat_curve(VALUATION, 0.04, DATES), pay_projection=flat_curve(VALUATION, 0.04, DATES), recv_projection=flat_curve(VALUATION, 0.028, DATES))


def test_the_calibration_instruments_built_from_the_template_feed_the_ladder():
    calibration_instruments = ladder()
    known = market(flat_curve(VALUATION, 0.025, DATES))
    built = hlx.calibration.cross_currency_calibration_instruments(
        TEMPLATE, VALUATION, [f"{y}Y" for y in range(1, 6)], [basis for _, _, basis in calibration_instruments], EUR_NOTIONAL, FX_RATE
    )
    # Dated by the template's own spot lag and calendar, which the hand-built
    # fixture above does not reproduce; five calibration instruments, strictly ascending.
    pillars = [pillar for pillar, _, _ in built]
    assert len(pillars) == 5 and pillars == sorted(pillars) and len(set(pillars)) == 5
    calibration = hlx.calibration.cross_currency(
        VALUATION, built, pay_discount=flat_curve(VALUATION, 0.04, DATES), pay_projection=flat_curve(VALUATION, 0.04, DATES), recv_projection=flat_curve(VALUATION, 0.028, DATES), market=known)
    solved = market(calibration.curve())
    for pillar, instrument, _ in built:
        assert abs(instrument.npv(solved)) < 1e-4, pillar
    with pytest.raises(ValueError, match="one quote per tenor"):
        hlx.calibration.cross_currency_calibration_instruments(TEMPLATE, VALUATION, ["1Y"], [0.0, 0.0], EUR_NOTIONAL, FX_RATE)
    with pytest.raises(ValueError, match="EUR-ESTR-OIS"):
        hlx.calibration.cross_currency_calibration_instruments("EUR-ESTR-OIS", VALUATION, ["1Y"], [0.0], EUR_NOTIONAL, FX_RATE)


def test_a_non_resetting_basis_ladder_reprices():
    """Calibration instruments on the constant-notional EUR/USD
    basis calibrate EUR under USD like the MtM ones do."""
    dates = [datetime.date(2028, 1, 1), datetime.date(2034, 1, 1), datetime.date(2037, 1, 1)]
    known = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, 0.04, dates))
        .with_discount("EUR", flat_curve(VALUATION, 0.025, dates), collateral="USD")
        .with_projection("USD-SOFR", flat_curve(VALUATION, 0.04, dates))
        .with_projection("EUR-ESTR", flat_curve(VALUATION, 0.028, dates))
        .with_fx_rates([("EUR", "USD", FX_RATE)])
    )
    built = hlx.calibration.cross_currency_calibration_instruments(
        "EUR-USD-ESTR-SOFR-BASIS-NR", VALUATION, [f"{y}Y" for y in range(1, 11)], [-0.0020] * 10, EUR_NOTIONAL, FX_RATE
    )
    calibration = hlx.calibration.cross_currency(
        VALUATION, built, pay_discount=flat_curve(VALUATION, 0.04, dates), pay_projection=flat_curve(VALUATION, 0.04, dates), recv_projection=flat_curve(VALUATION, 0.028, dates), market=known)
    solved = known.with_discount("EUR", calibration.curve(), collateral="USD")
    for pillar, instrument, _ in built:
        assert abs(instrument.npv(solved)) < 1e-4, pillar
