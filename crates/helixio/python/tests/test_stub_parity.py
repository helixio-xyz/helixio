"""The stub file and the native module agree, member for member.

A check on class names alone would miss a method; this one walks classes,
per-class methods, module functions, and exception classes, in BOTH
directions, so an unstubbed member and a phantom-stubbed member each fail by
name.
"""

import ast
import inspect

import helixio._core as core

import source_seam


#: (class, member) -> "method" | "attribute", as the native module has it and
#: as the stub declares it. A stub that declared a getter as a method would
#: pass a name-only comparison and mislead a caller into `records.columns()`.
MODULE_KINDS: dict[tuple[str, str], str] = {}
STUB_KINDS: dict[tuple[str, str], str] = {}


def _module_surface() -> tuple[dict[str, set[str]], set[str], set[str]]:
    """(classes -> public members, functions, module-level names) of _core."""
    classes: dict[str, set[str]] = {}
    functions: set[str] = set()
    names: set[str] = set()
    for name, obj in vars(core).items():
        if name.startswith("_") and name != "__version__":
            continue
        names.add(name)
        if inspect.isclass(obj):
            # An exception's own members are what its class declares — the
            # attributes a named refusal carries (`kind`, `key`, `trade`);
            # the inherited `BaseException` machinery is not in `vars`.
            classes[name] = {
                m
                for m in vars(obj)
                if not m.startswith("_") or m == "__len__"
            }
            for m in classes[name]:
                MODULE_KINDS[(name, m)] = "method" if callable(vars(obj)[m]) else "attribute"
        elif callable(obj):
            functions.add(name)
    return classes, functions, names


def _stub_surface() -> tuple[dict[str, set[str]], set[str], set[str]]:
    """The same three sets, parsed from the stub file."""
    tree = ast.parse(source_seam.stub_text(50_000))
    classes: dict[str, set[str]] = {}
    functions: set[str] = set()
    names: set[str] = set()
    for node in tree.body:
        if isinstance(node, ast.ClassDef):
            names.add(node.name)
            # A class's public members are its methods and its named values:
            # `Frequency.SemiAnnual` is declared `SemiAnnual: Frequency` in the
            # stub and is a class attribute on the native type.
            classes[node.name] = {
                n.name
                for n in node.body
                if isinstance(n, ast.FunctionDef)
                and (not n.name.startswith("_") or n.name == "__len__")
            } | {
                n.target.id
                for n in node.body
                if isinstance(n, ast.AnnAssign)
                and isinstance(n.target, ast.Name)
                and not n.target.id.startswith("_")
            }
            for n in node.body:
                if isinstance(n, ast.FunctionDef) and (not n.name.startswith("_") or n.name == "__len__"):
                    # A `@property` describes a getter, which is an attribute at runtime.
                    is_property = any(
                        (isinstance(d, ast.Name) and d.id == "property") for d in n.decorator_list
                    )
                    STUB_KINDS[(node.name, n.name)] = "attribute" if is_property else "method"
                elif isinstance(n, ast.AnnAssign) and isinstance(n.target, ast.Name) and not n.target.id.startswith("_"):
                    STUB_KINDS[(node.name, n.target.id)] = "attribute"
        elif isinstance(node, ast.FunctionDef):
            names.add(node.name)
            functions.add(node.name)
        elif isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name):
            names.add(node.target.id)
    return classes, functions, names


def test_every_module_member_is_stubbed():
    mod_classes, mod_functions, mod_names = _module_surface()
    stub_classes, stub_functions, stub_names = _stub_surface()

    assert mod_names <= stub_names, f"unstubbed module names: {mod_names - stub_names}"
    assert mod_functions <= stub_functions, (
        f"unstubbed functions: {mod_functions - stub_functions}"
    )
    for cls, members in mod_classes.items():
        assert cls in stub_classes, f"class `{cls}` has no stub"
        missing = members - stub_classes[cls]
        assert not missing, f"`{cls}` methods with no stub: {missing}"


