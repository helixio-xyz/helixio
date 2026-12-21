"""`payment_in_kind_bond(..., accrual_calendar=)`: every capitalisation
accrues over its rolled period; and `settlement_days=` with
`bonds.settlement_date`."""

import datetime

import helixio as hlx

D = datetime.date


def _pik(**kwargs) -> hlx.Instrument:
    return hlx.products.payment_in_kind_bond(
        "EUR", D(2021, 2, 8), D(2026, 2, 8), rate=0.03, frequency="SemiAnnual",
        day_count="30/360", face=10_000.0, **kwargs)


def test_a_pik_capitalises_on_rolled_boundaries():
    """A payment-in-kind bond: its final payment, 11606.36,
    holds only on the TARGET/Following schedule."""
    rolled = _pik(accrual_calendar=hlx.Calendar("TARGET"), business_day_convention="following")
    assert round(hlx.bonds.pik_accreted_redemption(rolled) * 100.0, 2) == 11606.36
    assert round(hlx.bonds.pik_accreted_redemption(_pik()) * 100.0, 2) == 11605.41
    # 2021-08-08 is a Sunday: the first capitalisation lands on the Monday.
    assert hlx.bonds.pik_capitalisations(rolled).to_dict()["date"][0] == D(2021, 8, 9)


def test_a_pik_settles_on_its_lag():
    """T+3 on TARGET from 2023-04-28 steps over the 1 May holiday."""
    pik = _pik(settlement_days=3, settlement_calendar=hlx.Calendar("TARGET"))
    assert hlx.bonds.settlement_date(pik, D(2023, 4, 28)) == D(2023, 5, 4)
    assert hlx.bonds.settlement_date(_pik(), D(2023, 4, 28)) == D(2023, 4, 28)
    assert hlx.bonds.settlement_date(pik, D(2020, 1, 1)) == D(2021, 2, 8)
