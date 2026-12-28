"""Check the shared source reader against complete and incomplete inputs.

A scan must reach every production module, exclude test fixtures and
reject a result below the caller's minimum size.
"""

from __future__ import annotations

import pathlib
import re

import pytest

import source_seam


def test_the_default_reader_strips_test_code():
    """Exclude signatures embedded in test fixtures."""
    whole = source_seam.whole_source(1)
    stripped = source_seam.binding_source(1)
    assert "#[cfg(test)]" in whole, "the binding carries test code; the fixture is stale"
    assert "#[cfg(test)]" not in stripped

    fixture = "pub(super) fn d() {}"
    assert fixture in whole
    assert fixture not in stripped


def test_production_inventory_excludes_test_modules_and_keeps_live_declarations():
    files = source_seam.binding_files()
    assert not any(path.startswith("product_parity") for path in files)
    assert {"binding_tests.rs", "structural_tests.rs"}.isdisjoint(files)
    assert "impl PyMarket {" in files["market.rs"]
    assert "impl PyBook {" in files["book.rs"]
    assert "mod structural_tests;" not in files["lib.rs"]
    assert "mod products;" in files["lib.rs"]
    assert "mod records;" in files["lib.rs"]
    assert "crate::product_parity::built" not in files["products.rs"]
    assert "PyInstrument { inner }" in files["products.rs"]
    assert "impl PyProductBuilder {" in files["products/builder.rs"]
    assert "fn fx_forward(" in files["products/fx.rs"]


def test_nested_test_modules_are_excluded_in_both_rust_layouts(tmp_path, monkeypatch):
    monkeypatch.setattr(source_seam, "BINDING_DIR", tmp_path)
    for name, text in {
        "lib.rs": "#[cfg(test)] mod fixtures;\nmod live;",
        "fixtures.rs": "mod nested;",
        "fixtures/nested.rs": "fn fixture() {}",
        "live.rs": "#[cfg(test)] pub(crate) mod tests;\nmod nested;",
        "live/tests/mod.rs": "mod nested;",
        "live/tests/nested.rs": "fn fixture() {}",
        "live/nested.rs": "fn retained() {}",
    }.items():
        path = tmp_path / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    files = source_seam.binding_files()
    assert set(files) == {"lib.rs", "live.rs", "live/nested.rs"}
    assert all("fixture" not in src for src in files.values())
    assert "fixture" in source_seam.whole_source(1)


@pytest.mark.parametrize("fixture", ["checks.rs", "checks/mod.rs"])
def test_inline_modules_scope_external_test_files(tmp_path, monkeypatch, fixture):
    monkeypatch.setattr(source_seam, "BINDING_DIR", tmp_path)
    for name, text in {
        "lib.rs": """
            mod checks;
            pub mod live {
                fn unrelated() { let _ = "mod fake {"; }
                mod inner { #[cfg(test)] mod checks; }
                mod checks;
            }
            #[cfg(test)] mod root_tests;
            mod retained;
        """,
        "checks.rs": "fn production() {}",
        "live/checks.rs": "fn sibling() {}",
        f"live/inner/{fixture}": "mod child;",
        "live/inner/checks/child.rs": "fn fixture() {}",
        "root_tests.rs": "fn fixture() {}",
        "retained.rs": "fn retained() {}",
    }.items():
        path = tmp_path / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    assert set(source_seam.binding_files()) == {
        "lib.rs", "checks.rs", "live/checks.rs", "retained.rs",
    }


@pytest.mark.parametrize("item", [
    "mod tests;",
    "struct Record(u32);",
    "struct Row([u32; 4]);",
    "record([0; 8]);",
    'record("}");',
    'mod tests { fn f() { let _ = r#"}"#; /* } */ } }',
])
def test_test_items_end_before_live_declarations(item):
    live = "mod live;\nfn retained() {}"
    assert source_seam.strip_test_code(f"#[cfg(test)] {item}\n{live}").strip() == live


