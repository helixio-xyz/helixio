"""The fixed-float cross-currency swap through the package: TRY fixed against
USD SOFR, the fair rate, the collateral ladder with no domestic curve, and the
helper verb pinning the cross discount from fixed-rate calibration instruments.

A collateral discount curve calibrates from
cross-currency calibration instruments — the fixed-float form. The
fixed-float swap on its template.
"""

import datetime

import pytest

import helixio as hlx
from helixio.calibration import helpers

from support import flat_curve

D = datetime.date
VAL = D(2026, 1, 1)
DATES = [D(2028, 1, 1), D(2033, 1, 1)]
USDTRY = 41.0
FX_RATE = 1.0 / USDTRY  # USD per TRY: the template quotes the TRY leg


def market(cross_zero=0.33):
    return (
        hlx.MarketContext(VAL)
        .with_discount("USD", flat_curve(VAL, 0.04, DATES))
        .with_discount("TRY", flat_curve(VAL, cross_zero, DATES), collateral="USD")
        .with_projection("USD-SOFR", flat_curve(VAL, 0.04, DATES))
        .with_fx_rates([("TRY", "USD", FX_RATE)])
    )


def swap(rate, years=4):
    return hlx.templates.get("TRY-USD-CCS").cross_currency_swap(D(2026, 1, 6), D(2026 + years, 1, 6), notional=100e6, fx_rate=FX_RATE, fixed_rate=rate
    )


def test_the_fixed_float_swap_builds_values_and_quotes_its_fair_rate():
    m = market()
    s = swap(0.35)
    assert s.product().code() == "CrossCurrencySwap"
    needs = dict(s.market_data_needs())
    assert needs["foreign_discount"] == "TRY-CSA-USD" and needs["projection"] == "USD-SOFR"
    assert "second_projection" not in needs
    fair = s.par_rate(m)
    assert 0.0 < fair < 1.0
    assert abs(swap(fair).npv(m)) < 1e-6 * 100e6 / USDTRY
    with pytest.raises(hlx.PricingError, match="fixed"):
        s.par_spread(m)
    # Affine in the rate.
    lo, mid, hi = swap(0.30).npv(m), swap(0.35).npv(m), swap(0.40).npv(m)
    assert abs(mid - 0.5 * (lo + hi)) < 1e-6 * 100e6 / USDTRY


def test_a_fixed_float_ladder_needs_no_domestic_curve():
    known = market()
    calibration_instruments = []
    for years in (1, 2, 3, 4):
        fair = swap(0.0, years).par_rate(known)
        calibration_instruments.append(hlx.calibration.CalibrationInstrument.par(swap(fair, years).final_payment_date(), swap(fair, years), fair))
    out = hlx.calibration.cross_currency(
        VAL, calibration_instruments, pay_discount=flat_curve(VAL, 0.04, DATES), pay_projection=flat_curve(VAL, 0.04, DATES), recv_projection=None, market=known)
    solved = (
        hlx.MarketContext(VAL)
        .with_discount("USD", flat_curve(VAL, 0.04, DATES))
        .with_discount("TRY", out.curve(), collateral="USD")
        .with_projection("USD-SOFR", flat_curve(VAL, 0.04, DATES))
        .with_fx_rates([("TRY", "USD", FX_RATE)])
    )
    for calibration_instrument in calibration_instruments:
        assert abs(calibration_instrument.instrument().npv(solved)) < 1e-4
    assert out.calibration_instruments().to_dict()["quote"] == [r.quote() for r in calibration_instruments]
    # A floating ladder without its projection is refused by name.
    basis = hlx.templates.get("EUR-USD-ESTR-SOFR-BASIS").cross_currency_swap(D(2026, 1, 6), D(2028, 1, 6), notional=1e6, fx_rate=1.1, spread=0.0
    )
    with pytest.raises(hlx.CalibrationError, match="fixed receive leg"):
        hlx.calibration.cross_currency(
            VAL, [(basis.final_payment_date(), basis, 0.0)], pay_discount=flat_curve(VAL, 0.04, DATES), pay_projection=flat_curve(VAL, 0.04, DATES), recv_projection=None, market=known.with_fx_rates([("EUR", "USD", 1.1)]))


def test_the_helper_verb_pins_the_cross_discount_from_fixed_rate_calibration_instruments():
    known = market()
    held = (
        hlx.MarketContext(VAL)
        .with_discount("USD", flat_curve(VAL, 0.04, DATES))
        .with_projection("USD-SOFR", flat_curve(VAL, 0.04, DATES))
        .with_fx_rates([("TRY", "USD", FX_RATE)])
    )
    calibration_instruments = []
    for tenor in ("1Y", "2Y", "3Y"):
        probe = helpers.xccy_basis("TRY-USD-CCS", VAL, tenor, 0.0, fx_rate=FX_RATE)
        fair = probe.instrument().par_rate(known)
        calibration_instrument = helpers.xccy_basis("TRY-USD-CCS", VAL, tenor, fair, fx_rate=FX_RATE)
        assert calibration_instrument.kind() == hlx.calibration.QuoteKind.Par
        calibration_instruments.append(calibration_instrument)
    pinned = held.with_curve_helpers(calibration_instruments)
    assert ("discount", "TRY-CSA-USD") in pinned.contents()
    for calibration_instrument in calibration_instruments:
        assert abs(calibration_instrument.instrument().npv(pinned)) < 1e-4


def test_a_swap_on_its_own_curves_reads_each_currencys_curve():
    """`own_curves=True` is the swap with no CSA: the TRY leg on `discount(TRY)`
    rather than `discount(TRY-CSA-USD)`, so with the same curve under both keys
    it is the collateralised swap's value, and the CSA key is not read."""
    cross = flat_curve(VAL, 0.33, DATES)
    collateralised = market()
    own = (
        hlx.MarketContext(VAL)
        .with_discount("USD", flat_curve(VAL, 0.04, DATES))
        .with_discount("TRY", cross)
        .with_projection("USD-SOFR", flat_curve(VAL, 0.04, DATES))
        .with_fx_rates([("TRY", "USD", FX_RATE)])
    )
    uncollateralised = hlx.templates.get("TRY-USD-CCS").cross_currency_swap(
        D(2026, 1, 6), D(2030, 1, 6), notional=100e6, fx_rate=FX_RATE, fixed_rate=0.30,
        own_curves=True,
    )
    assert uncollateralised.npv(own) == pytest.approx(swap(0.30).npv(collateralised), rel=1e-12)
    assert ("foreign_discount", "TRY-CSA-USD") not in uncollateralised.market_data_needs()
    with pytest.raises(hlx.MissingMarketInputError):
        swap(0.30).npv(own)
    # A non-deliverable swap settles in one currency on its curve.
    with pytest.raises(ValueError, match="non-deliverable"):
        hlx.templates.get("CLP-USD-NDCCS").cross_currency_swap(
            D(2026, 1, 6), D(2028, 1, 6), notional=1e9, fx_rate=1 / 950, fixed_rate=0.05,
            own_curves=True,
        )
