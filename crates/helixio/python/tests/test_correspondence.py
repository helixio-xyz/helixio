"""The correspondence contract: each public Rust item reaches Python, or says why not.

The Rust half is not declared: `source_seam.rust_surface()` reads every public
item of the core from rustdoc. Each one must be accounted for in one of three
ways, and `test_every_public_item_is_accounted_for` holds the whole set to it:

- **derived** — the item crosses under a spelling a rule produces: the same
  name, or a type's snake_case constructor, anywhere on the package. Derived
  items are not written down.
- **ruled** — the item sits under a module that `surface.txt` declares with an
  `under` line, which states once how that whole module reaches Python.
- **declared** — an entry in `surface.txt` names the item and the kind it
  crosses under. Only the exceptions are written down.

Each declared kind is then checked against its own obligation.
"""

from __future__ import annotations

import ast
import datetime
import inspect
import pathlib

import pytest

import helixio as hlx

import source_seam

SURFACE = pathlib.Path(__file__).parents[3] / "helixrs" / "surface.txt"

if not SURFACE.exists():  # pragma: no cover - only outside the repository
    pytest.skip(
        f"the crate's surface declaration is not on disk at {SURFACE}; "
        "this is a repository conformance test and does not run from a wheel",
        allow_module_level=True,
    )


class Entry:
    """One exception line of the declaration: `kind name[@module::path] python`."""

    __slots__ = ("kind", "name", "module", "python", "note")

    def __init__(self, kind: str, name: str, python: str, note: str) -> None:
        self.kind = kind
        self.name, _, self.module = name.partition("@")
        self.python = python
        self.note = note

    def covers(self, item: source_seam.RustItem) -> bool:
        return item.name == self.name and (not self.module or item.module == self.module)

    def __repr__(self) -> str:  # pragma: no cover - failure messages only
        where = f"@{self.module}" if self.module else ""
        return f"{self.kind} {self.name}{where}"


class Rule:
    """One `under module::path kind python` line: how every item below a module
    reaches Python, stated once."""

    __slots__ = ("module", "kind", "python", "note")

    def __init__(self, module: str, kind: str, python: str, note: str) -> None:
        self.module = module
        self.kind = kind
        self.python = python
        self.note = note

    def covers(self, item: source_seam.RustItem) -> bool:
        return item.module == self.module or item.module.startswith(self.module + "::")

    def __repr__(self) -> str:  # pragma: no cover - failure messages only
        return f"under {self.module} {self.kind}"


def _declaration() -> tuple[list[Entry], list[Rule]]:
    entries, rules = [], []
    for line in source_seam.surface_text(5_000).splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        body, _, note = line.partition(" #")
        fields = body.split()
        if fields[0] == "under":
            assert len(fields) == 4, f"surface.txt: `{line}` is not `under module kind python`"
            rules.append(Rule(fields[1], fields[2], fields[3], note.strip()))
            continue
        assert len(fields) >= 3, f"surface.txt: `{line}` has fewer than three fields"
        entries.append(Entry(fields[0], fields[1], fields[2], note.strip()))
    assert entries and rules, "surface.txt declares nothing"
    return entries, rules


DECLARATION, RULES = _declaration()

#: The core's public items, from rustdoc.
RUST = source_seam.rust_surface()


def _reachable() -> tuple[set[str], dict[str, set[str]], set[str]]:
    """(top-level names, class -> public members, every reachable spelling).

    Use the same definition of reachability as `test_stub_parity.py`.
    """
    import types

    top = set(hlx.__all__)
    members: dict[str, set[str]] = {}
    modules: dict[str, set[str]] = {}
    for name in top:
        obj = getattr(hlx, name)
        if isinstance(obj, types.ModuleType):
            modules[name] = set(obj.__all__)
            for member in obj.__all__:
                inner = getattr(obj, member)
                if inspect.isclass(inner):
                    members[f"{name}.{member}"] = {
                        m for m in vars(inner) if not m.startswith("_")
                    }
                elif isinstance(inner, types.ModuleType):
                    # A module inside a module — `risk.rates`, `calibration.helpers`
                    # — whose names a three-part spelling reaches.
                    modules[f"{name}.{member}"] = set(inner.__all__)
        elif inspect.isclass(obj):
            members[name] = {m for m in vars(obj) if not m.startswith("_")}
    top -= set(modules)
    every = set(top)
    for ms in members.values():
        every |= ms
    for ns in modules.values():
        every |= ns
    for node in ast.walk(ast.parse(source_seam.stub_text(50_000))):
        if isinstance(node, (ast.ClassDef, ast.FunctionDef)):
            every.add(node.name)
    return top, members, every, modules