def test_the_core_reader_strips_test_code_across_every_module():
    """Inline and external unit tests must stay out of public API scans."""
    files = sorted(source_seam.CORE_DIR.rglob("*.rs"))
    whole = "\n".join(p.read_text() for p in files)
    stripped = source_seam.core_source(1)
    assert "#[cfg(test)]" in whole, "the core carries test code; the fixture is stale"
    assert "#[cfg(test)]" not in stripped
    for helper in (
        "fn a_saved_historical_snapshot_restores_its_shared_curve_and_ladder(",
        "fn a_book_declares_per_trade_and_resolves_per_distinct_basket(",
    ):
        assert helper in whole, f"missing external test fixture {helper}"
        assert helper not in stripped, f"core scan included test helper {helper}"
    # Reaches nested modules, not only the crate root.
    assert "pub fn swaption_vols(" in stripped, "the read misses market/store/context.rs"
    assert "fn recipe() -> CurveRecipe" in stripped, "the read misses statics/recipes/"


@pytest.mark.parametrize(
    "read",
    [
        lambda n: source_seam.whole_source(n),
        lambda n: source_seam.binding_source(n),
        lambda n: source_seam.stub_text(n),
        lambda n: source_seam.module_source("products", n),
        lambda n: source_seam.core_source(n),
        lambda n: source_seam.parity_gaps_text(n),
    ],
)
def test_a_floor_that_is_not_met_fails(read):
    """Shown to fail. A floor is the whole reason the seam exists, and one that
    has never fired is an assertion nobody has tested."""
    read(1)  # healthy
    with pytest.raises(AssertionError) as excinfo:
        read(10_000_000)
    assert "floor" in str(excinfo.value)


def test_the_stripper_is_exercised_on_a_synthetic_block():
    """Brace matching, not a line scan: a `#[cfg(test)]` block containing braces
    must be removed whole, and the code after it kept."""
    src = (
        "pub fn live() -> u8 { 1 }\n"
        "#[cfg(test)]\n"
        "mod tests {\n"
        "    fn fixture() -> &'static str { \"fn wrong(convention: &str)\" }\n"
        "}\n"
        "pub fn also_live() -> u8 { 2 }\n"
    )
    out = source_seam.strip_test_code(src)
    assert "live()" in out and "also_live()" in out
    assert "fixture" not in out and "wrong(convention" not in out

    # Two blocks, not just the first.
    twice = src + "#[cfg(test)]\nmod more { fn f() {} }\npub fn third() {}\n"
    out = source_seam.strip_test_code(twice)
    assert "third()" in out and "mod more" not in out


# --- closing the class -------------------------------------------------------
#
# Fixing the read sites that exist leaves every future one making the same three
# decisions unaided. This derives the list of readers from the test sources, so
# a harness that opens a file itself is a failure rather than an omission.

#: Reads that are legitimately outside the seam, each with its reason.
#:
#: An entry is a decision. An entry whose reason *describes a problem* rather
#: than justifying the exception is a deferred fix wearing a decision's clothes
#: — this codebase has carried one of those before, and it took a rename to
#: notice.
ALLOWED_DIRECT_READS = {
    "rust_sources.py": "the shared Rust source inventory used by the seam and cargo test",
    "source_seam.py": "the seam itself; these are the reads every other harness goes through",
    "test_source_seam.py": "this file, which tests the seam and must scan the others",
    "test_records.py": (
        "reads a CSV the test just wrote to `tmp_path`. That is the output under "
        "test, not source under inspection, so it has no binding to strip and no "
        "reach to floor"
    ),
}

#: The allowlist may not grow silently.
ALLOWED_COUNT = 4

_READ = re.compile(r"\.read_text\s*\(|\.r?glob\s*\(|open\s*\(")


def _test_modules() -> list[pathlib.Path]:
    here = pathlib.Path(__file__).parent
    return sorted([*here.glob("test_*.py"), *here.glob("round_trips/*.py")]) + [
        here / name for name in ("conftest.py", "support.py", "source_seam.py", "rust_sources.py")
    ]


