//! The one table the Python surface hands back.
//!
//! The core's [`Records`] is a list of named [`Column`]s, and a `Column` is a
//! **typed** enum — text, number or date. Flattening that into a mapping of
//! lists loses the discriminant, and a dataframe library then infers back what
//! the engine already knew: polars guesses a date column right, pandas gives
//! `object`, and one absent number turns a numeric column into `object` too.
//!
//! So the type crosses whole. `to_dict` and `to_rows` are readings of it;
//! `to_polars` and `to_pandas` build with a **declared** schema taken from the
//! column kinds, which is the one thing a free function over a mapping could
//! not do. `to_csv` writes from the core columns directly and imports nothing.

use std::fmt::Write as _;
use std::fs;

use jiff::civil::Date;
use pyo3::exceptions::{PyImportError, PyKeyError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyTuple};

use helixrs::market::frame::{Column, ColumnKind, Records};

/// A table of results: named columns of equal length, each carrying its kind.
///
/// Returned by every reading taken against market data — a valuation, a
/// calibration, a fit, an attribution. A listing read off passive contract
/// terms with no market in hand stays a list of tuples.
///
/// Code outside the library — a data source returning a table of its own —
/// builds one with `Records(columns, kinds=None)`: `columns` maps each name
/// to its values, every column of one length. A column's kind is read from
/// its values — `str` is text, `int` and `float` a number, `datetime.date` a
/// date — and a column holding more than one kind is refused. `None` is an
/// absent cell, kept as the library keeps one: `nan` in a number column,
/// `None` in a date column, the empty string in a text column. `kinds` maps
/// a name to `"text"`, `"number"` or `"date"` and states what the values
/// cannot: the kind of a column that is empty or holds only `None`.
#[pyclass(name = "Records", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub struct PyRecords {
    inner: Records,
}

impl PyRecords {
    /// The number of rows.
    pub(crate) fn len(&self) -> usize {
        self.inner.len()
    }

    /// This table from the core's own record set.
    pub(crate) fn new(inner: impl Into<Records>) -> Self {
        Self {
            inner: inner.into(),
        }
    }

    /// The column named `name`, if the table holds one.
    fn column(&self, name: &str) -> Option<&Column> {
        self.inner.iter().find(|(n, _)| *n == name).map(|(_, c)| c)
    }
}

/// Column readers for the crate's own parity tests, which compare a binding's
/// table against the core's rows column by column rather than as tuples.
#[cfg(test)]
impl PyRecords {
    pub(crate) fn text(&self, name: &str) -> Vec<String> {
        match self.column(name) {
            Some(Column::Text(v)) => v.clone(),
            _ => panic!("{name} is not a text column"),
        }
    }

    pub(crate) fn numbers(&self, name: &str) -> Vec<f64> {
        match self.column(name) {
            Some(Column::Number(v)) => v.clone(),
            _ => panic!("{name} is not a numeric column"),
        }
    }

    pub(crate) fn dates(&self, name: &str) -> Vec<Option<Date>> {
        match self.column(name) {
            Some(Column::Date(v)) => v.clone(),
            _ => panic!("{name} is not a date column"),
        }
    }

    pub(crate) fn rows(&self) -> usize {
        self.__len__()
    }
}

/// `name` as the `&'static str` a core table keys its columns by.
///
/// A table rebuilt from a pickle names its columns at run time, and the core
/// keeps names that live as long as the program. Each distinct name is kept
/// once and handed out again after, so the set grows with the vocabulary of
/// column names — a few dozen — and not with the number of tables loaded.
fn interned(name: &str) -> &'static str {
    static NAMES: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut names = NAMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(kept) = names.iter().find(|kept| **kept == name) {
        return kept;
    }
    let kept: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.push(kept);
    kept
}

/// The kind a column reports, and the word it reports it under.
fn kind_of(column: &Column) -> &'static str {
    column.kind().code()
}

/// One column as a Python list, each cell at its natural type.
fn column_to_py(py: Python<'_>, column: &Column) -> PyResult<Py<PyAny>> {
    match column {
        Column::Text(v) => crate::to_python(py, v),
        Column::Number(v) => crate::to_python(py, v),
        Column::Date(v) => crate::to_python(py, v),
    }
}