TOP, MEMBERS, EVERY, MODULES = _reachable()


def _core_spelling(spelling: str) -> str | None:
    """The `_core` name behind a package spelling, or `None` if it resolves to
    no native object.

    The stub describes the flat native module, while the declaration names the
    package address — and a module may re-export under a shorter spelling, so
    `linker.real_price_from_real_yield` is `_core.linker_real_price_from_real_yield`. Resolving the object and
    asking `_core` what it is called is the only mapping that cannot drift.
    """
    import helixio._core as core

    obj = hlx
    for part in spelling.split("."):
        obj = getattr(obj, part, None)
        if obj is None:
            return None
    for name, candidate in vars(core).items():
        if candidate is obj:
            return name
    # a class member: `products.FixedRateBond.price` -> `FixedRateBond.price`
    head, _, tail = spelling.rpartition(".")
    if head:
        owner = _core_spelling(head)
        if owner:
            return f"{owner}.{tail}"
    return None


def _resolves(spelling: str) -> bool:
    """Whether one declared Python spelling resolves on the package.

    A dotted spelling is either `Class.member` or `module.name`, and a
    three-part one is `module.Class.member` or `module.submodule.name`. The
    module cases are what the `module` crossing produces.
    """
    if spelling == "-":
        return False
    if spelling.count(".") == 2:
        mod, cls, member = spelling.split(".")
        if f"{mod}.{cls}" in MODULES:
            return member in MODULES[f"{mod}.{cls}"]
        return f"{mod}.{cls}" in MEMBERS and member in MEMBERS[f"{mod}.{cls}"]
    if "." in spelling:
        head, _, tail = spelling.partition(".")
        if head in MODULES:
            return tail in MODULES[head]
        return head in MEMBERS and tail in MEMBERS[head]
    return spelling in TOP or spelling in EVERY


#: Targets that are Python builtins rather than package names.
_BUILTIN_TARGETS = {"ValueError"}


def _by_kind(kind: str) -> list[Entry]:
    return [e for e in DECLARATION if e.kind == kind]


def _snake(name: str) -> str:
    import re

    return re.sub(r"(?<!^)(?=[A-Z])", "_", name).lower()


def _concepts() -> set[str]:
    """Every spelling that could *be* a Rust concept: the top level, each
    module's names, and the stub's classes and functions — not a class's
    members. A vocabulary member such as `risk.Axis.Inflation` is a value of
    `Axis`, not the core's `Inflation` trait, and must not count as reaching it."""
    names = set(TOP)
    for ns in MODULES.values():
        names |= ns
    for node in ast.walk(ast.parse(source_seam.stub_text(50_000))):
        if isinstance(node, (ast.ClassDef, ast.FunctionDef)):
            names.add(node.name)
    return names


CONCEPTS = _concepts()

#: Every public member of every class: where a Rust free function may cross as
#: a method (`Calendar.amended`). Only a function may derive through one.
MEMBER_NAMES = set().union(*MEMBERS.values())


def _derives(name: str, kind: str) -> bool:
    """Whether a Rust name crosses under a spelling the rules produce: the same
    name or a type's snake_case constructor as a package concept, or — for a
    function — the same name as a class member."""
    if name in CONCEPTS:
        return True
    if kind == "function":
        return name in MEMBER_NAMES
    return _snake(name) in CONCEPTS


def _derived(item: source_seam.RustItem) -> bool:
    return _derives(item.name, item.kind)


