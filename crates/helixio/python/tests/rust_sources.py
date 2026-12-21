"""Source inventory shared by pytest and the embedded interpreter in cargo test.

Keep this module standard-library only. The Rust checks can run before the
extension and the Python test dependencies have been installed.
"""

from pathlib import Path
import re


# Ignore delimiters inside Rust comments, string literals and character literals.
# In particular a negative fixture can itself contain unmatched braces.
_TOKEN = re.compile(
    r'//[^\n]*|/\*.*?\*/|r(?P<hashes>#*)".*?"(?P=hashes)|"(?:\\.|[^"\\])*"'
    r"|'(?:\\.|[^'\\])'|(?P<test>#\[\s*cfg\s*\(\s*test\s*\)\s*\])"
    r"|\bmod\s+(?P<inline>\w+)\s*(?=\{)|[{}()\[\];]",
    re.S,
)
_EXTERNAL_MOD = re.compile(r"\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;")


def _test_ranges(src: str):
    """Yield the bounds and optional external module name of each test item."""
    if "cfg" not in src:
        return
    tokens = iter(_TOKEN.finditer(src))
    # Each opening brace owns either an inline module name or an ordinary
    # block. Test items are consumed whole below, so their braces stay local.
    scopes = []
    for attr in tokens:
        if attr["inline"]:
            next(tokens)  # opening brace guaranteed by the lookahead
            scopes.append(attr["inline"])
        elif attr[0] == "{":
            scopes.append(None)
        elif attr[0] == "}":
            scopes.pop()
        if not attr["test"]:
            continue
        depth = 0
        for token in tokens:
            if token[0] in ("{", "(", "["):
                depth += 1
            elif token[0] in ("}", ")", "]"):
                depth -= 1
                assert depth >= 0, "unmatched delimiter in test item"
                if token[0] == "}" and not depth:
                    yield attr.start(), token.end(), None
                    break
            elif token[0] == ";" and not depth:
                # A declaration or statement ends before the next item's body.
                module = _EXTERNAL_MOD.fullmatch(src, attr.end(), token.end())
                name = None
                if module:
                    name = "/".join([s for s in scopes if s] + [module[1]])
                yield attr.start(), token.end(), name
                break
        else:
            raise AssertionError("unterminated test item")


def strip_test_code(src: str, excluded: set[str] | None = None) -> str:
    """Drop test items, preserving line numbers for diagnostics."""
    out, start = [], 0
    for first, last, module in _test_ranges(src):
        if module and excluded is not None:
            excluded.add(module)
        out.extend((src[start:first], "\n" * src.count("\n", first, last)))
        start = last
    out.append(src[start:])
    return "".join(out)


def production_sources(root: str | Path) -> dict[str, str]:
    """Resolve test-only mod declarations under both Rust file layouts."""
    root = Path(root)
    files = {}
    excluded = set()
    for path in sorted(root.rglob("*.rs")):
        name = path.relative_to(root)
        modules = set()
        files[name] = strip_test_code(path.read_text(encoding="utf-8"), modules)
        parent = name.parent if name.name in {"lib.rs", "mod.rs"} else name.with_suffix("")
        excluded.update(parent / module for module in modules)
    assert files, f"no Rust source under {root}"
    return {
        name.as_posix(): text for name, text in files.items()
        if name.with_suffix("") not in excluded and excluded.isdisjoint(name.parents)
    }
