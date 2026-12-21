"""The named refusals under the layer classes.

Named exceptions inherit from their layer class, so `except PricingError`
catches its pricing subclasses. Missing inputs use the same names as
`MarketContext.contents()`.
"""

import datetime

import pytest

import helixio as hlx

from support import euribor_market, on, two_pillar_curve

from test_products_rates import ESTR, VALUATION, ladder

D = datetime.date
SIX = "EUR-EURIBOR-6M"

#: Each named refusal and the layer class it refines.
HIERARCHY = {
    hlx.MissingMarketInputError: hlx.PricingError,
    hlx.SolveError: hlx.PricingError,
    hlx.ConvergenceError: hlx.CalibrationError,
    hlx.NoLadderError: hlx.RiskError,
    hlx.MissingFixingError: hlx.MarketDataError,
    hlx.MissingFxRateError: hlx.MarketDataError,
}


def test_each_named_refusal_is_directly_under_its_layer():
    for cls, layer in HIERARCHY.items():
        assert cls.__bases__[0] is layer, cls
        assert issubclass(cls, hlx.HelixError)
        assert cls.__module__ == "helixio"
        assert cls.__name__ in hlx.__all__


def test_one_except_catches_every_input_a_market_does_not_hold():
    """A missing fixing or FX rate is a market-data refusal and a missing
    market input both, so a reader's miss is one class whichever store it
    read: a curve, a surface, a spot, a print."""
    market = hlx.MarketContext(D(2026, 10, 5))
    misses = {
        "discount": lambda: market.curve("discount(USD)"),
        "swaption_vol": lambda: market.swaption_vols("USD"),
        "fx": lambda: market.fx_rate("EUR", "USD"),
        "fixing": lambda: market.fixing("USD-SOFR", D(2026, 10, 1)),
        "equity": lambda: market.equity_spot("ACME"),
    }
    for kind, read in misses.items():
        with pytest.raises(hlx.MissingMarketInputError) as caught:
            read()
        assert caught.value.kind is not None and caught.value.key, kind
    for cls in (hlx.MissingFixingError, hlx.MissingFxRateError):
        assert cls.__bases__ == (hlx.MarketDataError, hlx.MissingMarketInputError)
        assert issubclass(cls, hlx.PricingError)


def test_has_answers_for_any_row_contents_lists():
    val = D(2026, 10, 5)
    market = (
        hlx.MarketContext(val)
        .with_discount("USD", two_pillar_curve(val, 0.03))
        .with_fx_rates({"EUR/USD": 1.085})
        .with_fixings([("USD-SOFR", D(2026, 10, 1), 0.04)])
    )
    for kind, key in market.contents():
        assert market.has(kind, key), (kind, key)
    assert market.has("fx", "EUR/USD") and not market.has("fx", "USD/EUR")
    assert market.has("fixing", "USD-SOFR@2026-10-01")
    assert not market.has("discount", "EUR")
    with pytest.raises(ValueError, match="unknown market input kind.*discount"):
        market.has("no-such-kind", "USD")
    assert not market.has("swaption_vol", "USD")
    # The hyphen in `security-spread` is not significant.
    assert market.has("security_spread", "X") == market.has("security-spread", "X")


