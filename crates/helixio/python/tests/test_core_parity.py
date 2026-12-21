"""Check documented Python and Rust method mappings.

A core type's members are its inherent `pub fn`s, every method of a trait it
implements (the trait's own declarations included, so a default method
counts), its `pub` fields, and the `pub fn`s a `macro_rules!` body emits for
the type an invocation names first — the core spells most vocabulary
`code()`s that way. Three shapes the binding dispatches through count too:
an enum's members include each variant's payload type's members and the
snake_case of each variant's name (a Python classmethod constructor such as
`DiscountCurve.step_forward`), and a type with a `view()` includes the
members of the type the view returns, where the core makes its AD reads.
"""

from __future__ import annotations

import functools
import re

import source_seam

#: Stub classes whose core type is spelled differently. Every other class with
#: methods maps to the core type of its own name, and must find one.
CORE_TYPE = {
    "Axis": "RiskAxis",
    "BondSpec": "BondStatic",
    "Calibration": "Calibrated",
    "DiscountCurve": "Curve",
    "HullWhiteFit": "CalibratedSigma",
    "Index": "AnyIndex",
    "InflationCurve": "Inflation",
    "Instrument": "AnyInstrument",
    "RepoSpreadCurve": "RepoSpread",
    "SpreadCurve": "Curve",
    "SurvivalCurve": "Survival",
    "Template": "AnyTemplate",
    "YieldConvention": "YieldQuoteConvention",
    "TradeLifecycle": "Trade",
}

#: The listed kinds: a gap still to close, a concept the core carries under
#: another spelling or shape, a method only Python has a use for, or a name the
#: core exposes as a public field rather than a method.
KINDS = {"gap", "translated", "python-only", "field"}


def _snake(name: str) -> str:
    """`CamelCase` to `snake_case`, as a Python constructor spells a variant."""
    return re.sub(r"(?<=[a-z0-9])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])", "_", name).lower()


# --- reading ------------------------------------------------------------------


def stub_classes(stub: str) -> dict[str, list[str]]:
    """Each stub class and its public method names, in stub order."""
    classes: dict[str, list[str]] = {}
    current = None
    for line in stub.split("\n"):
        if m := re.match(r"class (\w+)", line):
            current = m.group(1)
            classes[current] = []
        elif current and (m := re.match(r"    def ([a-z]\w*)\(", line)):
            classes[current].append(m.group(1))
    return classes


def _block(src: str, open_at: int) -> str:
    """The text inside the brace block opening at `open_at`."""
    depth = 0
    for j in range(open_at, len(src)):
        if src[j] == "{":
            depth += 1
        elif src[j] == "}":
            depth -= 1
            if depth == 0:
                return src[open_at + 1 : j]
    return ""


def _own_items(body: str) -> str:
    """`body` with every nested brace block's contents dropped, so a function
    body's local closures are not read as the block's own members."""
    out, depth = [], 0
    for ch in body:
        if ch == "{":
            depth += 1
            if depth == 1:
                out.append("{")
        elif ch == "}":
            depth -= 1
        elif depth == 0:
            out.append(ch)
    return "".join(out)


