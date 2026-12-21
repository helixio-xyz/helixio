"""The money-market deposit through the package, and the short-end pillar it
makes reachable.

The deposit by template code on explicit dates; a
swap template refused as a deposit by name; a discount curve calibrates from
calibration instruments, the deposit's pillar being its maturity.

The synthetic curve has a separate overnight pillar and a constant
daily growth factor after it.
"""

import datetime

import pytest

import helixio as hlx
from synthetic_sofr import ASOF, ON_MATURITY, ON_QUOTE, PILLARS, discount

NOTIONAL = 10_000_000.0


def on_deposit(rate: float = ON_QUOTE) -> hlx.Instrument:
    return hlx.templates.get("USD-SOFR-DEPO").money_market(ASOF, ON_MATURITY, kind="deposit", direction="lend", rate=rate, notional=NOTIONAL)


def reference_market() -> hlx.MarketContext:
    """The fixture's overnight print.

    The **swaps** need it: an OIS effective on the valuation date resets that
    day, and a reset on or before the valuation date is read rather than
    projected. The **deposit** does not, which
    :func:`test_a_deposit_reads_no_fixing` asserts directly.
    """
    return hlx.MarketContext(ASOF).with_fixings([("USD-SOFR", ASOF, ON_QUOTE)])


def reference_calibration_instruments():
    calibration_instruments = [(ON_MATURITY, on_deposit(), ON_QUOTE)]
    for maturity, quote in PILLARS:
        swap = hlx.products.vanilla_swap("USD", ASOF, maturity, fixed_rate=quote, index="USD-SOFR", notional=NOTIONAL, side="receiver")
        calibration_instruments.append((swap.final_payment_date(), swap, quote))
    return calibration_instruments


def test_the_deposit_is_constructible_and_declares_one_curve():
    depo = on_deposit()
    assert depo.product().code() == "MoneyMarket"
    needs = dict(depo.market_data_needs())
    assert needs == {"discount": "USD"}, "a deposit names no index"


def test_the_maturity_is_the_date_given():
    """Explicit dates are taken as given, never advanced by a convention."""
    depo = on_deposit()
    assert depo.final_payment_date() == ON_MATURITY

    # A date the SOFR calendar would have moved is still the date given.
    saturday = datetime.date(2023, 4, 29)
    assert (
        hlx.templates.get("USD-SOFR-DEPO").money_market(ASOF, saturday, kind="deposit", direction="lend", rate=ON_QUOTE, notional=NOTIONAL)
        .final_payment_date()
        == saturday
    )


def test_a_swap_template_is_refused_as_a_deposit():
    with pytest.raises(ValueError) as excinfo:
        hlx.templates.get("USD-SOFR-OIS").money_market(ASOF, ON_MATURITY, kind="deposit", direction="lend", rate=ON_QUOTE, notional=NOTIONAL)
    message = str(excinfo.value)
    assert "USD-SOFR-OIS" in message
    assert "OIS" in message
    assert "deposit" in message


def test_lending_and_borrowing_are_negatives():
    curve = hlx.calibration.curve(ASOF, reference_calibration_instruments(), market=reference_market()).curve()
    market = hlx.MarketContext(ASOF).with_discount("USD", curve)
    lent = hlx.templates.get("USD-SOFR-DEPO").money_market(ASOF, ON_MATURITY, kind="deposit", direction="lend", rate=0.06, notional=NOTIONAL)
    borrowed = hlx.templates.get("USD-SOFR-DEPO").money_market(ASOF, ON_MATURITY, kind="deposit", direction="borrow", rate=0.06, notional=NOTIONAL)
    assert lent.npv(market) == pytest.approx(-borrowed.npv(market), abs=1e-9)


def test_a_deposit_reads_no_fixing():
    """The property that lets a deposit calibrate.

    An overnight deposit starting on the valuation date has a published rate
    for its start date by construction. It must not enter the value, or the
    ladder loses the sensitivity it solves on.
    """
    curve = hlx.calibration.curve(ASOF, reference_calibration_instruments(), market=reference_market()).curve()
    depo = on_deposit()

    empty = hlx.MarketContext(ASOF).with_discount("USD", curve)
    published = (
        hlx.MarketContext(ASOF)
        .with_discount("USD", curve)
        .with_fixings([("USD-SOFR", ASOF, ON_QUOTE + 0.02)])
    )
    assert depo.npv(empty) == depo.npv(published)


def test_the_overnight_pillar_is_the_deposits_closed_form():
    calibration = hlx.calibration.curve(ASOF, [(ON_MATURITY, on_deposit(), ON_QUOTE)])
    df = calibration.curve().discount(ON_MATURITY)
    assert df == pytest.approx(1.0 / (1.0 + ON_QUOTE / 360.0), abs=1e-12)


def test_the_reference_ladder_reproduces_the_synthetic_factors():
    curve = hlx.calibration.curve(ASOF, reference_calibration_instruments(), market=reference_market()).curve()
    for maturity, _ in PILLARS:
        assert curve.discount(maturity) == pytest.approx(discount(maturity), rel=1e-9), (
            f"pillar {maturity}"
        )


def test_every_calibration_instrument_reprices_including_the_deposit():
    calibration_instruments = reference_calibration_instruments()
    curve = hlx.calibration.curve(ASOF, calibration_instruments, market=reference_market()).curve()
    market = (
        hlx.MarketContext(ASOF)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
        .with_fixings([("USD-SOFR", ASOF, ON_QUOTE)])
    )
    for pillar, instrument, _ in calibration_instruments:
        assert instrument.npv(market) == pytest.approx(0.0, abs=1e-6), (
            f"{instrument.product()} at {pillar}"
        )
