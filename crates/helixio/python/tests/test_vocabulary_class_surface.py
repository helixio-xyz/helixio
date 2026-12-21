"""Every vocabulary class has one surface.

Whichever way a class was produced, generated from a core declaration or
written by hand because a member carries a value, a caller lists its members,
builds one from a spelling by `parse` and by calling the class, reads its
code, prints it as that code, and keys a dictionary with it. A member equals
itself and never its spelling.
"""

import importlib
import inspect
import pkgutil

import pytest

import helixio as hlx

#: Written by hand, because a member carries a value. Each is held to the
#: surface by name, so one that lost `members` could not leave the sweep unseen.
#: Open sets with named members: any other code is a member too.
OPEN = {"CentralBank"}

HAND_WRITTEN = {"Frequency", "RollConvention", "DayCountFraction", "Measure", "Scale", "Interpolation"}


def _vocabulary_classes() -> dict[str, type]:
    """Every class on the package that lists members: the vocabulary classes."""
    found: dict[str, type] = {}
    modules = [hlx] + [
        importlib.import_module(info.name)
        for info in pkgutil.walk_packages(hlx.__path__, "helixio.")
    ]
    for module in modules:
        for name, value in vars(module).items():
            if inspect.isclass(value) and hasattr(value, "members") and hasattr(value, "code"):
                found[name] = value
    return found


CLASSES = _vocabulary_classes()


def test_the_sweep_sees_the_classes_written_by_hand():
    assert HAND_WRITTEN <= set(CLASSES), HAND_WRITTEN - set(CLASSES)
    assert len(CLASSES) >= 66


@pytest.mark.parametrize("name", sorted(CLASSES))
def test_a_vocabulary_class_has_the_whole_surface(name):
    cls = CLASSES[name]
    members = cls.members()
    assert members, name
    assert len({repr(m) for m in members}) == len(members), name
    for member in members:
        assert isinstance(member, cls)
        code = member.code()
        assert isinstance(code, str) and code
        assert str(member) == code
        # Both constructions read a spelling back to the member.
        assert cls.parse(code) == member
        assert cls(code) == member
        # `Class.Member`, and the member is on the class under that name.
        head, _, tail = repr(member).partition(".")
        assert head == name and getattr(cls, tail) == member
        # A dictionary key, equal to itself and not to its spelling.
        assert {member: 1}[cls.parse(code)] == 1
        assert member == member
        assert member != code
    # An open set reads any code as a member; only an empty one names nothing.
    refused = "" if name in OPEN else "no such spelling"
    with pytest.raises(ValueError):
        cls.parse(refused)
    with pytest.raises(ValueError):
        cls(refused)


def test_the_package_docstring_states_the_surface_and_the_rule():
    doc = " ".join(hlx.__doc__.split())
    for phrase in (
        "A convention is its class member or its spelling",
        "``Class.members()``",
        "``Class.parse(spelling)``",
        "``Class(spelling)``",
        "``member.code()``",
        "never equal to its spelling",
    ):
        assert phrase in doc, phrase
    # What the docstring says, the classes do.
    frequency = hlx.dates.Frequency
    assert frequency.SemiAnnual == frequency("6M") == frequency.parse("semi_annual")
    assert str(hlx.dates.DayCountFraction.Act360) == "ACT/360"
    assert hlx.dates.DayCountFraction.Act360 != "ACT/360"
    assert hlx.curves.Interpolation.tension_spline(2.0).code() == "tensionspline"
