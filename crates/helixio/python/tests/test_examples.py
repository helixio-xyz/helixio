"""Run the Python examples and compare their steps and numeric output with Rust."""

import collections
import contextlib
import datetime as _dt
import functools
import io
import re
import sys
import tomllib
from typing import NamedTuple

import pytest

import helixio as hlx

import source_seam

HLX_NAME = re.compile(r"\bhlx\.([A-Za-z_]\w*)(?:\.([A-Za-z_]\w*))?")
EXAMPLES = source_seam.example_paths()
IDS = [source_seam.example_name(p) for p in EXAMPLES]
FLOOR = 1_000
GROUPS = frozenset({
    "rates", "fx", "bonds", "inflation", "credit", "equity", "financing",
    "foundations", "curves", "calibration", "cashflows", "collateral", "workflows",
})

# The examples import the shared market as `market`, as they do when run with
# `python -m <group>.<stem>` from `examples/python/`.
if str(source_seam.EXAMPLES_DIR) not in sys.path:
    sys.path.insert(0, str(source_seam.EXAMPLES_DIR))


def test_there_is_at_least_one_example():
    assert EXAMPLES, f"no examples under {source_seam.EXAMPLES_DIR}"


def test_every_example_sits_in_a_group_folder():
    stray = sorted(p.name for p in source_seam.EXAMPLES_DIR.glob("*.py"))
    assert not stray, f"examples at the top level belong to no group: {stray}"
    folders = {
        p.name
        for p in source_seam.EXAMPLES_DIR.iterdir()
        if p.is_dir() and p != source_seam.MARKET_DIR and not p.name.startswith((".", "_"))
    }
    assert folders <= GROUPS, f"folders that are no asset class or feature: {sorted(folders - GROUPS)}"


@pytest.mark.parametrize("path", EXAMPLES, ids=IDS)
def test_every_name_an_example_uses_is_exported(path):
    source = source_seam.example_source(path, FLOOR)
    missing = []
    for top, member in sorted(set(HLX_NAME.findall(source))):
        if top not in hlx.__all__:
            missing.append(f"hlx.{top}")
        elif member and top in hlx.__all__ and not hasattr(getattr(hlx, top), member):
            missing.append(f"hlx.{top}.{member}")
    assert not missing, f"{path.name} uses names helixio does not export: {missing}"


#: How many times each example has been executed this session; read by the
#: test that holds the cache to running each example once.
RUNS: collections.Counter = collections.Counter()


@functools.cache
def _python_output(path) -> str:
    """What an example prints, run once per session in a fresh namespace and
    shared by every test that reads it."""
    RUNS[path] += 1
    namespace: dict = {"__name__": "__example__", "__file__": str(path)}
    source = source_seam.example_source(path, FLOOR)
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        exec(compile(source, str(path), "exec"), namespace)  # noqa: S102
    return out.getvalue()


@pytest.mark.parametrize("path", EXAMPLES, ids=IDS)
def test_every_example_runs_as_written(path):
    assert _python_output(path).strip(), f"{path.name} printed nothing; an example shows its work"


def test_an_example_runs_once_however_many_tests_read_it():
    path = EXAMPLES[0]
    _python_output(path)
    _python_output(path)
    assert RUNS[path] == 1, f"{path.name} ran {RUNS[path]} times"


# --- How an example documents itself ------------------------------------------

STEP_PY = re.compile(r"^# --- (\d+)\. (.+?) -+$", re.M)
STEP_RS = re.compile(r"^\s*// --- (\d+)\. (.+?) -+$", re.M)
DOCSTRING = re.compile(r'\A"""(.+?)"""', re.S)


def _run_commands(path):
    name = source_seam.example_name(path)
    group, stem = name.split("/")
    return f"python -m {group}.{stem}", f"cargo run -p helixio-examples --example {group}-{stem}"


