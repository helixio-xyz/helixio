"""Typed calls that margin a subaccount and explain the result."""

from datetime import datetime
from typing import assert_type

import helixio as hlx


def account_margin(
    subaccount: hlx.risk.Subaccount,
    rulebooks: list[hlx.risk.MarginRulebook],
    assumed: hlx.risk.CloseoutAssumption,
    as_of: datetime,
) -> None:
    r = hlx.risk
    assignments = [r.ManagerAssignment("a", "1", as_of)]
    manager = r.resolve_subaccount_manager("a", assignments, rulebooks, as_of=as_of)
    assert_type(manager.portfolio, r.PortfolioManagerRules | None)
    margin = r.account_margin(subaccount, assignments, rulebooks, as_of=as_of)
    assert_type(margin.available_funds(), float)
    assert_type(margin.detail, r.StandardMargin | r.PortfolioMargin)
    stressed = margin.stress(spot=-.1, confidence=.4, assumptions=[assumed])
    assert_type(stressed.maintenance_after(), float)
    snapshot = r.MarginSnapshot(
        "a", as_of=as_of, settlement="USDC", initial_margin=1., maintenance_margin=2.,
        figures=[r.SnapshotFigure("perpetual", underlying="BTC", initial=-2., maintenance=-1.)])
    assert_type(r.compare_to_snapshot(margin, snapshot), r.MarginComparison)
    assert_type(r.compare_margins(margin, margin).item_records(), hlx.Records)
