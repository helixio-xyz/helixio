"""NDF templates through the package: one per EMTA market, drafted by tenor.

Each template's terms are pinned, and `Template.ndf` drafts the cash-settled
forward they describe.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

TRADE = datetime.date(2026, 10, 6)
DATES = [datetime.date(2028, 1, 1), datetime.date(2033, 1, 1)]


def market(reference: str, spot: float) -> hlx.MarketContext:
    return (
        hlx.MarketContext(TRADE)
        .with_discount("USD", flat_curve(TRADE, 0.042, DATES))
        # A cash-settled leg in the reference currency discounts offshore.
        .with_discount(reference, flat_curve(TRADE, 0.064, DATES), collateral="USD")
        .with_fx_rates([("USD", reference, spot)])
    )


def by_hand(reference: str, notional: float, rate: float, value_date, fixing_date):
    return hlx.products.fx_forward(
        "USD",
        reference,
        base_amount=notional,
        contract_rate=rate,
        value_date=value_date,
        settlement_index=f"FX-USD{reference}",
        fixing_date=fixing_date,
        settlement_currency="USD",
    )


def test_a_krw_3m_ndf_takes_its_dates_from_the_template():
    template = hlx.templates.get("KRW-USD-NDF")
    ndf = template.ndf(TRADE, "3M", notional=10_000_000.0, forward_rate=1_385.50)
    assert ndf.product().code() == "FxForward"
    assert template.spot_date(TRADE) == datetime.date(2026, 10, 8)
    # Once the fixing date has passed, the forward asks for its one fixing.
    assert ndf.fixings_needed(datetime.date(2027, 1, 7)) == [
        ("FX-USDKRW", datetime.date(2027, 1, 6))
    ]
    # The value date reads back through the price: the drafted forward is the
    # hand-built one settling 8 January 2027, and not one a day later.
    m = market("KRW", 1_380.0)
    fixing = datetime.date(2027, 1, 6)
    same = by_hand("KRW", 10_000_000.0, 1_385.50, datetime.date(2027, 1, 8), fixing)
    later = by_hand("KRW", 10_000_000.0, 1_385.50, datetime.date(2027, 1, 11), fixing)
    assert abs(ndf.npv(m) - same.npv(m)) < 1e-9
    assert abs(ndf.npv(m) - later.npv(m)) > 1e-3


def test_the_family_is_listed():
    table = hlx.templates.catalogue()
    codes = [code for code, group in zip(table["code"], table["group"]) if group == "ndf"]
    # 32 against USD (and XOF/EUR), and the nine cross-currency rows.
    assert len(codes) == 41
    assert {"KRW-USD-NDF", "XOF-EUR-NDF", "EGP-USD-NDF"} <= set(codes)


def test_an_ndf_template_reads_back_its_calendar_and_spot_lag():
    template = hlx.templates.get("PHP-USD-NDF")
    assert template.spot_lag() == "2D"
    calendar = template.calendar()
    # Manila's Bonifacio Day, Monday 30 November 2026, closes the joint calendar.
    assert not calendar.is_business_day(datetime.date(2026, 11, 30))


def test_a_drafted_inr_ndf_prices_as_the_same_forward_built_by_hand():
    drafted = hlx.templates.get("INR-USD-NDF").ndf(
        TRADE, "3M", notional=5_000_000.0, forward_rate=88.90
    )
    # Spot 8 October; 8 January 2027 is a Mumbai and New York business day,
    # and the fixing is two Mumbai business days before it.
    [(index, fixing)] = drafted.fixings_needed(datetime.date(2027, 1, 8))
    assert (index, fixing) == ("FX-USDINR", datetime.date(2027, 1, 6))
    m = market("INR", 88.25)
    hand = by_hand("INR", 5_000_000.0, 88.90, datetime.date(2027, 1, 8), fixing)
    assert abs(drafted.npv(m) - hand.npv(m)) < 1e-9
    assert abs(drafted.npv(m)) > 1.0


def test_an_ois_template_drafts_no_ndf():
    with pytest.raises(ValueError, match="USD-SOFR-OIS.*NDF"):
        hlx.templates.get("USD-SOFR-OIS").ndf(
            TRADE, "3M", notional=1.0, forward_rate=1.0
        )