@pytest.mark.parametrize("path", EXAMPLES, ids=IDS)
def test_every_example_opens_with_a_docstring_that_says_how_to_run_it(path):
    source = source_seam.example_source(path, FLOOR)
    doc = DOCSTRING.match(source)
    assert doc, f"{path.name} does not open with a module docstring"
    python_run, cargo_run = _run_commands(path)
    for command in (python_run, cargo_run):
        assert command in doc.group(1), f"{path.name}'s docstring omits its run command `{command}`"
    rust = source_seam.rust_twin_source(path, FLOOR)
    header = "\n".join(line for line in rust.splitlines() if line.startswith("//!"))
    assert cargo_run in header, f"the Rust twin of {path.name} omits `{cargo_run}` from its //! header"


@pytest.mark.parametrize("path", EXAMPLES, ids=IDS)
def test_the_twins_walk_the_same_numbered_steps(path):
    python = STEP_PY.findall(source_seam.example_source(path, FLOOR))
    rust = STEP_RS.findall(source_seam.rust_twin_source(path, FLOOR))
    assert python, f"{path.name} has no `# --- 1. <heading> ---` steps"
    numbers = [int(n) for n, _ in python]
    assert numbers == list(range(1, len(numbers) + 1)), f"{path.name} numbers its steps {numbers}"
    assert python == rust, (
        f"{source_seam.example_name(path)}: the Python steps {python} and the Rust steps {rust} differ"
    )


# --- The twins call the same verbs --------------------------------------------

#: Methods of Python's own values (strings, dates, containers), which an
#: example calls on what helixio hands back, not on helixio.
PYTHON_METHODS = frozenset({
    "append", "copy", "count", "endswith", "extend", "format", "get", "index", "insert",
    "isoformat", "items", "join", "keys", "lower", "pop", "replace", "setdefault", "sort",
    "split", "startswith", "strip", "update", "upper", "values", "date", "replace",
    "datetime", "timedelta",  # the standard library's; Rust takes jiff's
    "log",  # math.log, which Rust spells `.ln()`
})
#: Readings of a result the Rust twin takes through typed fields or `records()`
#: rather than under these spellings.
READINGS = frozenset({
    "rows", "legs", "total", "to_dict", "to_rows", "flat", "columns",
    "where", "one", "to_records",  # a table narrowed and read; Rust reads the core's records by column
})
CALL = re.compile(r"\.([A-Za-z_]\w*)\(")


def _rust_spellings() -> dict[str, set[str]]:
    """Python verb -> the Rust names the surface declaration crosses it from,
    for the entries whose spellings differ (`calibration.helpers.deposit` is
    `deposit_calibration_instrument`)."""
    spellings: dict[str, set[str]] = {}
    for line in source_seam.SURFACE_PATH.read_text().splitlines():
        fields = line.split("#", 1)[0].split()
        if len(fields) < 3 or fields[2] == "-" or fields[0] == "under":
            continue
        rust, python = fields[1].split("@", 1)[0], fields[2].split(":", 1)[0]
        verb = python.rsplit(".", 1)[-1]
        if verb != rust:
            spellings.setdefault(verb, set()).add(rust)
    # A method the parity gaps record as `translated` names its Rust spelling
    # first, in backticks: `Instrument.product` is `AnyInstrument::product_name`.
    for line in source_seam.parity_gaps_text(2_000).splitlines():
        found = re.match(r"^[\w.]+\.(\w+)\s+translated\s+`[\w:]*?(\w+)(?:\(|`)", line)
        if found and found[1] != found[2]:
            spellings.setdefault(found[1], set()).add(found[2])
    return spellings


SPELLINGS = _rust_spellings()


def _camel(verb: str) -> str:
    return "".join(part[:1].upper() + part[1:] for part in verb.split("_"))


