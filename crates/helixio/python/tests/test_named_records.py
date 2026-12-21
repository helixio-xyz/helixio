"""A structured input is a dict keyed by field name.

A positional tuple makes the caller remember an order the signature never
shows. Every record names its fields, refuses a key it does not know, names
the one it misses, refuses the tuple it replaced, and is read back as the
record its constructor takes.
"""

import datetime as dt
import pickle

import pytest

import helixio as hlx

D = dt.date


def spec(**terms):
    return hlx.bonds.BondSpec(
        "X", "USD", D(2026, 1, 15), D(2036, 1, 15), coupon=0.02, frequency="SemiAnnual",
        day_count="ACT/ACT.ICMA", **terms,
    )


def bond():
    return hlx.products.fixed_rate_bond(
        "USD", D(2026, 1, 15), D(2036, 1, 15), coupon=0.04, frequency="SemiAnnual", day_count="30/360"
    )


LINKER = {"index": "US-CPI-U", "base_index": 200.0, "lag_months": 3,
          "index_interpolation": "interpolated", "redemption_floor": True}
SWITCH = {"date": D(2031, 1, 15), "index": "USD-SOFR", "margin": 0.01}
ROLL = {"convention": "MODFOLLOWING", "calendar": "HKHK"}

RECORDS = {
    "linker": (lambda r: spec(linker=r), LINKER, "base_index"),
    "switch": (lambda r: spec(switch=r), SWITCH, "margin"),
    "accrual_roll": (lambda r: spec(accrual_roll=r), ROLL, "calendar"),
    "ex_div": (lambda r: spec(ex_div=r), {"days": 7, "day_type": "Business"}, "days"),
    "a call schedule row": (
        lambda r: hlx.products.callable_bond(bond(), [r]),
        {"date": D(2030, 1, 15), "price": 100.0, "kind": "call"}, "kind",
    ),
    "a basket row": (
        lambda r: hlx.products.bond_future(D(2026, 12, 31), [r]),
        {"bond": bond(), "conversion_factor": 0.85}, "conversion_factor",
    ),
    "a basket constituent": (
        lambda r: hlx.products.bond_basket_total_return_swap(
            [r], notional=1e6, reset_schedule=[D(2026, 3, 1), D(2026, 6, 1)], repo_key="GC"),
        {"bond": bond(), "weight": 1.0, "initial_price": 99.0}, "weight",
    ),
    "an equity basket constituent": (
        lambda r: hlx.products.equity_basket_total_return_swap(
            [r], "USD", reset_schedule=[D(2026, 3, 1), D(2026, 6, 1)], funding_rate=0.03),
        {"equity": "ACME", "quantity": 100.0, "initial_price": 50.0}, "quantity",
    ),
}


@pytest.mark.parametrize("what", sorted(RECORDS))
def test_a_record_is_taken_by_field_name(what):
    build, record, _ = RECORDS[what]
    build(record)
    build(dict(reversed(list(record.items())))), "the order of the keys says nothing"


@pytest.mark.parametrize("what", sorted(RECORDS))
def test_an_unknown_key_is_refused_by_name(what):
    build, record, _ = RECORDS[what]
    with pytest.raises(ValueError, match=f'{what} has no key "colour": its keys are'):
        build({**record, "colour": "red"})


@pytest.mark.parametrize("what", sorted(RECORDS))
def test_a_missing_key_is_refused_by_name(what):
    build, record, key = RECORDS[what]
    short = {k: v for k, v in record.items() if k != key}
    with pytest.raises(ValueError, match=f'{what} states no "{key}"'):
        build(short)


@pytest.mark.parametrize("what", sorted(RECORDS))
def test_the_tuple_it_replaced_is_refused(what):
    build, record, _ = RECORDS[what]
    with pytest.raises(TypeError, match=f"{what} is a dict with keys .*, not a tuple"):
        build(tuple(record.values()))


def test_a_field_of_the_wrong_type_names_the_record_and_the_field():
    with pytest.raises(TypeError, match='switch\'s "margin"'):
        spec(switch={**SWITCH, "margin": "wide"})
    with pytest.raises(ValueError, match="sideways"):
        hlx.products.callable_bond(bond(), [{"date": D(2030, 1, 15), "price": 100.0, "kind": "sideways"}])


def test_a_reader_returns_the_record_its_constructor_takes():
    stated = spec(linker=LINKER, accrual_roll=ROLL)
    assert stated.linker == LINKER and stated.accrual_roll == ROLL
    assert spec(linker=stated.linker, accrual_roll=stated.accrual_roll) == stated
    switched = spec(switch=SWITCH)
    assert switched.switch == SWITCH
    assert spec(switch=switched.switch) == switched
    assert spec().linker is None and spec().switch is None and spec().accrual_roll is None


def test_an_optional_key_may_be_left_out_or_none():
    future = hlx.products.bond_future
    keyed = future(D(2026, 12, 31), [{"bond": bond(), "conversion_factor": 0.85, "key": "UST"}])
    assert keyed.keys() == ["UST"]
    assert future(D(2026, 12, 31), [{"bond": bond(), "conversion_factor": 0.85}]).keys() == ["0"]
    assert future(D(2026, 12, 31), [{"bond": bond(), "conversion_factor": 0.85, "key": None}]).keys() == ["0"]
    clean = hlx.products.callable_bond(bond(), [{"date": D(2030, 1, 15), "price": 100.0, "kind": "call"}])
    stated = hlx.products.callable_bond(
        bond(), [{"date": D(2030, 1, 15), "price": 100.0, "kind": "call", "basis": "clean"}])
    assert pickle.dumps(clean) == pickle.dumps(stated), "clean is the basis unless said"
