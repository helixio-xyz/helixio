"""A stub default is the canonical code of the member it names.

A parameter that takes a vocabulary class or its spelling states its default
as a string. That string is what a reader copies, so it is the one spelling
the member prints: `str(Class.parse(default)) == default`. An accepted alias
would parse just as well and teach a second spelling.
"""

import ast

import helixio as hlx

import source_seam

_CORE = hlx._core


def _vocabulary_classes() -> dict[str, type]:
    return {
        name: value
        for name, value in vars(_CORE).items()
        if isinstance(value, type) and hasattr(value, "parse") and hasattr(value, "code")
    }


def _defaults():
    """`(where, class name, default)` for every parameter annotated
    `Class | str` with a string default."""
    classes = _vocabulary_classes()
    for node in ast.walk(ast.parse(source_seam.stub_text(200_000))):
        if not isinstance(node, ast.FunctionDef):
            continue
        positional = node.args.posonlyargs + node.args.args
        pairs = list(zip(positional[len(positional) - len(node.args.defaults):], node.args.defaults))
        pairs += [(a, d) for a, d in zip(node.args.kwonlyargs, node.args.kw_defaults) if d is not None]
        for arg, default in pairs:
            if not (isinstance(default, ast.Constant) and isinstance(default.value, str)) or arg.annotation is None:
                continue
            names = {n.id for n in ast.walk(arg.annotation) if isinstance(n, ast.Name)}
            if "str" not in names:
                continue
            for name in sorted(names & set(classes)):
                yield f"{node.name}({arg.arg}=) line {node.lineno}", name, default.value


def test_the_sweep_reads_defaults():
    found = list(_defaults())
    assert len(found) >= 60, len(found)
    assert any(cls == "Direction" for _, cls, _ in found)


def test_each_default_is_the_code_of_the_member_it_parses_to():
    classes = _vocabulary_classes()
    wrong = []
    for where, name, default in _defaults():
        try:
            member = classes[name].parse(default)
        except (ValueError, TypeError):
            continue  # a union of classes: the default belongs to another of them
        if str(member) != default:
            wrong.append(f"{where}: {default!r} is {name}'s {str(member)!r}")
    assert not wrong, "\n".join(wrong)
