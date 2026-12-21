"""An equity total return swap through the package: the spot pinned on the
market, the accrual value by hand, and the delta on the equity axis.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import flat_curve, risk_pair

D = datetime.date
VALUATION = D(2026, 4, 2)


def market(spot: float = 105.0) -> hlx.MarketContext:
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, 0.04, [D(2028, 7, 1), D(2038, 7, 1)]))
        .with_equity_spot("ACME", spot)
    )


def swap(**overrides) -> hlx.Instrument:
    terms = dict(
        quantity=1_000.0,
        initial_price=100.0,
        reset_schedule=[D(2026, 1, 2), D(2026, 7, 2), D(2027, 1, 4)],
        funding_rate=0.005,
    )
    terms.update(overrides)
    return hlx.products.equity_total_return_swap("ACME", "USD", **terms)


def test_the_value_is_the_return_less_the_accrued_funding() -> None:
    m = market()
    assert m.equity_spot("ACME") == 105.0
    assert m.try_equity_spot("ACME") == 105.0 and m.try_equity_spot("OTHR") is None
    with pytest.raises(hlx.MissingMarketInputError, match="no spot carried for the equity OTHR") as missing:
        m.equity_spot("OTHR")
    assert (missing.value.kind, missing.value.key) == ("equity_spot", "OTHR")
    assert m.try_fx_rate("EUR", "USD") is None
    assert m.with_fx_rates([("EUR", "USD", 1.1)]).try_fx_rate("EUR", "USD") == 1.1
    by_hand = 1_000.0 * 5.0 - 100_000.0 * 0.005 * 90 / 360
    assert swap().npv(m) == pytest.approx(by_hand, abs=1e-9)
    assert swap(side="payer").npv(m) == pytest.approx(-by_hand, abs=1e-9)
    assert swap().product().code() == "EquityTotalReturnSwap"


def test_a_seasoned_period_starts_from_the_equity_fixing() -> None:
    m = (
        hlx.MarketContext(D(2026, 8, 31))
        .with_discount("USD", flat_curve(D(2026, 8, 31), 0.04, [D(2028, 7, 1), D(2038, 7, 1)]))
        .with_equity_spot("ACME", 105.0)
    )
    with pytest.raises(hlx.PricingError, match="EQ-ACME"):
        swap().npv(m)
    printed = m.with_fixings([("EQ-ACME", D(2026, 7, 2), 103.0)])
    by_hand = 1_000.0 * 2.0 - 100_000.0 * 0.005 * 60 / 360
    assert swap().npv(printed) == pytest.approx(by_hand, abs=1e-9)


def test_dividends_in_the_period_enter_the_return() -> None:
    paid = market().with_fixings(
        [("DIV-ACME", D(2026, 2, 13), 0.75), ("DIV-ACME", D(2026, 4, 3), 9.0)]
    )
    by_hand = 1_000.0 * (5.0 + 0.75) - 100_000.0 * 0.005 * 90 / 360
    assert swap().npv(paid) == pytest.approx(by_hand, abs=1e-9)


def test_a_basket_sums_its_constituents() -> None:
    basket = hlx.products.equity_basket_total_return_swap(
        [{"equity": "ACME", "quantity": 1_000.0, "initial_price": 100.0}, {"equity": "BETA", "quantity": 500.0, "initial_price": 40.0}],
        "USD",
        reset_schedule=[D(2026, 1, 2), D(2026, 7, 2), D(2027, 1, 4)],
        funding_rate=0.005,
    )
    m = market().with_equity_spot("BETA", 42.0)
    by_hand = 1_000.0 * 5.0 + 500.0 * 2.0 - 120_000.0 * 0.005 * 90 / 360
    assert basket.npv(m) == pytest.approx(by_hand, abs=1e-9)
    _, rows = risk_pair(hlx.Book().add("TRS", basket, 1.0), m)
    deltas = {k: v for k, v in rows.to_rows() if k.startswith("equity spot")}
    assert deltas == {
        "equity spot ACME": pytest.approx(1_000.0),
        "equity spot BETA": pytest.approx(500.0),
    }
    with pytest.raises(ValueError):
        hlx.products.equity_basket_total_return_swap(
            [], "USD", reset_schedule=[D(2026, 1, 2), D(2026, 7, 2)]
        )


def test_the_delta_is_the_quantity_on_the_equity_axis() -> None:
    book = hlx.Book().add("TRS", swap(), 1.0)
    _, rows = risk_pair(book, market())
    deltas = {k: v for k, v in rows.to_rows() if k.startswith("equity spot")}
    assert deltas == {"equity spot ACME": pytest.approx(1_000.0)}


def test_what_it_cannot_price_is_refused() -> None:
    with pytest.raises(ValueError):
        hlx.MarketContext(VALUATION).with_equity_spot("ACME", 0.0)
    with pytest.raises(ValueError):
        swap(quantity=-1.0)
    with pytest.raises(ValueError):
        swap(funding_margin=0.01)
    with pytest.raises(hlx.PricingError, match="OTHER"):
        hlx.products.equity_total_return_swap(
            "OTHER", "USD", quantity=1.0, initial_price=1.0,
            reset_schedule=[D(2026, 1, 2), D(2026, 7, 2)],
        ).npv(market())


def test_a_payout_ratio_scales_the_dividends() -> None:
    m = market().with_fixings(
        [("DIV-ACME", D(2026, 2, 13), 0.75), ("DIV-ACME", D(2026, 4, 3), 9.0)]
    )
    full, net = swap().npv(m), swap(dividend_payout_ratio=0.85).npv(m)
    assert full - net == pytest.approx(1_000.0 * 0.75 * 0.15, rel=1e-12)
    with pytest.raises(ValueError, match="payout ratio"):
        swap(dividend_payout_ratio=-0.1)


def test_overnight_funding_compounds_the_prints_to_date() -> None:
    """SOFR at 4.3% on every New York business day of the period so far,
    compounded, the margin beside it; averaged, the weighted sum."""
    cal = hlx.Calendar("USNY")
    start, today = D(2026, 1, 2), VALUATION
    days = [start]
    while True:
        nxt = cal.next_business_day(days[-1] + datetime.timedelta(days=1))
        if nxt >= today:
            break
        days.append(nxt)
    m = market().with_fixings([("USD-SOFR", day, 0.043) for day in days])
    weights = [(b - a).days / 360 for a, b in zip(days, days[1:] + [today])]
    growth = math.prod(1 + 0.043 * w for w in weights)
    margin = 0.002 * (today - start).days / 360
    asset = 1_000.0 * 5.0

    def funded(compounding: str) -> hlx.Instrument:
        return swap(
            funding_rate=None, funding_index="USD-SOFR", funding_margin=0.002,
            accrual_compounding=compounding,
        )

    assert funded("Compounded").npv(m) == pytest.approx(
        asset - 100_000.0 * (growth - 1 + margin), abs=1e-9
    )
    assert funded("Simple").npv(m) == pytest.approx(
        asset - 100_000.0 * (0.043 * sum(weights) + margin), abs=1e-9
    )
    with pytest.raises(ValueError, match="overnight funding_index"):
        swap(funding_rate=None, funding_index="USD-SOFR-TERM-3M", accrual_compounding="Compounded")
    with pytest.raises(ValueError, match="funding_lookback"):
        swap(funding_lookback=2)
