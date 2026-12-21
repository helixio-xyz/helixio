"""The credit family through the package: the single-name CDS, the index, the
note, the tranche and the basket, each at the figures the Rust tie-outs pin,
plus the construction refusals.

A credit product by family name; a builder option
is a keyword argument; a credit market values a CDS.

The index family is a public market name; the figures here are made up, not a
market record.
"""

import datetime

import pytest

import helixio as hlx

from support import NOTIONAL, TRADE, credit_market, flat_curve, on, risk_pair


def discount() -> hlx.curves.DiscountCurve:
    return flat_curve(TRADE, 0.03, [datetime.date(2032, 6, 20), datetime.date(2037, 6, 20)])


def cds(coupon: float = 0.01, **kwargs) -> hlx.Instrument:
    return hlx.products.credit_default_swap(TRADE, "ACME", "USD", "5Y", notional=NOTIONAL, coupon=coupon, **kwargs)


def test_the_swap_hands_back_its_own_legs():
    """A swap's two legs are readable.

    The pricer weights premiums by survival probability and integrates
    protection over a grid. Read both amounts to reconcile the net value.
    """
    market = credit_market("ACME", 0.012)
    contract = cds()
    parts = contract.diagnostics(market)

    # The parts are the value, which is the whole claim the reading makes.
    assert abs(parts.npv() - contract.npv(market)) < 1e-9

    # Signed as they enter a buyer's value.
    assert parts.premium < 0.0
    assert parts.accrual < 0.0
    assert parts.protection > 0.0
    assert parts.upfront == 0.0
    # The accrual the first coupon charges for but protection did not cover:
    # 63 days from the prior IMM to the protection start, 17,500, paid at the
    # T+3 cash settlement and discounted from it (the ISDA standard model).
    assert abs(parts.rebate - 17_492.809696738033) < 1e-6

    # The quote is the protection leg over the risky annuity.
    assert abs(parts.protection / parts.annuity - contract.par_rate(market)) < 1e-12

    # The premium leg is NOT the cashflow leg discounted. `legs()` hands back
    # the coupon schedule, and valuing it weights nothing by survival, so it
    # costs the buyer more than the leg they actually pay.
    schedule_only = contract.legs()[0].npv(market)
    assert schedule_only < parts.premium, (
        f"the unweighted schedule {schedule_only} should cost more than the "
        f"survival-weighted leg {parts.premium}"
    )

    # A product that is not a credit swap is refused by name rather than
    # answered. The refusal names the reading and the product it was given.
    with pytest.raises(ValueError, match="diagnostics takes .* not a OvernightIndexedSwap"):
        hlx.products.vanilla_swap(
                "USD", TRADE, datetime.date(2031, 6, 20), fixed_rate=0.03, index="USD-SOFR", notional=NOTIONAL, side="receiver"
            ).diagnostics(market)


def test_the_cds_ties_out():
    market = credit_market("ACME", 0.012)
    contract = cds()
    assert contract.product().code() == "CreditDefaultSwap"
    # The ISDA standard model at its defaults.
    assert abs(contract.npv(market) + 132_776.71064965066) < 1e-6
    assert abs(contract.par_rate(market) - 0.007128763451083879) < 1e-12
    # At zero coupon nothing accrues: the value is the protection leg.
    assert abs(cds(0.0).npv(market) - 329_660.66916070756) < 1e-6
    # The seller is the buyer's mirror.
    assert cds(side="seller").npv(market) == -contract.npv(market)


def test_a_builder_option_is_a_keyword_argument():
    market = credit_market("ACME", 0.012)
    plain = cds().npv(market)
    with_upfront = cds(upfront=0.02).npv(market)
    # The upfront is paid at T+3 cash settlement, discounted from it.
    settlement_df = discount().discount(datetime.date(2026, 5, 26))
    assert abs(plain - with_upfront - 0.02 * NOTIONAL * settlement_df) < 1e-9
    # A fixed recovery ignores the market's mark.
    marked = credit_market("ACME", 0.012, recovery=0.10)
    assert cds(fixed_recovery=0.40).npv(marked) == pytest.approx(plain, abs=1e-9)
    assert cds().npv(marked) != pytest.approx(plain, abs=1.0)


