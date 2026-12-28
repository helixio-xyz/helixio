"""Assemble the changelog from one file per pull request in changelog.d.

show              print the unreleased entries under one heading each
check             fail if a file is malformed or CHANGELOG.md was edited by hand
release VERSION   move the entries into CHANGELOG.md and delete their files
released VERSION  fail unless CHANGELOG.md has VERSION and no entry is waiting
"""

import argparse
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]
HEADINGS = ("Added", "Changed", "Deprecated", "Removed", "Fixed", "Security")
UNRELEASED = "## Unreleased\n"


def fragments(root: Path) -> list[Path]:
    return sorted(p for p in (root / "changelog.d").iterdir() if p.name != "README.md" and p.name[0] != ".")


def parse(path: Path) -> dict[str, list[str]]:
    """Heading -> its entries, each with the blank lines around it removed."""
    if path.suffix != ".md":
        raise SystemExit(f"{path.name}: a changelog file ends in .md")
    sections: dict[str, list[str]] = {}
    entries = None
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        where = f"{path.name}:{number}"
        if line.startswith("#"):
            name = line.removeprefix("### ")
            if name not in HEADINGS:
                raise SystemExit(f"{where}: {line!r} is not one of ### {', ### '.join(HEADINGS)}")
            if name in sections:
                raise SystemExit(f"{where}: a second ### {name}")
            entries = sections[name] = []
        elif line.startswith("- ") and entries is not None:
            entries.append(line)
        elif not line.strip() or line.startswith("  "):
            if entries:
                entries[-1] += "\n" + line.rstrip()
            elif line.strip():
                raise SystemExit(f"{where}: text outside an entry")
        else:
            raise SystemExit(f"{where}: start an entry with '- ' under a heading and indent its other lines")
    if not sections or not all(sections.values()):
        raise SystemExit(f"{path.name}: a heading without an entry, or no heading")
    return {name: [entry.strip() for entry in found] for name, found in sections.items()}


def assemble(root: Path) -> str:
    """Every waiting entry, once, under one heading each."""
    merged: dict[str, list[str]] = {name: [] for name in HEADINGS}
    for path in fragments(root):
        for name, entries in parse(path).items():
            for entry in entries:
                if entry in merged[name]:
                    raise SystemExit(f"{path.name}: this entry is there twice: {entry.splitlines()[0]}")
                merged[name].append(entry)
    return "\n\n".join(
        "\n\n".join([f"### {name}", *entries]) for name, entries in merged.items() if entries
    )


def split(root: Path) -> tuple[str, str, str]:
    """CHANGELOG.md as the text before, inside and after `## Unreleased`."""
    text = (root / "CHANGELOG.md").read_text(encoding="utf-8")
    if text.count(UNRELEASED) != 1:
        raise SystemExit("CHANGELOG.md needs exactly one ## Unreleased")
    before, rest = text.split(UNRELEASED)
    inside, mark, after = rest.partition("\n## ")
    return before, inside, mark + after


def check(root: Path) -> None:
    assemble(root)
    if re.search(r"^(#|- )", split(root)[1], re.M):
        raise SystemExit("CHANGELOG.md: put unreleased entries in changelog.d, not here")


def release(root: Path, version: str) -> None:
    check(root)
    entries = assemble(root)
    if not entries:
        raise SystemExit("changelog.d has no entries to release")
    before, inside, after = split(root)
    if f"\n## {version}\n" in after:
        raise SystemExit(f"CHANGELOG.md already has {version}")
    text = f"{before}{UNRELEASED}{inside}\n## {version}\n\n{entries}\n{after}"
    (root / "CHANGELOG.md").write_text(text, encoding="utf-8")
    for path in fragments(root):
        path.unlink()


def released(root: Path, version: str) -> None:
    check(root)
    if f"\n## {version}\n" not in split(root)[2]:
        raise SystemExit(f"CHANGELOG.md has no ## {version}")
    if waiting := fragments(root):
        raise SystemExit(f"entries not in CHANGELOG.md: {', '.join(p.name for p in waiting)}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", type=Path, default=ROOT, help="the checkout to work on")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("show")
    commands.add_parser("check")
    for name in ("release", "released"):
        commands.add_parser(name).add_argument("version")
    args = parser.parse_args()
    match args.command:
        case "show":
            print(assemble(args.root))
        case "check":
            check(args.root)
        case "release":
            release(args.root, args.version)
        case "released":
            released(args.root, args.version)


if __name__ == "__main__":
    main()
