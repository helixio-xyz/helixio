"""A credit curve is keyed by its printed
identity — `ENTITY/SENIORITY/DOCCLAUSE/CCY` or `FAMILY.SERIESvVERSION` — so an
issuer's tiers and currencies and an index's versions are held side by side,
a bare entity is refused, the template supplies the standard tier, and a
scenario, a surface and a refusal all address the same spelling.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import datetime

import pytest

import helixio as hlx

from support import TRADE, flat_curve, on

D = datetime.date
SENIOR = "ACME/SeniorUnSec/XR14/USD"
SUB = "ACME/SubTier2/XR14/USD"
SENIOR_EUR = "ACME/SeniorUnSec/XR14/EUR"
EXPIRY = D(2026, 11, 20)
TENORS = (1, 3, 5, 7)


def discount():
    return flat_curve(TRADE, 0.03, [D(2032, 6, 20), D(2037, 6, 20)])


def base():
    return hlx.MarketContext(TRADE).with_discount("USD", discount()).with_discount("EUR", discount())


def hazard(rate):
    return hlx.curves.SurvivalCurve.flat_hazard(TRADE, rate)


def cds(reference="ACME", currency="USD", tenor=5, coupon=0.01):
    return hlx.products.credit_default_swap(TRADE, reference, currency, f"{tenor}Y", notional=1e7, coupon=coupon)


def test_two_tiers_of_one_issuer_are_held_and_read_back_apart():
    m = base().with_credit_curve(SENIOR, hazard(0.02), 0.4).with_credit_curve(SUB, hazard(0.06), 0.2)
    assert ("credit", SENIOR) in m.contents() and ("credit", SUB) in m.contents()
    _, senior_recovery = m.credit_curve(SENIOR)
    _, sub_recovery = m.credit_curve(SUB)
    assert (senior_recovery, sub_recovery) == (0.4, 0.2)
    senior, sub = cds(), cds("ACME/SubTier2/XR14")
    assert ("credit_entity", SUB) in sub.market_data_needs()
    assert senior.npv(m) == cds().npv(base().with_credit_curve(SENIOR, hazard(0.02), 0.4))
    assert sub.npv(m) == sub.npv(base().with_credit_curve(SUB, hazard(0.06), 0.2))
    assert abs(senior.npv(m) - sub.npv(m)) > 1.0


def test_two_currencies_of_one_issuer_resolve_apart():
    m = base().with_credit_curve(SENIOR, hazard(0.02), 0.4).with_credit_curve(SENIOR_EUR, hazard(0.03), 0.4)
    in_eur = cds(currency="EUR")
    assert ("credit_entity", SENIOR_EUR) in in_eur.market_data_needs()
    assert in_eur.npv(m) == in_eur.npv(base().with_credit_curve(SENIOR_EUR, hazard(0.03), 0.4))
    for contract, own, other in ((cds(), SENIOR, SENIOR_EUR), (in_eur, SENIOR_EUR, SENIOR)):
        rows = dict(on(hlx.Book().add("cds", contract, 1.0), m).credit_bumps("recovery", 0.01).to_rows())
        assert rows[own] < 0.0 and rows[other] == 0.0


def test_two_versions_of_one_index_are_two_curves():
    original = hlx.products.index_credit_default_swap("CDX.NA.IG", TRADE, 45, "5Y", notional=1e7, side="buyer")
    after, _ = hlx.credit.after_credit_event(original, "ONE-OF-125", 1 / 125, 0.40, D(2026, 7, 10))
    assert ("credit_entity", "CDX.NA.IG.45v1") in original.market_data_needs()
    assert ("credit_entity", "CDX.NA.IG.45v2") in after.market_data_needs()
    both = base().with_credit_curve("CDX.NA.IG.45v1", hazard(0.012), 0.4).with_credit_curve("CDX.NA.IG.45v2", hazard(0.030), 0.4)
    v1_only = base().with_credit_curve("CDX.NA.IG.45v1", hazard(0.012), 0.4)
    assert original.npv(both) == original.npv(v1_only)
    assert after.npv(both) == after.npv(base().with_credit_curve("CDX.NA.IG.45v2", hazard(0.030), 0.4))
    with pytest.raises(hlx.MissingMarketInputError, match=r"credit\(CDX.NA.IG.45v2\).*holds credit\(CDX.NA.IG.45v1\)"):
        after.npv(v1_only)


def test_a_bare_entity_is_refused_naming_both_forms():
    with pytest.raises(ValueError, match=r"ENTITY/SENIORITY/DOCCLAUSE/CCY.*FAMILY\.SERIESvVERSION"):
        base().with_credit_curve("ACME", hazard(0.02), 0.4)
    with pytest.raises(ValueError, match=r"FAMILY\.SERIESvVERSION"):
        base().credit_curve("CDX.NA.IG.45")
    with pytest.raises(ValueError, match=r"FAMILY\.SERIESvVERSION"):
        hlx.Scenario("s").shift("credit_quotes(ACME)", 0.001)
    # An unknown clause is the vocabulary's refusal, listing its spellings.
    with pytest.raises(ValueError, match=r"XR03.*MM14"):
        base().with_credit_curve("ACME/SeniorUnSec/XR03/USD", hazard(0.02), 0.4)


def test_the_template_supplies_the_tier_and_the_reference_may_state_another():
    assert ("credit_entity", SENIOR) in cds().market_data_needs()
    assert ("credit_entity", "ACME/SeniorUnSec/XR14/EUR") in cds(currency="EUR").market_data_needs()
    assert ("credit_entity", "ACME/SubTier2/MM14/USD") in cds("ACME/SubTier2/MM14").market_data_needs()
    with pytest.raises(ValueError, match="SubTier2"):
        cds("ACME/Mezzanine/XR14")


def test_a_mark_is_refused_under_a_names_identity():
    for pin in (
        lambda m: m.with_recovery_floor(SENIOR, 0.1),
        lambda m: m.with_copula_dof(SENIOR, 5.0, 7.0),
        lambda m: m.with_base_correlation(SENIOR, hlx.curves.BaseCorrelation.flat(0.3)),
    ):
        with pytest.raises(ValueError, match=r"FAMILY\.SERIESvVERSION"):
            pin(base())


def calibrated(quotes, sub_hazard):
    calibration_instruments = [(dict(cds(tenor=t, coupon=q).contract_dates())["maturity"], cds(tenor=t, coupon=q), q) for t, q in zip(TENORS, quotes)]
    curve = hlx.calibration.survival(TRADE, calibration_instruments, discount=discount(), recovery=0.4).curve()
    return base().with_credit_curve(SENIOR, curve, 0.4).with_credit_curve(SUB, hazard(sub_hazard), 0.2)


def test_only_the_named_tiers_quotes_move():
    quoted = base().with_credit_curve(SENIOR, hazard(0.015), 0.4)
    quotes = [cds(tenor=t).par_rate(quoted) for t in TENORS]
    m = calibrated(quotes, 0.05)
    wider = m.under(hlx.Scenario("wide").shift(f"credit_quotes({SENIOR})", 0.001))
    sub, senior = cds("ACME/SubTier2/XR14", tenor=4), cds(tenor=4)
    assert sub.npv(wider) == sub.npv(m)
    assert senior.npv(wider) == pytest.approx(senior.npv(calibrated([q + 0.001 for q in quotes], 0.05)), rel=1e-12)
    assert senior.npv(wider) != senior.npv(m)
    with pytest.raises(ValueError, match=rf"credit_quotes\({SUB}\).*no ladder"):
        m.under(hlx.Scenario("sub").shift(f"credit_quotes({SUB})", 0.001))


def test_the_vol_surface_follows_the_tier():
    m = (
        base()
        .with_credit_curve(SENIOR, hazard(0.02), 0.4)
        .with_credit_curve(SUB, hazard(0.06), 0.2)
        .with_credit_vols(SENIOR, hlx.vols.CreditVolSurface.flat(0.45))
        .with_credit_vols(SUB, hlx.vols.CreditVolSurface.flat(0.60))
    )
    underlying = hlx.products.credit_default_swap(EXPIRY, "ACME/SubTier2/XR14", "USD", "5Y", notional=1e7, coupon=0.01)
    option = hlx.products.credit_default_swap_option(underlying, EXPIRY, strike=0.011, side="payer")
    kernel = hlx.credit.cds_option_value(underlying, EXPIRY, strike=0.011, vol=0.60, side="payer", market=m).npv
    assert option.npv(m) == pytest.approx(kernel, rel=1e-12)
    assert ("credit_vol", SUB) in option.market_data_needs()
    senior_surface_only = (
        base()
        .with_credit_curve(SENIOR, hazard(0.02), 0.4)
        .with_credit_curve(SUB, hazard(0.06), 0.2)
        .with_credit_vols(SENIOR, hlx.vols.CreditVolSurface.flat(0.45))
    )
    with pytest.raises(hlx.MissingMarketInputError, match=SUB):
        option.npv(senior_surface_only)


def test_the_refusal_names_the_missing_identity_and_lists_the_held_one():
    senior_only = base().with_credit_curve(SENIOR, hazard(0.02), 0.4)
    with pytest.raises(hlx.MissingMarketInputError, match=rf"credit\({SUB}\).*holds credit\({SENIOR}\)"):
        cds("ACME/SubTier2/XR14").npv(senior_only)
