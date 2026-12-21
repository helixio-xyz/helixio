"""The single-asset repack note through the package: building and booking it
from both roles, conservation of the collateral, the gap charge and its rows,
the credit-intensity pin, and the refusals.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import on

D = datetime.date
VALUATION = D(2026, 1, 1)
ISSUER = "ACME/SeniorUnSec/XR14/USD"
FACE = 1_000_000.0
INDEX = "USD-SOFR-TERM-3M"


def curve() -> hlx.curves.DiscountCurve:
    nodes = [(D(2026 + i, 1, 1), math.exp(-0.033 * (D(2026 + i, 1, 1) - VALUATION).days / 365.0)) for i in range(1, 16)]
    return hlx.curves.DiscountCurve(VALUATION, nodes)


def market(correlation=None) -> hlx.MarketContext:
    c = curve()
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", c)
        .with_projection(INDEX, c)
        .with_credit_curve(ISSUER, hlx.curves.SurvivalCurve.flat_hazard(VALUATION, 0.03), 0.4)
        .with_hull_white("USD", 0.03, 0.01)
    )
    if correlation is not None:
        m = m.with_credit_intensity(ISSUER, "USD", 0.2, 0.01, correlation)
    return m


def swap() -> hlx.Instrument:
    bond = hlx.products.callable_bond(
        hlx.products.fixed_rate_bond(
            "USD", D(2026, 2, 2), D(2036, 2, 2), coupon=0.05, frequency="Annual", day_count="30/360", face=FACE
        ),
        [],
    )
    return hlx.products.asset_swap(
        bond, D(2026, 2, 2), INDEX, "3M", notional=FACE, dirty_price=100.0, spread=0.008
    )


def note(**kw) -> hlx.Instrument:
    return hlx.products.repack_note(swap(), ISSUER, notional=FACE, **kw)


def collateral() -> hlx.Instrument:
    """The same bond, credit-tagged: its risky value is what the SPV holds."""
    return hlx.products.callable_bond(
        hlx.products.fixed_rate_bond(
            "USD", D(2026, 2, 2), D(2036, 2, 2), coupon=0.05, frequency="Annual", day_count="30/360", face=FACE
        ),
        [],
        issuer=ISSUER,
    )


def test_both_roles_book_price_and_conserve_the_collateral():
    for engine, m in (("independent", market()), ("correlated", market(-0.4))):
        bank = note(engine=engine)
        notes = note(engine=engine, repack_role=hlx.products.RepackRole.Noteholder)
        assert bank.product().code() == "RepackNote"
        assert hlx.credit.repack_gap(bank, m).charge() > 0.0
        book = hlx.Book().add("SWAP", bank, 1.0).add("NOTES", notes, FACE)
        # The bank and all the notes together hold exactly the collateral.
        assert on(book, m).npv() == pytest.approx(collateral().npv(m), rel=1e-10)


def test_the_rows_sum_to_the_charge():
    gap = hlx.credit.repack_gap(note(engine="correlated"), market(-0.3))
    rows = gap.records()
    assert rows.columns == ["date", "default_probability", "expected_gap", "contribution"]
    assert sum(rows["contribution"]) == pytest.approx(gap.charge(), rel=1e-12)
    assert len(rows["date"]) == 40
    assert "GapCharge" in repr(gap)


def test_zero_correlation_is_the_independent_engine():
    independent = hlx.credit.repack_gap(note(), market()).charge()
    correlated = hlx.credit.repack_gap(note(engine="correlated"), market(0.0)).charge()
    assert correlated == pytest.approx(independent, rel=1e-12)


def test_the_intensity_labels_are_listed():
    labels = [key for kind, key in market(0.2).contents() if kind == "watched"]
    for label in (
        f"CR-{ISSUER}-INTENSITY-MEAN-REVERSION",
        f"CR-{ISSUER}-INTENSITY-VOL",
        f"CORR-IR:USD-CR:{ISSUER}",
    ):
        assert label in labels


def test_the_refusals():
    with pytest.raises(ValueError, match="notional"):
        hlx.products.repack_note(swap(), ISSUER, notional=2 * FACE)
    with pytest.raises(ValueError):
        note(repack_role="issuer")
    with pytest.raises(ValueError, match="trigger"):
        note(trigger=hlx.products.ValuationTrigger(1.2, [D(2027, 1, 1)], 10))
    triggered = note(trigger=hlx.products.ValuationTrigger(0.6, [D(2027, 1, 1)], 10))
    with pytest.raises(hlx.PricingError, match="simulation"):
        triggered.npv(market())
    with pytest.raises(hlx.PricingError, match="INTENSITY-MEAN-REVERSION"):
        note(engine="correlated").npv(market())
    with pytest.raises(ValueError, match="repack_gap takes a RepackNote, not a AssetSwap"):
        hlx.credit.repack_gap(swap(), market())


def test_the_independent_engine_still_needs_hull_white_and_says_so():
    c = curve()
    without = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", c)
        .with_projection(INDEX, c)
        .with_credit_curve(ISSUER, hlx.curves.SurvivalCurve.flat_hazard(VALUATION, 0.03), 0.4)
    )
    with pytest.raises(hlx.PricingError, match=r"HW-USD-MEAN-REVERSION.*with_hull_white\(USD\).*repack note"):
        note().npv(without)
