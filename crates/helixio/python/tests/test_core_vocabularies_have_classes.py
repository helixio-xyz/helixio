"""Every vocabulary the core parses from a spelling is a class in Python.

The core declares a vocabulary with `impl_vocabulary!` or
`impl_code_vocabulary!`. Each one a caller selects from is importable as a
class that lists its members, so a value can be named by member wherever its
spelling is taken. A vocabulary added to the core with no class fails here by
name.
"""

import re

import source_seam
from test_vocabulary_class_surface import CLASSES

#: The macro invocation's first token is the type, after an optional
#: `normalized;` marker naming the match rule.
_DECLARED = re.compile(r"impl_(?:code_)?vocabulary!\s*\{\s*(?:normalized;\s*)?([\w:]+)\s*,")

#: A core vocabulary whose Python class carries another name.
RENAMED = {
    "RiskAxis": "Axis",
    "YieldQuoteConvention": "YieldConvention",
}

#: A core vocabulary that reaches Python as something other than a class of
#: members, each with why.
NOT_A_CLASS = {
    "Sensitivity": "the first word of a measure's grammar; it crosses inside `Measure`",
}


def core_vocabularies() -> set[str]:
    source = source_seam.core_source(1_000_000)
    return {m.group(1).split("::")[-1] for m in _DECLARED.finditer(source)}


def without_a_class() -> list[str]:
    return sorted(
        name
        for name in core_vocabularies()
        if name not in NOT_A_CLASS and RENAMED.get(name, name) not in CLASSES
    )


def test_the_scan_reads_the_cores_declarations():
    declared = core_vocabularies()
    assert len(declared) >= 90, len(declared)
    assert {"Side", "DayCountFraction", "Frequency", "StubPeriodType"} <= declared


def test_every_core_vocabulary_has_a_python_class():
    missing = without_a_class()
    assert not missing, (
        f"{len(missing)} core vocabularies have no Python class; add one with "
        "`simple_vocabulary!`, or record why in NOT_A_CLASS:\n  " + "\n  ".join(missing)
    )


def test_an_exemption_names_a_live_vocabulary():
    declared = core_vocabularies()
    stale = sorted((set(RENAMED) | set(NOT_A_CLASS)) - declared)
    assert not stale, stale
    assert not [core for core, python in RENAMED.items() if python not in CLASSES]
