"""`Leg.bps`: one basis point of every accruing coupon's rate, discounted."""

import datetime

import helixio as hlx

D = datetime.date
TODAY = D(2025, 7, 28)


def _leg(direction: str) -> hlx.Leg:
    bond = hlx.products.fixed_rate_bond(
        "EUR", D(2025, 4, 8), D(2030, 4, 8), coupon=0.03, frequency="SemiAnnual",
        day_count="30/360", face=10_000.0,
    ).with_accrual_adjustment(hlx.Calendar("TARGET"), "following")
    (leg,) = bond.instrument().legs()
    return hlx.Leg(leg.coupons(), direction, "EUR")


def test_a_leg_answers_reference_bps():
    """A bond on a flat 4% Act/360 curve; its
    redemption accrues nothing and adds nothing."""
    market = hlx.MarketContext(TODAY).with_discount(
        "EUR", hlx.curves.DiscountCurve.flat(TODAY, 0.04, "ACT/360"))
    received = _leg("receive").bps(market)
    assert abs(received - 4.535150508988854) < 1e-12
    assert _leg("pay").bps(market) == -received


def test_a_leg_answers_bps_flow_by_flow():
    """One figure per records row, the redemption's zero, summing to `bps`."""
    market = hlx.MarketContext(TODAY).with_discount(
        "EUR", hlx.curves.DiscountCurve.flat(TODAY, 0.04, "ACT/360"))
    leg = _leg("receive")
    flows = leg.bps_by_flow(market)
    assert len(flows) == len(leg.cashflow_records(market)["kind"])
    assert flows[-1] == 0.0 and all(f > 0 for f in flows[:-1])
    assert abs(sum(flows) - leg.bps(market)) < 1e-15
    assert _leg("pay").bps_by_flow(market) == [-f for f in flows]