def _entry_for(item: source_seam.RustItem) -> Entry | None:
    return next((e for e in DECLARATION if e.covers(item)), None)


def _rule_for(item: source_seam.RustItem) -> Rule | None:
    ruling = [r for r in RULES if r.covers(item)]
    return max(ruling, key=lambda r: len(r.module), default=None)


# --- the surface is accounted for --------------------------------------------


def test_every_public_item_is_accounted_for():
    """The whole contract in one assertion: no public Rust item is left without
    a way into Python that is either derived, ruled or declared."""
    stranded = [
        f"{item.kind} {item.module}::{item.name}" if item.module else f"{item.kind} {item.name}"
        for item in RUST.items
        if _entry_for(item) is None and not _derived(item) and _rule_for(item) is None
    ]
    assert not stranded, (
        f"{len(stranded)} public items reach Python under no spelling the rules derive, "
        "no `under` rule and no entry. Bind them, add an entry to surface.txt saying "
        "how they cross, or narrow them to `pub(crate)`:\n  " + "\n  ".join(stranded)
    )


def test_every_entry_names_a_live_item():
    """An entry for something the core no longer has is a stale claim. A method
    may be named by its bare name, since rustdoc does not path methods."""
    stale = [
        repr(e) for e in DECLARATION
        if not any(e.covers(item) for item in RUST.items)
        and (e.module or e.name not in RUST.methods)
    ]
    assert not stale, "these entries name no public item of the core:\n  " + "\n  ".join(stale)


def test_every_rule_covers_a_live_module():
    stale = [repr(r) for r in RULES if not any(r.covers(item) for item in RUST.items)]
    assert not stale, "these rules name a module with no public items:\n  " + "\n  ".join(stale)


def test_an_entry_does_not_restate_what_the_rules_derive():
    """Record only spellings the rules cannot derive, such as
    `calibrate_survival` exposed as `calibration.survival`."""
    def restates(e: Entry) -> bool:
        leaves = {p.partition(":")[0].rpartition(".")[2] for p in e.python.split("|")}
        return leaves <= {e.name, _snake(e.name)}

    redundant = [
        repr(e) for e in DECLARATION
        if e.kind in {"method", "module"} and restates(e)
    ]
    assert not redundant, (
        "these entries record a crossing the rules already derive; remove them:\n  "
        + "\n  ".join(redundant)
    )


def test_the_surface_is_read_from_the_whole_module_tree():
    """Most public items live in submodules without a root re-export."""
    nested = [item for item in RUST.items if item.module]
    assert len(nested) > len(RUST.items) // 2, "the read reached only the crate root"
    assert any(i.name == "MarketContext" for i in RUST.items)


# --- the derived kinds -------------------------------------------------------


@pytest.mark.parametrize("kind", ["method", "module"])
def test_a_declared_address_still_resolves(kind):
    """An entry that names where a Rust item lives in Python has to name a
    spelling that exists, so one that silently stops holding fails here."""
    broken = []
    for entry in _by_kind(kind):
        for spelling in entry.python.split("|"):
            if not _resolves(spelling):
                broken.append(f"{entry.name} -> {spelling}")
    assert not broken, (
        f"{len(broken)} declared `{kind}` crossings no longer resolve:\n  "
        + "\n  ".join(broken)
    )


# --- the declared kinds, each verified against its own obligation ------------


def _bond() -> hlx.products.FixedRateBond:
    return hlx.products.fixed_rate_bond(
        "USD", datetime.date(2026, 1, 1), datetime.date(2031, 1, 1),
        coupon=0.05, frequency="6M", day_count="30/360", face=100.0,
    )


def _linker():
    return hlx.products.inflation_linked_bond(
        "USD", "US-CPI", base_index=250.0, real_coupon=0.01875, lag_months=3, frequency="6M", day_count="ACT/ACT.ICMA", face=100.0,
        issue=datetime.date(2026, 1, 15), maturity=datetime.date(2036, 1, 15),
    )