/// One cell as a Python object, `None` for an absent date.
fn cell_to_py(py: Python<'_>, column: &Column, row: usize) -> PyResult<Py<PyAny>> {
    match column {
        Column::Text(v) => crate::to_python(py, &v[row]),
        Column::Number(v) => crate::to_python(py, v[row]),
        Column::Date(v) => crate::to_python(py, v[row]),
    }
}

/// One cell as a CSV field, quoted only where it must be.
///
/// An absent date and a `nan` number are both written as an **empty field**:
/// the alternative is the strings `None` and `nan`, which every reader would
/// then have to be told about.
fn cell_to_csv(column: &Column, row: usize) -> String {
    let raw = match column {
        Column::Text(v) => v[row].clone(),
        Column::Number(v) => {
            let x = v[row];
            if x.is_nan() {
                String::new()
            } else {
                let mut s = String::new();
                let _ = write!(s, "{x}");
                s
            }
        }
        Column::Date(v) => v[row].map_or_else(String::new, |d| d.strftime("%Y-%m-%d").to_string()),
    };
    if raw.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw
    }
}

/// `text` with the five characters HTML reserves escaped.
fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// The table as HTML: a caption with the row count, a header row, one row
/// per record, numeric cells right-aligned. The cells are the ones
/// `Display` prints, so a notebook and a prompt show the same figures.
fn render_html(records: &Records) -> String {
    let columns: Vec<(&str, Vec<String>, bool)> = records
        .iter()
        .map(|(name, column)| {
            let (cells, right) = column.render_cells();
            (*name, cells, right)
        })
        .collect();
    let rows = columns.first().map_or(0, |(_, cells, _)| cells.len());
    let mut out = String::from("<table class=\"helixio-records\">");
    let _ = write!(
        out,
        "<caption>{rows} row{}</caption>",
        if rows == 1 { "" } else { "s" }
    );
    out.push_str("<thead><tr>");
    for (name, _, right) in &columns {
        let align = if *right {
            " style=\"text-align:right\""
        } else {
            ""
        };
        let _ = write!(out, "<th{align}>{}</th>", escape_html(name));
    }
    out.push_str("</tr></thead><tbody>");
    for row in 0..rows {
        out.push_str("<tr>");
        for (_, cells, right) in &columns {
            let align = if *right {
                " style=\"text-align:right\""
            } else {
                ""
            };
            let _ = write!(out, "<td{align}>{}</td>", escape_html(&cells[row]));
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table>");
    out
}

/// The module `name` provides, or an `ImportError` naming the extra that
/// installs it.
///
/// The underlying error is **dropped** rather than chained: what a caller
/// needs is the install line, and a chained `ModuleNotFoundError` buries it.
fn import_or_extra<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyModule>> {
    // not-a-core-error: a missing optional dependency is Python's own
    // ModuleNotFoundError, not a helixrs error, and it is deliberately not
    // chained onto the line naming the extra.
    py.import(name).map_err(|_| {
        PyImportError::new_err(format!(
            "Records.to_{name}() needs {name}: pip install helixio[{name}]"
        ))
    })
}

/// The kind `cell` is, read from its Python type: `None` for an absent cell,
/// which says nothing about its column.
fn cell_kind(name: &str, cell: &Bound<'_, PyAny>) -> PyResult<Option<ColumnKind>> {
    if cell.is_none() {
        return Ok(None);
    }
    // A bool is an int to Python, and a flag is not a number a table holds.
    if !cell.is_instance_of::<pyo3::types::PyBool>() {
        if cell.is_instance_of::<pyo3::types::PyString>() {
            return Ok(Some(ColumnKind::Text));
        }
        if cell.extract::<Date>().is_ok() {
            return Ok(Some(ColumnKind::Date));
        }
        if cell.extract::<f64>().is_ok() {
            return Ok(Some(ColumnKind::Number));
        }
    }
    let given = cell
        .get_type()
        .name()
        .map_or_else(|_| "that".to_owned(), |n| n.to_string());
    Err(PyTypeError::new_err(format!(
        "{name} holds a {given}; a table holds text (str), numbers (int, float) and dates          (datetime.date)"
    )))
}

#[pymethods]
impl PyRecords {
    #[new]
    #[pyo3(signature = (columns, kinds = None))]
    fn py_new(columns: &Bound<'_, PyDict>, kinds: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let mut stated: Vec<(String, ColumnKind)> = Vec::new();
        for (name, kind) in kinds.into_iter().flatten() {
            let name: String = name.extract()?;
            let kind = kind
                .extract::<crate::vocab::Named<ColumnKind>>()
                .map_err(|e| {
                    PyValueError::new_err(format!(
                        "{name} is stated as a kind a table does not hold: {}",
                        e.value(kind.py())
                    ))
                })?
                .value();
            if !columns.contains(&name)? {
                return Err(PyValueError::new_err(format!(
                    "kinds names {name}, which is not a column"
                )));
            }
            stated.push((name, kind));
        }
        let mut built: Vec<(&'static str, Column)> = Vec::with_capacity(columns.len());
        for (name, values) in columns {
            let name: String = name
                .extract()
                .map_err(|_| PyTypeError::new_err("a column is named by a str"))?;
            // A str iterates as its characters, which is never what was meant.
            if values.is_instance_of::<pyo3::types::PyString>() {
                return Err(PyTypeError::new_err(format!(
                    "{name} is given a str; a column is a list of values"
                )));
            }
            let cells: Vec<Bound<'_, PyAny>> = values.try_iter()?.collect::<PyResult<_>>()?;
            let mut kind = stated.iter().find(|(n, _)| *n == name).map(|(_, k)| *k);
            for cell in &cells {
                let Some(found) = cell_kind(&name, cell)? else {
                    continue;
                };
                match kind {
                    None => kind = Some(found),
                    Some(held) if held != found => {
                        return Err(PyTypeError::new_err(format!(
                            "{name} is a {} column and holds a {} cell; a column                              holds one kind",
                            held.code(),
                            found.code()
                        )));
                    }
                    Some(_) => {}
                }
            }
            let column = match kind {
                Some(ColumnKind::Text) => Column::Text(
                    cells
                        .iter()
                        .map(|c| Ok(c.extract::<Option<String>>()?.unwrap_or_default()))
                        .collect::<PyResult<_>>()?,
                ),
                Some(ColumnKind::Number) => Column::Number(
                    cells
                        .iter()
                        .map(|c| Ok(c.extract::<Option<f64>>()?.unwrap_or(f64::NAN)))
                        .collect::<PyResult<_>>()?,
                ),
                Some(ColumnKind::Date) => Column::Date(
                    cells
                        .iter()
                        .map(PyAnyMethods::extract::<Option<Date>>)
                        .collect::<PyResult<_>>()?,
                ),
                None => {
                    return Err(PyValueError::new_err(format!(
                        "{name} holds no value to read its kind from; state it:                          kinds={{{name:?}: \"text\"}}, \"number\" or \"date\""
                    )));
                }
            };
            if let Some((first, held)) = built.first()
                && held.len() != column.len()
            {
                return Err(PyValueError::new_err(format!(
                    "{first} holds {} rows and {name} holds {}; every column of a table has                      the same number",
                    held.len(),
                    column.len()
                )));
            }
            built.push((interned(&name), column));
        }
        Ok(Self::new(Records::new(built)))
    }

    /// The column names, in the order the producing frame wrote them.
    #[getter]
    fn columns(&self) -> Vec<&'static str> {
        self.inner.iter().map(|(n, _)| *n).collect()
    }

    /// Each column's kind — `"text"`, `"number"` or `"date"` — in column order.
    ///
    /// What a caller building their own frame needs, and what the two
    /// dataframe readings declare their schema from. Held beside `columns`,
    /// and read as it is: an attribute, not a call.
    #[getter]
    fn column_kinds(&self) -> Vec<crate::products::PyColumnKind> {
        self.inner.iter().map(|(_, c)| c.kind().into()).collect()
    }

    /// How many **rows** the table holds.
    ///
    /// Rows, while `[...]` takes a column name — the two axes the table has,
    /// and the pair that makes `for row in records` ambiguous. See
    /// `__iter__`, which refuses it rather than choosing.
    fn __len__(&self) -> usize {
        self.inner.len()
    }

    /// One column's values, by name.
    ///
    /// The key is taken as `&Bound<PyAny>` rather than `&str` so that an index
    /// of the wrong type is refused *here*. Left to the extractor it came back
    /// as "argument 'name': 'int' object cannot be converted to 'PyString'",
    /// which names neither the type being indexed nor the thing to do instead
    /// — and which is what a caller writing `for row in records` actually saw,
    /// because the sequence protocol reaches this with `0`.
    fn __getitem__(&self, py: Python<'_>, key: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let Ok(name) = key.extract::<String>() else {
            let kind = key
                .get_type()
                .name()
                .map_or_else(|_| "that".to_owned(), |n| n.to_string());
            return Err(PyTypeError::new_err(format!(
                "a Records is indexed by column name, not by {kind}. Held: {}. \
                 For rows, call `to_rows()`.",
                self.columns().join(", ")
            )));
        };
        match self.column(&name) {
            Some(column) => column_to_py(py, column),
            None => Err(PyKeyError::new_err(format!(
                "{name} is not a column; held: {}",
                self.columns().join(", ")
            ))),
        }
    }

    /// Refused, and deliberately.
    ///
    /// A table has two axes and the name says nothing about which one a loop
    /// wants. The two dataframe libraries a caller is likely to arrive from do
    /// not agree either — pandas iterates column *names*, polars iterates
    /// columns — so any choice here silently surprises half of them.
    ///
    /// Without this the loop still failed, because `__len__` made the sequence
    /// protocol apply and it reached `__getitem__` with `0`. It failed with a
    /// message about converting an `int` to a `PyString`, which sent at least
    /// one reader looking for a string they had passed wrongly. This says what
    /// to call instead.
    fn __iter__(&self) -> PyResult<Py<PyAny>> {
        Err(PyTypeError::new_err(format!(
            "a Records has rows and columns, so iterating it would have to pick \
             one. Call `to_rows()` for rows, `columns` for the names, or \
             `to_dict()` for name-to-values. Held: {}.",
            self.columns().join(", ")
        )))
    }

    fn __repr__(&self) -> String {
        format!(
            "Records({} rows: {})",
            self.__len__(),
            self.columns().join(", ")
        )
    }

    /// The table rendered for reading: a header, a rule, one line per row.
    ///
    /// `print(records)` is the whole of the reading a caller at a prompt
    /// wants, so it needs no method. Text and dates sit left, numbers right
    /// with thousands separators; a numeric column prints two decimals when
    /// its largest magnitude is at least a thousand and six otherwise, so
    /// money reads as money and a rate or a discount factor keeps its digits.
    /// `repr` stays the one-line summary, which is what a traceback or a list
    /// of tables can bear.
    fn __str__(&self) -> String {
        self.inner.to_string()
    }

    /// The table as HTML, which is what a notebook shows for a cell whose
    /// value is a `Records`: the same cells `str` prints, numbers sitting
    /// right, text escaped, captioned with the row count.
    fn _repr_html_(&self) -> String {
        render_html(&self.inner)
    }

    /// The rows whose cells equal every value given, as a table of the same
    /// columns: `report.where(measure="PAR_LADDER")`, `flows.where(leg=0.0,
    /// kind="Fixed")`. Several columns are matched together, a row kept only
    /// where all of them agree; no keyword keeps every row.
    ///
    /// A text column is matched by a `str`, a numeric one by a number (exact
    /// equality), a date one by a `datetime.date` or `None` for the rows that
    /// carry none. A name the table does not hold raises `KeyError` listing
    /// the columns it does; a value of the wrong kind raises `TypeError`
    /// naming the column's kind, rather than matching nothing.
    #[pyo3(name = "where", signature = (**equals))]
    fn where_(&self, equals: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let mut keep = vec![true; self.__len__()];
        for (name, wanted) in equals.into_iter().flatten() {
            let name: String = name.extract()?;
            let column = self.column(&name).ok_or_else(|| {
                PyKeyError::new_err(format!(
                    "{name} is not a column; held: {}",
                    self.columns().join(", ")
                ))
            })?;
            // One value, or several: a list, tuple or set keeps the rows
            // matching any of them.
            let several = wanted.is_instance_of::<PyList>()
                || wanted.is_instance_of::<pyo3::types::PyTuple>()
                || wanted.is_instance_of::<pyo3::types::PySet>()
                || wanted.is_instance_of::<pyo3::types::PyFrozenSet>();
            let wanted: Vec<Bound<'_, PyAny>> = if several {
                wanted.try_iter()?.collect::<PyResult<_>>()?
            } else {
                vec![wanted]
            };
            let mismatch = |wanted: &Bound<'_, PyAny>| {
                let given = wanted
                    .get_type()
                    .name()
                    .map_or_else(|_| "that".to_owned(), |n| n.to_string());
                PyTypeError::new_err(format!(
                    "{name} is a {} column and cannot be matched by {given}",
                    kind_of(column)
                ))
            };
            match column {
                Column::Text(cells) => {
                    let wanted = wanted
                        .iter()
                        .map(|w| w.extract::<String>().map_err(|_| mismatch(w)))
                        .collect::<PyResult<Vec<_>>>()?;
                    for (kept, cell) in keep.iter_mut().zip(cells) {
                        *kept &= wanted.contains(cell);
                    }
                }
                Column::Number(cells) => {
                    let wanted = wanted
                        .iter()
                        .map(|w| {
                            // A bool is an int to Python, and a flag is not
                            // a number a report holds.
                            if w.is_instance_of::<pyo3::types::PyBool>() {
                                return Err(mismatch(w));
                            }
                            w.extract::<f64>().map_err(|_| mismatch(w))
                        })
                        .collect::<PyResult<Vec<_>>>()?;
                    for (kept, cell) in keep.iter_mut().zip(cells) {
                        *kept &= wanted.contains(cell);
                    }
                }
                Column::Date(cells) => {
                    let wanted = wanted
                        .iter()
                        .map(|w| w.extract::<Option<Date>>().map_err(|_| mismatch(w)))
                        .collect::<PyResult<Vec<_>>>()?;
                    for (kept, cell) in keep.iter_mut().zip(cells) {
                        *kept &= wanted.contains(cell);
                    }
                }
            }
        }
        Ok(Self::new(self.inner.rows_where(|row| keep[row])))
    }

    /// The one cell under `column` of a table of exactly one row:
    /// `report.where(measure="DV01").one("value")`.
    ///
    /// The reading for a row a caller has narrowed down to, so a table of no
    /// rows or of several raises `ValueError` saying how many it holds
    /// rather than handing back the first. A name the table does not hold
    /// raises `KeyError` listing the columns it does.
    fn one(&self, py: Python<'_>, column: &str) -> PyResult<Py<PyAny>> {
        let cells = self.column(column).ok_or_else(|| {
            PyKeyError::new_err(format!(
                "{column} is not a column; held: {}",
                self.columns().join(", ")
            ))
        })?;
        match self.__len__() {
            1 => cell_to_py(py, cells, 0),
            rows => Err(PyValueError::new_err(format!(
                "one({column:?}) reads a table of exactly one row, and this one holds {rows}; \
                 narrow it with where(...), or read the column with [{column:?}]"
            ))),
        }
    }

    /// One column keyed by another: `{key cell: value cell}` in row order —
    /// `report.where(measure="PAR_LADDER").to_map("label", "value")` is the
    /// ladder by tenor. Each cell is at the type `to_dict` gives it.
    ///
    /// A key that repeats raises `ValueError` naming it rather than keeping
    /// the last row: narrow the table with `where(...)` first. A name the
    /// table does not hold raises `KeyError` listing the columns it does.
    fn to_map<'py>(&self, py: Python<'py>, key: &str, value: &str) -> PyResult<Bound<'py, PyDict>> {
        let column = |name: &str| {
            self.column(name).ok_or_else(|| {
                PyKeyError::new_err(format!(
                    "{name} is not a column; held: {}",
                    self.columns().join(", ")
                ))
            })
        };
        let (keys, values) = (column(key)?, column(value)?);
        let map = PyDict::new(py);
        for row in 0..self.__len__() {
            let cell = cell_to_py(py, keys, row)?;
            if map.contains(&cell)? {
                return Err(PyValueError::new_err(format!(
                    "to_map({key:?}, {value:?}) keys each row by {key}, and {} repeats; \
                     narrow the table with where(...)",
                    cell.bind(py).str()?
                )));
            }
            map.set_item(cell, cell_to_py(py, values, row)?)?;
        }
        Ok(map)
    }

    /// `pickle` and `copy` support: the table rebuilt from its columns, each
    /// as `(name, kind, values)`, so a result computed in a worker process
    /// comes back as the same table — the same columns, kinds and cells.
    fn __reduce__<'py>(&self, py: Python<'py>) -> PyResult<(Py<PyAny>, (Bound<'py, PyList>,))> {
        let columns = PyList::empty(py);
        for (name, column) in &self.inner {
            columns.append((*name, kind_of(column), column_to_py(py, column)?))?;
        }
        let rebuild = py.get_type::<Self>().getattr("_from_columns")?.unbind();
        Ok((rebuild, (columns,)))
    }

    /// The table `__reduce__` took apart: `(name, kind, values)` per column,
    /// every column of one length. Not a constructor a caller writes: that
    /// is `Records(columns, kinds)`.
    #[staticmethod]
    fn _from_columns(columns: Vec<(String, String, Bound<'_, PyAny>)>) -> PyResult<Self> {
        let mut built = Vec::with_capacity(columns.len());
        for (name, kind, values) in columns {
            let column = match kind.parse::<ColumnKind>().map_err(crate::value_err)? {
                ColumnKind::Text => Column::Text(values.extract()?),
                ColumnKind::Number => Column::Number(values.extract()?),
                ColumnKind::Date => Column::Date(values.extract()?),
            };
            built.push((interned(&name), column));
        }
        if let Some((_, first)) = built.first()
            && let Some((name, _)) = built.iter().find(|(_, c)| c.len() != first.len())
        {
            return Err(PyValueError::new_err(format!(
                "{name} holds a different number of rows from the first column"
            )));
        }
        Ok(Self::new(Records::new(built)))
    }

    /// The table as a mapping of column name to list of values.
    ///
    /// `Text` becomes `str`, `Number` `float`, and `Date` `datetime.date` with
    /// `None` where a row has none. An absent number is `nan`, not `None`:
    /// the cell belongs to a numeric column and keeping it numeric is what
    /// stops the column changing type around it.
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let out = PyDict::new(py);
        for (name, column) in &self.inner {
            out.set_item(*name, column_to_py(py, column)?)?;
        }
        Ok(out)
    }

    /// The table as a list of row tuples, each in column order.
    fn to_rows<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let rows = (0..self.__len__()).map(|row| {
            let cells = self.inner.iter().map(|(_, c)| cell_to_py(py, c, row));
            PyTuple::new(py, cells.collect::<PyResult<Vec<_>>>()?)
        });
        PyList::new(py, rows.collect::<PyResult<Vec<_>>>()?)
    }

    /// The table as a list of rows, each a mapping of column name to cell in
    /// column order: the reading a caller loops over by **name**, which a
    /// table gaining a column does not break as it breaks a tuple unpacked
    /// by position. Each cell is at the type `to_dict` gives it.
    fn to_records<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let rows = PyList::empty(py);
        for row in 0..self.__len__() {
            let record = PyDict::new(py);
            for (name, column) in &self.inner {
                record.set_item(*name, cell_to_py(py, column, row)?)?;
            }
            rows.append(record)?;
        }
        Ok(rows)
    }

    /// The table as a `polars.DataFrame`, built with a **declared** schema.
    ///
    /// Raises:
    /// `ImportError` naming the `helixio[polars]` extra when polars is absent.
    fn to_polars(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let pl = import_or_extra(py, "polars")?;
        let schema = PyDict::new(py);
        for (name, column) in &self.inner {
            let dtype = match column {
                Column::Text(_) => pl.getattr("Utf8")?,
                Column::Number(_) => pl.getattr("Float64")?,
                Column::Date(_) => pl.getattr("Date")?,
            };
            schema.set_item(*name, dtype)?;
        }
        let kwargs = PyDict::new(py);
        kwargs.set_item("schema", schema)?;
        Ok(pl
            .getattr("DataFrame")?
            .call((self.to_dict(py)?,), Some(&kwargs))?
            .into())
    }

    /// The table as a `pandas.DataFrame`, with **declared** dtypes.
    ///
    /// A date column becomes `datetime64[ns]` with `NaT` where absent, rather
    /// than the `object` column pandas infers from `datetime.date` values.
    ///
    /// Raises:
    /// `ImportError` naming the `helixio[pandas]` extra when pandas is absent.
    fn to_pandas(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let pd = import_or_extra(py, "pandas")?;
        // Built, not mutated. Assigning a cast column back into a finished
        // frame is chained assignment under copy-on-write, which pandas warns
        // is not guaranteed to reach the original — so the dates are converted
        // on the way in and the rest is cast in one call that returns a new
        // frame.
        let data = PyDict::new(py);
        let casts = PyDict::new(py);
        for (name, column) in &self.inner {
            match column {
                Column::Date(_) => {
                    let dates = pd
                        .getattr("to_datetime")?
                        .call1((column_to_py(py, column)?,))?;
                    data.set_item(*name, dates)?;
                }
                Column::Text(_) => {
                    data.set_item(*name, column_to_py(py, column)?)?;
                    casts.set_item(*name, "object")?;
                }
                Column::Number(_) => {
                    data.set_item(*name, column_to_py(py, column)?)?;
                    casts.set_item(*name, "float64")?;
                }
            }
        }
        let frame = pd.getattr("DataFrame")?.call1((data,))?;
        Ok(frame.call_method1("astype", (casts,))?.into())
    }

    /// Writes the table to `path` as CSV — a header row, then one line per row.
    ///
    /// Imports nothing. Writing a text format through a dataframe library
    /// would make a plain `to_csv` the one call in this package that needs a
    /// dependency, which is what this avoids.
    ///
    /// Raises:
    /// `OSError` if the file cannot be written.
    fn to_csv(&self, py: Python<'_>, path: &str) -> PyResult<()> {
        let mut out = self.columns().join(",");
        let rows = self.__len__();
        let records = &self.inner;
        py.detach(|| {
            out.push('\n');
            for row in 0..rows {
                for (at, (_, column)) in records.iter().enumerate() {
                    if at > 0 {
                        out.push(',');
                    }
                    out.push_str(&cell_to_csv(column, row));
                }
                out.push('\n');
            }
            fs::write(path, out)
        })?;
        Ok(())
    }
}

