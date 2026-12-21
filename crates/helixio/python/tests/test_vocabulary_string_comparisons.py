"""No test or example compares a vocabulary getter with a string literal.

A getter that reads a convention returns the member, and a member does not
equal its spelling: ``leg.direction() == "pay"`` is ``False`` whatever the
leg, so an assertion written that way passes or fails for the wrong reason.
This lint reads the stub for the getters that return a vocabulary class and
flags a comparison of one with a string literal, in the tests and in the
examples.

A getter name the stub also uses for a string-returning method (``kind`` is
an index's ``IndexKind`` and a coupon's kind column) cannot be judged from
the call alone and is left out; `AMBIGUOUS` records them so the omission is
visible.
"""

import ast

import helixio as hlx

import source_seam

_CORE = hlx._core


def _vocabulary_names() -> set[str]:
    return {
        name
        for name, value in vars(_CORE).items()
        if isinstance(value, type) and hasattr(value, "code") and (hasattr(value, "members") or name in {"QuoteKind", "JacobianEngine"})
    }


def _getters() -> tuple[set[str], set[str]]:
    """`(unambiguous, ambiguous)` getter names: methods and properties of the
    stub taking nothing whose return names a vocabulary class."""
    vocabulary = _vocabulary_names()
    returning: dict[str, set[bool]] = {}
    for cls in ast.parse(source_seam.stub_text(200_000)).body:
        if not isinstance(cls, ast.ClassDef):
            continue
        for fn in cls.body:
            if not isinstance(fn, ast.FunctionDef) or fn.name.startswith("_") or fn.returns is None:
                continue
            if len(fn.args.args) + len(fn.args.kwonlyargs) > 1:
                continue
            if any(isinstance(d, ast.Name) and d.id == "staticmethod" for d in fn.decorator_list):
                continue
            names = {n.id for n in ast.walk(fn.returns) if isinstance(n, ast.Name)}
            names |= {n.value for n in ast.walk(fn.returns) if isinstance(n, ast.Constant) and isinstance(n.value, str)}
            returning.setdefault(fn.name, set()).add(bool(names & vocabulary))
    unambiguous = {name for name, seen in returning.items() if seen == {True}}
    ambiguous = {name for name, seen in returning.items() if seen == {True, False}}
    return unambiguous, ambiguous


GETTERS, AMBIGUOUS = _getters()

#: `code` reads the spelling on purpose, and `parse`/`members` are the class.
NOT_A_READING = {"code", "parse", "members"}


def _reads_a_getter(node: ast.expr) -> str | None:
    """The getter `node` reads, as a call `x.getter()` or an attribute
    `x.getter` (a property), or `None`."""
    if isinstance(node, ast.Call) and not node.args and not node.keywords:
        node = node.func
        if isinstance(node, ast.Attribute) and node.attr in GETTERS - NOT_A_READING:
            return node.attr
        return None
    return None


def _is_text(node: ast.expr) -> bool:
    return isinstance(node, ast.Constant) and isinstance(node.value, str)


def violations(source: str, where: str) -> list[str]:
    found = []
    for node in ast.walk(ast.parse(source)):
        if not isinstance(node, ast.Compare):
            continue
        sides = [node.left, *node.comparators]
        for left, op, right in zip(sides, node.ops, sides[1:]):
            if not isinstance(op, (ast.Eq, ast.NotEq)):
                continue
            for getter, text in ((left, right), (right, left)):
                name = _reads_a_getter(getter)
                if name and _is_text(text):
                    found.append(
                        f"{where}:{node.lineno}: `.{name}()` returns a member and is compared with "
                        f"{text.value!r}; compare with the member, or read `.code()`"
                    )
    return found


def test_the_lint_reads_the_stub_for_its_getters():
    assert {"direction", "vol_convention", "family", "product", "strike_axis", "jacobian_engine"} <= GETTERS
    assert "kind" in AMBIGUOUS and "kind" not in GETTERS
    assert len(GETTERS) >= 25, sorted(GETTERS)


def test_a_planted_comparison_is_flagged():
    planted = 'assert leg.direction() == "pay"\nassert "IRS" != template.family()\n'
    found = violations(planted, "planted.py")
    assert len(found) == 2 and "direction" in found[0] and "family" in found[1]
    clean = 'assert leg.direction() == Direction.Pay\nassert leg.direction().code() == "pay"\nassert coupon.kind() == "Fixed"\n'
    assert violations(clean, "clean.py") == []


def test_no_test_compares_a_vocabulary_getter_with_a_string():
    found = []
    for name, source in source_seam.test_sources(500_000).items():
        if name == "test_vocabulary_string_comparisons.py":
            continue
        found += violations(source, name)
    assert not found, "\n".join(found)


def test_no_example_compares_a_vocabulary_getter_with_a_string():
    found = []
    paths = source_seam.example_paths()
    assert len(paths) >= 30
    for path in paths:
        found += violations(source_seam.example_source(path, 1), source_seam.example_name(path))
    assert not found, "\n".join(found)
