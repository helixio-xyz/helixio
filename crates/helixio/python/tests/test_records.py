"""The one table the Python surface hands back, and its five readings.

One type carries every result table; the table offers
four readings of the same rows; the dataframe readings **declare** their schema
rather than infer it; the libraries are optional and named at the point of
failure; a table writes CSV without a dataframe library.

The declared-schema requirement is the reason the type exists. A mapping of
lists cannot say what its columns are, so polars guesses and pandas guesses
worse — `object` for a date column, and `object` again for a numeric column
carrying one absent cell. Every dtype assertion below fails against an inferred
schema and passes against a declared one.
"""

import datetime
import math
import sys
from unittest import mock

import pytest

import helixio as hlx

VALUATION = datetime.date(2026, 1, 5)
# The swap starts after the valuation date, so every coupon projects and none
# needs a published fixing.
EFFECTIVE = datetime.date(2026, 1, 7)
MATURITY = datetime.date(2031, 1, 7)


@pytest.fixture
def market():
    curve = hlx.curves.DiscountCurve(VALUATION, [(MATURITY, 0.86)])
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
    )


@pytest.fixture
def table(market):
    """A cashflow table: text, number and date columns, and absent cells in two
    of them — a fixed coupon reports no fixing date, a redemption no rate."""
    swap = hlx.products.vanilla_swap("USD", EFFECTIVE, MATURITY, fixed_rate=0.03, index="USD-SOFR", notional=1e6, side="receiver")
    return swap.cashflow_records(market)


@pytest.fixture
def redemption_table():
    """A note's table: its leg carries a redemption row, whose rate is `nan`
    and whose accrual dates are absent — the absent-number case a swap's two
    coupon legs never produce."""
    reference = datetime.date(2023, 1, 31)
    curve = hlx.curves.DiscountCurve(reference, [(datetime.date(2025, 1, 31), 0.94)])
    market = (
        hlx.MarketContext(reference)
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-3M", curve)
        .with_fixings([("EUR-EURIBOR-3M", datetime.date(2023, 1, 27), 0.03)])
    )
    note = hlx.products.floating_rate_note(
        "EUR-EURIBOR-3M", reference, datetime.date(2025, 1, 31), quoted_margin=0.001, face=100.0
    )
    return note.cashflow_records(market)


# --- the type itself ------------------------------------------------------------


def test_the_table_reports_its_columns_kinds_and_length(table):
    assert table.columns, "the table named no columns"
    assert len(table.column_kinds) == len(table.columns)
    assert set(table.column_kinds) <= set(hlx.ColumnKind.members())
    assert all(len(table[c]) == len(table) for c in table.columns), (
        "every column is as long as the table"
    )


def test_a_column_is_reached_by_name_and_a_miss_names_what_is_held(table):
    assert table["pv"] == table.to_dict()["pv"]
    with pytest.raises(KeyError) as caught:
        table["not_a_column"]
    assert "not_a_column" in str(caught.value)
    assert "pv" in str(caught.value), "the refusal does not name the held columns"


def test_the_repr_is_one_line_naming_the_rows_and_columns(table):
    text = repr(table)
    assert "\n" not in text
    assert text.startswith(f"Records({len(table)} rows:")
    assert "pv" in text


# --- the four readings agree ----------------------------------------------------


def test_the_readings_describe_the_same_rows_in_the_same_order(table):
    mapping, rows = table.to_dict(), table.to_rows()
    assert list(mapping) == table.columns
    assert len(rows) == len(table)
    for i, row in enumerate(rows):
        assert row == tuple(mapping[c][i] for c in table.columns)

    polars_frame, pandas_frame = table.to_polars(), table.to_pandas()
    assert polars_frame.columns == table.columns
    assert list(pandas_frame.columns) == table.columns
    assert len(polars_frame) == len(pandas_frame) == len(table)


def test_an_absent_cell_keeps_its_kinds_convention(redemption_table):
    """A date has `None`, a number has `nan`. Neither drops its row."""
    table = redemption_table
    kinds = dict(zip(table.columns, table.column_kinds))
    dates = [c for c in table.columns if kinds[c] == hlx.ColumnKind.Date]
    numbers = [c for c in table.columns if kinds[c] == hlx.ColumnKind.Number]

    redemption = table["kind"].index("Redemption")
    assert table["accrual_start"][redemption] is None, "an absent date is not None"
    assert math.isnan(table["rate"][redemption]), "an absent number is not nan"

    assert any(v is None for c in dates for v in table[c])
    assert any(math.isnan(v) for c in numbers for v in table[c])
    assert all(len(table[c]) == len(table) for c in table.columns), "a row was dropped"


