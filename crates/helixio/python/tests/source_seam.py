"""The reading seam: every file a test reads from the repository is read here.

A harness that inspects source makes three decisions: which files to read,
whether to strip test code, and whether the read reached anything. Each reader
below makes them once — it names the full file set, strips `#[cfg(test)]`
blocks where the text is Rust source, and asserts the caller's floor, so a
broken extraction fails instead of reporting no violations.
`test_source_seam.py` tests the readers and holds every other test module to
them.
"""

import functools
import json
import os
import pathlib
import re
import shutil
import subprocess
import tomllib
from typing import NamedTuple

import pytest

import helixio as hlx
from rust_sources import production_sources
from rust_sources import strip_test_code as strip_test_code

#: The binding's Rust sources — named once, so a harness cannot read a subset
#: while reporting on the whole.
BINDING_DIR = pathlib.Path(hlx.__file__).parents[2] / "src"

#: The package's own Python modules.
PACKAGE_DIR = pathlib.Path(hlx.__file__).parent

#: The type stub: the caller's view of the surface.
STUB_PATH = pathlib.Path(hlx._core.__file__).with_name("_core.pyi")

#: The parts of the stub kept one file per addition. `__init__.pyi` lists them.
STUB_PARTS_DIR = STUB_PATH.with_name("_stubs")

#: The API surface declaration every crossing check is driven from.
SURFACE_PATH = pathlib.Path(hlx.__file__).parents[3] / "helixrs" / "surface.txt"

#: The core's Rust sources: the types a stub class is the Python face of.
CORE_DIR = SURFACE_PATH.parent / "src"

#: The repository README, whose quickstart is executed as a claim.
README_PATH = pathlib.Path(hlx.__file__).parents[4] / "README.md"

#: The runnable Python examples under the repository's `examples/python/`, one
#: folder per asset class or feature; every `.py` in a folder is executed by
#: `test_examples.py`.
EXAMPLES_DIR = README_PATH.parent / "examples" / "python"

#: The shared dated market the examples price on: data only, not an example.
MARKET_DIR = EXAMPLES_DIR / "market"


def _floor(text: str, minimum: int, what: str) -> str:
    """`text`, having checked it carries at least `minimum` characters.

    The floor is the caller's number, not a global minimum on this function: a
    sweep can read the whole binding and still extract nothing, so the useful
    claim is what *this* harness expects to find.
    """
    assert len(text) >= minimum, (
        f"{what} came back with {len(text)} characters against a floor of "
        f"{minimum}; the read is not reaching what this check constrains"
    )
    return text


def whole_source(minimum: int) -> str:
    """Every binding source file, **as written**, test code included.

    Named separately so the one harness that wants the raw text says so at the
    call site rather than getting it by omission.
    """
    files = sorted(BINDING_DIR.rglob("*.rs"))
    assert files, f"no binding source under {BINDING_DIR}"
    return _floor("\n".join(p.read_text(encoding="utf-8") for p in files), minimum, "the binding source")


def binding_files() -> dict[str, str]:
    """Relative path to production source, shared with the Rust checks."""
    return production_sources(BINDING_DIR)


def binding_source(minimum: int) -> str:
    """Every binding source file, with test code stripped."""
    whole = whole_source(1)
    stripped = "\n".join(binding_files().values())
    # The stripper removes whole brace blocks, so a bug in it shrinks what every
    # caller reads without emptying it — which no non-empty check would catch.
    assert len(stripped) > len(whole) * 0.4, (
        f"stripping test code left {len(stripped)} of {len(whole)} characters; "
        "the stripper is cutting live code"
    )
    return _floor(stripped, minimum, "the stripped binding source")


def stub_text(minimum: int) -> str:
    """The type stub: `_core.pyi` and every part it re-exports, as one module.

    A part that `__init__.pyi` does not list would be read here and be missing
    for a type checker, so the list has to match the folder."""
    listed = re.findall(r"^from helixio\._stubs\.(\w+) import \*$", (STUB_PARTS_DIR / "__init__.pyi").read_text(), re.M)
    parts = sorted(p for p in STUB_PARTS_DIR.glob("*.pyi") if p.stem != "__init__")
    assert sorted(listed) == [p.stem for p in parts], (
        f"_stubs/__init__.pyi lists {sorted(listed)} and the folder holds {[p.stem for p in parts]}"
    )
    text = "\n".join(p.read_text() for p in [STUB_PATH, *parts])
    return _floor(text, minimum, f"the stub at {STUB_PATH.name}")


