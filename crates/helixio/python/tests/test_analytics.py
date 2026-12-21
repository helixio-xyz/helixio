"""Every per-product analytic through the package, at the figures the Rust
tie-outs hold: the FRA strip's settlements, the futures price, the fair
forward rate, the fair margin, the forward price ladder, the OAS round trip,
the note's components, the index ratio, the accrued — and the wrong-family
refusals.

Every per-product analytic is reachable.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import NOTIONAL, TRADE, credit_market, flat_curve
from test_products_rates import VALUATION, eur_market, usd_market  # noqa: F401

D = datetime.date


def test_the_fra_strip_settlements_and_the_futures_price(eur_market, usd_market):
    for start, settlement in [
        (None, -5_191.531018319528),
        ("3M", -5_191.531018319528),
        ("6M", -5_246.030427443442),
        ("9M", -5_246.030427443442),
    ]:
        fra = hlx.templates.get("EUR-EURIBOR-3M-FRA").forward_rate_agreement(VALUATION, start, notional=NOTIONAL, struck_rate=0.0270, side="payer")
        assert abs(hlx.rates.fra_settlement(fra, eur_market) - settlement) < 1e-6, start
    future = hlx.templates.get("USD-SOFR-3M-FUT").rate_future(VALUATION, contracts=10.0, traded_price=95.94, position="short")
    assert abs(hlx.rates.futures_price(future, usd_market) - 95.94329403035235) < 1e-12
    with pytest.raises(ValueError, match="RateFuture"):
        hlx.rates.fra_settlement(future, usd_market)
    with pytest.raises(ValueError, match="ForwardRateAgreement"):
        hlx.rates.futures_price(fra, eur_market)


def test_the_fair_forward_rate_makes_the_forward_worthless():
    valuation = D(2026, 1, 1)
    dates = [D(2028, 1, 1), D(2033, 1, 1)]
    m = (
        hlx.MarketContext(valuation)
        .with_discount("USD", flat_curve(valuation, 0.045, dates))
        .with_discount("EUR", flat_curve(valuation, 0.025, dates))
        .with_fx_rates([("EUR", "USD", 1.10)])
    )
    forward = hlx.products.fx_forward("EUR", "USD", base_amount=1_000_000.0, contract_rate=1.10, value_date=D(2026, 7, 1))
    fair = hlx.rates.fair_forward_rate(forward, m)
    assert fair > 1.10, "USD rates above EUR: the forward is above spot"
    at_fair = hlx.products.fx_forward("EUR", "USD", base_amount=1_000_000.0, contract_rate=fair, value_date=D(2026, 7, 1))
    assert abs(at_fair.npv(m)) < 1e-6
    with pytest.raises(ValueError, match="FxSwap"):
        far = hlx.products.fx_forward("EUR", "USD", base_amount=-1_000_000.0, contract_rate=1.12, value_date=D(2027, 1, 1))
        hlx.rates.fair_forward_rate(hlx.products.fx_swap(forward, far), m)


def test_the_bond_analytics():
    # The fixture bond: 4% semiannual ACT/ACT.ICMA, flat 4.2%, forward 2026-09-30.
    bond = hlx.products.fixed_rate_bond("USD", D(2025, 5, 15), D(2033, 8, 15), coupon=0.04, frequency="SemiAnnual", day_count="ACT/ACT.ICMA")
    valuation = D(2026, 7, 1)
    dates = [valuation + datetime.timedelta(days=730), valuation + datetime.timedelta(days=4380)]
    m = hlx.MarketContext(datetime.date(2026, 7, 1)).with_discount("USD", flat_curve(valuation, 0.042, dates))
    assert abs(hlx.bonds.forward_price(bond, m, valuation, "dirty") - 99.992220) < 5e-7
    assert abs(hlx.bonds.forward_price(bond, m, valuation, "clean") - 98.489458) < 5e-7
    assert abs(
        hlx.bonds.forward_price(bond, m, valuation, "dirty") - hlx.bonds.forward_price(bond, m, valuation, "clean")
        - bond.accrued(valuation)
    ) < 1e-12
    for repo, reference in [(0.020, 98.487009), (0.030, 98.735335), (0.050, 99.233857), (0.060, 99.484057)]:
        with_repo_curve = m.with_repo_curve("UST-5Y", flat_curve(valuation, repo, dates))
        assert abs(hlx.bonds.forward_price(bond, with_repo_curve, D(2026, 9, 30), "dirty", "UST-5Y") - reference) < 5e-7, repo
    # Carrying on the discount curve itself is the 4.2% calibration instrument.
    assert abs(hlx.bonds.forward_price(bond, m, D(2026, 9, 30), "dirty") - 99.034149) < 5e-7
    with pytest.raises(hlx.PricingError, match="UST-5Y"):
        hlx.bonds.forward_price(bond, m, D(2026, 9, 30), "dirty", "UST-5Y")

    # The TRS's fair margin, 381.8368 bp.
    trs_bond = hlx.products.fixed_rate_bond("USD", D(2026, 1, 1), D(2031, 1, 1), coupon=0.05, frequency="Annual", day_count="30/360")
    resets = [
        D(2026, 1, 1), D(2026, 4, 1), D(2026, 7, 1), D(2026, 10, 1),
        D(2027, 1, 1), D(2027, 4, 1), D(2027, 7, 1), D(2027, 10, 1),
        D(2028, 1, 3), D(2028, 4, 3), D(2028, 7, 3), D(2028, 10, 2), D(2029, 1, 1),
    ]
    v = D(2026, 1, 1)
    dates = [v + datetime.timedelta(days=730), v + datetime.timedelta(days=4380)]
    trs_market = (
        hlx.MarketContext(v)
        .with_discount("USD", flat_curve(v, 0.03, dates))
        .with_repo_curve("UST-5Y", flat_curve(v, 0.035, dates))
    )
    swap = hlx.products.bond_total_return_swap(trs_bond, notional=1_000_000.0, initial_price=100.0, reset_schedule=resets, repo_key="UST-5Y", funding_margin=0.004)
    fair = hlx.bonds.trs_fair_margin(swap, trs_market)
    assert abs(fair * 1e4 - 381.8368) < 1e-3
    assert fair == swap.par_spread(trs_market)

    # The callable's OAS round trip.
    callable_bond = hlx.products.fixed_rate_bond("USD", v, D(2031, 1, 1), coupon=0.06, frequency="Annual", day_count="30/360")
    callable_ = hlx.products.callable_bond(callable_bond, [{"date": D(2028, 6, 15), "price": 100.0, "kind": "call"}])
    hw = (
        hlx.MarketContext(v)
        .with_discount("USD", flat_curve(v, 0.045, [D(2028, 1, 1), D(2033, 1, 1)]))
        .with_hull_white("USD", 0.03, 0.012)
    )
    oas = hlx.bonds.callable_oas(callable_, hw, 98.0)
    assert oas > 0.0, "a quote below the model price is a positive spread"
    assert abs(hlx.bonds.clean_price_at_oas(callable_, hw, oas) - 98.0) < 1e-7
    assert abs(hlx.bonds.clean_price_at_oas(callable_, hw, 0.0) - callable_.npv(hw)) < 1e-9
    with pytest.raises(hlx.PricingError):
        hlx.bonds.callable_oas(callable_, hw, 500.0)
    # With a settlement lag the quote is read at settlement: the model value
    # carried there, less accrued there.
    usny = hlx.Calendar("USNY")
    lagged_bond = callable_bond.with_settlement_lag(3, usny)
    lagged = hlx.products.callable_bond(lagged_bond, [{"date": D(2028, 6, 15), "price": 100.0, "kind": "call"}])
    settles = lagged_bond.settlement_date(v)
    carried = callable_.npv(hw) / hw.discount_factor("USD", settles) - lagged_bond.accrued(settles)
    assert abs(hlx.bonds.clean_price_at_oas(lagged, hw, 0.0) - carried) < 1e-9
    lagged_oas = hlx.bonds.callable_oas(lagged, hw, 98.0)
    assert abs(hlx.bonds.clean_price_at_oas(lagged, hw, lagged_oas) - 98.0) < 1e-7
    assert lagged_oas != oas
    with pytest.raises(ValueError, match="CallableBond"):
        hlx.bonds.trs_fair_margin(callable_, hw)


def test_the_note_components_and_the_index_ratio():
    m = credit_market("ACME", 0.02)
    note = hlx.products.credit_linked_note(TRADE, "ACME", "USD", "5Y", notional=NOTIONAL, coupon=0.05)
    parts = hlx.credit.note_components(note, m)
    coupons, redemption, recovery = parts.coupons, parts.redemption, parts.recovery
    assert abs(coupons - 2_349_105.823673224) < 1e-6
    assert abs(redemption - 7_755_005.591535984) < 1e-6
    assert abs(recovery - 359_199.1053542427) < 1e-6
    assert abs(coupons + redemption + recovery - note.npv(m)) < 1e-6

    valuation, maturity = D(2026, 7, 1), D(2036, 1, 15)
    linker = hlx.products.inflation_linked_bond(
        "USD", "USCPI", base_index=250.0, real_coupon=0.01875, lag_months=3, frequency="SemiAnnual", day_count="ACT/ACT.ICMA", face=100.0, issue=D(2026, 1, 15), maturity=maturity
    )
    levels = [(D(2026 + i, 1, 1), 250.0 * 1.02 ** (i - 0.5)) for i in range(12)]
    curve = hlx.curves.InflationCurve(valuation, levels)
    im = hlx.MarketContext(valuation).with_discount("USD", flat_curve(valuation, 0.04, [maturity])).with_inflation_curve("USCPI", curve)
    # The ratio is the level three months before the date over the base.
    at = D(2028, 7, 15)
    assert abs(hlx.linker.index_ratio(linker, im, at) - curve.index_level(D(2028, 4, 15)) / 250.0) < 1e-12
    # A fixing on the lagged date is read first — one the market can have
    # seen, dated on or before its own date.
    seen = D(2026, 6, 15)
    fixed = im.with_fixings([("USCPI", D(2026, 3, 15), 400.0)])
    assert abs(hlx.linker.index_ratio(linker, fixed, seen) - 400.0 / 250.0) < 1e-12
    with pytest.raises(ValueError, match="CreditLinkedNote"):
        hlx.linker.index_ratio(note, m, at)


def test_the_fx_option_explains_itself_and_the_delta_helpers_round_trip():
    valuation = D(2026, 1, 1)
    expiry, delivery = D(2026, 7, 1), D(2026, 7, 6)
    dates = [D(2028, 1, 1), D(2033, 1, 1)]
    surface = hlx.vols.FxVolSurface(
        "EUR", "USD", valuation, [(expiry, 0.10, 0.0, 0.0), (D(2027, 1, 1), 0.10, 0.0, 0.0)], delta_convention="forward"
    )
    curves = (
        hlx.MarketContext(valuation)
        .with_discount("USD", flat_curve(valuation, 0.045, dates))
        .with_discount("EUR", flat_curve(valuation, 0.025, dates))
    )
    # The figures are for a spot of 1.10 today; the quote settles at spot.
    settle = curves.with_fx_rates([("EUR", "USD", 1.10)]).fx_settlement("EUR", "USD")
    quote = 1.10 * flat_curve(valuation, 0.025, dates).discount(settle) / flat_curve(valuation, 0.045, dates).discount(settle)
    m = curves.with_fx_rates([("EUR", "USD", quote)]).with_fx_vols(surface)
    call = hlx.products.fx_option("EUR", "USD", base_amount=1_000_000.0, kind="call", expiry=expiry, value_date=delivery, strike=1.11)
    diag = call.diagnostics(m)
    # The two amounts strike the same option.
    by_amounts = hlx.products.fx_option("EUR", "USD", base_amount=1_000_000.0, kind="call", expiry=expiry, value_date=delivery, quote_amount=1_110_000.0)
    assert by_amounts.npv(m) == call.npv(m)
    with pytest.raises(ValueError, match="strike, delta or quote_amount"):
        hlx.products.fx_option("EUR", "USD", base_amount=1_000_000.0, kind="call", expiry=expiry, value_date=delivery, strike=1.11, quote_amount=1_110_000.0)
    assert diag.strike == 1.11
    assert abs(diag.delta - 0.5205069938) < 5e-11
    assert abs(diag.vol - 0.10) < 1e-12
    assert abs(diag.expiry_years - 181 / 365) < 1e-12
    assert diag.forward > 1.10, "USD rates above EUR: the forward is above spot"
    # The delta-labelled strikes of the fixture: the option's own delta, so the
    # 50-delta call is the delta-neutral straddle's strike under the forward
    # convention.
    for magnitude, kind, reference in [(0.25, "call", 1.16821698), (0.50, "call", 1.11402704), (0.25, "put", 1.06235080)]:
        labelled = hlx.products.fx_option("EUR", "USD", base_amount=1_000_000.0, kind=kind, expiry=expiry, value_date=delivery, delta=magnitude)
        assert abs(labelled.diagnostics(m).strike - reference) < 5e-9, (magnitude, kind)
    # The helpers on the diagnosed numbers round-trip.
    df_base = math.exp(-0.025 * diag.expiry_years)
    put_delta = hlx.vols.fx_delta(diag.forward, diag.strike, diag.vol, diag.expiry_years, df_base, "forward", "put")
    call_delta = hlx.vols.fx_delta(diag.forward, diag.strike, diag.vol, diag.expiry_years, df_base, "forward", "call")
    assert abs(call_delta - put_delta - 1.0) < 1e-12, "forward deltas of a call and a put differ by one"
    # A signed delta: the put's is negative, and its strike comes back.
    struck = hlx.vols.strike_from_delta(put_delta, diag.forward, diag.vol, diag.expiry_years, df_base, "forward")
    assert abs(struck - diag.strike) < 1e-9
    atm = hlx.vols.atm_delta_neutral_strike(diag.forward, diag.vol, diag.expiry_years, "forward")
    assert abs(atm - diag.forward * math.exp(0.5 * diag.vol ** 2 * diag.expiry_years)) < 1e-12
    with pytest.raises(ValueError, match="delta"):
        hlx.vols.strike_from_delta(1.5, diag.forward, diag.vol, diag.expiry_years, df_base, "forward")
    with pytest.raises(ValueError, match="delta convention"):
        hlx.vols.atm_delta_neutral_strike(1.11, 0.1, 0.5, "sideways")
    with pytest.raises(ValueError, match="option kind"):
        hlx.vols.fx_delta(1.11, 1.11, 0.1, 0.5, 0.99, "forward", "straddle")
    with pytest.raises(ValueError, match="FxForward"):
        hlx.products.fx_forward("EUR", "USD", base_amount=1.0, contract_rate=1.10, value_date=expiry).diagnostics(m)


def test_a_linker_tables_its_indexed_flows():
    """A linker tables its indexed flows, and the table reconciles to
    its value."""
    valuation, maturity = D(2026, 7, 1), D(2036, 1, 15)
    linker = hlx.products.inflation_linked_bond(
        "USD", "USCPI", base_index=250.0, real_coupon=0.01875, lag_months=3, frequency="SemiAnnual", day_count="ACT/ACT.ICMA", face=100.0, issue=D(2026, 1, 15), maturity=maturity
    )
    levels = [(D(2026 + i, 1, 1), 250.0 * 1.02 ** (i - 0.5)) for i in range(12)]
    curve = hlx.curves.InflationCurve(valuation, levels)
    im = hlx.MarketContext(valuation).with_discount("USD", flat_curve(valuation, 0.04, [maturity])).with_inflation_curve("USCPI", curve)
    table = linker.cashflow_records(im).to_dict()
    assert abs(sum(table["pv"]) - linker.npv(im)) < 1e-9
    assert set(table["kind"][:-1]) == {"Indexed"} and table["kind"][-1] == "Redemption"
    assert table["amount"][-1] > 100.0


def test_the_bond_trs_states_its_funding_terms():
    """The funding notional written as the financed cash and a fixed funding
    rate as a rate; helixio takes both as stated."""
    bond = hlx.products.fixed_rate_bond("USD", D(2026, 1, 1), D(2031, 1, 1), coupon=0.05, frequency="Annual", day_count="30/360")
    resets = [D(2026, 1, 1), D(2026, 7, 1), D(2027, 1, 1), D(2027, 7, 1), D(2028, 1, 3)]
    v = D(2026, 1, 1)
    dates = [v + datetime.timedelta(days=730), v + datetime.timedelta(days=4380)]
    m = hlx.MarketContext(v).with_discount("USD", flat_curve(v, 0.03, dates)).with_repo_curve("UST-5Y", flat_curve(v, 0.035, dates))

    def trs(**kw):
        return hlx.products.bond_total_return_swap(
            bond, notional=1_000_000.0, initial_price=98.0, reset_schedule=resets, repo_key="UST-5Y", **kw
        ).npv(m)

    implied = trs()
    assert trs(funding_notional=980_000.0) == implied
    # The return is priced where the bond settles from each reset: a zero lag
    # changes nothing, a two-day lag moves the value.
    def lagged(days):
        b = bond.with_settlement_lag(days, hlx.Calendar("USNY"))
        return hlx.products.bond_total_return_swap(
            b, notional=1_000_000.0, initial_price=98.0, reset_schedule=resets, repo_key="UST-5Y"
        ).npv(m)
    assert lagged(0) == implied
    assert lagged(2) != implied
    # The funding leg is linear in its notional.
    step = trs(funding_notional=1_960_000.0) - implied
    assert step == pytest.approx(implied - trs(funding_notional=0.0), rel=1e-12)
    assert trs(funding_rate=-0.0055) == trs(funding_gearing=0.0, funding_margin=-0.0055)
    with pytest.raises(ValueError, match="funding_rate"):
        trs(funding_rate=0.01, funding_margin=0.004)
