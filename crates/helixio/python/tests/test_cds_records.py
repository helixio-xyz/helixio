"""A CDS's `cashflow_records`: its premium leg as coupons with every detail,
its default leg with the notional each period protects, and the accrual on
default and settlements beside them, so the `pv` column is the swap's value.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import math

import helixio as hlx

from support import TRADE, credit_market


def cds(buys: bool) -> hlx.Instrument:
    return hlx.products.credit_default_swap(
        TRADE, "ACME", "USD", "5Y", notional=10_000_000.0, coupon=0.01, side="buyer" if buys else "seller")


def test_a_cds_tables_both_legs_and_reconciles():
    market = credit_market("ACME", 0.02, 0.40)
    buyer = cds(True)
    rows = buyer.cashflow_records(market).to_dict()
    kinds = rows["kind"]
    premium = [i for i, k in enumerate(kinds) if k == "Premium"]
    protection = [i for i, k in enumerate(kinds) if k == "Protection"]
    assert premium and len(protection) == len(premium)
    assert math.isclose(sum(rows["pv"]), buyer.npv(market), rel_tol=1e-12)
    for i in premium:
        assert rows["direction"][i] == "pay" and rows["leg"][i] == 0.0
        assert rows["payment_date"][i] is not None and rows["rate"][i] == 0.01
        # The survival a coupon is weighted by, read back from its row.
        survival = rows["pv"][i] / -(rows["amount"][i] * rows["discount_factor"][i])
        assert 0.0 < survival < 1.0
    for i in protection:
        assert rows["direction"][i] == "receive" and rows["leg"][i] == 1.0
        assert rows["notional"][i] == 10_000_000.0
        assert math.isclose(rows["amount"][i], 10_000_000.0 * 0.6)
        assert rows["payment_date"][i] is None and rows["pv"][i] > 0.0
    seller = cds(False).cashflow_records(market).to_dict()
    assert seller["kind"] == kinds
    assert all(math.isclose(a, -b, rel_tol=1e-15) for a, b in zip(seller["pv"], rows["pv"]))


def test_an_index_cds_tables_its_legs_at_its_factor():
    """The index contract's rows at its remaining fraction: notionals scaled,
    and the `pv` column the index's value."""
    market = credit_market("CDX.NA.IG.45v1", 0.02, 0.40)

    def index(factor):
        return hlx.products.index_credit_default_swap(
            "CDX.NA.IG", TRADE, 45, "5Y", notional=10_000_000.0, index_factor=factor)

    whole = index(1.0).cashflow_records(market).to_dict()
    part = index(0.96)
    rows = part.cashflow_records(market).to_dict()
    assert rows["kind"] == whole["kind"]
    assert all(math.isclose(a, 0.96 * b) for a, b in zip(rows["notional"], whole["notional"]))
    assert math.isclose(sum(rows["pv"]), part.npv(market), rel_tol=1e-12)