def binding_file(name: str, minimum: int) -> str:
    """One binding source file, stripped and floored — for a check whose claim
    is about that file rather than about the surface as a whole."""
    files = binding_files()
    assert name in files, f"no production binding file named {name}"
    return _floor(files[name], minimum, f"the binding file {name}")


def core_source(minimum: int) -> str:
    """Every core source file, recursively, with test code stripped — for a
    check whose claim is about the core's public surface rather than the
    binding's."""
    files = sorted(CORE_DIR.rglob("*.rs"))
    assert files, f"no core source under {CORE_DIR}"
    whole = "\n".join(p.read_text() for p in files)
    stripped = "\n".join(production_sources(CORE_DIR).values())
    assert len(stripped) > len(whole) * 0.4, (
        f"stripping test code left {len(stripped)} of {len(whole)} characters; "
        "the stripper is cutting live code"
    )
    return _floor(stripped, minimum, "the stripped core source")


def readme_text(minimum: int) -> str:
    """The repository README. Data, not source, so it is not stripped."""
    return _floor(README_PATH.read_text(), minimum, "the README")


SKILLS = README_PATH.parent / "contributing" / "skills"


def checkout_skill_entries() -> dict[str, str]:
    """Tracked skill entries, excluding personal and generated copies."""
    return {
        path.parent.name: path.read_text(encoding="utf-8")
        for path in SKILLS.glob("*/SKILL.md")
    }


def contributor_skill_document(skill: str, name: str, minimum: int) -> str:
    """One document of a checkout-only contributor skill
    (`helixio-add-product`, `references/families.md`), as written and floored."""
    path = SKILLS / skill / name
    assert path.is_file(), f"no contributor skill document at {path}"
    return _floor(path.read_text(encoding="utf-8"), minimum, f"the contributor skill document {name}")


def core_file(name: str, minimum: int) -> str:
    """One core source file by its path under the crate's `src`
    (`fpml/mod.rs`), stripped of test code and floored."""
    files = production_sources(CORE_DIR)
    assert name in files, f"no production core file named {name}"
    return _floor(files[name], minimum, f"the core file {name}")


#: Search the repository and both packages for distribution files.
LICENCE_HOMES = {
    "the repository": README_PATH.parent,
    "crates/helixio": pathlib.Path(hlx.__file__).parents[2],
    "crates/helixrs": README_PATH.parent / "crates" / "helixrs",
}


def licence_copies(name: str) -> dict[str, bytes]:
    """Return the original bytes from each location containing this file."""
    return {home: (root / name).read_bytes() for home, root in LICENCE_HOMES.items() if (root / name).is_file()}


def example_paths() -> list[pathlib.Path]:
    """Every runnable example under the repository's `examples/python/` group
    folders, in path order. The shared market package is data, not an example,
    and a file at the top level belongs to no group, so neither is listed."""
    return sorted(
        path
        for path in EXAMPLES_DIR.glob("*/*.py")
        if path.parent != MARKET_DIR and "__pycache__" not in path.parts
    )


def _suite_files() -> list[pathlib.Path]:
    here = pathlib.Path(__file__).parent
    return sorted([*here.glob("*.py"), *here.glob("round_trips/*.py")])


def test_sources(minimum: int) -> dict[str, str]:
    """Every Python module of this test suite, by file name, as written.

    What a lint over the tests themselves reads; floored on the total so a
    glob that finds nothing fails instead of reporting a clean tree."""
    found = {path.name: path.read_text() for path in _suite_files()}
    _floor("".join(found.values()), minimum, "the test suite's sources")
    return found


def example_name(path: pathlib.Path) -> str:
    """An example's name: its path under `examples/python/`, as the test ids
    and the Rust twin's relative path spell it (`rates/fra`)."""
    return path.relative_to(EXAMPLES_DIR).with_suffix("").as_posix()


def example_source(path: pathlib.Path, minimum: int) -> str:
    """One example, as written. Executable prose a reader runs, not binding
    source, so it is not stripped; floored so an empty file is a failure."""
    return _floor(path.read_text(), minimum, f"the example {path.name}")


#: The Rust twins of the examples: `examples/rust/examples/<group>/<stem>.rs`,
#: the examples of the unpublished `helixio-examples` package.
RUST_EXAMPLES_DIR = README_PATH.parent / "examples" / "rust" / "examples"

#: The examples package manifest, which registers each nested twin by path.
RUST_EXAMPLES_MANIFEST = RUST_EXAMPLES_DIR.parent / "Cargo.toml"

