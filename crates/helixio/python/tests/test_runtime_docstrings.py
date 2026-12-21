"""Every object the stub documents carries a docstring at
runtime, so `help()` in a REPL shows what the stub promises an editor.

The stub and the binding's doc comments are written separately and may word
the same contract differently; what this holds is that neither is missing.
"""

from __future__ import annotations

import ast

import source_seam
import helixio as hlx


def _documented() -> list[str]:
    """The stub's documented functions, classes and members, by dotted name."""
    tree = ast.parse(source_seam.STUB_PATH.read_text())
    names = []
    for node in tree.body:
        if isinstance(node, (ast.FunctionDef, ast.ClassDef)) and ast.get_docstring(node):
            names.append(node.name)
        if isinstance(node, ast.ClassDef):
            names.extend(
                f"{node.name}.{member.name}"
                for member in node.body
                if isinstance(member, ast.FunctionDef)
                and ast.get_docstring(member)
                and not member.name.startswith("__")
            )
    return names


def test_every_documented_export_has_a_runtime_docstring():
    empty = []
    for name in _documented():
        obj = hlx._core
        try:
            for part in name.split("."):
                obj = getattr(obj, part)
        except AttributeError:
            continue  # a module-level name the stub declares but the core spells elsewhere
        if not (getattr(obj, "__doc__", None) or "").strip():
            empty.append(name)
    assert not empty, f"documented in the stub, empty at runtime: {empty}"


def test_help_on_a_calibration_instrument_builder_shows_its_text():
    assert "par swap calibration instruments, each carrying the tenor it was quoted at" in hlx.calibration.par_calibration_instruments.__doc__


def test_no_docstring_names_a_member_its_class_does_not_have():
    """A docstring that says ``Book.measures`` when the method is
    ``Book.available_measures`` sends a reader to a name that is not there.
    Every ``Class.member`` a module, class, method or function docstring
    names, for a class the extension defines, is a member of that class."""
    import inspect
    import re

    import helixio as hlx
    import helixio._core as core

    def stale(text):
        found = []
        for cls, member in re.findall(r"\b([A-Z]\w+)\.([a-z_]\w*)\b", text or ""):
            owner = getattr(core, cls, None)
            if inspect.isclass(owner) and not hasattr(owner, member):
                found.append(f"{cls}.{member}")
        return found

    modules = [hlx, *(getattr(hlx, name) for name in hlx.__all__ if inspect.ismodule(getattr(hlx, name)))]
    assert len(modules) == 17
    refusals = {module.__name__: stale(module.__doc__) for module in modules}
    scanned = 0
    for name, obj in vars(core).items():
        docs = [(name, getattr(obj, "__doc__", None))]
        if inspect.isclass(obj):
            docs += [
                (f"{name}.{member}", getattr(value, "__doc__", None))
                for member, value in vars(obj).items()
                if not member.startswith("__")
            ]
        for where, text in docs:
            scanned += 1
            refusals[where] = stale(text)
    assert scanned > 1_000, "the sweep read too few docstrings to mean anything"
    assert {where: names for where, names in refusals.items() if names} == {}