def _swap() -> hlx.Instrument:
    return hlx.products.vanilla_swap(
        "USD", D(2026, 1, 1), D(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver"
    )


def test_a_missing_projection_is_a_missing_market_input():
    v = D(2026, 1, 1)
    bare = hlx.MarketContext(v).with_discount("USD", two_pillar_curve(v, 0.03))
    with pytest.raises(hlx.MissingMarketInputError) as caught:
        _swap().npv(bare)
    e = caught.value
    assert isinstance(e, hlx.PricingError)  # the layer handler still catches it
    assert (e.kind, e.key, e.trade) == ("projection", "USD-SOFR", None)
    assert "projection(USD-SOFR)" in str(e)  # the core's text, unchanged
    supplied = bare.with_projection("USD-SOFR", two_pillar_curve(v, 0.03))
    assert (e.kind, e.key) in supplied.contents()


def test_a_book_refusal_names_the_trade():
    v = D(2026, 1, 1)
    bare = hlx.MarketContext(v).with_discount("USD", two_pillar_curve(v, 0.03))
    book = hlx.Book().add("SWAP-001", _swap(), 1.0)
    with pytest.raises(hlx.MissingMarketInputError) as caught:
        on(book, bare).npv()
    assert caught.value.trade == "SWAP-001"
    assert caught.value.kind == "projection"


def _euribor_leg() -> hlx.Leg:
    sch = hlx.dates.schedule(D(2026, 1, 6), D(2031, 1, 6), "6M", hlx.Calendar("EUTA"))
    pays = sch.payment_dates(0, hlx.Calendar("EUTA"))
    strip = hlx.legs.ibor_coupons(sch, pays, "EUR", notional=1e7, index=SIX, day_count="ACT/360")
    return hlx.Leg(strip, "receive", "EUR")


def test_a_missing_fixing_is_a_missing_input_caused_by_the_lookups_refusal():
    m = euribor_market(D(2026, 3, 2))
    with pytest.raises(hlx.MissingMarketInputError) as valuation:
        _euribor_leg().npv(m)
    with pytest.raises(hlx.MissingFixingError) as lookup:
        m.fixing(SIX, D(2026, 1, 2))
    assert (lookup.value.kind, lookup.value.key) == ("fixing", f"{SIX}@2026-01-02")
    assert (valuation.value.kind, valuation.value.key) == (lookup.value.kind, lookup.value.key)
    cause = valuation.value.__cause__
    assert isinstance(cause, hlx.MissingFixingError), repr(cause)
    assert str(cause) == str(lookup.value)
    assert isinstance(valuation.value, hlx.PricingError)
    assert isinstance(lookup.value, hlx.MarketDataError)
    assert isinstance(cause, hlx.MarketDataError)
    assert SIX in str(cause) and "2026-01-02" in str(cause)


def test_a_failure_with_no_cause_has_none():
    """A missing curve is the valuation's own failure: nothing wraps it."""
    m = hlx.MarketContext(D(2026, 3, 2)).with_discount("EUR", two_pillar_curve(D(2026, 3, 2), 0.02))
    with pytest.raises(hlx.PricingError) as caught:
        _euribor_leg().npv(m)
    assert caught.value.__cause__ is None


def test_a_missing_fx_rate():
    with pytest.raises(hlx.MissingFxRateError) as caught:
        hlx.MarketContext(D(2026, 1, 1)).fx_rate("EUR", "USD")
    assert isinstance(caught.value, hlx.MarketDataError)
    assert caught.value.kind == "fx"
    assert "EUR" in caught.value.key and "USD" in caught.value.key


def test_an_unreachable_price_is_a_solve_error():
    bond = hlx.products.fixed_rate_bond(
        "USD", D(2026, 1, 1), D(2031, 1, 1),
        coupon=0.05, frequency="6M", day_count="30/360", face=100.0,
    )
    v = D(2026, 1, 1)
    market = hlx.MarketContext(v).with_discount("USD", two_pillar_curve(v, 0.04))
    with pytest.raises(hlx.SolveError) as caught:
        hlx.bonds.z_spread(bond, market, 0.001, "dirty")
    assert isinstance(caught.value, hlx.PricingError)


def test_a_calibration_out_of_steps_is_a_convergence_error():
    budget = hlx.calibration.Tolerance(max_iterations=1, max_sweeps=0, residual=1e-30, step=1e-300)
    with pytest.raises(hlx.ConvergenceError) as caught:
        hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-ESTR", ESTR), tolerance=budget)
    assert isinstance(caught.value, hlx.CalibrationError)
    assert "did not converge" in str(caught.value)


def test_par_risk_on_a_hand_pinned_curve_is_a_no_ladder_error():
    calibration = hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-ESTR", ESTR))
    built = hlx.curves.DiscountCurve(VALUATION, [(d, 0.97) for d in calibration.calibration_instruments()["pillar"]])
    bare = hlx.MarketContext(VALUATION).with_discount("EUR", built).with_projection("EUR-ESTR", built)
    swap = hlx.products.vanilla_swap(
        "EUR", D(2026, 1, 6), D(2033, 1, 6), fixed_rate=0.025, index="EUR-ESTR", notional=1e7, side="receiver"
    )
    with pytest.raises(hlx.NoLadderError) as caught:
        on(hlx.Book().add("t1", swap, 1.0), bare).report(["delta:rate:par:ladder"])
    assert isinstance(caught.value, hlx.RiskError)


def test_an_input_mistake_is_still_a_value_error():
    """The standing rule: no named refusal is involved in a caller's typo."""
    with pytest.raises(ValueError) as caught:
        hlx.MarketContext(D(2026, 1, 1)).with_discount("NOTACCY", two_pillar_curve(D(2026, 1, 1), 0.03))
    assert not isinstance(caught.value, hlx.HelixError)


def test_a_book_with_no_snapshot_is_one_refusal_whichever_verb_meets_it():
    v, other = D(2026, 1, 1), D(2026, 1, 5)
    flat = two_pillar_curve(v, 0.03)
    market = hlx.MarketContext(v).with_discount("USD", flat).with_projection("USD-SOFR", flat)
    book = hlx.Book().add("T", _swap(), 1.0).attach_market(market.with_data_source(None))
    raised = []
    for verb in (
        lambda: book.npv(as_of=other),
        lambda: book.npv_by_trade(as_of=other),
        lambda: book.report(["npv", "delta:rate"], as_of=other),
        lambda: book.risk(as_of=other),
    ):
        with pytest.raises(hlx.PricingError, match="holds no snapshot") as caught:
            verb()
        raised.append(type(caught.value))
    assert set(raised) == {hlx.PricingError}