#: host -> a probe that exercises one declared literal against it. Every
#: `host:"literal"` entry must have one: a literal nobody calls is a claim, and
#: the point of the kind is that it is not a claim.
LITERAL_PROBES = {
    "products.FixedRateBond.yield_": lambda lit: _bond().yield_(98.5, datetime.date(2028, 3, 10), "clean", lit),
    "products.FixedRateBond.price": lambda lit: _bond().price(0.05, datetime.date(2028, 3, 10), "clean", lit),
    "linker.real_price_from_real_yield": lambda lit: hlx.linker.real_price_from_real_yield(
        _linker(), "tips", 0.02, datetime.date(2029, 8, 17), lit
    ),
    "products.vanilla_swap": lambda lit: hlx.products.vanilla_swap(
        "EUR", datetime.date(2026, 1, 1), datetime.date(2031, 1, 1),
        fixed_rate=0.032, index=lit, notional=1_000_000.0,
        side="receiver",
    ),
    "Template.cross_currency_swap": lambda lit: hlx.templates.get(lit).cross_currency_swap(datetime.date(2026, 1, 5), datetime.date(2031, 1, 5),
        notional=1_000_000.0, fx_rate=1.08, spread=0.0,
    ),
    # The two rule-based calendars are reserved codes in the lookup expression,
    # so naming one is the whole of reaching it. Constructing proves the code
    # resolves; the predicate proves it resolved to the right one, since
    # "EVERYDAY" and "WEEKDAYS" differ precisely on a weekend.
    "Calendar": lambda lit: _reserved_calendar(lit),
}


#: 2026-05-30 is a Saturday: a business day under "EVERYDAY" and not under
#: "WEEKDAYS".
_SATURDAY = datetime.date(2026, 5, 30)
_RESERVED_WEEKEND = {"EVERYDAY": True, "WEEKDAYS": False}


def _reserved_calendar(literal):
    """Resolve a reserved calendar code and check it is the calendar it names."""
    calendar = hlx.Calendar(literal)
    expected = _RESERVED_WEEKEND[literal]
    assert calendar.is_business_day(_SATURDAY) is expected, (
        f"the reserved code {literal!r} resolved to a calendar that does not "
        "treat a Saturday the way that code means"
    )
    return calendar


def test_a_kernel_selected_by_a_string_is_reached_by_naming_it():
    """`string_argument` claims a literal the binding accepts. The claim is
    discharged by calling with it, not by the note saying so."""
    for entry in _by_kind("string_argument"):
        host, _, selector = entry.python.partition(":")
        assert _resolves(host) or host in LITERAL_PROBES, (
            f"`{entry.name}` crosses through `{host}`, which does not itself cross"
        )
        if not selector.startswith('"'):
            continue
        literal = selector.strip('"')
        probe = LITERAL_PROBES.get(host)
        assert probe is not None, (
            f"`{entry.name}` names the literal {selector!r} on `{host}` and no probe "
            "exercises it; add one rather than trusting the entry"
        )
        probe(literal)  # a rejected literal raises, and that is the assertion


def test_a_string_argument_parameter_is_on_the_hosts_signature():
    """The enum-into-string form names a parameter rather than a literal. The
    parameter has to be on the host the entry names."""
    stub = ast.parse(source_seam.stub_text(50_000))
    signatures: dict[str, set[str]] = {}
    for node in ast.walk(stub):
        if isinstance(node, ast.ClassDef):
            for item in node.body:
                if isinstance(item, ast.FunctionDef):
                    signatures[f"{node.name}.{item.name}"] = {
                        a.arg for a in item.args.args + item.args.kwonlyargs
                    }
        elif isinstance(node, ast.FunctionDef):
            signatures.setdefault(
                node.name, {a.arg for a in node.args.args + node.args.kwonlyargs}
            )
    missing = []
    ruled = [r for r in RULES if r.kind == "string_argument"]
    for entry in _by_kind("string_argument") + ruled:
        host, _, selector = entry.python.partition(":")
        if selector.startswith('"'):
            continue
        native = _core_spelling(host) or host
        params = (
            signatures.get(native)
            or signatures.get(f"{native}.__init__")
            or signatures.get(host)
            or signatures.get(f"{host}.__init__")
        )
        if params is None or selector not in params:
            missing.append(f"{entry!r} -> {entry.python}")
    assert not missing, (
        "these `string_argument` entries and rules name a parameter the host's stub does "
        "not declare:\n  " + "\n  ".join(missing)
    )