class Core:
    """The public members of every core type, read once from `source`."""

    def __init__(self, source: str):
        self.source = source
        self.types = set(re.findall(r"\bpub (?:struct|enum|trait) (\w+)", source))
        self.traits = {
            m.group(1): set(re.findall(r"\bfn (\w+)", _own_items(_block(source, m.end() - 1))))
            for m in re.finditer(r"\bpub trait (\w+)[^{;]*\{", source)
        }
        self.by_macro: dict[str, set[str]] = {}
        for m in re.finditer(r"macro_rules!\s+(\w+)\s*\{", source):
            emitted = set(re.findall(r"\bpub (?:const )?fn (\w+)", _block(source, m.end() - 1)))
            if not emitted:
                continue
            invocation = re.compile(
                r"\b" + m.group(1) + r"!\s*[\{\(]\s*(?:#\[[^\]]*\]\s*|///[^\n]*\n\s*)*(?:(?:normalized|exact);\s*)?(\w+)"
            )
            for inv in invocation.finditer(source):
                self.by_macro.setdefault(inv.group(1), set()).update(emitted)

        # Every enum's variants and their payload types, so a Python class that
        # dispatches over the enum counts what its variants carry.
        self.variants: dict[str, list[tuple[str, str | None]]] = {}
        for m in re.finditer(r"\bpub enum (\w+)\b[^{;]*\{", source):
            body = _own_items(_block(source, m.end() - 1))
            for line in body.split("\n"):
                v = re.match(r"\s*(?:#\[[^\]]*\]\s*)?([A-Z]\w*)\s*(?:\(\s*(?:Box<)?([\w:]+))?", line)
                if v:
                    payload = v.group(2).split("::")[-1] if v.group(2) else None
                    self.variants.setdefault(m.group(1), []).append((v.group(1), payload))
        # The products! invocation supplies the variant payloads of AnyInstrument.
        for invocation in re.finditer(r"\bproducts!\s*\{\s*\$", source):
            body = _block(source, source.index("{", invocation.start()))
            for variant, payload in re.findall(r"(?m)^\s*([A-Z]\w*)\((?:Box<)?([\w:]+)>?\)\s*=>", body):
                self.variants.setdefault("AnyInstrument", []).append((variant, payload.split("::")[-1]))
        # The type a `view()` returns, where the core makes its AD reads.
        self.views: dict[str, str] = {}

        # Every struct's public fields, indexed once.
        self.struct_fields: dict[str, set[str]] = {}
        for m in re.finditer(r"\bpub struct (\w+)\b[^{;(]*\{", source):
            self.struct_fields.setdefault(m.group(1), set()).update(
                re.findall(r"\bpub (\w+)\s*:", _own_items(_block(source, m.end() - 1)))
            )
        # Every impl block, indexed once by the type it is for.
        self.impls: dict[str, set[str]] = {}
        header = re.compile(
            r"\bimpl(?:<[^{]*?>)?\s+(?:([\w:]+)(?:<[^{]*?>)?\s+for\s+)?(?:dyn\s+)?(?:[\w:]+::)?(\w+)"
            r"(?:<[^{]*?>)?\s*(?:where[^{]*)?\{"
        )
        for m in header.finditer(source):
            trait, ty = m.group(1), m.group(2)
            body = _own_items(_block(source, m.end() - 1))
            got = self.impls.setdefault(ty, set())
            if trait:
                got |= set(re.findall(r"\bfn (\w+)", body))
                got |= self.traits.get(trait.split("::")[-1], set())
            else:
                got |= set(re.findall(r"\bpub (?:const )?fn (\w+)", body))
            # An inherent `view()` or a family's associated `View` type.
            view = re.search(
                r"\bpub fn view\s*<[^>]*>\s*\(\s*&self\s*\)\s*->\s*(\w+)"
                r"|\btype View\s*(?:<[^=]*?>)?\s*=\s*(\w+)",
                body,
            )
            if view:
                self.views[ty] = view.group(1) or view.group(2)

    def members(self, ty: str, _seen: frozenset[str] = frozenset()) -> set[str]:
        """The type's own members, plus its variants' and its view's."""
        if ty in _seen:
            return set()
        seen = _seen | {ty}
        have = (
            self.by_macro.get(ty, set())
            | self.traits.get(ty, set())
            | self.impls.get(ty, set())
            | self.fields(ty)
        )
        for variant, payload in self.variants.get(ty, ()):
            have.add(_snake(variant))
            if payload in self.types:
                # A Python constructor is named for the variant or for its type.
                have.add(_snake(payload))
                have |= self.members(payload, seen)
        if (view := self.views.get(ty)) is not None:
            have |= self.members(view, seen)
        return have

    def fields(self, ty: str) -> set[str]:
        return self.struct_fields.get(ty, set())


