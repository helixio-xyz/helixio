"""The Python crossing of perpetual funding; the core's own tests hold the
arithmetic (`crates/helixrs/tests/funding.rs`)."""

import datetime as dt
import math

import pytest

from helixio import products, risk

START = dt.datetime(2026, 12, 23, tzinfo=dt.timezone.utc)
HOUR = dt.timedelta(hours=1)
END = START + 2 * HOUR
CONTRACT = products.LinearPerpetual("SYN", quote="USD", settlement="USD")
LONG = risk.PositionActivity("SYN", CONTRACT, opening_quantity=2.0, closing_quantity=2.0)
RATE = risk.FundingRate(START, 0.001, 100.0)


def test_a_policy_turns_a_premium_into_a_rate():
    policy = risk.FundingPolicy(
        convergence_hours=8.0, interest_rate=1e-5, interest_bound=5e-5, min_rate=-0.002, max_rate=0.001
    )
    premium = risk.funding_premium(100.4, 101.0, 100.0)
    assert premium == pytest.approx(0.004)
    assert policy.hourly_rate(premium) == pytest.approx(0.00045)
    assert policy.hourly_rate(0.08) == 0.001
    with pytest.raises(ValueError, match="convergence_hours"):
        risk.FundingPolicy(convergence_hours=0.0)
    with pytest.raises(ValueError, match="above max_rate"):
        risk.FundingPolicy(convergence_hours=8.0, min_rate=0.1, max_rate=0.0)


def test_an_accrual_crosses_and_its_payments_reach_the_pnl():
    report = risk.accrue_funding(
        LONG, START, END, rates=[RATE], max_rate_age=2 * HOUR, settlements=[START + HOUR], opening_accrued=0.5
    )
    assert (report.settlement, report.opening_accrued) == ("USD", 0.5)
    assert report.paid() == pytest.approx(0.3)
    assert report.closing_accrued == pytest.approx(-0.2)
    row = {name: values[0] for name, values in report.records().to_dict().items()}
    assert (row["start"], row["end"]) == ("2026-12-23T00:00:00Z", "2026-12-23T01:00:00Z")
    assert (row["quantity"], row["price"], row["index_change"]) == pytest.approx((2.0, 100.0, 0.1))
    (payment,) = report.payments
    assert (payment.time, payment.amount) == (START + HOUR, pytest.approx(0.3))
    mark = risk.MarkPrice(START, 100.0)
    held = risk.PositionActivity(
        "SYN",
        CONTRACT,
        opening_quantity=2.0,
        closing_quantity=2.0,
        opening_mark=mark,
        closing_mark=mark,
        funding=report.payments,
    )
    assert risk.explain_intraday_pnl([held], START, END, max_mark_age=2 * HOUR).total() == pytest.approx(0.3)


def test_an_index_crosses():
    index = [risk.FundingIndex(START, 5.0), risk.FundingIndex(END, 5.2)]
    report = risk.accrue_funding(LONG, START, END, index=index)
    assert report.closing_accrued == pytest.approx(-0.4)
    assert math.isnan(report.records().to_dict()["hourly_rate"][0])


def test_a_periodic_payment_crosses():
    (payment,) = risk.periodic_funding(LONG, [RATE], START, END, period_hours=1.0)
    assert (payment.time, payment.amount) == (START, pytest.approx(-0.2))


def test_refusals_name_the_reason():
    with pytest.raises(ValueError, match="longer than max_rate_age"):
        risk.accrue_funding(LONG, START, END, rates=[RATE], max_rate_age=HOUR)
    for arguments in ({}, {"rates": [RATE]}, {"index": [], "max_rate_age": HOUR}):
        with pytest.raises(ValueError, match="give rates with max_rate_age, or index alone"):
            risk.accrue_funding(LONG, START, END, **arguments)
    spot = risk.PositionActivity("SYN", products.SpotPair("SYN", "USD"))
    with pytest.raises(ValueError, match="does not apply to a spot position"):
        risk.accrue_funding(spot, START, END, rates=[RATE], max_rate_age=HOUR)
