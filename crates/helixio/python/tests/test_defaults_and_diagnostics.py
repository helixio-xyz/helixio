"""Defaults that agree with each other, a side that must be stated, and
refusals that name what they wanted and keep their class.
"""

import datetime

import pytest

import helixio as hlx

import test_products_cap_floor as caps
from support import on, two_pillar_curve
from test_products_rates import ESTR, VALUATION, ladder

D = datetime.date


# --- the first caplet ------------------------------------------------------------------


def test_a_term_cap_and_its_stripped_caplets_agree_on_the_first_caplet():
    """Neither call states `first_caplet_excluded`: the stripper reads each
    quote as a cap without its first caplet, and the cap built beside it is
    that cap, so it reprices on the stripped surface at its quoted vol."""
    m = caps.market(None)
    quotes = [(D(2028, 1, 15), 0.0070), (D(2029, 1, 15), 0.0085)]
    stripped = m.with_cap_vols("EUR", hlx.vols.caplet_vols(caps.INDEX, caps.EFFECTIVE, quotes, market=m, strike=caps.STRIKE))
    for termination, vol in quotes:
        cap = hlx.products.interest_rate_cap_floor(
            caps.INDEX, caps.EFFECTIVE, termination, notional=caps.NOTIONAL, strike=caps.STRIKE
        )
        flat = m.with_cap_vols("EUR", hlx.vols.RateVolSurface([1.0], [0.25], [[vol]]))
        assert cap.npv(stripped) == pytest.approx(cap.npv(flat), rel=1e-8)
        whole = hlx.products.interest_rate_cap_floor(
            caps.INDEX, caps.EFFECTIVE, termination, notional=caps.NOTIONAL, strike=caps.STRIKE,
            first_caplet_excluded=False,
        )
        dropped = hlx.products.interest_rate_cap_floor(
            caps.INDEX, caps.EFFECTIVE, termination, notional=caps.NOTIONAL, strike=caps.STRIKE,
            first_caplet_excluded=True,
        )
        assert len(cap.optionlet_greeks(stripped)) == len(dropped.optionlet_greeks(stripped))
        assert len(whole.optionlet_greeks(stripped)) == len(cap.optionlet_greeks(stripped)) + 1


def test_an_overnight_cap_keeps_its_first_caplet_as_its_stripper_does():
    """An overnight coupon is not fixed at trade, so its stripper drops
    nothing, and neither does the cap left unstated."""
    kw = dict(notional=caps.NOTIONAL, strike=caps.STRIKE, frequency="3M")
    args = ("EUR-ESTR", caps.EFFECTIVE, D(2028, 1, 15))
    m = (
        hlx.MarketContext(caps.VALUATION)
        .with_discount("EUR", caps.curve())
        .with_projection("EUR-ESTR", caps.curve())
        .with_cap_vols("EUR", hlx.vols.RateVolSurface([1.0], [0.25], [[0.008]]))
    )
    unstated = hlx.products.interest_rate_cap_floor(*args, **kw)
    whole = hlx.products.interest_rate_cap_floor(*args, first_caplet_excluded=False, **kw)
    assert unstated.npv(m) == whole.npv(m)


# --- a side must be stated -------------------------------------------------------------


def test_a_swap_without_a_side_is_refused_naming_both():
    template = hlx.templates.get("USD-SOFR-OIS")
    with pytest.raises(ValueError, match='"payer".*"receiver"'):
        template.vanilla_swap(VALUATION, "5Y", fixed_rate=0.03, notional=1e7)
    with pytest.raises(ValueError, match='"payer".*"receiver"'):
        hlx.products.vanilla_swap(
            "USD", D(2026, 1, 6), D(2031, 1, 6), fixed_rate=0.03, index="USD-SOFR", notional=1e7
        )
    with pytest.raises(ValueError, match='"payer".*"receiver"'):
        hlx.templates.get("BRL-CDI-NDS").nds(VALUATION, "2Y", notional=1e7, fixed_rate=0.1)
    payer = template.vanilla_swap(VALUATION, "5Y", fixed_rate=0.03, notional=1e7, side="payer")
    receiver = template.vanilla_swap(VALUATION, "5Y", fixed_rate=0.03, notional=1e7, side=hlx.products.Side.Receiver)
    assert payer.product() == receiver.product()


# --- a wrong product is refused naming the one wanted ------------------------------------