/// A table of `(date, value)` rows under the two names given.
///
/// The shape four swept readings share, none of which has a core producer.
pub(crate) fn dated_records(
    date_name: &'static str,
    value_name: &'static str,
    rows: &[(Date, f64)],
) -> Records {
    Records::new(vec![
        (
            date_name,
            Column::Date(rows.iter().map(|(d, _)| Some(*d)).collect()),
        ),
        (
            value_name,
            Column::Number(rows.iter().map(|(_, v)| *v).collect()),
        ),
    ])
}

/// A table of `(label, value)` rows, an absent label becoming an empty cell.
///
/// The unexplained leg of an attribution has no axis. It is carried as an
/// empty label rather than dropped: a leg that vanished from the table would
/// make the legs stop summing to the move they explain.
pub(crate) fn labelled_records(
    label_name: &'static str,
    value_name: &'static str,
    rows: &[(String, f64)],
) -> Records {
    Records::new(vec![
        (
            label_name,
            Column::Text(rows.iter().map(|(l, _)| l.clone()).collect()),
        ),
        (
            value_name,
            Column::Number(rows.iter().map(|(_, v)| *v).collect()),
        ),
    ])
}

/// A table of `(expiry, end, value)` rows under the three names given.
///
/// A strip point is a **pair** of dates in the core. A column cannot hold a
/// pair, and splitting it here is what finally labels the two: which of them
/// was which lived only in a docstring before.
pub(crate) fn strip_records(
    expiry_name: &'static str,
    end_name: &'static str,
    value_name: &'static str,
    rows: &[((Date, Date), f64)],
) -> Records {
    Records::new(vec![
        (
            expiry_name,
            Column::Date(rows.iter().map(|((e, _), _)| Some(*e)).collect()),
        ),
        (
            end_name,
            Column::Date(rows.iter().map(|((_, e), _)| Some(*e)).collect()),
        ),
        (
            value_name,
            Column::Number(rows.iter().map(|(_, v)| *v).collect()),
        ),
    ])
}