def test_a_collapsed_concept_reaches_the_target_it_collapses_into():
    unreached = []
    for entry in _by_kind("collapses_into"):
        target = entry.python
        if target in _BUILTIN_TARGETS:  # a builtin, not a package name
            continue
        if not _resolves(target):
            unreached.append(f"{entry.name} -> {target}")
    assert not unreached, (
        "these concepts declare a collapse into a target that does not cross:\n  "
        + "\n  ".join(unreached)
    )


def test_a_collapsed_error_is_still_catchable_at_its_layer():
    """The error collapse is the largest single group; the error tests own the
    behaviour, and this only holds the classes the declaration names."""
    for entry in _by_kind("collapses_into"):
        if not entry.name.endswith(("Error", "Mismatch")):
            continue
        if entry.python in _BUILTIN_TARGETS:
            continue
        cls = getattr(hlx, entry.python, None)
        assert cls is not None and issubclass(cls, hlx.HelixError), (
            f"`{entry.name}` collapses into `{entry.python}`, which is not a "
            "HelixError subclass — the layer is no longer catchable"
        )


def test_a_renamed_crossing_resolves_under_the_spelling_it_names():
    broken = [
        f"{e.name} -> {e.python}"
        for e in _by_kind("renamed")
        if not _resolves(e.python)
    ]
    assert not broken, (
        "these renamed crossings name a Python spelling that does not exist:\n  "
        + "\n  ".join(broken)
    )


def test_an_irreducible_concept_is_reachable_under_no_spelling():
    """So a concept that later gains a binding loses its exemption rather than
    keeping it silently."""
    crossed = [e.name for e in _by_kind("irreducible") if e.name in CONCEPTS]
    assert not crossed, (
        "these are declared irreducible and are now reachable from Python; "
        f"reclassify them: {', '.join(crossed)}"
    )


def test_an_internal_function_is_not_public_api():
    crossed = [e.name for e in _by_kind("internal") if e.name in TOP]
    assert not crossed, (
        "these are declared internal and the package exports them: "
        f"{', '.join(crossed)}"
    )


# --- the gaps ----------------------------------------------------------------


def test_a_gap_reaches_python_under_no_kind():
    """A gap is a concept the surface is required to carry and does not. If one
    starts resolving it is no longer a gap, and the entry has to say so."""
    closed = [f"{e.name} ({e.note})" for e in _by_kind("gap") if e.name in EVERY]
    assert not closed, (
        f"{len(closed)} entries are declared `gap` and now resolve — reclassify "
        "them with the kind they cross under:\n  " + "\n  ".join(closed)
    )


def test_every_vocabulary_entry_crosses_or_is_a_declared_gap():
    """The whole contract in one assertion: nothing is public vocabulary,
    non-crossing, and unaccounted for."""
    stranded = []
    for entry in DECLARATION:
        # `forwards_to` names a *Rust* target, so this Python-side declaration
        # records it without trying to resolve a Python spelling; `internal`,
        # `irreducible` and `gap` cross by construction under no spelling at all.
        if entry.kind in {"internal", "irreducible", "gap", "forwards_to"}:
            continue
        if entry.python in _BUILTIN_TARGETS:
            continue
        if not any(_resolves(s) for s in entry.python.split("|")):
            if entry.kind == "string_argument":
                continue  # its host is checked above, not the concept's own name
            stranded.append(f"{entry.kind} {entry.name} -> {entry.python}")
    assert not stranded, (
        f"{len(stranded)} entries claim a crossing that does not resolve:\n  "
        + "\n  ".join(stranded)
    )


# --- the negative half: each check has to discriminate -----------------------
#
# Every assertion above passes today. Without these, a check that had stopped
# discriminating — a resolver that returns True for everything, a probe that
# swallows its exception — would pass just as quietly.


