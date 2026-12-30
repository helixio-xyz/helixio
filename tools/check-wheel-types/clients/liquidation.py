"""Typed calls that map a maintenance breach and close part of an account."""

from datetime import datetime
from typing import assert_type

import helixio as hlx


def liquidation(
    standard: hlx.risk.StandardMarginAccount,
    portfolio: hlx.risk.MarginAccount,
    universes: list[hlx.risk.RiskUniverse],
    assumed: hlx.risk.CloseoutAssumption,
    as_of: datetime,
) -> None:
    r = hlx.risk
    moves = r.ShockRange(-.5, .5, steps=20)
    boundary = r.liquidation_boundary(
        standard, spot=moves, vol=moves, collateral=moves, as_of=as_of, universes=universes,
        tracking=["wSYN"])
    assert_type(boundary, r.LiquidationBoundary)
    assert_type(boundary.threshold(), tuple[str, float] | None)
    assert_type(boundary.surface_records(), hlx.Records)
    moved = r.shock_margin_account(portfolio, spot=-.1, underlying="SYN")
    assert_type(moved, r.MarginAccount)
    closed = r.partial_closeout(
        moved, [r.PartialClose("SYN", "hedge", .5)], assumptions=[assumed], as_of=as_of, perpetual_fee=.001)
    assert_type(closed.margin_after, float)
    assert_type(closed.residual, r.StandardMarginAccount | r.MarginAccount)
