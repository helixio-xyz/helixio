"""Verify contributor skill copies in temporary directories."""

import runpy

import pytest

import source_seam

manager = runpy.run_path(str(source_seam.SKILLS / "manage.py"))
sync = manager["sync"]


def test_checkout_preflight(tmp_path, monkeypatch):
    first, last = (tmp_path / "sources" / n for n in ("z", "a"))
    home = tmp_path / "checkout"
    monkeypatch.setitem(sync.__globals__, "CHECKOUT", (first, last))
    for root in (last, first):
        root.mkdir(parents=True)
    (first / "SKILL.md").write_text("first")
    with pytest.raises(SystemExit, match="Missing entry"):
        sync("render", "both", home)
    entry = last / "SKILL.md"
    entry.write_text("[other](../z/SKILL.md)")
    with pytest.raises(SystemExit, match="Broken link"):
        sync("render", "both", home)
    assert not home.exists()
    entry.write_text("last")
    conflict = home / ".claude/skills/a/SKILL.md"
    conflict.mkdir(parents=True)
    with pytest.raises(SystemExit, match="Conflicting destination"):
        sync("render", "both", home)
    assert not (home / ".agents").exists()
    conflict.rmdir()
    sync("render", "both", home)
    sync("check", "both", home)


@pytest.mark.parametrize("target", ["codex", "claude", "both"])
def test_checkout_catalogue(tmp_path, target):
    assert manager["ROOT"] == source_seam.README_PATH.parent.resolve()
    entries = source_seam.checkout_skill_entries()
    assert set(entries) == {
        "helixio-dev", "helixio-add-product",
        "helixio-validate", "helixio-review",
    }
    assert {root.name for root in manager["CHECKOUT"]} == set(entries)
    sync("render", target, tmp_path)
    sync("check", target, tmp_path)
    for tool, directory in manager["TARGETS"].items():
        folder = tmp_path / directory / "skills"
        if target not in (tool, "both"):
            assert not folder.exists()
            continue
        for skill, body in entries.items():
            assert body.startswith(f"---\nname: {skill}\ndescription: ")
            assert manager["files"](folder / skill)["SKILL.md"] == body.encode()
        drift = folder / "helixio-review/SKILL.md"
        drift.write_text("stale")
        with pytest.raises(SystemExit) as error:
            sync("check", target, tmp_path)
        assert str(drift) in str(error.value)
        sync("render", target, tmp_path)
