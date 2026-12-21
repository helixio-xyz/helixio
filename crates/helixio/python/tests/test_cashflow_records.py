"""Check the cashflow table against a synthetic SOFR curve.

Compute the two annual accruals, coupon rates and discounted amounts
independently of the calibrated market.
"""

import datetime

import pytest

import helixio as hlx

from support import on
from synthetic_sofr import ASOF, ON_MATURITY, ON_QUOTE, PILLARS, QUOTE_2Y, discount

NOTIONAL = 10_000_000.0

COLUMNS = [
    "kind",
    "direction",
    "currency",
    "accrual_start",
    "accrual_end",
    "payment_date",
    "fixing_date",
    "notional",
    "year_fraction",
    "rate",
    "amount",
    "discount_factor",
    "pv",
    "settlement_currency",
    "fx_fixing_date",
    "leg",
    "index",
]


@pytest.fixture(scope="module")
def sofr_market():
    seed = hlx.MarketContext(ASOF).with_fixings([("USD-SOFR", ASOF, ON_QUOTE)])
    calibration_instruments = [
        (
            ON_MATURITY,
            hlx.templates.get("USD-SOFR-DEPO").money_market(ASOF, ON_MATURITY, kind="deposit", direction="lend", rate=ON_QUOTE, notional=NOTIONAL),
            ON_QUOTE,
        )
    ]
    for maturity, quote in PILLARS:
        swap = hlx.products.vanilla_swap("USD", ASOF, maturity, fixed_rate=quote, index="USD-SOFR", notional=NOTIONAL, side="receiver")
        calibration_instruments.append((swap.final_payment_date(), swap, quote))
    curve = hlx.calibration.curve(ASOF, calibration_instruments, market=seed).curve()
    return (
        hlx.MarketContext(ASOF)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
        .with_fixings([("USD-SOFR", ASOF, ON_QUOTE)])
    )


def two_year(notional: float = 1_000_000.0) -> hlx.Instrument:
    return hlx.products.vanilla_swap(
        "USD", ASOF, datetime.date(2025, 1, 31), fixed_rate=QUOTE_2Y, index="USD-SOFR", notional=notional, side="receiver"
    )


def rows_where(table, kind):
    return [i for i, k in enumerate(table["kind"]) if k == kind]


# --- the shape ------------------------------------------------------------------


def test_the_columns_are_named_and_parallel(sofr_market):
    table = two_year().cashflow_records(sofr_market)
    assert table.columns == COLUMNS
    lengths = {len(table[c]) for c in table.columns}
    assert len(lengths) == 1, "every column is the same length"
    assert lengths.pop() == 4, "two coupons on each of two legs"
    assert len(table) == 4, "the table's own length is its row count"


def test_dates_cross_as_dates_and_absent_ones_as_none(sofr_market):
    table = two_year().cashflow_records(sofr_market)
    for value in table["payment_date"]:
        assert isinstance(value, datetime.date)
    # A fixed coupon was agreed on the term sheet; an overnight coupon observes
    # a strip rather than one date. Neither reports a fixing date.
    assert all(v is None for v in table["fixing_date"])


def test_a_product_with_no_legs_refuses_by_name(sofr_market):
    option = hlx.products.fx_option(
        "EUR", "USD", base_amount=1e6, kind="call", expiry=datetime.date(2023, 6, 30),
        value_date=datetime.date(2023, 7, 5), strike=1.10,
    )
    with pytest.raises(Exception) as excinfo:
        option.cashflow_records(sofr_market)
    assert "cashflow_records" in str(excinfo.value)
    assert "FxOption" in str(excinfo.value)


def test_the_pv_column_explains_the_valuation(sofr_market):
    swap = two_year()
    table = swap.cashflow_records(sofr_market)
    assert sum(table["pv"]) == pytest.approx(swap.npv(sofr_market), abs=1e-6)


# --- the reference schedule -----------------------------------------------------