#: The Rust twin of the shared market.
RUST_MARKET_PATH = RUST_EXAMPLES_DIR.parent / "src" / "lib.rs"


#: The examples index, `examples/README.md`.
EXAMPLES_INDEX_PATH = EXAMPLES_DIR.parent / "README.md"


def examples_index_text(minimum: int) -> str:
    """The examples index, as written; floored so an emptied index fails."""
    return _floor(EXAMPLES_INDEX_PATH.read_text(), minimum, "the examples index")


def rust_twin_source(path: pathlib.Path, minimum: int) -> str:
    """The Rust twin of a Python example, at the same relative path, as
    written. Read for the verbs it calls — `run_rust_twin` is what executes
    it — and floored so a twin that lost its steps is a failure."""
    twin = RUST_EXAMPLES_DIR / f"{example_name(path)}.rs"
    assert twin.exists(), f"no Rust twin for {path.name} at {twin}"
    return _floor(twin.read_text(), minimum, f"the Rust twin {twin.name}")


#: Set to `1` where the twins must run — the release gates — so a missing
#: cargo fails the suite there instead of skipping it.
REQUIRE_TWINS_VAR = "HELIXIO_REQUIRE_TWINS"

#: The longest one twin may run. The slowest takes under 1.5 s in a debug build.
TWIN_TIMEOUT = 60


class TwinRun(NamedTuple):
    """What one Rust twin did: its exit status and both streams."""

    status: int
    stdout: str
    stderr: str


def twin_cargo() -> str:
    """The cargo the twins are built with. Where there is none, or no
    workspace — a wheel install has neither — the twin gate skips, naming
    what is missing, unless `HELIXIO_REQUIRE_TWINS=1` makes that a failure."""
    cargo = shutil.which("cargo")
    missing = (
        "cargo was not found on PATH" if cargo is None
        else None if RUST_EXAMPLES_MANIFEST.exists()
        else f"there is no examples workspace at {RUST_EXAMPLES_MANIFEST.parent}"
    )
    if missing is None:
        return cargo
    if os.environ.get(REQUIRE_TWINS_VAR) == "1":
        pytest.fail(f"{missing}, and {REQUIRE_TWINS_VAR}=1 requires the Rust twins to run", pytrace=False)
    pytest.skip(f"the Rust twins are built with cargo from a workspace checkout: {missing}")


@functools.cache
def _build_twins(cargo: str) -> dict[str, pathlib.Path] | str:
    """Every twin built once, in the dev profile `cargo run --example` uses:
    example name (`rates-fra`) -> executable, or cargo's complaint. The
    complaint is returned rather than raised so a failed build is attempted
    once per session, not once per example."""
    run = subprocess.run(
        [cargo, "build", "--locked", "-p", "helixio-examples", "--examples", "--message-format=json-render-diagnostics"],
        cwd=README_PATH.parent, capture_output=True, text=True, timeout=1800, check=False,
    )
    if run.returncode != 0:
        return f"cargo could not build the Rust twins:\n{run.stderr[-4000:]}"
    binaries = {}
    for line in run.stdout.splitlines():
        message = json.loads(line) if line.startswith("{") else {}
        target = message.get("target", {})
        if message.get("reason") == "compiler-artifact" and "example" in target.get("kind", ()) and message.get("executable"):
            binaries[target["name"]] = pathlib.Path(message["executable"])
    return binaries


def rust_twin_binaries() -> dict[str, pathlib.Path]:
    """Every Rust twin's executable by example name (`rates-fra`), built once
    per session; floored at the Python examples, so a build that reached only
    some twins fails."""
    built = _build_twins(twin_cargo())
    if isinstance(built, str):
        pytest.fail(built, pytrace=False)
    expected = len(example_paths())
    assert len(built) == expected, f"cargo built {len(built)} twins against {expected} Python examples"
    return built


def run_rust_twin(path: pathlib.Path) -> TwinRun:
    """Run the Rust twin of a Python example from the workspace root, as its
    documented `cargo run` does."""
    name = example_name(path).replace("/", "-")
    binaries = rust_twin_binaries()
    assert name in binaries, f"cargo built no twin named {name}"
    try:
        run = subprocess.run(
            [binaries[name]], cwd=README_PATH.parent,
            capture_output=True, text=True, timeout=TWIN_TIMEOUT, check=False,
        )
    except subprocess.TimeoutExpired:
        pytest.fail(f"the Rust twin {name} ran past {TWIN_TIMEOUT} s", pytrace=False)
    return TwinRun(run.returncode, run.stdout, run.stderr)