def test_a_credit_market_is_needed():
    bare = hlx.MarketContext(TRADE).with_discount("USD", discount())
    with pytest.raises(hlx.PricingError):
        cds().npv(bare)


def test_the_index_ties_out():
    market = credit_market("CDX.NA.IG.46", 0.012)
    index = hlx.products.index_credit_default_swap("CDX.NA.IG", TRADE, 46, "5Y", notional=NOTIONAL)
    assert index.product().code() == "IndexCreditDefaultSwap"
    assert ("credit_entity", "CDX.NA.IG.46v1") in index.market_data_needs()
    value = index.npv(market)
    assert abs(value + 132_776.71064965066) < 1e-6
    fair = index.par_rate(market)
    assert abs(fair - 0.007128763451083879) < 1e-12
    for factor, reference in [
        (0.992, -131_714.49696445346),
        (0.95, -126_137.87511716812),
        (0.60, -79_666.0263897904),
    ]:
        scaled = hlx.products.index_credit_default_swap(
            "CDX.NA.IG", TRADE, 46, "5Y", notional=NOTIONAL, index_factor=factor
        )
        assert abs(scaled.npv(market) - reference) < 1e-6
        assert scaled.par_rate(market) == fair
    # iTraxx Europe on the same curve: the same contract in EUR.
    eur_market = (
        hlx.MarketContext(TRADE)
        .with_discount("EUR", discount())
        .with_credit_curve("ITRAXX.EUROPE.45v1", hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.012), 0.40)
    )
    itraxx = hlx.products.index_credit_default_swap("ITRAXX.EUROPE", TRADE, 45, "5Y", notional=NOTIONAL)
    assert itraxx.npv(eur_market) == value


def test_the_note_ties_out():
    market = credit_market("ACME", 0.02)
    note = hlx.products.credit_linked_note(TRADE, "ACME", "USD", "5Y", notional=NOTIONAL, coupon=0.05)
    assert note.product().code() == "CreditLinkedNote"
    value = note.npv(market)
    assert abs(value - 10_463_310.52056345) < 1e-6
    issued = hlx.products.credit_linked_note(TRADE, "ACME", "USD", "5Y", notional=NOTIONAL, coupon=0.05, position="short")
    assert issued.npv(market) == -value
    for mark, reference in [(0.10, 10_193_911.191547768), (0.90, 10_912_309.402256254)]:
        assert abs(note.npv(credit_market("ACME", 0.02, mark)) - reference) < 1e-6


def test_a_tranches_correlation_risk_is_a_row_per_detachment():
    skew = hlx.curves.BaseCorrelation([(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)])
    market = credit_market("CDX.NA.IG.46", 0.012).with_base_correlation("CDX.NA.IG.46v1", skew)
    mezzanine = hlx.products.cdo_tranche("CDX.NA.IG", TRADE, 46, "5Y", pool_notional=NOTIONAL, attach=0.03, detach=0.07, coupon=0.01)
    book = hlx.Book().add("MZ", mezzanine, 1.0)
    _, risk = risk_pair(book, market)
    rows = {k: v for k, v in zip(risk["input"], risk["value"]) if k.startswith("base correlation")}
    # The mezzanine is the difference of two base tranches: a row at each of
    # its points, and none at 15%.
    assert sorted(rows) == ["base correlation CDX.NA.IG.46v1 3%", "base correlation CDX.NA.IG.46v1 7%"]
    # The axis total is the parallel bump's first order.
    total = on(book, market).report(["delta:correlation"])["value"][0]
    assert abs(total - sum(rows.values())) < 1e-9 * abs(total)
    h = 1e-5
    ((_, bumped),) = on(book, market).credit_bumps("correlation", h).to_rows()
    assert abs(total - bumped / h) < 1e-6 * abs(total)


