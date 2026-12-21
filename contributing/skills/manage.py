"""Render and check the four contributor skills using only the standard library."""

import argparse
import re
from pathlib import Path

SKILLS = Path(__file__).resolve().parent
ROOT = SKILLS.parents[1]
CHECKOUT = (
    SKILLS / "helixio-dev",
    SKILLS / "helixio-add-product",
    SKILLS / "helixio-validate",
    SKILLS / "helixio-review",
)
TARGETS = {"codex": ".agents", "claude": ".claude"}


def files(folder):
    result = {}
    for path in folder.rglob("*"):
        if path.is_symlink() or path.is_junction():
            raise SystemExit(f"Unexpected link: {path}")
        if path.is_file():
            result[path.relative_to(folder).as_posix()] = path.read_bytes()
    return result


def validate(source, root):
    for name, body in source.items():
        if name.endswith(".md"):
            for link in re.findall(r"\]\(([^)]+)\)", body.decode()):
                if link.startswith(("https://", "#")):
                    continue
                path = (root / name).parent / link.split("#")[0]
                resolved = path.resolve()
                if (
                    not resolved.is_relative_to(root)
                    or resolved.relative_to(root).as_posix() not in source
                ):
                    raise SystemExit(f"Broken link in {name}: {link}")


def plan(action, target, home, root):
    source = files(root)
    if "SKILL.md" not in source:
        raise SystemExit(f"Missing entry: {root / 'SKILL.md'}")
    validate(source, root)
    plans = []
    for tool, directory in TARGETS.items():
        if target not in ("both", tool):
            continue
        folder = home / directory / "skills" / root.name
        for part in (folder, folder.parent, folder.parent.parent):
            if part.is_symlink() or part.is_junction():
                raise SystemExit(f"Refusing linked destination: {part}")
            if part.exists() and not part.is_dir():
                raise SystemExit(f"Expected directory: {part}")
        current = files(folder)
        for name in source:
            path = folder / name
            if path.is_dir() or any(parent.is_file() for parent in path.parents):
                raise SystemExit(f"Conflicting destination: {path}")
        expected = source
        if action == "check":
            for name in sorted(current.keys() | expected.keys()):
                if current.get(name) != expected.get(name):
                    raise SystemExit(f"Skill drift: {folder / name}")
            continue
        plans.append((folder, current, expected))

    return plans


def sync(action, target, home):
    # Validate every selected destination before changing any of them.
    plans = [item for root in CHECKOUT for item in plan(action, target, home, root)]
    for folder, current, expected in plans:
        for name in current.keys() - expected.keys():
            (folder / name).unlink()
        for name, content in expected.items():
            if current.get(name) != content:
                path = folder / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(content)
        print(action, folder)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["render", "check"])
    parser.add_argument("--target", choices=[*TARGETS, "both"], default="both")
    args = parser.parse_args()
    sync(args.action, args.target, ROOT)
