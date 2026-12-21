"""Check the README quickstart."""

import re

import helixio as hlx

from support import on

import pytest
import source_seam

README = source_seam.README_PATH
FENCE = re.compile(r"^```(python|rust|toml|text)\n(.*?)^```$", re.M | re.S)
HLX_NAME = re.compile(r"\bhlx\.([A-Za-z_]\w*)")


def _blocks(section: str, language: str, *, read=source_seam.readme_text) -> list[str]:
    text = read(1_000).split(f"\n## {section}\n", 1)[1].split("\n## ", 1)[0]
    return [body for lang, body in FENCE.findall(text) if lang == language]


def _the_block(language: str = "python") -> str:
    blocks = _blocks("Quickstart", language)
    assert len(blocks) == 1, f"expected one {language} block, found {len(blocks)}"
    return blocks[0]


def test_every_name_the_quickstart_uses_is_exported():
    used = sorted(set(HLX_NAME.findall(_the_block())))
    missing = [n for n in used if n not in hlx.__all__]
    assert not missing, f"the README uses names helixio does not export: {missing}"


def test_the_quickstart_gives_the_figures_the_readme_states():
    namespace: dict = {"__name__": "__readme__"}
    exec(compile(_the_block(), str(README), "exec"), namespace)  # noqa: S102
    readme = source_seam.readme_text(1_000)
    assert f'NPV is USD {namespace["book"].npv():,.2f}' in readme
    rows = on(namespace["book"], namespace["market"]).report([hlx.risk.rates.PAR_LADDER]).to_rows()
    ladder = {label: value for _, label, value, _, _, _ in rows}
    assert len(ladder) == 6, "one ladder row per quote"
    largest = max(ladder, key=lambda label: abs(ladder[label]))
    sign = "\u2212" if ladder[largest] < 0 else ""
    assert f"The {largest} quote has the largest sensitivity at {sign}{abs(ladder[largest]):,.2f} USD/bp" in readme


@pytest.mark.parametrize(
    ("name", "copies"),
    [
        ("LICENSE.md", 3),
        ("NOTICE.txt", 2),
    ],
)
def test_every_copy_of_a_licence_file_is_byte_identical(name, copies):
    found = source_seam.licence_copies(name)
    assert len(found) == copies, f"{name}: expected {copies} copies, found them in {sorted(found)}"
    first = next(iter(found.values()))
    differing = [home for home, text in found.items() if text != first]
    assert not differing, f"{name} differs in {differing}"


def test_python_distribution_preserves_rust_notices():
    bundles = source_seam.licence_copies("THIRD_PARTY_LICENSES.txt")
    assert set(bundles) == {"crates/helixio"}, "the Python bundle is the one copy"
    bundle = bundles["crates/helixio"]
    titles = (b"QuantLib 1.43", b"holidays 0.106", b"fdlibm", b"Rust dependencies")
    found = [bundle.index(b"===== " + title + b" =====") for title in titles]
    assert found == sorted(found), "the Rust notices come first, in order"
