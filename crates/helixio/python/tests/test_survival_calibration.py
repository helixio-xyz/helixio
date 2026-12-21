"""A survival curve calibrates from CDS calibration instruments through the package.

`calibrate_survival` takes spread-quoted credit
default swaps, discounted on a built curve, and returns a `CalibratedSurvival`
whose curve reprices every calibration instrument once pinned under the entity.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import on

TRADE = datetime.date(2026, 5, 21)
ENTITY = "ACME"
# The market key the standard contract on ENTITY is valued under.
CREDIT = f"{ENTITY}/SeniorUnSec/XR14/USD"
NOTIONAL = 10_000_000.0
RECOVERY = 0.40
HAZARDS = [0.008, 0.010, 0.013, 0.017, 0.022, 0.028, 0.030, 0.030]


def discount() -> hlx.curves.DiscountCurve:
    pillars = []
    for date in (datetime.date(2032, 6, 20), datetime.date(2037, 6, 20)):
        t = (date - TRADE).days / 365.0
        pillars.append((date, math.exp(-0.03 * t)))
    return hlx.curves.DiscountCurve(TRADE, pillars)


def maturities() -> list[datetime.date]:
    return [hlx.dates.cds_standard_maturity(TRADE, f"{t}Y") for t in range(1, 9)]


def known() -> hlx.curves.SurvivalCurve:
    """Log-linear survival between the standard pillars: flat hazard per segment,
    the ISDA shape the ladder solves for, so the answer is representable."""
    pillars, cumulative, prev = [], 0.0, TRADE
    for date, h in zip(maturities(), HAZARDS):
        cumulative += h * (date - prev).days / 365.0
        pillars.append((date, math.exp(-cumulative)))
        prev = date
    return hlx.curves.SurvivalCurve(TRADE, pillars)


def market(curve: hlx.curves.SurvivalCurve) -> hlx.MarketContext:
    return hlx.MarketContext(TRADE).with_discount("USD", discount()).with_credit_curve(CREDIT, curve, RECOVERY)


def cds(tenor: int, coupon: float) -> hlx.Instrument:
    return hlx.products.credit_default_swap(TRADE, ENTITY, "USD", f"{tenor}Y", notional=NOTIONAL, coupon=coupon, side="buyer")


def spread_ladder() -> list[tuple[datetime.date, hlx.Instrument, float]]:
    m = market(known())
    calibration_instruments = []
    for tenor, maturity in enumerate(maturities(), start=1):
        fair = cds(tenor, 0.01).par_rate(m)
        calibration_instruments.append((maturity, cds(tenor, fair), fair))
    return calibration_instruments


def test_a_cds_ladder_reprices_from_python():
    calibration_instruments = spread_ladder()
    calibrated = hlx.calibration.survival(TRADE, calibration_instruments, discount=discount(), recovery=RECOVERY)
    solved = market(calibrated.curve())
    for maturity, instrument, _ in calibration_instruments:
        assert abs(instrument.npv(solved)) < 1e-6, maturity
    solves = calibrated.solves()
    assert solves["pillar"] == [float(i) for i in range(len(calibration_instruments))]
    # The last two known hazards are equal, so the last pillar re-seeded from
    # the one before starts converged and takes no step; every other one steps.
    assert all(i >= 1 for i in solves["iterations"][:-1])
    assert all(abs(r) < 1e-8 for r in solves["residual"])
    # The solved survival is the known one at every pillar: the two curves are
    # the same shape, so the quotes pin the probabilities, not just the values.
    for date in maturities():
        assert abs(calibrated.curve().survival(date) - known().survival(date)) < 1e-9


def test_a_ladder_that_cannot_solve_raises_the_calibration_error():
    swap = hlx.products.vanilla_swap("USD", datetime.date(2026, 5, 26), datetime.date(2027, 6, 20), fixed_rate=0.03, index="USD-SOFR", notional=NOTIONAL, side="receiver")
    with pytest.raises(hlx.CalibrationError, match="no effect"):
        hlx.calibration.survival(TRADE, [(datetime.date(2027, 6, 20), swap, 0.03)], discount=discount(), recovery=RECOVERY)


def test_a_contract_needing_the_market_recovery_fails_without_one():
    calibration_instruments = spread_ladder()
    with pytest.raises(hlx.CalibrationError, match="recovery"):
        hlx.calibration.survival(TRADE, calibration_instruments, discount=discount())


def test_the_calibration_instruments_table_names_the_quotes():
    calibration_instruments = spread_ladder()
    calibrated = hlx.calibration.survival(TRADE, calibration_instruments, discount=discount(), recovery=RECOVERY)
    table = calibrated.calibration_instruments()
    assert table["pillar"] == [maturity for maturity, _, _ in calibration_instruments]
    assert table["quote"] == [spread for _, _, spread in calibration_instruments]
    jacobian = calibrated.jacobian()
    assert len(jacobian) == len(calibration_instruments) and all(len(row) == len(calibration_instruments) for row in jacobian)
    # The pinned curve comes back from the market still carrying its ladder,
    # which is what a par-basis reading on the credit axis flips through.
    pinned = market(calibrated.curve())
    curve, recovery = pinned.credit_curve(CREDIT)
    assert recovery == RECOVERY
    assert abs(curve.survival(maturities()[-1]) - calibrated.curve().survival(maturities()[-1])) < 1e-15


def test_an_upfront_quoted_calibration_instrument_solves_the_ladder_from_python():
    calibration_instruments = spread_ladder()
    on_known = market(known())
    contract = cds(5, 0.01)
    # The upfront the contract carrying it is worth nothing at: paid at cash
    # settlement, so the value over the settlement discount factor.
    bare = contract.npv(on_known)
    carrying_one = hlx.products.credit_default_swap(TRADE, ENTITY, "USD", "5Y", notional=NOTIONAL, coupon=0.01, side="buyer", upfront=1.0)
    fair_upfront = bare / (bare - carrying_one.npv(on_known))
    assert abs(fair_upfront) > 1e-4
    traded = hlx.products.credit_default_swap(TRADE, ENTITY, "USD", "5Y", notional=NOTIONAL, coupon=0.01, side="buyer", upfront=fair_upfront)
    assert abs(traded.npv(on_known)) < 1e-6
    upfront = hlx.calibration.CalibrationInstrument.upfront(maturities()[4], contract, fair_upfront)
    assert upfront.kind().code() == "priced" and upfront.kind().money_per_quote() is not None and upfront.quote() == fair_upfront and upfront.pillar() == maturities()[4]
    mixed = list(calibration_instruments)
    mixed[4] = upfront
    mixed[0] = hlx.calibration.CalibrationInstrument.par(*calibration_instruments[0])
    calibrated = hlx.calibration.survival(TRADE, mixed, discount=discount(), recovery=RECOVERY)
    spread_only = hlx.calibration.survival(TRADE, calibration_instruments, discount=discount(), recovery=RECOVERY)
    for date in maturities():
        assert abs(calibrated.curve().survival(date) - spread_only.curve().survival(date)) < 1e-9
    # The contract as traded reprices to nothing on the curve its quote solved.
    assert abs(traded.npv(market(calibrated.curve()))) < 1e-6
    with pytest.raises(ValueError, match="credit default swap"):
        hlx.calibration.CalibrationInstrument.upfront(TRADE, hlx.products.vanilla_swap("USD", datetime.date(2026, 5, 26), datetime.date(2027, 6, 20), fixed_rate=0.03, index="USD-SOFR", notional=NOTIONAL, side="receiver"), 0.01)


def test_quote_held_recovery_risk_solves_the_ladder_again():
    """A contract at its own ladder quote keeps its value when the recovery
    moves with the quotes held; with the curve held it does not. A bare curve
    has no quotes to hold, so it reports no row."""
    calibration_instruments = spread_ladder()
    calibrated = hlx.calibration.survival(TRADE, calibration_instruments, discount=discount(), recovery=RECOVERY)
    m = market(calibrated.curve())
    _, on_ladder, _ = calibration_instruments[4]
    book = hlx.Book().add("cds-5y", on_ladder, 1.0)
    ((entity, quote_held),) = on(book, m).credit_bumps("recovery-quote-held").to_rows()
    ((_, curve_held),) = on(book, m).credit_bumps("recovery").to_rows()
    assert entity == CREDIT
    assert abs(curve_held) > 1_000.0
    assert abs(quote_held) < 1e-4 * abs(curve_held)
    # The market's curve read back still carries what it was solved from.
    curve, recovery = m.credit_curve(CREDIT)
    again = market(curve)
    assert on(book, again).credit_bumps("recovery-quote-held").to_rows()[0][0] == CREDIT
    assert on(book, market(known())).credit_bumps("recovery-quote-held").to_rows() == []


@pytest.mark.parametrize("solve", [hlx.calibration.survival, hlx.calibration.survival_density])
def test_configured_mixed_ladder_and_recovery_refit(solve):
    cfg = hlx.credit.IsdaCdsConfig.no_bias_piecewise()
    inputs = spread_ladder()[:3]
    first = inputs[0][1]
    last = cds(3, 0.01)
    inputs[-1] = hlx.calibration.CalibrationInstrument.upfront(inputs[-1][0], last, 0.001)
    result = solve(TRADE, inputs, discount=discount(), recovery=RECOVERY, cds_config=cfg)
    assert result.cds_config == cfg
    m = market(result.curve())
    assert abs(first.npv(m, cds_config=cfg)) < 1e-5
    paid = hlx.products.credit_default_swap(TRADE, ENTITY, "USD", "3Y", notional=NOTIONAL, coupon=0.01, upfront=0.001)
    assert abs(paid.npv(m, cds_config=cfg)) < 1e-5
    book = hlx.Book().add("first", first, 1.0, cds_config=cfg)
    assert abs(on(book, m).npv()) < 1e-5
    ((_, held),) = on(book, m).credit_bumps("recovery-quote-held").to_rows()
    assert abs(held) < 1e-4