def test_the_resolver_rejects_a_spelling_the_package_does_not_carry():
    assert _resolves("Book")
    assert _resolves("products.FixedRateBond.yield_")
    assert not _resolves("-")
    assert not _resolves("a_name_the_package_does_not_carry")
    assert not _resolves("FixedRateBond.a_member_it_does_not_have")
    assert not _resolves("NotAClass.quoted_yield")


def test_a_literal_the_binding_does_not_accept_raises():
    """The `string_argument` probes assert by *not* raising, so the raise has to
    be real. A literal the binding stops accepting fails its entry rather than passing quietly."""
    with pytest.raises((ValueError, hlx.HelixError)):
        LITERAL_PROBES["products.FixedRateBond.yield_"]("a-kernel-that-was-never-registered")
    with pytest.raises((ValueError, hlx.HelixError)):
        LITERAL_PROBES["linker.real_price_from_real_yield"]("neither-clean-nor-dirty")


def test_the_declaration_carries_every_kind_it_claims_to():
    """The header names a closed set. A kind with no entries is either dead
    vocabulary or a generator that stopped emitting it — except `gap`, which
    records debt and is empty exactly when the surface owes nothing."""
    kinds = {e.kind for e in DECLARATION} | {r.kind for r in RULES}
    closed_set = {
        "method", "module", "string_argument", "forwards_to",
        "collapses_into", "renamed", "irreducible", "gap", "internal",
    }
    assert kinds <= closed_set, f"unexpected kind set: {sorted(kinds - closed_set)}"
    assert kinds >= closed_set - {"gap"}, f"a kind stopped being emitted: {sorted(closed_set - kinds)}"


# --- a claimed crossing reaches a live Rust name ------------------------------

#: The binding crate's own source. A declared crossing is a claim about *this*
#: layer, so the claim is checked against it rather than against the package's
#: Python surface alone.
BINDING = pathlib.Path(__file__).parents[2] / "src"

#: The kinds whose entry claims the Rust name *itself* crosses, and so must be
#: named somewhere in the binding. `forwards_to` and `collapses_into` are
#: excluded by construction: both say the Rust name reaches Python through a
#: *different* name, so having no reference of its own is what they assert.
NAMED_CROSSINGS = frozenset({"renamed", "method", "module"})


def _binding_source() -> str:
    """The binding **proper**. This read whole files, so a Rust name that
    appears only inside a `#[cfg(test)]` block satisfied "the binding uses it"
    — which is exactly the crossing-that-does-not-happen the check below exists
    to catch, one level down."""
    return source_seam.binding_source(400_000)


def test_a_named_crossing_reaches_a_rust_name_the_binding_uses():
    """The other half of `..._resolves_under_the_spelling_it_names`.

    That test asks whether the Python spelling exists; this asks whether
    anything reaches the Rust name it was declared for. Both are needed: an
    entry whose Python side resolves and whose Rust side is dead describes a
    crossing that does not happen — a declaration `renamed -> module.name`
    whose Rust function has no caller in this crate, while the Python spelling
    resolves to a hand-built path that never touches it.
    """
    import re

    source = _binding_source()
    assert source, f"no binding source found under {BINDING}"
    unreached = [
        f"{e.kind} {e.name} -> {e.python}"
        for e in DECLARATION
        if e.name[:1].islower()
        and e.kind in NAMED_CROSSINGS
        and not re.search(rf"\b{re.escape(e.name)}\b", source)
    ]
    # A derived function claims the same thing without an entry: that the
    # same-named Python spelling is this function crossing.
    unreached += [
        f"derived {item.module}::{item.name}"
        for item in RUST.items
        if item.kind == "function"
        and _entry_for(item) is None
        and _derived(item)
        and not re.search(rf"\b{re.escape(item.name)}\b", source)
    ]
    assert not unreached, (
        "these entries declare that the Rust name itself crosses, and the "
        "binding never names it — the Python spelling may still resolve, by a "
        "path that does not reach this function:\n  " + "\n  ".join(unreached)
    )