def test_every_direct_read_is_through_the_seam_or_recorded():
    """A harness that opens a file itself fails, naming the file and line."""
    modules = _test_modules()
    assert len(modules) >= 40, (
        f"the scan found only {len(modules)} test modules; it is not reaching "
        "the test directory"
    )

    stray = []
    for path in modules:
        if path.name in ALLOWED_DIRECT_READS:
            continue
        for n, line in enumerate(path.read_text().splitlines(), 1):
            if _READ.search(line) and "source_seam." not in line:
                stray.append(f"{path.name}:{n}  {line.strip()}")
    assert not stray, (
        "these open a file without going through the reading seam — which means "
        "deciding, at that line, which files to read, whether to strip test code, "
        "and whether to check the read reached anything:\n  " + "\n  ".join(stray)
    )


def test_the_allowlist_carries_reasons_and_does_not_grow_silently():
    assert len(ALLOWED_DIRECT_READS) == ALLOWED_COUNT, (
        f"the allowlist holds {len(ALLOWED_DIRECT_READS)} entries against a "
        f"recorded {ALLOWED_COUNT}; change the number with the entry"
    )
    for name, reason in ALLOWED_DIRECT_READS.items():
        assert (pathlib.Path(__file__).parent / name).exists(), (
            f"{name} is allowed to read directly and no longer exists"
        )
        assert len(reason.strip()) > 30, f"{name}'s reason says too little to be a decision"


def test_the_scan_names_an_unrecorded_read():
    """Shown to fail. The scan is the part that closes the class, so a version
    of it that cannot fail would leave the class open while reading as shut."""
    def stray_in(text: str) -> list[str]:
        return [
            f"{n}: {line.strip()}"
            for n, line in enumerate(text.splitlines(), 1)
            if _READ.search(line) and "source_seam." not in line
        ]

    assert stray_in("x = source_seam.binding_source(10)\n") == []
    found = stray_in("data = pathlib.Path('x').read_text()\n")
    assert len(found) == 1 and "read_text" in found[0]
    assert len(stray_in("for p in SRC.glob('*.rs'):\n")) == 1
    assert len(stray_in("with open('f') as fh:\n")) == 1


# --- the Rust twins -------------------------------------------------------------
#
# The seam is also the one place cargo builds and runs the examples' Rust
# twins, so the gate in `test_examples.py` never shells out itself.


def test_every_python_example_has_a_built_twin():
    binaries = source_seam.rust_twin_binaries()
    names = {source_seam.example_name(p).replace("/", "-") for p in source_seam.example_paths()}
    assert set(binaries) == names, (
        f"built but no Python example {sorted(set(binaries) - names)}, "
        f"a Python example with no built twin {sorted(names - set(binaries))}"
    )
    assert all(path.is_file() for path in binaries.values()), "cargo reported a twin it did not write"


def test_a_twin_runs_and_prints():
    run = source_seam.run_rust_twin(source_seam.EXAMPLES_DIR / "rates" / "fra.py")
    assert run.status == 0, run.stderr[-2000:]
    assert "forward" in run.stdout


def test_the_twin_gate_skips_without_cargo(monkeypatch):
    monkeypatch.setattr(source_seam.shutil, "which", lambda _: None)
    monkeypatch.delenv(source_seam.REQUIRE_TWINS_VAR, raising=False)
    with pytest.raises(pytest.skip.Exception, match="cargo was not found on PATH"):
        source_seam.twin_cargo()


def test_the_twin_gate_fails_without_cargo_where_twins_are_required(monkeypatch):
    """Shown to fail: in the release gates a missing toolchain is a failure,
    so the twins cannot silently stop being checked there."""
    monkeypatch.setattr(source_seam.shutil, "which", lambda _: None)
    monkeypatch.setenv(source_seam.REQUIRE_TWINS_VAR, "1")
    with pytest.raises(pytest.fail.Exception, match="requires the Rust twins to run"):
        source_seam.twin_cargo()


def test_a_failed_twin_build_is_reported_with_cargos_complaint():
    """A cargo that fails is returned as its complaint, so the build is tried
    once per session and every twin test fails naming why."""
    complaint = source_seam._build_twins.__wrapped__("false")
    assert isinstance(complaint, str) and complaint.startswith("cargo could not build the Rust twins")


def test_release_inputs_cover_all_installation_guides():
    version, documents = source_seam.release_inputs()
    assert version
    assert set(documents) == {"crates/helixio/README.md"}
    assert all(f"pip install helixio=={version}" in text for text in documents.values())