def _swap() -> hlx.Instrument:
    return hlx.products.vanilla_swap(
        "EUR", D(2026, 1, 6), D(2033, 1, 6), fixed_rate=0.025, index="EUR-ESTR", notional=1e7, side="receiver"
    )


def test_a_wrong_product_is_refused_naming_the_one_wanted_and_the_one_given():
    swap = _swap()
    given = swap.product()
    market = hlx.MarketContext(VALUATION)
    with pytest.raises(ValueError, match=f"index_intrinsic takes a IndexCreditDefaultSwap, not a {given}"):
        hlx.credit.index_intrinsic(swap, [("ACME", 1.0)], market)
    with pytest.raises(ValueError, match=f"cds_option_value takes a CreditDefaultSwap, not a {given}"):
        hlx.credit.cds_option_value(swap, D(2027, 1, 6), strike=0.01, vol=0.4, side="payer", market=market)
    with pytest.raises(ValueError, match=f"repack_note takes a AssetSwap, not a {given}"):
        hlx.products.repack_note(swap, "ACME/SeniorUnSec/XR14/USD", notional=1e6)
    with pytest.raises(ValueError, match=f"float_float_swaption_on takes a TenorBasisSwap.*not a {given}"):
        hlx.products.float_float_swaption_on(swap, D(2027, 1, 6), normal_vol=0.005)
    with pytest.raises(ValueError, match=f"optionlet_greeks takes an InterestRateCapFloor.*not a {given}"):
        swap.optionlet_greeks(market)


# --- a wrapped failure keeps its class and its cause --------------------------------------


def test_a_sizing_failure_is_the_risk_verbs_failure_with_its_cause():
    """`Book.add(dv01=...)` runs a risk pass. What that pass refuses is raised
    as the risk verb raises it — same class, cause chained — not flattened to
    a bare `RiskError` carrying only the text.

    A curve pinned with no ladder is not the witness: sizing reads a
    zero-rate DV01, which needs no ladder, so that refusal cannot arise here
    (and `carry_roll` refuses such a market earlier, for holding no quotes to
    roll). A market missing the projection is."""
    market = hlx.MarketContext(VALUATION).with_discount("EUR", two_pillar_curve(VALUATION, 0.03))
    with pytest.raises(hlx.RiskError) as direct:
        hlx.Book([("t1", _swap(), 1.0)], market=market).report([hlx.risk.rates.DV01])
    with pytest.raises(hlx.RiskError) as sized:
        hlx.Book(market=market).add("t1", _swap(), dv01=10_000)
    assert type(sized.value) is type(direct.value)
    assert isinstance(sized.value.__cause__, hlx.MissingMarketInputError)
    assert type(sized.value.__cause__) is type(direct.value.__cause__)
    # A ladderless curve sizes: the zero-rate DV01 asks for no ladder.
    calibration = hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-ESTR", ESTR))
    built = hlx.curves.DiscountCurve(VALUATION, [(d, 0.97) for d in calibration.calibration_instruments()["pillar"]])
    bare = hlx.MarketContext(VALUATION).with_discount("EUR", built).with_projection("EUR-ESTR", built)
    hlx.Book(market=bare).add("t1", _swap(), dv01=10_000)
    with pytest.raises(hlx.NoLadderError):
        on(hlx.Book().add("t1", _swap(), 1.0), bare).report(["delta:rate:par:ladder"])


def test_the_known_refusals_keep_their_classes():
    """The mappers' named arms: a caller's mistake stays `ValueError`, and is
    not a `HelixError`; only a failure the mapper has no arm for is the
    general class."""
    m = hlx.MarketContext(D(2026, 1, 1)).with_discount("USD", two_pillar_curve(D(2026, 1, 1), 0.03))
    book = hlx.Book(market=m)
    with pytest.raises(ValueError) as sizing:
        book.add("fee", hlx.products.fee("USD", D(2026, 6, 1), amount=1_000.0), dv01=0)
    assert not isinstance(sizing.value, hlx.HelixError)
    with pytest.raises(ValueError) as horizon:
        hlx.Book([("fee", hlx.products.fee("USD", D(2026, 6, 1), amount=1_000.0), 1.0)], market=m).carry_roll(D(2025, 1, 1))
    assert not isinstance(horizon.value, hlx.HelixError)
    with pytest.raises(ValueError) as scenario:
        m.under(hlx.Scenario("fx").shift("fx(EUR/USD)", 0.01))
    assert not isinstance(scenario.value, hlx.HelixError)
