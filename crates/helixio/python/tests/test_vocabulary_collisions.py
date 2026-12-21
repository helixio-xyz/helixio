"""No spelling means two things within one signature.

Where a function takes two vocabularies, a caller who moves a word from one
parameter to the other must not get a different convention under the same
word. For every stub signature with two or more vocabulary parameters, every
code and member name of each vocabulary is offered to the others: it is
either refused or names a member of the same name or the same code.

Only codes and member names are offered — a class does not list its aliases —
so an alias colliding with another alias is outside this check.
"""

import ast
import itertools

import helixio as hlx

from source_seam import stub_text


def _vocabularies() -> dict[str, type]:
    found = {}
    for module in vars(hlx).values():
        for name, value in getattr(module, "__dict__", {}).items():
            if isinstance(value, type) and hasattr(value, "members") and hasattr(value, "parse"):
                found[name] = value
    for name, value in vars(hlx).items():
        if isinstance(value, type) and hasattr(value, "members") and hasattr(value, "parse"):
            found[name] = value
    return found


def _named_classes(annotation: ast.expr) -> set[str]:
    """The class names in an `X | str` annotation."""
    names = {node.id for node in ast.walk(annotation) if isinstance(node, ast.Name)}
    names |= {node.attr for node in ast.walk(annotation) if isinstance(node, ast.Attribute)}
    return names if "str" in names else set()


def _signatures():
    """`(qualified name, {parameter: vocabulary class name})` for the stub."""
    tree = ast.parse(stub_text(200_000))

    def walk(body, prefix):
        for node in body:
            if isinstance(node, ast.ClassDef):
                yield from walk(node.body, f"{prefix}{node.name}.")
            elif isinstance(node, ast.FunctionDef):
                args = node.args.posonlyargs + node.args.args + node.args.kwonlyargs
                yield f"{prefix}{node.name}", {a.arg: a.annotation for a in args if a.annotation is not None}

    yield from walk(tree.body, "")


def _spellings(cls) -> set[str]:
    out = set()
    for member in cls.members():
        out.add(member.code())
        out.add(repr(member).rsplit(".", 1)[-1])
    return out


def _member_name(member) -> str:
    return repr(member).rsplit(".", 1)[-1]


def collisions() -> list[str]:
    vocabularies = _vocabularies()
    found = set()
    for name, parameters in _signatures():
        taken = {}
        for parameter, annotation in parameters.items():
            classes = _named_classes(annotation) & vocabularies.keys()
            if len(classes) == 1:
                taken[parameter] = classes.pop()
        for (p, a), (q, b) in itertools.permutations(taken.items(), 2):
            if a == b:
                continue
            for spelling in sorted(_spellings(vocabularies[a])):
                try:
                    other = vocabularies[b].parse(spelling)
                except ValueError:
                    continue
                own = vocabularies[a].parse(spelling)
                # The same code under two member names is one word with one
                # meaning: `none` is `AccrualBias.NoBias` and `NumericalFix.NoFix`
                # only because a member cannot be named `None`.
                if _member_name(own) != _member_name(other) and own.code() != other.code():
                    found.add(
                        f"{name}: {spelling!r} is {a}.{_member_name(own)} as {p} "
                        f"but {b}.{_member_name(other)} as {q}"
                    )
    return sorted(found)


def test_the_stub_declares_signatures_with_several_vocabularies():
    """The check is not vacuous: it finds vocabularies and signatures to pair."""
    vocabularies = _vocabularies()
    assert len(vocabularies) > 20
    paired = 0
    for _, parameters in _signatures():
        classes = {c for a in parameters.values() for c in _named_classes(a) & vocabularies.keys()}
        paired += len(classes) >= 2
    assert paired > 20


def test_no_spelling_names_two_conventions_in_one_signature():
    found = collisions()
    assert not found, "\n".join(found)