def _twin_calls(verb: str, rust: str) -> bool:
    """`verb` as the twin may spell it: the same method or free function, a
    public field Python reads through a getter (`.basis()` against
    `.basis`), a declared type's constructor (`PiecewiseDiscount::…`),
    the type a snake_case constructor names, or a spelling the surface
    declares."""
    names = {verb, *SPELLINGS.get(verb, ())}
    if any(re.search(rf"\b{re.escape(n)}(?:\(|::)", rust) for n in names):
        return True
    if re.search(rf"\.{re.escape(verb)}\b(?!\()", rust):
        return True
    return re.search(rf"\b{_camel(verb)}\b", rust) is not None


@pytest.mark.parametrize("path", EXAMPLES, ids=IDS)
def test_the_rust_twin_calls_the_same_verbs(path):
    python = source_seam.example_source(path, FLOOR)
    rust = source_seam.rust_twin_source(path, FLOOR)
    defined = set(re.findall(r"^\s*def (\w+)\(", python, re.M))
    verbs = sorted(set(CALL.findall(python)) - PYTHON_METHODS - READINGS - defined)
    missing = [verb for verb in verbs if not _twin_calls(verb, rust)]
    assert not missing, f"{source_seam.example_name(path)}: verbs the Rust twin does not call: {missing}"


# --- Every twin is built ------------------------------------------------------


def test_every_rust_twin_is_registered_with_cargo():
    manifest = tomllib.loads(source_seam.RUST_EXAMPLES_MANIFEST.read_text())
    registered = {e["path"]: e["name"] for e in manifest.get("example", [])}
    on_disk = {
        p.relative_to(source_seam.RUST_EXAMPLES_DIR.parent).as_posix()
        for p in source_seam.RUST_EXAMPLES_DIR.glob("**/*.rs")
    }
    assert set(registered) == on_disk, (
        f"unregistered twins {sorted(on_disk - set(registered))}, "
        f"registered but absent {sorted(set(registered) - on_disk)}"
    )
    for path, name in registered.items():
        group, stem = path.removeprefix("examples/").removesuffix(".rs").split("/")
        assert name == f"{group}-{stem}", f"{path} is registered as {name}, not {group}-{stem}"


# --- The twins print the same numbers -----------------------------------------
#
# Labels, reprs and spacing differ between the languages; the numbers may not.
# Each printed number is a token carrying the unit of its last printed digit,
# and two tokens agree when they are equal at the coarser of the two units, so
# `0.019608` agrees with `0.019607843137254943` and `100.38` with `100.381604`.


class _Token(NamedTuple):
    value: float | str  # a number, or an ISO date compared as text
    unit: float  # the place value of the last printed digit; 0 for a date
    text: str
    line: str


_PY_DATE = re.compile(r"datetime\.date\((\d+), (\d+), (\d+)\)")
_SEPARATOR = re.compile(r"(?<=\d),(?=\d{3}(?!\d))")
_NUMBER = re.compile(
    r"(?P<date>\b\d{4}-\d{2}-\d{2}\b)"
    r"|(?<![\w.])(?P<num>-?\d+(?:\.(?P<frac>\d+))?(?:[eE](?P<exp>[-+]?\d+))?)"
)


def _numbers(text: str) -> list[_Token]:
    """Every number `text` prints, in order: `datetime.date(2026, 9, 11)` and
    `2026-09-11` are one date; `3,868.05` is `3868.05`; `0.0e+00` and `0.0e0`
    are one spelling of zero. A digit inside a word (`EURIBOR-3M`'s 3) still
    counts, unsigned, since both twins print the same labels."""
    tokens = []
    for raw in text.splitlines():
        line = _SEPARATOR.sub("", _PY_DATE.sub(lambda m: f"{int(m[1]):04d}-{int(m[2]):02d}-{int(m[3]):02d}", raw))
        for m in _NUMBER.finditer(line):
            if m["date"]:
                tokens.append(_Token(m["date"], 0.0, m["date"], raw))
                continue
            exponent = int(m["exp"] or 0)
            unit = 10.0 ** (exponent - len(m["frac"] or ""))
            tokens.append(_Token(float(m["num"]), unit, m["num"], raw))
    return tokens


