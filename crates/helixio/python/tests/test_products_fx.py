"""The FX family through the package: the forward and the NDF, the swap, the
option — at the figures the Rust tie-outs pin.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import flat_curve, on

VALUATION = datetime.date(2026, 1, 1)
VALUE_DATE = datetime.date(2026, 7, 1)
# The eve of the value date: a fixed NDF is its cash discounted one day there,
# and settled on the value date itself.
EVE = VALUE_DATE - datetime.timedelta(days=1)
EVE_DF = math.exp(-0.045 / 365.0)
NOTIONAL = 1_000_000.0
DATES = [datetime.date(2028, 1, 1), datetime.date(2033, 1, 1)]


def market(valuation=VALUATION, spot=1.10, fixing=None, vols=None) -> hlx.MarketContext:
    m = (
        hlx.MarketContext(valuation)
        .with_discount("USD", flat_curve(valuation, 0.045, DATES))
        .with_discount("EUR", flat_curve(valuation, 0.025, DATES))
        # The same curve under dollar collateral, for a leg settled in cash.
        .with_discount("EUR", flat_curve(valuation, 0.025, DATES), collateral="USD")
        .with_fx_rates([("EUR", "USD", spot)])
    )
    if fixing is not None:
        m = m.with_fixings([("FX-EURUSD", *fixing)])
    if vols is not None:
        m = m.with_fx_vols(vols)
    return m


def quoted_so_that_today_is(rate: float, valuation=VALUATION) -> float:
    """The EUR/USD quote, settling on its spot date, whose rate today is
    `rate`: the reference figures below are for a spot of 1.10 **today**."""
    settle = market(valuation).fx_settlement("EUR", "USD")
    eur = flat_curve(valuation, 0.025, DATES).discount(settle)
    usd = flat_curve(valuation, 0.045, DATES).discount(settle)
    return rate * eur / usd


def forward(**kwargs) -> hlx.Instrument:
    return hlx.products.fx_forward("EUR", "USD", base_amount=NOTIONAL, contract_rate=1.10, value_date=VALUE_DATE, **kwargs)


def test_the_forward_and_the_ndf_tie_out():
    physical = forward()
    assert physical.product().code() == "FxForward"
    assert dict(physical.market_data_needs())["foreign_discount"] == "EUR"
    m = market(spot=quoted_so_that_today_is(1.10))
    assert abs(m.fx_rate_today("EUR", "USD") - 1.10) < 1e-12
    value = physical.npv(m)
    assert abs(value - 10_721.9181) < 5e-5
    ndf = forward(
        settlement_index="FX-EURUSD",
        fixing_date=datetime.date(2026, 6, 29),
        settlement_currency="USD",
    )
    assert abs(ndf.npv(m) - value) < 1e-6
    # Fixed, the eve of its value date, the NDF is its cash whatever the spot;
    # on the value date it has settled.
    for spot in (1.05, 1.30):
        fixed = market(EVE, spot, (datetime.date(2026, 6, 29), 1.20))
        assert abs(ndf.npv(fixed) - 100_000.0 * EVE_DF) < 1e-6
    assert ndf.npv(market(VALUE_DATE, 1.05, (datetime.date(2026, 6, 29), 1.20))) == 0.0
    with pytest.raises(ValueError, match="together"):
        forward(settlement_index="FX-EURUSD")
    with pytest.raises(ValueError):
        forward(
            settlement_index="FX-EURUSD",
            fixing_date=datetime.date(2026, 6, 29),
            settlement_currency="GBP",
        )


def test_the_swap_is_its_two_forwards():
    near = forward()
    far = hlx.products.fx_forward("EUR", "USD", base_amount=-NOTIONAL, contract_rate=1.12, value_date=datetime.date(2027, 1, 1))
    swap = hlx.products.fx_swap(near, far)
    assert swap.product().code() == "FxSwap"
    m = market()
    assert abs(swap.npv(m) - (near.npv(m) + far.npv(m))) < 1e-9
    same_direction = hlx.products.fx_forward("EUR", "USD", base_amount=NOTIONAL, contract_rate=1.12, value_date=datetime.date(2027, 1, 1))
    with pytest.raises(ValueError):
        hlx.products.fx_swap(near, same_direction)
    from support import NOTIONAL as CREDIT_NOTIONAL, TRADE

    cds = hlx.products.credit_default_swap(TRADE, "ACME", "USD", "5Y", notional=CREDIT_NOTIONAL, coupon=0.01)
    with pytest.raises(ValueError, match="CreditDefaultSwap"):
        hlx.products.fx_swap(near, cds)


def test_the_surface_answers_a_reading():
    e1, e2 = datetime.date(2026, 7, 1), datetime.date(2027, 1, 1)
    surface = hlx.vols.FxVolSurface(
        "EUR",
        "USD",
        VALUATION,
        [(e1, 0.10, -0.01, 0.005), (e2, 0.14, -0.02, 0.010)],
    )
    # A quote reads its node's vol: the ATM, and the 25-delta put wing at
    # atm + bf - rr/2.
    assert surface.quotes() == ["25P", "ATM", "25C"]
    assert surface.vol_at_quote(e1, "ATM") == 0.10
    assert surface.vol_at_quote(e1, "25P") == pytest.approx(0.11, abs=1e-15)
    # Read at a strike, a node's own strike gives back its vol, and a strike
    # halfway in log-moneyness between the ATM and 25-delta call strikes
    # reads the mean of the two vols.
    forward, df_base = 1.10, 0.98
    t1 = (e1 - VALUATION).days / 365.0
    k_atm = hlx.vols.atm_delta_neutral_strike(forward, 0.10, t1, "spot")
    k_call = hlx.vols.strike_from_delta(0.25, forward, 0.10 + 0.005 - 0.005, t1, df_base, "spot")
    assert surface.vol_at_strike(e1, k_atm, forward, df_base) == pytest.approx(0.10, abs=1e-15)
    assert surface.vol_at_strike(e1, math.sqrt(k_atm * k_call), forward, df_base) == pytest.approx((0.10 + 0.10) / 2, abs=1e-15)
    # Between expiries each quote blends in total variance on Act/365F, which
    # is what the Rust view returns for the same date.
    mid = datetime.date(2026, 10, 1)
    t1, t2, t = ((d - VALUATION).days / 365.0 for d in (e1, e2, mid))
    w = (t - t1) / (t2 - t1)
    v1, v2 = surface.vol_at_quote(e1, "ATM"), surface.vol_at_quote(e2, "ATM")
    expected = math.sqrt((v1 * v1 * t1 * (1 - w) + v2 * v2 * t2 * w) / t)
    assert surface.vol_at_quote(mid, "ATM") == pytest.approx(expected, abs=1e-15)
    # A quote the surface does not carry, and an expiry on or before the
    # reference date, are refusals, not values.
    with pytest.raises(hlx.MarketDataError):
        surface.vol_at_quote(e1, "10P")
    with pytest.raises(hlx.MarketDataError, match="must follow"):
        surface.vol_at_quote(VALUATION, "ATM")


def test_the_option_ties_out():
    expiry, delivery = datetime.date(2026, 7, 1), datetime.date(2026, 7, 6)
    surface = hlx.vols.FxVolSurface(
        "EUR",
        "USD",
        VALUATION,
        [(expiry, 0.10, 0.0, 0.0), (datetime.date(2027, 1, 1), 0.10, 0.0, 0.0)],
        delta_convention="forward",
    )
    assert surface.expiries() == [expiry, datetime.date(2027, 1, 1)]
    m = market(spot=quoted_so_that_today_is(1.10), vols=surface)
    call = hlx.products.fx_option("EUR", "USD", base_amount=NOTIONAL, kind="call", expiry=expiry, value_date=delivery, strike=1.11)
    assert call.product().code() == "FxOption"
    assert dict(call.market_data_needs())["fx_vol"] == "EURUSD"
    assert abs(call.npv(m) - 31_111.5091) < 5e-5
    put = hlx.products.fx_option("EUR", "USD", base_amount=NOTIONAL, kind="put", expiry=expiry, value_date=delivery, strike=1.11)
    assert abs(put.npv(m) - 29_871.9785) < 5e-5
    # A delta-struck option is struck where the surface says.
    at_delta = hlx.products.fx_option("EUR", "USD", base_amount=NOTIONAL, kind="put", expiry=expiry, value_date=delivery, delta=0.25)
    assert at_delta.npv(m) > 0.0
    with pytest.raises(ValueError, match="exactly one"):
        hlx.products.fx_option("EUR", "USD", base_amount=NOTIONAL, kind="call", expiry=expiry, value_date=delivery, strike=1.11, delta=0.5)
    with pytest.raises(ValueError, match="option kind"):
        hlx.products.fx_option("EUR", "USD", base_amount=NOTIONAL, kind="straddle", expiry=expiry, value_date=delivery, strike=1.11)
    with pytest.raises(ValueError, match="delta convention"):
        hlx.vols.FxVolSurface("EUR", "USD", VALUATION, [(expiry, 0.1, 0.0, 0.0)], delta_convention="sideways")
    # Without the surface the seam refuses.
    with pytest.raises(hlx.PricingError):
        call.npv(market())


def test_a_straddle_quotes_one_vol():
    """`Book.implied_vol`: the flat vol under which the legs sum to a premium —
    the book's own value by default — so a straddle under a flat 10% surface
    quotes 10%, and a richer premium quotes more."""
    expiry, delivery = datetime.date(2026, 7, 1), datetime.date(2026, 7, 6)
    flat = hlx.vols.FxVolSurface("EUR", "USD", VALUATION, [(expiry, 0.10, 0.0, 0.0), (datetime.date(2027, 1, 1), 0.10, 0.0, 0.0)])
    m = market(vols=flat)
    call = hlx.products.fx_option("EUR", "USD", base_amount=NOTIONAL, kind="call", expiry=expiry, value_date=delivery, strike=1.10)
    put = hlx.products.fx_option("EUR", "USD", base_amount=NOTIONAL, kind="put", expiry=expiry, value_date=delivery, strike=1.10)
    straddle = hlx.Book().add("C", call, 1.0).add("P", put, 1.0)
    assert abs(on(straddle, m).implied_vol() - 0.10) < 1e-9
    assert abs(on(straddle, m).implied_vol(on(straddle, m).npv()) - 0.10) < 1e-9
    assert on(straddle, m).implied_vol(1.25 * on(straddle, m).npv()) > 0.10
    # A forward beside the option is not a strategy.
    with pytest.raises(hlx.PricingError):
        on(hlx.Book().add("C", call, 1.0).add("F", forward(), 1.0), m).implied_vol()
    with pytest.raises(hlx.PricingError):
        on(hlx.Book(), m).implied_vol()


def test_a_smile_is_a_value_of_its_own():
    quotes = hlx.vols.FxVolSmile.from_quotes(0.10, -0.01, 0.005)
    assert quotes.quotes() == ["25P", "ATM", "25C"]
    assert quotes.vols() == pytest.approx([0.10 + 0.005 + 0.005, 0.10, 0.10 + 0.005 - 0.005])
    nodes = hlx.vols.FxVolSmile([("25C", 0.11), ("25p", 0.12), ("atm", 0.10)])
    assert nodes.quotes() == ["25P", "ATM", "25C"] and nodes.vols() == [0.12, 0.10, 0.11]
    for bad in ([("0P", 0.1)], [("ATM", -0.1)], [("ATM", 0.1), ("atm", 0.2)], [("25X", 0.1)], []):
        with pytest.raises(ValueError):
            hlx.vols.FxVolSmile(bad)
    # A surface takes a built smile beside a quote quadruple, and hands the
    # stored smile back by its expiry.
    e1, e2 = datetime.date(2026, 7, 1), datetime.date(2027, 1, 1)
    surface = hlx.vols.FxVolSurface("EUR", "USD", VALUATION, [(e1, 0.10, -0.01, 0.005), (e2, nodes)])
    assert surface.smile(e1).vols() == quotes.vols()
    assert surface.smile(e2).vols() == nodes.vols()
    assert surface.smile(datetime.date(2026, 10, 1)) is None
    assert surface.vol_at_quote(e2, "25P") == pytest.approx(0.12)
    as_quotes = hlx.vols.FxVolSurface("EUR", "USD", VALUATION, [(e1, 0.10, -0.01, 0.005), (e2, 0.10, -0.01, 0.005)])
    assert surface.vol_at_quote(e1, "ATM") == as_quotes.vol_at_quote(e1, "ATM")
    # Every smile of a surface quotes the same deltas.
    with pytest.raises(ValueError, match="same deltas"):
        hlx.vols.FxVolSurface("EUR", "USD", VALUATION, [(e1, 0.10, -0.01, 0.005), (e2, hlx.vols.FxVolSmile([("ATM", 0.1)]))])
    assert "FxVolSmile" in repr(nodes)


def test_an_fx_index_names_the_ndf_settlement():
    index = hlx.Index.fx("EUR", "USD", hlx.Calendar("EUTA"), 2, settlement=hlx.Calendar("USNY"))
    assert (index.kind(), index.name(), index.pair()) == (hlx.IndexKind.Fx, "FX-EURUSD", "EURUSD")
    fixing = index.fixing_date(VALUE_DATE)
    assert fixing < VALUE_DATE and index.value_date(fixing) == VALUE_DATE
    assert index.fixing_lag_days() == 2
    # T+2 on TARGET from 2026-07-01 is the observed US Independence Day; the
    # settlement calendar rolls the value date to Monday.
    july_first = datetime.date(2026, 7, 1)
    assert index.value_date(july_first) == datetime.date(2026, 7, 6)
    assert hlx.Index.fx("EUR", "USD", hlx.Calendar("EUTA"), 2).value_date(july_first) == datetime.date(2026, 7, 3)
    with pytest.raises(ValueError):
        index.currency()
    # The index names the settlement, and its fixing is read once it has printed.
    ndf = forward(settlement_index=index, fixing_date=fixing, settlement_currency="USD")
    by_key = forward(settlement_index="FX-EURUSD", fixing_date=fixing, settlement_currency="USD")
    assert ndf.npv(market()) == by_key.npv(market())
    fixed = market(EVE, 1.05).with_fixings([(index, fixing, 1.20)])
    assert abs(ndf.npv(fixed) - 100_000.0 * EVE_DF) < 1e-6
    assert ndf.fixings_needed(VALUE_DATE) == [("FX-EURUSD", fixing)]


def test_an_fx_swap_sheet_refuses_an_outright_that_cannot_be_one():
    t = datetime.date(2026, 10, 1)
    base = (
        hlx.MarketContext(t)
        .with_recipe_quotes("USD", {"USD-SOFR-OIS": {"1Y": 0.04, "2Y": 0.039, "5Y": 0.038}})
        .with_recipe_quotes("EUR", {"EUR-ESTR-OIS": {"1Y": 0.02, "2Y": 0.021, "5Y": 0.022}})
        .with_fx_rates([("EUR", "USD", 1.17)])
    )
    # EUR/USD FX swaps are outrights in USD per EUR, on the pair's own template.
    base.with_recipe_quotes("USD-CSA-EUR", {"EUR-USD-FXSWAP": {"6M": 1.1834, "1Y": 1.1983}})
    with pytest.raises(ValueError, match="EUR-USD-FXSWAP 6M.*not an outright"):
        base.with_recipe_quotes("USD-CSA-EUR", {"EUR-USD-FXSWAP": {"6M": 0.0042}})
    with pytest.raises(ValueError, match="other way round"):
        base.with_recipe_quotes("USD-CSA-EUR", {"EUR-USD-FXSWAP": {"6M": 1 / 1.17}})


def test_an_fx_swap_on_the_reverse_pair_is_refused_naming_the_one_to_quote():
    """One market, one spelling."""
    t = datetime.date(2026, 10, 1)
    base = (
        hlx.MarketContext(t)
        .with_recipe_quotes("USD", {"USD-SOFR-OIS": {"1Y": 0.04, "2Y": 0.039, "5Y": 0.038}})
        .with_recipe_quotes("EUR", {"EUR-ESTR-OIS": {"1Y": 0.02, "2Y": 0.021, "5Y": 0.022}})
        .with_fx_rates([("EUR", "USD", 1.17)])
    )
    for key in ("USD-CSA-EUR", "EUR-CSA-USD"):
        with pytest.raises(ValueError, match="USD-EUR-FXSWAP.*EUR-USD-FXSWAP.*USD per EUR"):
            base.with_recipe_quotes(key, {"USD-EUR-FXSWAP": {"6M": 0.8450}})
    # The template itself stays registered for booking trades.
    assert hlx.templates.get("USD-EUR-FXSWAP").family() == hlx.templates.TemplateFamily.parse("FX swap")


def test_fx_swap_templates_are_registered_for_a_stated_set_of_pairs():
    """Each of EUR, GBP, JPY, ZAR and TRY under USD, and no other."""
    for code in (
        "EUR-USD-FXSWAP",
        "GBP-USD-FXSWAP",
        "JPY-USD-FXSWAP",
        "ZAR-USD-FXSWAP",
        "TRY-USD-FXSWAP",
    ):
        assert hlx.templates.get(code).family() == hlx.templates.TemplateFamily.parse("FX swap"), code
    with pytest.raises(ValueError, match="CHF-USD-FXSWAP is not a registered template"):
        hlx.templates.get("CHF-USD-FXSWAP")


def test_a_usd_base_pair_is_quoted_in_usd_per_foreign_unit():
    """USD/JPY trades as JPY per USD; the JPY-under-USD strip is USD per JPY."""
    from helixio.calibration import helpers

    t = datetime.date(2026, 10, 1)
    spot = 1 / 157.94
    calibration_instruments = [
        helpers.fx_swap("JPY-USD-FXSWAP", t, tenor, spot=spot, outright=1 / jpy_per_usd)
        for tenor, jpy_per_usd in (("3M", 156.7609), ("1Y", 153.401))
    ]
    market = (
        hlx.MarketContext(t)
        .with_recipe_quotes("USD", {"USD-SOFR-OIS": {"1Y": 0.04, "2Y": 0.039, "5Y": 0.038}})
        .with_fx_rates([("USD", "JPY", 157.94)])
        .with_curve_helpers(calibration_instruments)
    )
    assert market.curve("discount(JPY-CSA-USD)").parameter_count() == 2
    for calibration_instrument in calibration_instruments:
        assert abs(calibration_instrument.instrument().npv(market)) < 1e-9
    with pytest.raises(ValueError, match="JPY-USD-FXSWAP 3M.*not an outright"):
        helpers.fx_swap("JPY-USD-FXSWAP", t, "3M", spot=spot, outright=156.7609)


def test_the_strike_at_a_delta_is_the_smiles_own_fixed_point():
    """The strike whose delta at the smile's vol there is the target: read back
    through the smile, a fixed-vol strike-from-delta at that vol returns it."""
    e1 = datetime.date(2026, 7, 1)
    surface = hlx.vols.FxVolSurface("EUR", "USD", VALUATION, [(e1, 0.10, -0.01, 0.005), (datetime.date(2027, 1, 1), 0.14, -0.02, 0.010)])
    forward, df_base = 1.10, 0.98
    t1 = (e1 - VALUATION).days / 365.0
    for delta in (0.25, -0.25, 0.10):
        k = surface.strike_at_delta(e1, delta, forward, df_base)
        vol = surface.vol_at_strike(e1, k, forward, df_base)
        assert hlx.vols.strike_from_delta(delta, forward, vol, t1, df_base, "spot") == pytest.approx(k, rel=1e-10)


def test_a_forward_is_stated_by_its_two_amounts():
    """A forward written as the amounts exchanged; the rate is their ratio."""
    by_amounts = hlx.products.fx_forward(
        "EUR", "USD", base_amount=NOTIONAL, quote_amount=1.10 * NOTIONAL, value_date=VALUE_DATE
    )
    assert by_amounts.npv(market()) == pytest.approx(forward().npv(market()), rel=1e-15)
    with pytest.raises(ValueError, match="exactly one"):
        hlx.products.fx_forward("EUR", "USD", base_amount=NOTIONAL, contract_rate=1.1, quote_amount=1.1e6, value_date=VALUE_DATE)
    with pytest.raises(ValueError, match="exactly one"):
        hlx.products.fx_forward("EUR", "USD", base_amount=NOTIONAL, value_date=VALUE_DATE)
    with pytest.raises(ValueError, match="zero base_amount"):
        hlx.products.fx_forward("EUR", "USD", base_amount=0.0, quote_amount=1.0, value_date=VALUE_DATE)


def test_an_imm_letter_code_names_its_month():
    assert hlx.dates.imm_code_to_dates("H22") == hlx.dates.imm_code_to_dates("MAR22")
    with pytest.raises(ValueError):
        hlx.dates.imm_code_to_dates("F22")


def test_a_pinned_quote_settles_on_its_spot_date_and_converts_today_through_both_curves():
    m = market()
    # Off New Year's Day the pair settles the following Monday, T+2 on both
    # centres; a pair the market holds no quote for has no date.
    assert m.fx_settlement("EUR", "USD") == datetime.date(2026, 1, 5)
    assert m.fx_settlement("USD", "EUR") == datetime.date(2026, 1, 5)
    assert m.fx_settlement("GBP", "USD") is None
    # The quote is the quote; today's rate carries it through the two curves.
    assert m.fx_rate("EUR", "USD") == 1.10
    settle = m.fx_settlement("EUR", "USD")
    usd = flat_curve(VALUATION, 0.045, DATES).discount(settle)
    eur = flat_curve(VALUATION, 0.025, DATES).discount(settle)
    assert abs(m.fx_rate_today("EUR", "USD") - 1.10 * usd / eur) < 1e-12
    assert abs(m.fx_rate_today("USD", "EUR") - 1.0 / (1.10 * usd / eur)) < 1e-12
    # Under dollar collateral the euro reads its dollar-collateralised curve,
    # the same flat one here, so the rate is unchanged; a pair no quote
    # reaches is refused by name.
    assert abs(m.fx_rate_today("EUR", "USD", collateral="USD") - 1.10 * usd / eur) < 1e-12
    with pytest.raises(hlx.MissingMarketInputError, match="GBP"):
        m.fx_rate_today("GBP", "USD")


def test_fx_barrier_and_exercise_state_roundtrip():
    import pickle

    surface = hlx.vols.FxVolSurface(
        "EUR", "USD", VALUATION, [(VALUE_DATE, 0.10, -0.01, 0.002)], delta_convention="forward"
    )
    m = market(spot=quoted_so_that_today_is(1.10), vols=surface)
    call = hlx.products.fx_option(
        "EUR", "USD", base_amount=NOTIONAL, kind="call", expiry=VALUE_DATE,
        value_date=VALUE_DATE + datetime.timedelta(days=2), strike=1.11,
    )
    vv = call.with_vanna_volga()
    out = vv.with_fx_barrier(lower=1.0, upper=1.2, action="knock_out")
    inside = vv.with_fx_barrier(lower=1.0, upper=1.2, action="knock_in")
    assert 0 < out.npv(m) < vv.npv(m)
    assert out.npv(m) + inside.npv(m) == pytest.approx(vv.npv(m))
    assert pickle.loads(pickle.dumps(out)).npv(m) == pytest.approx(out.npv(m))
    assert call.with_fx_barrier(lower=1.0, action="knock_out", already_touched=True).npv(m) == 0
    with pytest.raises(ValueError):
        call.with_fx_barrier(lower=1.2, upper=1.0, action="knock_out")
    after = market(VALUE_DATE + datetime.timedelta(days=1), spot=1.05)
    assert call.with_exercise_decision(False).npv(after) == 0
    assert call.with_exercise_decision(True).npv(after) < 0
