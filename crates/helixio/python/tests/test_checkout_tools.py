"""The checkout's own tools: how two branches merge, and the changelog."""

import importlib.util
import shutil
import subprocess
import sys

import pytest

import source_seam

ROOT = source_seam.README_PATH.parent


def _changelog():
    spec = importlib.util.spec_from_file_location("changelog", ROOT / "tools" / "changelog" / "changelog.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


changelog = _changelog()


@pytest.fixture
def waiting(tmp_path):
    """A copy of the changelog with only two files waiting."""
    shutil.copy(ROOT / "CHANGELOG.md", tmp_path)
    folder = tmp_path / "changelog.d"
    folder.mkdir()
    (folder / "A-1.md").write_text("### Added\n\n- One,\n  wrapped.\n\n### Fixed\n\n- Two.\n")
    (folder / "B-2.md").write_text("### Fixed\n\n- Three.\n\n### Added\n- Four.\n")
    return tmp_path


def test_two_branches_that_each_add_a_feature_merge_without_a_hand_edit():
    run = subprocess.run(
        [sys.executable, ROOT / "tools" / "check-merges" / "check.py"],
        capture_output=True, text=True, timeout=300, check=False,
    )
    assert run.returncode == 0, run.stdout + run.stderr


def test_the_changelog_is_well_formed():
    changelog.check(ROOT)


def test_entries_of_several_files_share_one_heading(waiting):
    assert changelog.assemble(waiting) == (
        "### Added\n\n- One,\n  wrapped.\n\n- Four.\n\n### Fixed\n\n- Two.\n\n- Three."
    )


def test_a_release_moves_every_entry_into_the_changelog(waiting):
    entries, before = changelog.assemble(waiting), changelog.split(waiting)
    with pytest.raises(SystemExit, match="has no ## 9.9.9"):
        changelog.released(waiting, "9.9.9")
    changelog.release(waiting, "9.9.9")
    changelog.released(waiting, "9.9.9")
    assert changelog.split(waiting) == (before[0], before[1], f"\n## 9.9.9\n\n{entries}\n{before[2]}")
    assert changelog.fragments(waiting) == []


@pytest.mark.parametrize("text, reason", [
    ("### New\n\n- One.\n", "is not one of"),
    ("### Added\n\n- One.\n\n### Added\n\n- Two.\n", "a second ### Added"),
    ("- One.\n", "start an entry"),
    ("### Added\n", "a heading without an entry"),
    ("### Added\n\n- Four.\n", "this entry is there twice"),
])
def test_a_malformed_file_is_refused(waiting, text, reason):
    (waiting / "changelog.d" / "C-3.md").write_text(text)
    with pytest.raises(SystemExit, match=reason):
        changelog.check(waiting)


def test_an_entry_written_into_the_changelog_itself_is_refused(waiting):
    before, inside, after = changelog.split(waiting)
    (waiting / "CHANGELOG.md").write_text(f"{before}## Unreleased\n{inside}\n### Added\n\n- By hand.\n{after}")
    with pytest.raises(SystemExit, match="put unreleased entries in changelog.d"):
        changelog.check(waiting)