def _agree(a: _Token, b: _Token) -> bool:
    if isinstance(a.value, str) or isinstance(b.value, str):
        return a.value == b.value
    coarser = max(a.unit, b.unit)
    return abs(a.value - b.value) <= coarser / 2 + 1e-12 * max(abs(a.value), abs(b.value))


def _compare(python: str, rust: str) -> str | None:
    """`None` when the two outputs print the same numbers in the same order;
    otherwise where they first part, with both lines."""
    left, right = _numbers(python), _numbers(rust)
    for i, (a, b) in enumerate(zip(left, right)):
        if not _agree(a, b):
            return (
                f"number {i + 1} differs: Python {a.text!r} against Rust {b.text!r}\n"
                f"  Python: {a.line.strip()}\n  Rust:   {b.line.strip()}"
            )
    if len(left) != len(right):
        n = min(len(left), len(right))
        rest = left[n:] or right[n:]
        side = "Python" if len(left) > len(right) else "Rust"
        return (
            f"Python prints {len(left)} numbers and Rust {len(right)}; "
            f"{side} goes on with {rest[0].text!r} in: {rest[0].line.strip()}"
        )
    return None


@pytest.mark.parametrize("path", EXAMPLES, ids=IDS)
def test_the_rust_twin_runs_and_prints_the_same_numbers(path):
    name = source_seam.example_name(path)
    twin = source_seam.run_rust_twin(path)
    assert twin.status == 0, f"the Rust twin of {name} exited {twin.status}:\n{(twin.stdout + twin.stderr)[-2000:]}"
    assert twin.stdout.strip(), f"the Rust twin of {name} printed nothing"
    parted = _compare(_python_output(path), twin.stdout)
    assert parted is None, f"{name}: the twins print different numbers. {parted}"


def test_numbers_drops_thousands_separators():
    assert [t.value for t in _numbers("lend at 3.90%: 3,868.05; notional 25,000,000")] == [3.90, 3868.05, 25_000_000]


def test_numbers_reads_a_python_date_repr_as_one_iso_date():
    python = _numbers("needs: [('EUR-EURIBOR-3M', datetime.date(2026, 9, 11))]")
    rust = _numbers('needs: [("EUR-EURIBOR-3M", 2026-09-11)]')
    assert [t.value for t in python] == [3, "2026-09-11"] == [t.value for t in rust]


def test_numbers_reads_both_exponent_spellings():
    assert [(t.value, t.unit) for t in _numbers("value 0.0e+00")] == [(0.0, 0.1)]
    assert [(t.value, t.unit) for t in _numbers("value 0.0e0")] == [(0.0, 0.1)]
    assert _numbers("at par -1.16e-10")[0].unit == pytest.approx(1e-12)


def test_numbers_keeps_the_sign_and_ignores_digits_glued_to_a_dot():
    assert [t.value for t in _numbers("seller -6,280.44 on CDX.NA.IG.47v1")] == [-6280.44]


def test_compare_passes_twins_that_differ_only_in_formatting():
    assert _compare("receive 2.50%: -704,016.10", "receive 2.50%: -704016.10") is None


def test_compare_names_a_differing_value_and_both_lines():
    found = _compare("receive 2.50%: -704,016.10", "receive 2.50%: -704016.11")
    assert found and "number 2" in found and "-704,016.10" in found and "-704016.11" in found


def test_compare_fails_a_twin_that_prints_fewer_numbers():
    found = _compare("12 pillars after 0 sweeps", "12 pillars")
    assert found and "Python prints 2 numbers and Rust 1" in found


def test_compare_fails_numbers_out_of_order():
    found = _compare("1 2 3 4 5", "1 2 4 3 5")
    assert found and "number 3 differs" in found


def test_compare_holds_numbers_to_the_coarser_printed_precision():
    assert _compare("haircut 0.019608", "haircut 0.019607843137254943") is None
    assert _compare("callable 100.38", "callable 100.381604") is None
    assert _compare("callable 100.38", "callable 100.391604") is not None