def test_every_stubbed_member_has_the_kind_the_module_gives_it():
    """A stubbed attribute is not callable at runtime; a stubbed method is.

    A vocabulary member (`Frequency.SemiAnnual`) and a getter (`Records.columns`,
    stubbed as a `@property`) are attributes; a method, a static method and a
    class method are callable. A name-only comparison would let a bare `def`
    describe a getter, or an annotation describe a method."""
    _module_surface()
    _stub_surface()
    assert ("Records", "columns") in STUB_KINDS and STUB_KINDS[("Records", "columns")] == "attribute"
    disagree = {
        key: (STUB_KINDS[key], MODULE_KINDS[key])
        for key in STUB_KINDS.keys() & MODULE_KINDS.keys()
        if STUB_KINDS[key] != MODULE_KINDS[key]
    }
    assert not disagree, f"stub and module disagree on member kinds (stub, module): {disagree}"


def test_every_stubbed_member_exists():
    mod_classes, mod_functions, mod_names = _module_surface()
    stub_classes, stub_functions, stub_names = _stub_surface()

    assert stub_names <= mod_names, f"phantom stub names: {stub_names - mod_names}"
    assert stub_functions <= mod_functions, (
        f"phantom stub functions: {stub_functions - mod_functions}"
    )
    for cls, members in stub_classes.items():
        assert cls in mod_classes, f"stubbed class `{cls}` does not exist"
        phantom = members - mod_classes[cls]
        assert not phantom, f"`{cls}` stubs methods that do not exist: {phantom}"


def test_the_package_reexports_exactly_the_stubbed_surface():
    import helixio

    from test_contracts import PYTHON_SIDE

    _, _, stub_names = _stub_surface()
    # Compare by identity so aliases and re-exports share one native object.
    reached: dict[int, str] = {}
    for name in set(helixio.__all__) - PYTHON_SIDE:
        reached[id(getattr(helixio, name))] = name
    for mod in sorted(PYTHON_SIDE):
        module = getattr(helixio, mod)
        for name in module.__all__:
            reached[id(getattr(module, name))] = name

    native = {
        id(getattr(core, n)): n
        for n in stub_names
        if hasattr(core, n)
    }
    unreachable = {n for i, n in native.items() if i not in reached}
    foreign = {n for i, n in reached.items() if i not in native}
    assert not unreachable and not foreign, (
        f"stubbed but reachable from no module: {sorted(unreachable)}; "
        f"reachable but not stubbed: {sorted(foreign)}"
    )


def test_every_public_member_says_what_it_does():
    """`help()` and an IDE's hover read the stub. A public function or method
    with no docstring there is one a notebook user meets blind; the text is the
    Rust `///` comment the runtime object carries, so the two say one thing."""
    tree = ast.parse(source_seam.stub_text(50_000))
    silent = []
    for node in tree.body:
        members = [(None, node)] if isinstance(node, ast.FunctionDef) else (
            [(node.name, m) for m in node.body if isinstance(m, ast.FunctionDef)]
            if isinstance(node, ast.ClassDef)
            else []
        )
        for owner, fn in members:
            if fn.name.startswith("_"):
                continue
            if not ast.get_docstring(fn):
                silent.append(f"{owner + '.' if owner else ''}{fn.name}")
    assert not silent, f"public members with no docstring: {silent}"


#: Classes that read back a `code()` without being a closed vocabulary: the
#: grammars with payloads (`Interpolation`, `Measure`), the read-only values
#: no parameter takes (`JacobianEngine`, `QuoteKind`), and the identifiers a
#: registry resolves (`Index`, `Template`, `CalendarSpec`). Everything else that
#: codes is a vocabulary, and a vocabulary lists and parses its members.
NOT_A_VOCABULARY = {
    "CalendarSpec", "Index", "Interpolation", "JacobianEngine", "Measure", "QuoteKind", "Selector", "Template",
}


def test_every_vocabulary_class_lists_and_parses_its_members():
    """`members()` and `parse()` read the same declaration as the parser, so
    every listed member's code parses back to itself and no class is left
    listing nothing."""
    seen = []
    for name, obj in vars(core).items():
        if not inspect.isclass(obj) or not hasattr(obj, "code") or name in NOT_A_VOCABULARY:
            continue
        assert hasattr(obj, "members") and hasattr(obj, "parse"), f"{name} lists or parses nothing"
        members = obj.members()
        assert members, f"{name}.members() is empty"
        for member in members:
            assert obj.parse(member.code()) == member, f"{name}.parse({member.code()!r})"
        seen.append(name)
    assert len(seen) >= 40, seen
