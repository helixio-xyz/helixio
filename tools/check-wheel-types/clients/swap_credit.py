"""Typed calls that report the CVA and DVA of one swap."""

from typing import assert_type

import helixio as hlx


def swap_report(swap: hlx.Instrument, market: hlx.MarketContext) -> None:
    report = hlx.risk.swap_credit_adjustments(
        swap, market,
        reporting_party="BANK/SeniorUnSec/XR14/USD", counterparty="CLIENT/SeniorUnSec/XR14/USD",
        margin=None, netted_with=[], counterparty_recovery=0.4,
    )
    assert_type(report, hlx.risk.SwapCreditAdjustments)
    assert_type(report.adjusted_npv, float)
    assert_type(report.limitations, list[str])
    assert_type(report.records(), hlx.Records)