# --- The shared market and its Rust twin agree --------------------------------

TOKEN = re.compile(r'"((?:[^"\\]|\\.)*)"|(-?\d+(?:\.\d+)?(?:e-?\d+)?)')
RUST_CONST = re.compile(r"^pub const ([A-Z_0-9]+): [^=]+= (.+?);$", re.M | re.S)


def _python_tokens(value) -> list:
    if isinstance(value, _dt.date):
        return [value.year, value.month, value.day]
    if isinstance(value, str):
        return [value]
    if isinstance(value, (int, float)):
        return [float(value)]
    if isinstance(value, dict):
        return [t for k, v in value.items() for t in _python_tokens(k) + _python_tokens(v)]
    return [t for item in value for t in _python_tokens(item)]


def _rust_tokens(body: str) -> list:
    return [s if num == "" else float(num) for s, num in TOKEN.findall(body)]


def _flatten_sheet(value: dict) -> list:
    """A Python sheet `{template: {locator: rate}}` as Rust spells it, rows of
    `(template, locator, rate)`."""
    return [t for template, rows in value.items() for loc, q in rows.items() for t in (template, loc, float(q))]


def test_the_two_markets_hold_the_same_values():
    import market

    python = {n: getattr(market, n) for n in dir(market) if n.isupper()}
    rust = dict(RUST_CONST.findall(source_seam.RUST_MARKET_PATH.read_text()))
    assert set(python) == set(rust), (
        f"only in Python {sorted(set(python) - set(rust))}, only in Rust {sorted(set(rust) - set(python))}"
    )
    for name, value in python.items():
        expected = _flatten_sheet(value) if isinstance(value, dict) else _python_tokens(value)
        expected = [float(t) if isinstance(t, int) else t for t in expected]
        assert _rust_tokens(rust[name]) == expected, f"market value {name} differs between Python and Rust"


# --- The index covers every example ---------------------------------------------

INDEX_ROW = re.compile(r"^\| \[(\w+)\]\(python/([\w/]+)\.py\) · \[rs\]\(rust/examples/([\w/]+)\.rs\) \| ([^|]*) \|", re.M)


def _index_rows() -> dict[str, list[str]]:
    """Example name -> the product codes its index row names."""
    rows = {}
    for _, python, rust, products in INDEX_ROW.findall(source_seam.examples_index_text(FLOOR)):
        assert python == rust, f"index row links {python}.py to the Rust twin {rust}.rs"
        assert python not in rows, f"the index has two rows for {python}"
        rows[python] = re.findall(r"`(\w+)`", products)
    return rows


def test_the_index_lists_every_example_and_only_existing_ones():
    rows = _index_rows()
    names = {source_seam.example_name(p) for p in EXAMPLES}
    assert set(rows) == names, (
        f"examples missing from the index {sorted(names - set(rows))}, "
        f"index rows with no example {sorted(set(rows) - names)}"
    )


def test_every_registered_product_has_an_example():
    rows = _index_rows()
    indexed = {name for names in rows.values() for name in names} - {"MarketBond"}
    source = source_seam.core_source(10_000)
    registry = re.search(r"^products! \{(.*?)^\}", source, re.M | re.S)
    assert registry, "the instrument registry moved"
    products = set(re.findall(r'=> "(\w+)"', registry[1]))
    assert indexed == products, (
        f"registered products no example names {sorted(products - indexed)}, "
        f"index names that are no registered product {sorted(indexed - products)}"
    )


def test_the_readme_claims_coverage_without_a_count():
    """The claim holds by the two tests above. A number here would be rewritten
    by every pull request that adds an example, and two of them that write the
    same number merge into a wrong one."""
    readme = " ".join(source_seam.readme_text(1_000).split())
    assert "has a paired example for every instrument variant" in readme
    assert not re.search(r"\d+ (paired|of the \d+) ", readme)
