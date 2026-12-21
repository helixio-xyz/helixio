"""A payment-in-kind bond's accretion reaches Python.

A PIK bond pays once, at maturity, so `cashflow_records` refuses it: a
capitalisation is not a cash flow. The accretion is computed in the
core: every capitalisation, the face on a date and the accreted redemption.
These hold the three crossings to the core's
arithmetic: each period grows the face by `1 + c·τ`, the face on a date
carries every capitalisation on or before it, and the redemption is the last
face per 100 of par.
"""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
FACE = 10_000.0


def _pik():
    return hlx.products.payment_in_kind_bond(
        "EUR", D(2021, 2, 8), D(2026, 2, 8), rate=0.03, frequency="SemiAnnual", day_count="30/360", face=FACE
    )


def test_each_capitalisation_grows_the_face_by_its_period():
    rows = hlx.bonds.pik_capitalisations(_pik()).to_dict()
    assert len(rows["date"]) == 10
    assert rows["date"][0] == D(2021, 8, 8) and rows["date"][-1] == D(2026, 2, 8)
    face = FACE
    for before, after, rate, tau, amount in zip(
        rows["face_before"], rows["face_after"], rows["rate"],
        rows["year_fraction"], rows["amount"],
    ):
        assert before == face
        assert math.isclose(after, before * (1 + rate * tau), rel_tol=1e-15)
        assert math.isclose(amount, after - before, rel_tol=1e-12)
        face = after


def test_the_face_on_a_date_carries_every_capitalisation_before_it():
    pik = _pik()
    rows = hlx.bonds.pik_capitalisations(pik).to_dict()
    assert hlx.bonds.pik_accreted_face(pik, D(2021, 8, 7)) == FACE
    # The face on a date is par times the product of the factors; the table
    # multiplies period by period. The same number to round-off.
    assert math.isclose(hlx.bonds.pik_accreted_face(pik, D(2021, 8, 8)), rows["face_after"][0], rel_tol=1e-15)
    assert math.isclose(hlx.bonds.pik_accreted_face(pik, D(2023, 5, 4)), rows["face_after"][3], rel_tol=1e-15)
    assert math.isclose(hlx.bonds.pik_accreted_face(pik, D(2023, 2, 7)), rows["face_after"][2], rel_tol=1e-15)


def test_the_redemption_is_the_last_face_per_100_of_par():
    pik = _pik()
    last = hlx.bonds.pik_capitalisations(pik).to_dict()["face_after"][-1]
    assert math.isclose(hlx.bonds.pik_accreted_redemption(pik), last * 100 / FACE, rel_tol=1e-15)


def test_another_product_is_refused_by_name():
    bond = hlx.products.fixed_rate_bond(
        "EUR", D(2021, 2, 8), D(2026, 2, 8), coupon=0.03, frequency="SemiAnnual", day_count="30/360", face=FACE
    )
    instrument = hlx.products.callable_bond(bond, [])
    with pytest.raises(ValueError, match="capitalisations takes a PaymentInKindBond, not a CallableBond"):
        hlx.bonds.pik_capitalisations(instrument)
