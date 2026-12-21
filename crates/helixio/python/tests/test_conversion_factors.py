"""Exchange conversion factors from Python.

The CME and Eurex (EUR, BTP and CHF) formulas price a bond at
the contract's notional coupon, so a bond paying it is worth about par.
"""

import datetime

import pytest

import helixio as hlx

D = datetime.date


def test_a_coupon_at_the_notional_is_about_par():
    cme = hlx.products.cme_conversion_factor(0.06, D(2036, 5, 15), D(2026, 3, 1), rounding="quarter")
    assert cme == pytest.approx(1.0, abs=2e-3)
    eurex = hlx.products.eurex_conversion_factor(
        0.06, D(2035, 1, 4), D(2026, 1, 4), interest_start=D(2020, 1, 4), first_coupon=D(2021, 1, 4)
    )
    assert eurex == pytest.approx(1.0, abs=1e-6)
    btp = hlx.products.eurex_btp_conversion_factor(
        0.06, D(2035, 3, 1), D(2026, 9, 1), interest_start=D(2020, 3, 1), first_coupon=D(2020, 9, 1)
    )
    assert btp == pytest.approx(1.0, abs=1e-4)
    chf = hlx.products.eurex_chf_conversion_factor(0.06, D(2035, 6, 20), D(2026, 6, 20), notional_coupon=0.06)
    assert chf == pytest.approx(1.0, abs=1e-14)


def test_the_rounding_rule_decides_how_much_maturity_counts():
    # Made-up bond, not a market record: a 4.125% maturing 15 February 2041,
    # delivered into June 2027 — thirteen years and eight months out.
    coupon, maturity, delivery = 0.04125, D(2041, 2, 15), D(2027, 6, 1)
    by_month = hlx.products.cme_conversion_factor(coupon, maturity, delivery, rounding="month")
    by_quarter = hlx.products.cme_conversion_factor(coupon, maturity, delivery, rounding="quarter")
    # Below the 6% notional the bond is worth less than par, and less the
    # longer it runs: the month rule keeps the two months the quarter rule drops.
    assert by_month < by_quarter < 1.0
    # A maturity already on a quarter leaves the two rules nothing to disagree on.
    on_quarter = D(2040, 12, 15)
    assert hlx.products.cme_conversion_factor(coupon, on_quarter, delivery, rounding="month") == hlx.products.cme_conversion_factor(coupon, on_quarter, delivery, rounding="quarter")
    # The vocabulary is closed: a rule the exchange does not publish is refused.
    with pytest.raises(ValueError, match="CME maturity rounding"):
        hlx.products.cme_conversion_factor(coupon, maturity, delivery, rounding="week")


def test_every_factor_takes_the_bond_then_maturity_then_delivery():
    """One order across the exchanges, and one name for the delivery date; what
    a formula needs beyond those is stated by name."""
    import inspect

    expected = {
        "cme_conversion_factor": (["coupon", "maturity", "delivery"], ["rounding"]),
        "eurex_conversion_factor": (
            ["coupon", "maturity", "delivery"],
            ["interest_start", "first_coupon", "notional_coupon"],
        ),
        "eurex_btp_conversion_factor": (
            ["coupon", "maturity", "delivery"],
            ["interest_start", "first_coupon", "notional_coupon"],
        ),
        "eurex_chf_conversion_factor": (["coupon", "maturity", "delivery"], ["notional_coupon"]),
        "ice_gilt_conversion_factor": (["bond", "delivery"], ["notional_coupon"]),
    }
    for name, (positional, keyword) in expected.items():
        parameters = inspect.signature(getattr(hlx.products, name)).parameters.values()
        assert [p.name for p in parameters if p.kind is p.POSITIONAL_OR_KEYWORD] == positional, name
        assert [p.name for p in parameters if p.kind is p.KEYWORD_ONLY] == keyword, name
    # The dates are one type, so an old positional call must fail rather than
    # read an interest start as a maturity.
    with pytest.raises(TypeError):
        hlx.products.eurex_conversion_factor(0.06, D(2020, 1, 4), D(2021, 1, 4), D(2035, 1, 4), D(2026, 1, 4))
    with pytest.raises(TypeError):
        hlx.products.cme_conversion_factor(0.06, D(2036, 5, 15), D(2026, 3, 1), "quarter")
