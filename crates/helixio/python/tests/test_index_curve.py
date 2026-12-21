"""The index curve calibrates from Python: upfront-quoted index contracts
through `CalibrationInstrument.upfront` and `calibrate_survival`, pinned under the index id,
priced by a tranche and fed to `calibrate_base_correlation`.

The index curve calibrates from Python.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import helixio as hlx

from test_products_credit import NOTIONAL, TRADE, discount

INDEX = "CDX.NA.IG.46v1"
FIXTURE_SKEW = [(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)]
TENORS = [3, 5, 7, 10]


def contract(tenor: int) -> hlx.Instrument:
    return hlx.products.index_credit_default_swap("CDX.NA.IG", TRADE, 46, f"{tenor}Y", notional=NOTIONAL)


def fair_upfront(tenor: int, on: hlx.MarketContext) -> float:
    """The upfront the contract carrying it is worth nothing at. It is paid at
    cash settlement, so it is the value over the settlement discount factor,
    which the value's slope in the upfront gives."""
    bare = contract(tenor).npv(on)
    one = hlx.products.index_credit_default_swap("CDX.NA.IG", TRADE, 46, f"{tenor}Y", notional=NOTIONAL, upfront=1.0)
    return bare / (bare - one.npv(on))


def market(curve: hlx.curves.SurvivalCurve) -> hlx.MarketContext:
    return (
        hlx.MarketContext(TRADE)
        .with_discount("USD", discount())
        .with_credit_curve(INDEX, curve, 0.40)
        .with_base_correlation(INDEX, hlx.curves.BaseCorrelation(FIXTURE_SKEW))
    )


def tranche(attach: float, detach: float, spread: float) -> hlx.Instrument:
    return hlx.products.cdo_tranche("CDX.NA.IG", TRADE, 46, "5Y", pool_notional=NOTIONAL, attach=attach, detach=detach, coupon=spread)


def test_upfront_quoted_index_contracts_calibrate_the_index_curve():
    flat = hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.012)
    on_known = market(flat)
    calibration_instruments = []
    for tenor in TENORS:
        c = contract(tenor)
        maturity = hlx.dates.cds_standard_maturity(TRADE, f"{tenor}Y")
        calibration_instruments.append(hlx.calibration.CalibrationInstrument.upfront(maturity, c, fair_upfront(tenor, on_known)))
    solved = hlx.calibration.survival(TRADE, calibration_instruments, discount=discount(), recovery=0.40)
    for calibration_instrument in calibration_instruments:
        assert abs(solved.curve().survival(calibration_instrument.pillar()) - flat.survival(calibration_instrument.pillar())) < 1e-9
    on_solved = market(solved.curve())
    equity = tranche(0.0, 0.03, 0.01)
    assert abs(equity.npv(on_solved) - equity.npv(on_known)) < 1e-6
    structure, attach = [], 0.0
    for detach, _ in FIXTURE_SKEW:
        structure.append(tranche(attach, detach, tranche(attach, detach, 0.01).par_rate(on_known)))
        attach = detach
    skew = hlx.calibration.base_correlation(discount(), solved.curve(), structure, recovery=0.40)
    for detach, rho in FIXTURE_SKEW:
        assert abs(skew.curve().correlation(detach) - rho) < 1e-8
