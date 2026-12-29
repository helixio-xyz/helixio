"""Spellings on the standalone swap CVA and DVA report."""

import helixio as hlx

from round_trips import OPEN, _rt

DAY = "2026-03-02"
BANK, CLIENT = "BANK/SeniorUnSec/XR14/USD", "CLIENT/SeniorUnSec/XR14/USD"


def _report(reporting_party: str = BANK, counterparty: str = CLIENT) -> hlx.risk.SwapCreditAdjustments:
    curve = hlx.curves.DiscountCurve.flat(DAY, 0.04)
    hazard = hlx.curves.SurvivalCurve.flat_hazard(DAY, 0.02)
    market = (
        hlx.MarketContext(DAY)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
        .with_swaption_vols("USD", hlx.vols.RateVolSurface([1.0], [1.0], [[0.01]], "normal"))
        .with_credit_curve(BANK, hazard, 0.4)
        .with_credit_curve(CLIENT, hazard, 0.4)
    )
    swap = hlx.templates.get("USD-SOFR-OIS").swap(DAY).with_maturity("2Y").with_fixed_rate(0.04).build()
    return hlx.risk.swap_credit_adjustments(
        swap, market, reporting_party=reporting_party, counterparty=counterparty,
        margin=None, netted_with=[],
    )


def _discounted_on(currency: str) -> str:
    curve = hlx.curves.DiscountCurve.flat(DAY, 0.04)
    hlx.MarketContext(DAY).with_discount(currency, curve).discount(currency)
    return currency


ROWS = [
    ("SwapCreditAdjustments.reporting_party", _rt("swap_credit_adjustments", lambda: (
        _report().reporting_party,
        _report(reporting_party=_report().reporting_party).reporting_party))),
    ("SwapCreditAdjustments.counterparty", _rt("swap_credit_adjustments", lambda: (
        _report().counterparty,
        _report(counterparty=_report().counterparty).counterparty))),
    ("SwapCreditAdjustments.currency", _rt("MarketContext.with_discount", lambda: (
        _report().currency, _discounted_on(_report().currency)))),
    ("SwapCreditAdjustments.discount_curve", (OPEN, "the key the swap discounts on, as its market lists it", None)),
    ("SwapCreditAdjustments.default_convention", (OPEN, "a sentence describing the method", None)),
    ("SwapCreditAdjustments.limitations", (OPEN, "sentences describing the method", None)),
    ("SwapCreditAdjustments.records", (OPEN, "interval dates and amounts, with no text column", None)),
]