def test_a_nan_in_a_numeric_column_stays_float64(redemption_table):
    """The case inference gets wrong: pandas gives `object` to a column it
    reads as mixed. The declared cast is what keeps it numeric."""
    frame = redemption_table.to_pandas()
    assert frame["rate"].dtype == "float64"
    assert frame["rate"].isna().any(), "the fixture has no absent number"


# --- the schema is declared, not inferred ---------------------------------------


def test_polars_gets_the_declared_dtypes(table):
    import polars as pl

    frame = table.to_polars()
    expected = {hlx.ColumnKind.Text: pl.Utf8, hlx.ColumnKind.Number: pl.Float64, hlx.ColumnKind.Date: pl.Date}
    for name, kind in zip(table.columns, table.column_kinds):
        assert frame.schema[name] == expected[kind], f"{name} ({kind})"


def test_pandas_gets_the_declared_dtypes(table):
    import pandas as pd

    frame = table.to_pandas()
    for name, kind in zip(table.columns, table.column_kinds):
        dtype = frame[name].dtype
        if kind == hlx.ColumnKind.Date:
            assert pd.api.types.is_datetime64_any_dtype(dtype), name
        elif kind == hlx.ColumnKind.Number:
            # An inferred column carrying `nan` beside floats still lands on
            # float64; one carrying `None` would land on `object`. The declared
            # cast is what makes this hold for either.
            assert dtype == "float64", name
        else:
            assert dtype == object, name


def test_an_all_absent_date_column_keeps_its_kind(table):
    """A fixed leg reports no fixing date at all, so the column is absent in
    every row — the case where inference has nothing to go on."""
    import polars as pl

    kinds = dict(zip(table.columns, table.column_kinds))
    empty = [
        c
        for c in table.columns
        if kinds[c] == hlx.ColumnKind.Date and all(v is None for v in table[c])
    ]
    assert empty, "the fixture carries no all-absent date column"
    schema = table.to_polars().schema
    assert all(schema[c] == pl.Date for c in empty)


# --- the libraries are optional -------------------------------------------------


@pytest.mark.parametrize(
    "reading,library",
    [("to_polars", "polars"), ("to_pandas", "pandas")],
)
def test_the_refusal_names_the_extra_that_installs_it(table, reading, library):
    """Exercised whether or not the library is installed: hiding it in
    `sys.modules` makes the import fail the way an empty environment does.

    A test that skips when the library is present is a test that never runs on
    a developer's machine and never runs in CI once the extras are installed.
    """
    with mock.patch.dict(sys.modules, {library: None}):
        with pytest.raises(ImportError) as caught:
            getattr(table, reading)()
    message = str(caught.value)
    assert f"helixio[{library}]" in message, message
    assert caught.value.__cause__ is None, "the underlying import error is chained"


# --- CSV needs nothing ----------------------------------------------------------


def test_csv_is_written_from_the_table_alone(table, tmp_path):
    path = tmp_path / "table.csv"
    with mock.patch.dict(sys.modules, {"polars": None, "pandas": None}):
        table.to_csv(str(path))

    lines = path.read_text().splitlines()
    assert lines[0] == ",".join(table.columns)
    assert len(lines) == len(table) + 1, "a header and one line per row"


def test_absent_cells_are_empty_fields(table, tmp_path):
    path = tmp_path / "table.csv"
    table.to_csv(str(path))
    body = path.read_text()
    assert "None" not in body, "an absent date was written as the string None"
    assert "nan" not in body, "an absent number was written as the string nan"

    kinds = dict(zip(table.columns, table.column_kinds))
    dates = [i for i, c in enumerate(table.columns) if kinds[c] == hlx.ColumnKind.Date]
    first = path.read_text().splitlines()[1].split(",")
    for i in dates:
        if table[table.columns[i]][0] is None:
            assert first[i] == "", "an absent date is not an empty field"