def surface_text(minimum: int) -> str:
    """The API surface declaration. Data, not source, so it is not stripped —
    but it is floored, because a declaration that came back empty would let
    every check driven from it pass with nothing to check."""
    return _floor(SURFACE_PATH.read_text(), minimum, "the surface declaration")


class RustItem(NamedTuple):
    """One public item of the core: its module path below the crate root
    (`statics::templates::irs`, empty at the root), its name, and rustdoc's
    kind for it (`function`, `struct`, `enum`, `constant`, `static`, `trait`,
    `type_alias`)."""

    module: str
    name: str
    kind: str


class RustSurface(NamedTuple):
    """The core's public surface as the compiler sees it: every public item
    reachable from the crate root, and the names of every public method."""

    items: tuple[RustItem, ...]
    methods: frozenset[str]


#: Where the surface's rustdoc build writes, apart from the ordinary `target/`
#: so its flags never invalidate a normal build.
RUSTDOC_TARGET = README_PATH.parent / "target" / "surface"

#: The item kinds that make up the surface. Variants travel with their enum and
#: methods with their type (`test_core_parity.py` holds members), so neither
#: is an item of its own here.
_SURFACE_KINDS = frozenset({"function", "struct", "enum", "constant", "static", "trait", "type_alias"})


@functools.cache
def rust_surface() -> RustSurface:
    """The core's public items, read from rustdoc's JSON output rather than
    declared by hand, so a new `pub` item is on the surface the moment it
    compiles. JSON output is unstable rustdoc; `RUSTC_BOOTSTRAP=1` enables it
    on the pinned toolchain, whose JSON format the pin fixes. Skips where there
    is no workspace or no cargo — a wheel install has neither."""
    cargo = shutil.which("cargo")
    if cargo is None or not (README_PATH.parent / "Cargo.toml").exists():
        pytest.skip("the core's surface is read with cargo, from a workspace checkout", allow_module_level=True)
    run = subprocess.run(
        [cargo, "rustdoc", "-p", "helixrs", "--lib", "--quiet", "--target-dir", str(RUSTDOC_TARGET),
         "--", "-Z", "unstable-options", "--output-format", "json"],
        cwd=README_PATH.parent, env={**os.environ, "RUSTC_BOOTSTRAP": "1"},
        capture_output=True, text=True, timeout=900, check=False,
    )
    assert run.returncode == 0, f"rustdoc could not read the core's surface:\n{run.stderr[-4000:]}"
    doc = json.loads((RUSTDOC_TARGET / "doc" / "helixrs.json").read_text())
    local = [p for p in doc["paths"].values() if p["crate_id"] == 0]
    # The path table also lists methods under their type. An item of the
    # surface sits in a module, never inside another item.
    owners = {tuple(p["path"]) for p in local if p["kind"] != "module"}
    items = tuple(sorted(
        RustItem("::".join(p["path"][1:-1]), p["path"][-1], p["kind"])
        for p in local
        if p["kind"] in _SURFACE_KINDS and tuple(p["path"][:-1]) not in owners
    ))
    methods = frozenset(
        item["name"] for item in doc["index"].values()
        if item.get("crate_id") == 0 and item.get("name") and "function" in (item.get("inner") or {})
    )
    assert len(items) > 500, f"rustdoc reported only {len(items)} public items; the read is not reaching the crate"
    return RustSurface(items, methods)


PARITY_GAPS_PATH = pathlib.Path(__file__).with_name("parity_gaps.txt")


def parity_gaps_text(minimum: int) -> str:
    """The known-gaps list. Data, not source, so it is not stripped."""
    return _floor(PARITY_GAPS_PATH.read_text(), minimum, "the parity gaps list")


def module_source(name: str, minimum: int) -> str:
    """One of the package's own Python modules."""
    path = PACKAGE_DIR / f"{name}.py"
    assert path.exists(), f"no package module named {name}"
    return _floor(path.read_text(), minimum, f"the module {name}")


def release_inputs() -> tuple[str, dict[str, str]]:
    """Workspace version and every document that pins an installation."""
    root = README_PATH.parent
    workspace = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
    paths = (BINDING_DIR.parent / "README.md",)
    return workspace["package"]["version"], {
        path.relative_to(root).as_posix(): path.read_text(encoding="utf-8") for path in paths
    }