def read_gaps(text: str) -> dict[str, tuple[str, str]]:
    """`Class.method -> (kind, reason)` from the known-gaps file."""
    listed: dict[str, tuple[str, str]] = {}
    for n, line in enumerate(text.split("\n"), 1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split(None, 2)
        assert len(parts) >= 2, f"parity_gaps.txt:{n}: `Class.method kind [reason]`, got {line!r}"
        pair, kind = parts[0], parts[1]
        reason = parts[2] if len(parts) > 2 else ""
        assert kind in KINDS, f"parity_gaps.txt:{n}: kind {kind!r} is not one of {sorted(KINDS)}"
        assert reason, f"parity_gaps.txt:{n}: every row states its reason; a {kind} row has none"
        assert pair not in listed, f"parity_gaps.txt:{n}: {pair} is listed twice"
        listed[pair] = (kind, reason)
    return listed


# --- the drift ------------------------------------------------------------------


def drift(classes, core: Core, listed, core_type=CORE_TYPE):
    unmapped, closed, misfiled = [], [], []
    for cls, methods in classes.items():
        if not methods:
            continue
        ty = core_type.get(cls, cls)
        if ty not in core.types:
            unmapped.append(cls)
            continue
        have = core.members(ty)
        for method in sorted(set(methods)):
            pair = f"{cls}.{method}"
            kind = listed.get(pair, (None,))[0]
            if method in have:
                if kind in ("gap", "translated"):
                    closed.append(pair)
                elif kind == "field" and method not in core.fields(ty):
                    misfiled.append(pair)
    return unmapped, closed, misfiled


# --- the gate -------------------------------------------------------------------


@functools.cache
def _read():
    return stub_classes(source_seam.stub_text(50_000)), Core(source_seam.core_source(2_000_000))


def _inputs():
    classes, core = _read()
    return classes, core, read_gaps(source_seam.parity_gaps_text(2_000))


def test_documented_method_mappings_are_current():
    classes, core, listed = _inputs()
    assert sum(1 for m in classes.values() if m) >= 60, "the stub read reached too few classes"
    unmapped, closed, misfiled = drift(classes, core, listed)
    assert not unmapped, f"stub classes with no core type; map them in CORE_TYPE: {unmapped}"
    assert not closed, f"listed gaps the core has closed; remove them from parity_gaps.txt: {closed}"
    assert not misfiled, f"`field` rows naming no public field of the core type: {misfiled}"


def test_every_listed_pair_names_a_stub_method():
    classes, _, listed = _inputs()
    stale = [p for p in listed if p.split(".", 1)[1] not in classes.get(p.split(".", 1)[0], [])]
    assert not stale, f"parity_gaps.txt lists pairs the stub no longer has: {stale}"


def test_a_closed_gap_must_leave_the_list():
    classes, core, listed = _inputs()
    _, before, _ = drift(classes, core, listed)
    planted = {**listed, "MarketContext.curve": ("gap", "")}
    _, after, _ = drift(classes, core, planted)
    assert sorted(set(after) - set(before)) == ["MarketContext.curve"]


def test_an_unmapped_class_fails():
    classes, core, listed = _inputs()
    planted = {**classes, "NoSuchCoreType": ["value"]}
    unmapped, _, _ = drift(planted, core, listed)
    assert "NoSuchCoreType" in unmapped


def test_macro_and_trait_members_count():
    """The two members a plain `impl` scan misses: a vocabulary `code()` the
    `impl_vocabulary!` macro emits, and a trait's default method."""
    _, core, _ = _inputs()
    assert "code" in core.members("OptionKind")
    assert "is_business_day" in core.members("Calendar")


def test_instrument_dispatch_includes_boxed_product_methods():
    _, core, _ = _inputs()
    assert "optionlet_greeks" in core.members("AnyInstrument")