def test_the_tranches_and_the_basket_tie_out():
    skew = hlx.curves.BaseCorrelation([(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)])
    market = credit_market("CDX.NA.IG.46", 0.012).with_base_correlation("CDX.NA.IG.46v1", skew)
    # The Rust suite's figures, with the capped loss's kink integrated exactly
    # (a fixed grid is off by up to 5e-4).
    for attach, detach, fair, protection in [
        (0.00, 0.03, 0.18035785519703376, 172_806.16580129447),
        (0.03, 0.07, 0.027024654424254935, 50_658.33771885887),
        (0.07, 1.00, 0.0023202441514574984, 106_012.70966576357),
    ]:
        tranche = hlx.products.cdo_tranche(
            "CDX.NA.IG", TRADE, 46, "5Y", pool_notional=NOTIONAL, attach=attach, detach=detach, coupon=0.01
        )
        assert tranche.product().code() == "CdoTranche"
        assert abs(tranche.par_rate(market) - fair) < 1e-12
        at_zero = hlx.products.cdo_tranche(
            "CDX.NA.IG", TRADE, 46, "5Y", pool_notional=NOTIONAL, attach=attach, detach=detach, coupon=0.0
        )
        assert abs(at_zero.npv(market) - protection) < 1e-6
    needs = dict(tranche.market_data_needs())
    assert needs["base_correlation"] == "true" and needs["market_recovery"] == "true"
    # Without the skew the seam refuses.
    with pytest.raises(hlx.PricingError):
        tranche.npv(credit_market("CDX.NA.IG.46", 0.012))

    basket_market = credit_market("A", 0.008)
    basket_market = basket_market.with_credit_curve("B/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.012), 0.40
    ).with_credit_curve("C/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.020), 0.40)
    for n, reference in [
        (1, 486_431.00687505427),
        (2, -349_495.15131211234),
        (3, -479_478.59144000895),
    ]:
        basket = hlx.products.nth_to_default_swap(
            TRADE, ["A", "B", "C"], n, "USD", "5Y", notional=NOTIONAL, coupon=0.01, correlation=0.30
        )
        assert basket.product().code() == "NthToDefaultSwap"
        assert abs(basket.npv(basket_market) - reference) < 1e-6
    assert [v for k, v in basket.market_data_needs() if k == "credit_basket"] == [
        f"{name}/SeniorUnSec/XR14/USD" for name in ("A", "B", "C")
    ]
    # A missing constituent is the seam's refusal, naming it.
    with pytest.raises(hlx.PricingError, match="C"):
        basket.npv(credit_market("A", 0.008).with_credit_curve("B/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.012), 0.40))


def test_construction_refusals_are_value_errors():
    with pytest.raises(ValueError, match="outside"):
        hlx.products.index_credit_default_swap("CDX.NA.IG", TRADE, 46, "5Y", notional=NOTIONAL, index_factor=1.5)
    with pytest.raises(ValueError, match="ITRAXX.EUROPE"):
        hlx.products.index_credit_default_swap("CDX.NA.XO", TRADE, 44, "5Y", notional=NOTIONAL)
    with pytest.raises(ValueError):
        hlx.products.cdo_tranche("CDX.NA.IG", TRADE, 46, "5Y", pool_notional=NOTIONAL, attach=0.07, detach=0.03, coupon=0.01)
    with pytest.raises(ValueError):
        hlx.curves.BaseCorrelation([(0.07, 0.4), (0.03, 0.3)])
    with pytest.raises(ValueError, match="currency"):
        hlx.products.credit_default_swap(TRADE, "ACME", "US$", "5Y", notional=NOTIONAL, coupon=0.01)


def test_a_basket_can_read_its_correlation_from_the_market():
    """`correlation_key=` reads the market's basket correlation: the basket
    prices as the contract one at the same number, declares the key it needs,
    and carries a row on the correlation axis equal to the bump's first order;
    a contract basket carries none. Exactly one of the two is taken."""
    m = credit_market("A", 0.008).with_credit_curve("B/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.012), 0.40
    ).with_credit_curve("C/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(TRADE, 0.020), 0.40)

    def build(**kw):
        return hlx.products.nth_to_default_swap(TRADE, ["A", "B", "C"], 1, "USD", "5Y", notional=NOTIONAL, coupon=0.01, **kw)

    on_market = build(correlation_key="ABC")
    contract = build(correlation=0.30)
    at = lambda rho: m.with_basket_correlation("ABC", rho)
    assert on_market.npv(at(0.30)) == contract.npv(at(0.30))
    assert at(0.30).basket_correlation("ABC") == 0.30
    assert ("basket_correlation", "ABC") in on_market.market_data_needs()

    _, risk = risk_pair(hlx.Book().add("NTD", on_market, 1.0), at(0.30))
    rows = {k: v for k, v in zip(risk["input"], risk["value"]) if k.startswith("basket correlation")}
    assert list(rows) == ["basket correlation ABC"]
    h = 1e-5
    bumped = (on_market.npv(at(0.30 + h)) - on_market.npv(at(0.30 - h))) / (2 * h)
    assert rows["basket correlation ABC"] == pytest.approx(bumped, rel=1e-6)
    _, contract_risk = risk_pair(hlx.Book().add("NTD", contract, 1.0), at(0.30))
    assert not [k for k in contract_risk["input"] if k.startswith("basket correlation")]

    with pytest.raises(hlx.PricingError, match="ABC"):
        on_market.npv(m)
    with pytest.raises(ValueError, match="exactly one"):
        build(correlation=0.3, correlation_key="ABC")
    with pytest.raises(ValueError, match=r"\[0, 1\)"):
        m.with_basket_correlation("ABC", 1.0)


def test_the_accrual_on_default_convention_is_chosen():
    t = datetime.date(2026, 5, 21)
    market = (
        hlx.MarketContext(t)
        .with_discount("USD", hlx.curves.DiscountCurve.flat(t, 0.03))
        .with_credit_curve("ACME/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(t, 0.02), recovery=0.4)
    )

    def value(convention):
        cds = hlx.products.credit_default_swap(
            t, "ACME", "USD", "5Y", notional=1e7, coupon=0.01, accrual_on_default=convention
        )
        return cds.npv(market)

    proportional, halfway, none = value("proportional"), value("halfway"), value("none")
    assert proportional == value(hlx.credit.AccrualOnDefault.Proportional)
    assert len({proportional, halfway, none}) == 3
    # The buyer pays no accrual on default under `none`, so values it most.
    assert none > max(proportional, halfway)
    with pytest.raises(ValueError, match="proportional"):
        value("daily")


def test_a_tranche_on_a_finite_pool_converges_to_the_large_one():
    """A basket of identical names: the capital structure's loss is the
    pool's whatever the count, and a tranche's nears the large pool's as
    names are added."""
    market = credit_market("CDX.NA.IG.46", 0.012).with_base_correlation(
        "CDX.NA.IG.46v1", hlx.curves.BaseCorrelation.flat(0.30)
    )
    def value(attach, detach, names=None):
        return hlx.products.cdo_tranche(
            "CDX.NA.IG", TRADE, 46, "5Y", pool_notional=NOTIONAL, attach=attach, detach=detach,
            coupon=0.0, names=names,
        ).npv(market)
    whole = value(0.0, 1.0)
    for names in (10, 125):
        assert abs(value(0.0, 1.0, names) / whole - 1) < 1e-9
    large = value(0.03, 0.07)
    near, far = value(0.03, 0.07, 500), value(0.03, 0.07, 125)
    assert abs(near - large) < abs(far - large) < 0.05 * abs(large)
    with pytest.raises(ValueError, match="at least one name"):
        value(0.03, 0.07, 0)


def test_cds_conventions_are_local_and_reported():
    settings = hlx.credit.IsdaCdsConfig
    m = credit_market("ACME", 0.02)
    trade = hlx.products.credit_default_swap(TRADE, "ACME", "USD", "1Y", notional=1e6, coupon=0.01)
    default = trade.diagnostics(m)
    assert default.cds_config == settings.helixio_default()
    assert default.accrual == pytest.approx(-28.4234860089353, abs=1e-7)
    other = settings.no_bias_flat()
    details = trade.diagnostics(m, cds_config=other)
    assert details.cds_config == other
    assert details.accrual > default.accrual
    assert details.npv() == pytest.approx(trade.npv(m, cds_config=other), abs=1e-8)
    fair = trade.par_rate(m, cds_config=other)
    assert fair == trade.par_spread(m, cds_config=other)
    assert fair == pytest.approx(details.protection / details.annuity)
    assert trade.npv(m) == trade.npv(m, cds_config=settings())
    for field in ("accrual_bias", "numerical_fix", "settlement_date_flows", "forwards_in_coupon_period"):
        with pytest.raises(ValueError, match=field):
            settings(**{field: "invalid"})
