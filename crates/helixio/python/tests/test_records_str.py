"""``print(records)`` shows the table; ``repr`` stays the one-line summary.

A report's repr names its shape and hides its values, which is right for a
traceback and wrong for a prompt. ``str`` renders the table: header, rule,
one line per row, numbers right-aligned with thousands separators, decimals
chosen per column so money reads as money and a rate keeps its digits.
"""

import datetime

import helixio as hlx

from support import on

VALUATION = datetime.date(2026, 9, 25)


def calibrated():
    sofr = hlx.templates.get("USD-SOFR-OIS")
    spot = sofr.spot_date(VALUATION)
    quotes = {"1Y": 0.0400, "2Y": 0.0410, "5Y": 0.0430}
    calibration_instruments = [
        (hlx.dates.add_period(spot, t), sofr.vanilla_swap(VALUATION, t, fixed_rate=q, notional=1.0, side="receiver"), q)
        for t, q in quotes.items()
    ]
    cal = hlx.calibration.curve(VALUATION, calibration_instruments)
    curve = cal.curve()
    market = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
    )
    book = hlx.Book().add("S", sofr.vanilla_swap(VALUATION, "2Y2Y", fixed_rate=0.048, notional=100_000_000, side="receiver"), 1.0)
    return sofr, cal, market, book


def test_a_report_prints_its_values_one_line_per_row():
    _, _, market, book = calibrated()
    records = on(book, market).report(["npv", "delta:rate:par:ladder:bp"])
    lines = str(records).splitlines()
    assert len(lines) == 2 + len(records)
    header, rule, *body = lines
    assert [h.strip() for h in header.split("│")] == ["measure", "label", "value", "scale", "curve", "date"]
    assert set(rule) == {"─", "┼"} and rule.count("┼") == 5
    for (measure, label, value, scale, curve, date), line in zip(records.to_rows(), body):
        cells = [c.strip() for c in line.split("│")]
        assert cells[0] == measure and cells[1] == label and cells[3] == scale
        assert cells[2] == f"{value:,.2f}".replace("-0.00", "0.00")
        assert cells[4] == curve and cells[5] == ("" if date is None else date.isoformat())


def test_money_prints_with_two_decimals_and_a_rate_keeps_six():
    _, cal, market, book = calibrated()
    money = str(on(book, market).report(["npv"])).splitlines()[-1]
    npv = on(book, market).npv()
    assert f"{npv:,.2f}" in money and abs(npv) >= 1_000
    calibration_instruments = str(cal.calibration_instruments()).splitlines()
    assert calibration_instruments[-1].split("│")[-1].strip() == "0.043000"
    assert calibration_instruments[-1].split("│")[0].strip() == "2031-09-29"


def test_a_missing_date_prints_blank_and_columns_align():
    sofr, _, market, _ = calibrated()
    swap = sofr.vanilla_swap(VALUATION, "2Y", fixed_rate=0.04, notional=1_000_000, side="receiver")
    lines = str(swap.cashflow_records(market)).splitlines()
    widths = {len(line) for line in lines}
    assert len(widths) == 1, "every line is the table's width"
    header = [h.strip() for h in lines[0].split("│")]
    fixing = header.index("fixing_date")
    fixed_row = next(line for line in lines[2:] if line.split("│")[0].strip() == "Fixed")
    assert fixed_row.split("│")[fixing].strip() == ""

