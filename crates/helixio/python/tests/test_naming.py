"""Validate quote defaults using their declared types."""

import ast

import helixio._core as core

import source_seam


def test_quote_defaults_parse_as_their_declared_types():
    tree = ast.parse(source_seam.stub_text(50_000))
    vocabularies = {cls.__name__: cls for cls in (core.PriceBasis, core.YieldConvention, core.Basis)}
    checked = set()
    for fn in ast.walk(tree):
        if not isinstance(fn, ast.FunctionDef):
            continue
        args = fn.args
        positional = args.posonlyargs + args.args
        defaults = [None] * (len(positional) - len(args.defaults)) + args.defaults
        for arg, default in zip(positional + args.kwonlyargs, defaults + args.kw_defaults):
            if not isinstance(default, ast.Constant) or not isinstance(default.value, str):
                continue
            if arg.annotation is None:
                continue
            for node in ast.walk(arg.annotation):
                if isinstance(node, ast.Name) and node.id in vocabularies:
                    vocabularies[node.id].parse(default.value)
                    checked.add(node.id)
    assert "PriceBasis" in checked
