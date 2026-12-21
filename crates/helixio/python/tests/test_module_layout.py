"""Verify that Python submodules expose native objects."""

import ast
import types

import helixio as hlx

import source_seam

MODULES = tuple(
    sorted(
        name
        for name in hlx.__all__
        if isinstance(getattr(hlx, name), types.ModuleType)
    )
)

def test_a_submodule_re_exports_and_defines_nothing():
    """A behaviour defined in Python would be a
    behaviour with no Rust twin, and a module boundary is not a place that
    becomes acceptable."""
    import helixio._core as core

    for mod in MODULES:
        source = source_seam.module_source(mod, 100)
        tree = ast.parse(source)
        defined = [
            n.name
            for n in tree.body
            if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef))
        ]
        assert not defined, f"`{mod}` defines {defined}; a shim re-exports only"
        for name in getattr(hlx, mod).__all__:
            obj = getattr(getattr(hlx, mod), name)
            assert any(obj is c for c in vars(core).values()), (
                f"`{mod}.{name}` is not an object the native module defines"
            )