# Independently specified accrual boundaries and payment dates.
ENDS = [datetime.date(2024, 1, 31), datetime.date(2025, 1, 31)]
PAYMENTS = [datetime.date(2024, 2, 2), datetime.date(2025, 2, 4)]
FRACTIONS = [365 / 360, 366 / 360]
GROWTH = [discount(start) / discount(end) - 1 for start, end in zip([ASOF, ENDS[0]], ENDS)]


def test_the_reference_schedule_reproduces(sofr_market):
    table = two_year().cashflow_records(sofr_market)
    fixed = rows_where(table, "Fixed")
    assert [table["accrual_end"][i] for i in fixed] == ENDS
    assert [table["payment_date"][i] for i in fixed] == PAYMENTS
    assert [table["year_fraction"][i] for i in fixed] == pytest.approx(FRACTIONS, abs=1e-12)
    assert table["accrual_start"][fixed[0]] == ASOF


def test_the_reference_rates_and_discount_factors_reproduce(sofr_market):
    table = two_year().cashflow_records(sofr_market)
    floating = rows_where(table, "Overnight")
    rates = [growth / fraction for growth, fraction in zip(GROWTH, FRACTIONS)]
    assert [table["rate"][i] for i in floating] == pytest.approx(rates, abs=1e-10)
    factors = [discount(pay) for pay in PAYMENTS]
    assert [table["discount_factor"][i] for i in floating] == pytest.approx(factors, abs=1e-10)


def test_the_reference_per_period_values_reproduce(sofr_market):
    notional = 1_000_000.0
    table = two_year(notional).cashflow_records(sofr_market)
    fixed = rows_where(table, "Fixed")
    floating = rows_where(table, "Overnight")
    expected_fixed = [notional * QUOTE_2Y * t * discount(pay) for t, pay in zip(FRACTIONS, PAYMENTS)]
    expected_float = [-notional * growth * discount(pay) for growth, pay in zip(GROWTH, PAYMENTS)]
    assert [table["pv"][i] for i in fixed] == pytest.approx(expected_fixed, abs=0.005)
    assert [table["pv"][i] for i in floating] == pytest.approx(expected_float, abs=0.005)
    assert sum(table["pv"][i] for i in fixed) == pytest.approx(sum(expected_fixed), abs=0.005)


def test_the_decomposition_agrees_with_the_two_point_solve(sofr_market):
    """The two-point route, which reaches only the total.

    `NPV(r) = r·Annuity − floatPV` is linear in the fixed rate, so pricing at
    two rates recovers the annuity. The two routes agreeing is what makes the
    per-period decomposition trustworthy.
    """
    at_zero = hlx.products.vanilla_swap(
        "USD", ASOF, datetime.date(2025, 1, 31), fixed_rate=0.0, index="USD-SOFR", notional=1_000_000.0, side="receiver"
    ).npv(sofr_market)
    at_one = hlx.products.vanilla_swap(
        "USD", ASOF, datetime.date(2025, 1, 31), fixed_rate=0.01, index="USD-SOFR", notional=1_000_000.0, side="receiver"
    ).npv(sofr_market)
    annuity = (at_one - at_zero) / 0.01
    fixed_leg_pv = QUOTE_2Y * annuity

    table = two_year().cashflow_records(sofr_market)
    decomposed = sum(table["pv"][i] for i in rows_where(table, "Fixed"))
    assert decomposed == pytest.approx(fixed_leg_pv, rel=1e-12)


def test_the_amount_is_unsigned_and_the_pv_is_signed(sofr_market):
    """The amount belongs to the coupon and the sign to the leg."""
    receiver = two_year().cashflow_records(sofr_market)
    payer = hlx.products.vanilla_swap(
        "USD", ASOF, datetime.date(2025, 1, 31), fixed_rate=QUOTE_2Y, index="USD-SOFR",
        notional=1_000_000.0, side="payer",
    ).cashflow_records(sofr_market)

    assert receiver["amount"] == payer["amount"]
    for a, b in zip(receiver["pv"], payer["pv"]):
        assert a == pytest.approx(-b, abs=1e-9)


# --- the readings of the returned table ----------------------------------------------------------


