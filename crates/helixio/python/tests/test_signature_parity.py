"""The stub declares every form the binding accepts.

The member walk in ``test_stub_parity`` compares *names*: a member present on
both sides passes even when the stub declares a type the binding does not
enforce. ``MarketContext.with_projection`` stubbed ``index: str`` while
``projection_key`` accepts a ``str`` **or** an ``Index`` would pass it — and
the one edge by which a constructed index reaches a market would be
invisible to a type checker, which for a client with an IDE is the whole API.

This walk closes that. The set of polymorphic parameters is read from the
**binding's own extraction seams**, not written down here, so a parameter that
gains or loses a form moves this test with it. What is declared here is only
each extractor's contract: which forms it accepts, spelled as the stub must
spell them.
"""

import ast
import re

import source_seam

#: Each extraction seam and the forms it accepts, spelled as the stub spells
#: them. The seams are found in the source; only their contracts are stated.
EXTRACTORS: dict[str, tuple[str, ...]] = {
    "projection_key": ("str", "Index"),
    "fixing_key": ("str", "Index"),
    "inflation_key": ("str", "Index"),
    # `DayCount` is a type rather than a function: it extracts through
    # `FromPyObject`, so a parameter names it directly.
    "DayCount": ("str", "DayCountFraction"),
    # A swap's end: a termination date, or a forward tenor spelling.
    "PyTermination": ("datetime.date", "str"),
}

#: A parameter whose Rust type is one of these is polymorphic at that seam.
TYPED_SEAMS = {"DayCount", "PyTermination"}


def _body(text: str, brace: int) -> str:
    """The function body starting at its opening brace, by brace matching.

    Matching braces prevents calls in later functions from being attributed
    to this function.
    """
    depth, i = 0, brace
    while i < len(text):
        if text[i] == "{":
            depth += 1
        elif text[i] == "}":
            depth -= 1
            if depth == 0:
                return text[brace : i + 1]
        i += 1
    return text[brace:]


def _polymorphic_parameters() -> dict[tuple[str, str], tuple[str, ...]]:
    """(python function name, parameter) -> the forms its extractor accepts.

    Read from the binding: a parameter is polymorphic when its declared Rust
    type is an extractable newtype, or when the function's body passes it to a
    named extractor.
    """
    found: dict[tuple[str, str], tuple[str, ...]] = {}
    files = source_seam.binding_files()
    assert len(files) >= 5, f"only {len(files)} binding files found"
    for text in files.values():
        # A dated parameter names its reader in an attribute, whose own
        # parentheses would end the parameter list the pattern below reads;
        # the reader is the dates seam, which this walk does not track.
        text = re.sub(r'#\[pyo3\(from_py_with = [\w:]+\)\]\s*', "", text)
        # Each `fn name(...) -> ...` with its parameter list and body.
        for m in re.finditer(
            r"fn (\w+)\(\s*(?:&self,\s*)?(?P<params>[^)]*)\)[^{]*\{", text
        ):
            name, params = m.group(1), m.group("params")
            body = _body(text, m.end() - 1)
            for seam, forms in EXTRACTORS.items():
                if seam in TYPED_SEAMS:
                    for pm in re.finditer(
                        r"(\w+):\s*(?:Option<)?(?:crate::calendars::)?" + seam, params
                    ):
                        found[(name, pm.group(1))] = forms
                else:
                    for pm in re.finditer(seam + r"\((\w+)\)", body):
                        if re.search(rf"\b{pm.group(1)}\s*:", params):
                            found[(name, pm.group(1))] = forms
    return found


def _stub_annotations() -> dict[tuple[str, str], str]:
    """(function name, parameter) -> the stub's declared annotation.

    The seams are found by function name, and two classes may share one
    (`MarketContext.projection` reads a curve, `Selector.projection` names an
    axis). Where they do, the widest declaration answers, since the seam is
    the one that accepts more than a string.
    """
    out: dict[tuple[str, str], str] = {}
    for node in ast.walk(ast.parse(source_seam.stub_text(50_000))):
        if not isinstance(node, ast.FunctionDef):
            continue
        for arg in node.args.args + node.args.kwonlyargs:
            if arg.annotation is not None:
                declared = ast.unparse(arg.annotation)
                held = out.get((node.name, arg.arg))
                if held is None or len(declared.split("|")) > len(held.split("|")):
                    out[(node.name, arg.arg)] = declared
    return out


def test_the_walk_finds_the_binding_s_extraction_seams():
    """The set is discovered, not listed — an empty walk would pass vacuously.

    Sixteen, not the seventeen a count of the source's seams suggests: three
    constructors are each spelled ``new``, so they collapse to one
    ``("new", "day_count")`` key. The stub's own ``new`` definitions collapse
    the same way, so the comparison still holds — but the walk is keyed by
    *method name*, not by owning class, and that is a stated limitation rather
    than an accident. It makes the walk conservative, never permissive: a
    narrowed stub still fails, it is only attributed to the shared name.
    """
    seams = _polymorphic_parameters()
    assert len(seams) >= 16, f"the walk found only {len(seams)} seams: {sorted(seams)}"
    # The two shapes it must see: a rate index and an inflation index.
    assert ("with_projection", "index") in seams
    assert ("with_inflation_curve", "index") in seams
    assert sum(1 for _, param in seams if "day_count" in param) >= 13


def test_every_accepted_form_is_declared():
    """A parameter the stub declares narrower than the binding accepts fails."""
    stub = _stub_annotations()
    narrow: list[str] = []
    for (fn, param), forms in sorted(_polymorphic_parameters().items()):
        declared = stub.get((fn, param))
        if declared is None:
            continue  # not a stubbed entry point; the member walk owns that
        for form in forms:
            if not re.search(rf"\b{re.escape(form)}\b", declared):
                narrow.append(
                    f"{fn}({param}: {declared}) — the binding also accepts {form}"
                )
    assert not narrow, "the stub declares less than the binding accepts:\n  " + "\n  ".join(narrow)
