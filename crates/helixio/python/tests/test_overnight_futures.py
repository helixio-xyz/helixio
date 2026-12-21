"""Listed rate futures on overnight indices, from Python.

A contract is booked by its delivery month and
settles on its reference period's overnight rate — compounded for SR3,
averaged for SR1 — reading the days already fixed from the market's fixings.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

D = datetime.date
ASOF = D(2026, 7, 15)


def market(fixings):
    curve = flat_curve(ASOF, 0.04, [D(2027, 1, 1), D(2029, 1, 1)])
    return (
        hlx.MarketContext(ASOF)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
        .with_fixings(fixings)
    )


def test_an_sr1_in_its_month_reads_the_days_already_fixed():
    sr1 = hlx.templates.get("USD-SOFR-1M-FUT").rate_future_contract(2026, 7, contracts=1.0, traded_price=96.0)
    needed = sr1.fixings_needed(ASOF)
    assert needed and all(index == "USD-SOFR" for index, _ in needed)
    past = [(i, d, 0.05) for i, d in needed if d < ASOF]
    low = sr1.par_rate(market(past))
    high = sr1.par_rate(market([(i, d, 0.07) for i, d, _ in past]))
    # Ten realised days of a 31-day month moved by 200bp: about 200 × 14/31 bp.
    assert high - low == pytest.approx(0.02 * 14 / 31, rel=0.05)
    # A realised day missing is reported, not projected.
    with pytest.raises(hlx.PricingError, match="USD-SOFR"):
        sr1.par_rate(market(past[1:]))


def test_an_off_cycle_month_is_refused():
    with pytest.raises(ValueError, match="off its cycle"):
        hlx.templates.get("USD-SOFR-3M-FUT").rate_future_contract(2026, 8, contracts=1.0, traded_price=96.0)


def test_a_listed_contract_states_its_last_trading_day_and_tick():
    """The exchanges' rules against the reference period the contract settles
    over: SR3 stops the business day before its quarter ends and trades in
    quarter ticks from 17 February 2026 for the March contract; EURIBOR stops
    at its fixing; SR1 on the month's last business day; €STR's rule is not
    sourced, so it is None."""
    sr3 = hlx.templates.get("USD-SOFR-3M-FUT")
    assert sr3.reference_period(2026, 3) == (D(2026, 3, 18), D(2026, 6, 17))
    assert sr3.last_trading_day(2026, 3) == D(2026, 6, 16)
    assert sr3.tick_size(2026, 3, as_of=D(2026, 2, 16)) == 0.005
    assert sr3.tick_size(2026, 3, as_of=D(2026, 2, 17)) == 0.0025
    assert hlx.templates.get("EUR-EURIBOR-3M-FUT").last_trading_day(2026, 3) == D(2026, 3, 16)
    assert hlx.templates.get("USD-SOFR-1M-FUT").last_trading_day(2026, 5) == D(2026, 5, 29)
    assert hlx.templates.get("EUR-ESTR-3M-FUT").last_trading_day(2026, 3) is None
    with pytest.raises(ValueError):
        hlx.templates.get("USD-SOFR-OIS").last_trading_day(2026, 3)
