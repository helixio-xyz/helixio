"""The stub's signatures are the extension's.

`test_stub_parity.py` holds the two to the same *names*. This holds every
function and method to the same parameters: their names, their order, their
kind (positional, keyword-only, variadic) and whether each has a default —
and, where the extension reports a default as text, the same default.

The extension prints a default it computes in Rust — a vocabulary's member,
a tolerance — as `...`. The stub spells that default out, and the gate then
checks only that the parameter *has* one.
"""

import ast
import inspect

import pytest

from helixio import _core
from source_seam import stub_text

#: Parameters the stub declares required while the extension takes `None`,
#: so that leaving one out is refused in words — naming the values to choose
#: between — rather than by the interpreter naming the parameter alone. A
#: type checker reads the stub and reports the omission before the call.
REQUIRED_BY_THE_STUB = {
    ("vanilla_swap", "side"),
    ("Template.vanilla_swap", "side"),
    ("Template.nds", "side"),
}

_KINDS = {
    inspect.Parameter.POSITIONAL_ONLY: "positional",
    inspect.Parameter.POSITIONAL_OR_KEYWORD: "positional",
    inspect.Parameter.KEYWORD_ONLY: "keyword",
    inspect.Parameter.VAR_POSITIONAL: "*",
    inspect.Parameter.VAR_KEYWORD: "**",
}


def _stub_signatures() -> dict[str, list[tuple[str, str, str | None]]]:
    """`{qualified name: [(parameter, kind, default text or None)]}`."""
    tree = ast.parse(stub_text(200_000))
    found: dict[str, list[tuple[str, str, str | None]]] = {}

    def record(node: ast.FunctionDef, name: str) -> None:
        a = node.args
        positional = a.posonlyargs + a.args
        defaults = [None] * (len(positional) - len(a.defaults)) + list(a.defaults)
        rows = [
            (arg.arg, "positional", ast.unparse(d) if d is not None else None)
            for arg, d in zip(positional, defaults)
        ]
        if a.vararg:
            rows.append((a.vararg.arg, "*", None))
        rows += [
            (arg.arg, "keyword", ast.unparse(d) if d is not None else None)
            for arg, d in zip(a.kwonlyargs, a.kw_defaults)
        ]
        if a.kwarg:
            rows.append((a.kwarg.arg, "**", None))
        # An overloaded name keeps its last declaration: the implementation's.
        found[name] = rows

    def is_property(node: ast.FunctionDef) -> bool:
        return any(isinstance(d, ast.Name) and d.id == "property" for d in node.decorator_list)

    for node in tree.body:
        if isinstance(node, ast.FunctionDef):
            record(node, node.name)
        elif isinstance(node, ast.ClassDef):
            for member in node.body:
                # A property is read, not called: it has no parameters to hold.
                if isinstance(member, ast.FunctionDef) and not is_property(member):
                    name = node.name if member.name == "__init__" else f"{node.name}.{member.name}"
                    record(member, name)
    return found


def _runtime_signature(name: str):
    """The extension's signature for a stub name, or `None` where it reports none."""
    target = _core
    for part in name.split("."):
        target = getattr(target, part, None)
        if target is None:
            return None
    try:
        return inspect.signature(target)
    except (TypeError, ValueError):
        return None


def _runtime_rows(signature, drop_self: bool) -> list[tuple[str, str, str | None]]:
    rows = []
    for parameter in signature.parameters.values():
        default = None if parameter.default is inspect.Parameter.empty else repr(parameter.default)
        rows.append((parameter.name, _KINDS[parameter.kind], default))
    if drop_self and rows and rows[0][0] in ("self", "cls"):
        rows = rows[1:]
    return rows


def _normal(text: str) -> str:
    """A default's text with the differences of notation removed."""
    text = text.replace("'", '"').replace("_", "") if text[:1].isdigit() else text.replace("'", '"')
    try:
        return repr(float(text)) if text.replace(".", "").replace("e", "").replace("-", "").replace("+", "").isdigit() else text
    except ValueError:
        return text


def compare(stub=None):
    """`(disagreements, checked, defaults compared by text, defaults the extension elides, unreported)`."""
    stub = _stub_signatures() if stub is None else stub
    problems, checked, textual, elided, unreported = [], 0, 0, 0, []
    for name, declared in sorted(stub.items()):
        if name.rsplit(".", 1)[-1].startswith("__") and "." in name:
            continue
        signature = _runtime_signature(name)
        if signature is None:
            unreported.append(name)
            continue
        is_method = "." in name or isinstance(getattr(_core, name, None), type)
        declared = [row for row in declared if not (is_method and row[0] in ("self", "cls"))]
        actual = _runtime_rows(signature, drop_self=True)
        checked += 1
        if [(n, k) for n, k, _ in declared] != [(n, k) for n, k, _ in actual]:
            problems.append(
                f"{name}: the stub declares ({', '.join(n if k != 'keyword' else n + '=' for n, k, _ in declared)}) "
                f"and the extension takes ({', '.join(n if k != 'keyword' else n + '=' for n, k, _ in actual)})"
            )
            continue
        for (parameter, _, stubbed), (_, _, built) in zip(declared, actual):
            if (name, parameter) in REQUIRED_BY_THE_STUB:
                if stubbed is not None or built != "None":
                    problems.append(f"{name}: `{parameter}` is listed as required by the stub alone and is not")
                continue
            if (stubbed is None) != (built is None):
                problems.append(
                    f"{name}: `{parameter}` is {'required' if stubbed is None else 'optional'} in the stub "
                    f"and {'required' if built is None else 'optional'} in the extension"
                )
            elif built == "Ellipsis":
                elided += 1
            elif stubbed is not None:
                textual += 1
                if _normal(stubbed) != _normal(built):
                    problems.append(f"{name}: `{parameter}` defaults to {stubbed} in the stub and {built} in the extension")
    return problems, checked, textual, elided, unreported


def test_every_stub_signature_is_the_extensions():
    problems, checked, textual, _, _ = compare()
    assert checked > 1000, f"only {checked} signatures compared; the walk is reaching almost none of the stub"
    assert textual > 500, f"only {textual} defaults compared by text"
    assert not problems, f"{len(problems)} stub signatures disagree with the extension:\n  " + "\n  ".join(problems)


def test_a_default_changed_by_hand_is_caught():
    """Against a stub edited away from the extension, the gate fails naming
    the parameter — otherwise it is decoration that happens to pass."""
    stub = _stub_signatures()
    rows = stub["interest_rate_cap_floor"]
    stub["interest_rate_cap_floor"] = [
        (n, k, "False" if n == "first_caplet_excluded" else d) for n, k, d in rows
    ]
    stub["MarketContext.has"] = [("key", "positional", None), ("kind", "positional", None)]
    problems, *_ = compare(stub)
    assert any("interest_rate_cap_floor" in p and "first_caplet_excluded" in p for p in problems), problems
    assert any(p.startswith("MarketContext.has:") for p in problems), problems


def test_every_callable_reports_a_signature():
    """Nothing is checked by name alone: every stubbed function and method
    has a signature the extension reports. A default the extension computes
    in Rust is the one thing it elides — printed `...` — and for those the
    gate holds that the parameter is optional, not what it defaults to."""
    _, _, textual, elided, unreported = compare()
    assert not unreported, f"the extension reports no signature for: {sorted(unreported)}"
    assert elided < textual, f"{elided} defaults are elided against {textual} compared by text"