def test_the_mapping_reading_is_the_shape_it_replaced(sofr_market):
    """`to_dict()` is the table as a mapping of column to values."""
    table = two_year().cashflow_records(sofr_market)
    mapping = table.to_dict()
    assert list(mapping) == COLUMNS
    assert all(mapping[c] == table[c] for c in table.columns)


def test_the_report_reader_is_unchanged(sofr_market):
    """The report's shape and values must not have moved with its type."""
    book = hlx.Book().add("SWAP-1", two_year(), 1.0)
    records = on(book, sofr_market).report(["npv"])
    assert records.columns == ["measure", "label", "value", "scale", "curve", "date"]
    assert records["measure"] == ["NPV"], "a row is keyed by the preset naming it"
    assert records["value"][0] == pytest.approx(on(book, sofr_market).npv(), abs=1e-9)

    # The three readings, one table each.
    assert records.to_dict() == {
        "measure": records["measure"],
        "label": records["label"],
        "value": records["value"],
        "scale": records["scale"],
        "curve": records["curve"],
        "date": records["date"],
    }
    # A total is labelled by its own name, and carries no curve and no date.
    assert records.to_rows() == [("NPV", "npv", records["value"][0], "unit", "", None)]


def test_a_term_coupon_reports_its_fixing_date():
    """The column a swap's table cannot show.

    An overnight coupon observes a strip rather than one date, so the SOFR
    fixture's `fixing_date` is empty throughout. A term coupon fixes once, and
    that date is what the column is for.
    """
    reference = datetime.date(2023, 1, 31)
    curve = hlx.curves.DiscountCurve(
        reference,
        [
            (datetime.date(2024, 1, 31), 0.96),
            (datetime.date(2025, 1, 31), 0.92),
            (datetime.date(2026, 1, 31), 0.88),
        ],
    )
    market = (
        hlx.MarketContext(reference)
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-3M", curve)
        # The first coupon fixed two business days before issue, and a reset
        # that has passed is read rather than projected.
        .with_fixings([("EUR-EURIBOR-3M", datetime.date(2023, 1, 27), 0.03)])
    )
    note = hlx.products.floating_rate_note(
        "EUR-EURIBOR-3M", reference, datetime.date(2025, 1, 31), quoted_margin=0.001, face=100.0
    )
    table = note.cashflow_records(market)

    # The note's leg is its whole schedule: the coupons and the redemption of
    # face at maturity, which is a coupon of the leg rather than a term the
    # pricer adds beside it.
    assert set(table["kind"]) == {"Ibor", "Redemption"}
    assert table["kind"].count("Redemption") == 1, "the face is paid once"

    coupons = [i for i, kind in enumerate(table["kind"]) if kind == "Ibor"]
    assert table["fixing_date"][coupons[0]] == datetime.date(2023, 1, 27)
    assert all(table["fixing_date"][i] is not None for i in coupons)
    for i in coupons:
        assert table["fixing_date"][i] < table["accrual_start"][i], (
            "a term coupon fixes in advance of its accrual"
        )


def test_a_missing_historical_fixing_fails_the_whole_table():
    """A partial table with one silently projected rate in it is a wrong number
    presented as a right one."""
    reference = datetime.date(2023, 1, 31)
    curve = hlx.curves.DiscountCurve(
        reference,
        [(datetime.date(2025, 1, 31), 0.92), (datetime.date(2026, 1, 31), 0.88)],
    )
    market = (
        hlx.MarketContext(reference).with_discount("EUR", curve).with_projection("EUR-EURIBOR-3M", curve)
    )
    note = hlx.products.floating_rate_note(
        "EUR-EURIBOR-3M", reference, datetime.date(2025, 1, 31), quoted_margin=0.001, face=100.0
    )
    with pytest.raises(Exception) as excinfo:
        note.cashflow_records(market)
    assert "fixing" in str(excinfo.value).lower()


# The redemption row — empty accrual dates and a `nan` rate — is asserted in
# `crates/helixrs/tests/cashflow_records.rs` against a leg built directly. No
# Python-constructible instrument carries a `Redemption` coupon on a leg its
# `legs()` returns: a note's principal is handled in pricing rather than as a
# coupon.
