"""A `Records` built from named columns by code outside the library: the same
table type every reading returns, with the kinds its values state.
"""

import datetime as dt
import math
import pickle

import pytest

import helixio as hlx

DAY, NEXT = dt.date(2026, 11, 13), dt.date(2026, 11, 16)


def table():
    return hlx.Records({"name": ["ACME US", "GLOBEX LN"], "price": [228.5, 71], "listed": [DAY, NEXT]})


def test_a_table_is_built_and_read_back():
    t = table()
    assert len(t) == 2
    assert t.columns == ["name", "price", "listed"]
    assert [k.code() for k in t.column_kinds] == ["text", "number", "date"]
    assert t.to_rows() == [("ACME US", 228.5, DAY), ("GLOBEX LN", 71.0, NEXT)]
    assert t.to_dict() == {
        "name": ["ACME US", "GLOBEX LN"],
        "price": [228.5, 71.0],
        "listed": [DAY, NEXT],
    }
    assert t["price"] == [228.5, 71.0]


def test_a_built_table_behaves_as_any_other():
    t = table()
    assert t.where(name="GLOBEX LN").one("price") == 71.0
    assert t.to_map("name", "price") == {"ACME US": 228.5, "GLOBEX LN": 71.0}
    assert t.to_records()[0] == {"name": "ACME US", "price": 228.5, "listed": DAY}
    assert repr(t) == "Records(2 rows: name, price, listed)"
    assert "ACME US" in str(t)
    back = pickle.loads(pickle.dumps(t))
    assert back.to_rows() == t.to_rows() and back.column_kinds == t.column_kinds


def test_columns_of_unequal_length_are_refused():
    with pytest.raises(ValueError, match=r"name holds 2 rows and price holds 1"):
        hlx.Records({"name": ["a", "b"], "price": [1.0]})


@pytest.mark.parametrize(
    "values",
    [["a", 1.0], [1.0, "a"], [DAY, 1.0], [1.0, DAY], ["a", DAY]],
)
def test_a_column_of_mixed_kinds_is_refused(values):
    with pytest.raises(TypeError, match=r"^mixed is a \w+ column and holds a \w+ cell"):
        hlx.Records({"mixed": values})


@pytest.mark.parametrize("cell", [True, [1.0], object()])
def test_a_cell_a_table_cannot_hold_is_refused_naming_the_column(cell):
    with pytest.raises(TypeError, match="^flag holds a "):
        hlx.Records({"flag": [cell]})


def test_a_missing_value_is_kept():
    t = hlx.Records({"price": [1.5, None], "listed": [None, DAY], "name": ["a", None]})
    assert [k.code() for k in t.column_kinds] == ["number", "date", "text"]
    price = t["price"]
    assert price[0] == 1.5 and math.isnan(price[1])
    assert t["listed"] == [None, DAY]
    assert t["name"] == ["a", ""]


def test_an_empty_table_is_built_from_stated_kinds():
    t = hlx.Records(
        {"name": [], "price": [], "listed": []},
        kinds={"name": "text", "price": "number", "listed": "date"},
    )
    assert len(t) == 0
    assert t.columns == ["name", "price", "listed"]
    assert [k.code() for k in t.column_kinds] == ["text", "number", "date"]
    assert len(hlx.Records({})) == 0


def test_a_column_of_only_missing_values_takes_its_stated_kind():
    t = hlx.Records({"listed": [None, None]}, kinds={"listed": "date"})
    assert [k.code() for k in t.column_kinds] == ["date"] and t["listed"] == [None, None]


def test_a_column_with_no_kind_to_read_is_refused():
    for values in ([], [None]):
        with pytest.raises(ValueError, match="^price holds no value to read its kind from"):
            hlx.Records({"price": values})


def test_a_stated_kind_must_agree_with_the_values():
    with pytest.raises(TypeError, match="^price is a text column and holds a number cell"):
        hlx.Records({"price": [1.0]}, kinds={"price": "text"})


def test_an_unknown_kind_or_column_in_kinds_is_refused():
    with pytest.raises(ValueError, match='price is stated as a kind a table does not hold: unknown column kind "money"'):
        hlx.Records({"price": [1.0]}, kinds={"price": "money"})
    with pytest.raises(ValueError, match="kinds names cost, which is not a column"):
        hlx.Records({"price": [1.0]}, kinds={"cost": "number"})


def test_a_str_given_as_a_column_is_refused():
    with pytest.raises(TypeError, match="^name is given a str"):
        hlx.Records({"name": "ACME US"})


def test_dataframes_declare_the_kinds_stated():
    import polars as pl

    frame = table().to_polars()
    assert frame.schema == {"name": pl.Utf8, "price": pl.Float64, "listed": pl.Date}
    empty = hlx.Records({"listed": []}, kinds={"listed": "date"}).to_polars()
    assert empty.schema == {"listed": pl.Date}


def test_pandas_declares_the_kinds_stated():
    frame = table().to_pandas()
    assert str(frame["price"].dtype) == "float64"
    assert str(frame["listed"].dtype).startswith("datetime64")
