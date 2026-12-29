"""The option and cashflow-variant families through the package: the European
and Bermudan swaption on a pinned vol surface, the bond option under both
engines, the payment-in-kind bond and the asset swap — at the figures the
Rust tie-outs pin.

The option and cashflow-variant families are
constructible; the rate volatility surfaces are pinnable.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import REFERENCE, on

D = datetime.date
VALUATION = D(2026, 1, 1)
EXPIRY, TERMINATION = D(2027, 1, 5), D(2032, 1, 5)
NOTIONAL = 10_000_000.0
STRIKE = 0.030
# The fixture's Hull-White parameters, fitted to the same surface.
A, SIGMA = 0.03, 0.010_780_951_457


def curve() -> hlx.curves.DiscountCurve:
    """The fixture's curve: zero rates on Act/365F, log-linear between pillars."""
    zeros = [(D(2027, 1, 1), 0.0280), (D(2031, 1, 1), 0.0310), (D(2036, 1, 1), 0.0330), (D(2041, 1, 1), 0.0340)]
    return hlx.curves.DiscountCurve(
        VALUATION,
        [(date, math.exp(-z * (date - VALUATION).days / 365.0)) for date, z in zeros],
    )


def surface(vol_convention: str = "normal") -> hlx.vols.RateVolSurface:
    return hlx.vols.RateVolSurface(
        [1.0, 2.0, 3.0, 5.0],
        [2.0, 5.0, 10.0],
        [
            [0.0090, 0.0100, 0.0110],
            [0.0095, 0.0105, 0.0115],
            [0.0100, 0.0110, 0.0120],
            [0.0105, 0.0115, 0.0125],
        ],
        vol_convention=vol_convention,
    )


def market(convention: str = "normal", hull_white: bool = False) -> hlx.MarketContext:
    c = curve()
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", c)
        .with_projection("USD-SOFR", c)
        .with_swaption_vols("USD", surface(convention))
    )
    return m.with_hull_white("USD", A, SIGMA) if hull_white else m


def underlying(strike: float = STRIKE) -> hlx.Instrument:
    return hlx.products.vanilla_swap("USD", EXPIRY, TERMINATION, fixed_rate=strike, index="USD-SOFR", notional=NOTIONAL, side="payer")


def test_the_surface_is_a_grid_in_years():
    s = surface()
    assert s.expiries() == [1.0, 2.0, 3.0, 5.0]
    assert s.tenors() == [2.0, 5.0, 10.0]
    assert s.vol_convention().code() == "normal"
    assert hlx.vols.RateVolSurface([1.0], [5.0], [[0.01]], vol_convention="lognormal").vol_convention().code() == "lognormal"
    with pytest.raises(ValueError, match="volatility convention"):
        hlx.vols.RateVolSurface([1.0], [5.0], [[0.01]], vol_convention="shifted")
    with pytest.raises(ValueError):
        hlx.vols.RateVolSurface([1.0, 2.0], [5.0], [[0.01]], vol_convention="normal")


def test_the_surface_answers_a_reading():
    s = surface()
    # At a node the read returns the node's vol.
    assert s.vol(2.0, 5.0) == 0.0105
    assert s.vol(5.0, 10.0) == 0.0125
    # At a quoted expiry the row is linear in vol across tenor.
    assert s.vol(1.0, 7.5) == pytest.approx((s.vol(1.0, 5.0) + s.vol(1.0, 10.0)) / 2, abs=1e-15)
    # Between quoted expiries the blend is in total variance, not in vol —
    # the same claim off-pillar would pass for the wrong reason.
    t0, t1, t = 1.0, 2.0, 1.5
    w = (t - t0) / (t1 - t0)
    v0, v1 = s.vol(t0, 5.0), s.vol(t1, 5.0)
    in_variance = math.sqrt((v0 * v0 * t0 * (1 - w) + v1 * v1 * t1 * w) / t)
    assert s.vol(t, 5.0) == pytest.approx(in_variance, abs=1e-15)
    in_vol = v0 * (1 - w) + v1 * w
    assert abs(s.vol(t, 5.0) - in_vol) > 1e-6
    # Flat beyond every edge.
    assert s.vol(10.0, 20.0) == s.vol(5.0, 10.0)


def test_a_swaption_straddle_quotes_the_surface_vol():
    """A payer and a receiver at one strike quote the vol the surface reads at
    the option's expiry and tenor — the same number one leg alone quotes —
    and a Hull-White leg has no flat vol to state."""
    m = market()
    payer = hlx.products.european_swaption(underlying(), EXPIRY, strike=STRIKE, side="payer")
    receiver = hlx.products.european_swaption(underlying(), EXPIRY, strike=STRIKE, side="receiver")
    straddle = hlx.Book().add("PAY", payer, 1.0).add("REC", receiver, 1.0)
    vol = on(straddle, m).implied_vol()
    assert 0.0090 <= vol <= 0.0125
    assert abs(vol - on(hlx.Book().add("PAY", payer, 1.0), m).implied_vol()) < 1e-9
    assert abs(on(straddle, m).implied_vol(on(straddle, m).npv()) - vol) < 1e-9
    hw = hlx.products.european_swaption(underlying(), EXPIRY, strike=STRIKE, side="payer", engine="hull_white")
    with pytest.raises(hlx.PricingError):
        on(hlx.Book().add("HW", hw, 1.0), market(hull_white=True)).implied_vol()


def test_swaption_side_codes_preserve_payer_and_receiver_values():
    m = market()

    def price(side):
        return hlx.products.european_swaption(underlying(), EXPIRY, strike=STRIKE, side=side).npv(m)

    payer, receiver = hlx.products.Side.Payer, hlx.products.Side.Receiver
    values = [price(payer), price(receiver)]
    assert values[0] != values[1]
    assert [price(payer.code()), price(receiver.code())] == values


def test_the_european_swaption_ties_out():
    payer = hlx.products.european_swaption(underlying(), EXPIRY, strike=STRIKE, side="payer")
    assert payer.product().code() == "EuropeanSwaption"
    assert abs(payer.npv(market()) - 240_093.0680736253) < 1e-6
    # The same 1.00% read as a lognormal vol is a different, smaller number.
    assert abs(payer.npv(market("lognormal")) - 109_558.9362246520) < 1e-6
    # Payer minus receiver is the forward swap, whatever the vol convention.
    receiver = hlx.products.european_swaption(underlying(), EXPIRY, strike=STRIKE, side="receiver")
    m = market()
    assert abs((payer.npv(m) - receiver.npv(m)) - underlying().npv(m)) < 1e-6
    # The Hull-White engine prices the same option off the fitted model.
    hw = hlx.products.european_swaption(underlying(), EXPIRY, strike=STRIKE, side="payer", engine="hull_white")
    assert abs(hw.npv(market(hull_white=True)) - payer.npv(m)) < 0.05 * payer.npv(m)
    with pytest.raises(hlx.PricingError):
        payer.npv(hlx.MarketContext(REFERENCE).with_discount("USD", curve()).with_projection("USD-SOFR", curve()))


def test_the_bermudan_is_worth_at_least_the_european():
    m = market(hull_white=True)
    european = hlx.products.european_swaption(underlying(), EXPIRY, strike=STRIKE, side="payer", engine="hull_white")
    bermudan = hlx.products.bermudan_swaption(
        underlying(), [EXPIRY, D(2028, 1, 5), D(2029, 1, 5)], strike=STRIKE, side="payer"
    )
    assert bermudan.product().code() == "BermudanSwaption"
    assert bermudan.npv(m) >= european.npv(m) - 1e-6, "more exercise dates cannot be worth less"
    # The lattice needs the model: without it, the seam refuses.
    with pytest.raises(hlx.PricingError):
        bermudan.npv(market())
    with pytest.raises(ValueError):
        hlx.products.bermudan_swaption(underlying(), [], strike=STRIKE, side="payer")
    with pytest.raises(ValueError):
        hlx.products.bermudan_swaption(underlying(), [D(2028, 1, 5), EXPIRY], strike=STRIKE, side="payer")


def test_the_underlying_must_be_a_swap():
    from support import NOTIONAL as CREDIT_NOTIONAL, TRADE

    cds = hlx.products.credit_default_swap(TRADE, "ACME", "USD", "5Y", notional=CREDIT_NOTIONAL, coupon=0.01)
    with pytest.raises(ValueError, match="CreditDefaultSwap"):
        hlx.products.european_swaption(cds, EXPIRY, strike=STRIKE, side="payer")
    with pytest.raises(ValueError, match="unknown side"):
        hlx.products.european_swaption(underlying(), EXPIRY, strike=STRIKE, side="straddle")
    with pytest.raises(ValueError, match="swaption engine"):
        hlx.products.european_swaption(underlying(), EXPIRY, strike=STRIKE, side="payer", engine="lattice")


def flat(zero: float) -> hlx.curves.DiscountCurve:
    dates = [D(2028, 1, 1), D(2033, 1, 1)]
    return hlx.curves.DiscountCurve(
        VALUATION, [(d, math.exp(-zero * (d - VALUATION).days / 365.0)) for d in dates]
    )


def bullet() -> hlx.Instrument:
    bond = hlx.products.fixed_rate_bond("USD", VALUATION, D(2031, 1, 1), coupon=0.05, frequency="Annual", day_count="30/360")
    return hlx.products.callable_bond(bond, [])


def test_the_bond_option_prices_on_both_engines():
    yield_vols = hlx.vols.RateVolSurface([0.5, 5.0], [1.0, 12.0], [[0.0080, 0.0080], [0.0080, 0.0080]])
    m = hlx.MarketContext(VALUATION).with_discount("USD", flat(0.04)).with_bond_yield_vols("USD", yield_vols)
    call = hlx.products.bond_option(bullet(), D(2028, 1, 1), strike=98.0, kind="call")
    assert call.product().code() == "BondOption"
    assert call.npv(m) > 0.0
    put = hlx.products.bond_option(bullet(), D(2028, 1, 1), strike=98.0, kind="put")
    # A call struck below the forward is worth more than the put at the same strike.
    assert call.npv(m) > put.npv(m)
    # Struck on the yield instead of the price flips which side is in the money.
    on_yield = hlx.products.bond_option(bullet(), D(2028, 1, 1), strike=0.04, strike_kind="yield", kind="call")
    assert on_yield.npv(m) > 0.0
    hw = m.with_hull_white("USD", 0.03, 0.010)
    lattice = hlx.products.bond_option(bullet(), D(2028, 1, 1), strike=98.0, kind="call", engine="hull_white")
    assert lattice.npv(hw) > 0.0
    with pytest.raises(hlx.PricingError):
        lattice.npv(m)
    with pytest.raises(ValueError, match="bond strike"):
        hlx.products.bond_option(bullet(), D(2028, 1, 1), strike=98.0, strike_kind="par")
    # The core refuses a callable or credit-tagged underlying.
    bond = hlx.products.fixed_rate_bond("USD", VALUATION, D(2031, 1, 1), coupon=0.05, frequency="Annual", day_count="30/360")
    with pytest.raises(ValueError):
        hlx.products.bond_option(hlx.products.callable_bond(bond, [{"date": D(2029, 1, 1), "price": 100.0, "kind": "call"}]), D(2028, 1, 1), strike=98.0)
    with pytest.raises(ValueError):
        hlx.products.bond_option(hlx.products.callable_bond(bond, [], issuer="ACME/SeniorUnSec/XR14/USD"), D(2028, 1, 1), strike=98.0)


def test_a_bond_option_reads_the_surface_its_key_names():
    """A surface pinned under a security's own key
    is the one an option naming it reads; the currency's stays the default."""
    flat_vol = lambda v: hlx.vols.RateVolSurface([0.5, 5.0], [1.0, 12.0], [[v, v], [v, v]])
    m = (hlx.MarketContext(VALUATION).with_discount("USD", flat(0.04))
         .with_bond_yield_vols("USD", flat_vol(0.0080)).with_bond_yield_vols("SEC1", flat_vol(0.0160)))
    assert m.bond_yield_vols("SEC1").vol(1.0, 5.0) == 0.0160
    on_currency = hlx.products.bond_option(bullet(), D(2028, 1, 1), strike=98.0, kind="call")
    on_security = hlx.products.bond_option(bullet(), D(2028, 1, 1), strike=98.0, kind="call", yield_vol="SEC1")
    assert on_security.npv(m) > on_currency.npv(m)
    assert on_security.diagnostics(m).yield_vol == 0.0160
    with pytest.raises(hlx.PricingError, match="SEC2"):
        hlx.products.bond_option(bullet(), D(2028, 1, 1), strike=98.0, kind="call", yield_vol="SEC2").npv(m)
    with pytest.raises(hlx.PricingError, match="SEC2"):
        m.bond_yield_vols("SEC2")


def test_the_pik_bond_accretes_instead_of_paying():
    m = hlx.MarketContext(REFERENCE).with_discount("USD", flat(0.04))
    pik = hlx.products.payment_in_kind_bond("USD", VALUATION, D(2031, 1, 1), rate=0.05, frequency="Annual", day_count="30/360", face=100.0)
    assert pik.product().code() == "PaymentInKindBond"
    # Nothing is paid until maturity, so its value is one discounted redemption
    # of an accreted face — above par at a 5% accretion against a 4% curve.
    value = pik.npv(m)
    assert value > 100.0
    cash = hlx.products.callable_bond(
        hlx.products.fixed_rate_bond("USD", VALUATION, D(2031, 1, 1), coupon=0.05, frequency="Annual", day_count="30/360"), []
    ).npv(m)
    assert value != pytest.approx(cash, abs=1e-6), "a PIK bond is not its cash-paying twin"
    with pytest.raises(ValueError):
        hlx.products.payment_in_kind_bond("USD", VALUATION, D(2031, 1, 1), rate=0.0, frequency="Annual", day_count="30/360", face=100.0)


def test_the_asset_swap_prices_under_both_conventions():
    c = flat(0.04)
    m = hlx.MarketContext(REFERENCE).with_discount("USD", c).with_projection("USD-SOFR", c)

    def package(**kw):
        return hlx.products.asset_swap(bullet(), VALUATION, "USD-SOFR", "6M", notional=1_000_000.0, dirty_price=101.0, spread=0.0025, **kw)

    par_par = package()
    proceeds = package(kind="proceeds")
    assert par_par.product().code() == "AssetSwap"
    assert par_par.npv(m) != proceeds.npv(m), "the two conventions differ"
    sold = package(position="short")
    assert abs(sold.npv(m) + par_par.npv(m)) < 1e-9, "the seller is the buyer's mirror"
    with pytest.raises(ValueError, match="asset swap convention"):
        package(kind="matched")
    with pytest.raises(ValueError, match="CreditDefaultSwap"):
        from support import NOTIONAL as CN, TRADE

        hlx.products.asset_swap(
            hlx.products.credit_default_swap(TRADE, "ACME", "USD", "5Y", notional=CN, coupon=0.01),
            VALUATION,
            "USD-SOFR",
            "6M",
            notional=1.0,
            dirty_price=100.0,
            spread=0.0,
        )


def test_the_asset_swap_reads_its_index_curve():
    """The index part is valued, not assumed to be par. Projected below where
    it discounts, the package needs a wider spread, and on a market with no
    curve for its index it refuses rather than pricing the index at par."""
    c = flat(0.04)
    one = hlx.MarketContext(REFERENCE).with_discount("USD", c).with_projection("USD-SOFR", c)
    two = hlx.MarketContext(REFERENCE).with_discount("USD", c).with_projection("USD-SOFR", flat(0.035))
    swap = hlx.products.asset_swap(bullet(), VALUATION, "USD-SOFR", "6M", notional=1_000_000.0, dirty_price=101.0, spread=0.0)
    widened = (swap.par_spread(two) - swap.par_spread(one)) * 1e4
    assert 45.0 < widened < 55.0, widened
    with pytest.raises(hlx.PricingError):
        swap.npv(hlx.MarketContext(REFERENCE).with_discount("USD", c))


def test_an_option_reads_back_its_engine_and_its_underlying():
    swap = underlying()
    payer = hlx.products.european_swaption(swap, EXPIRY, strike=STRIKE, side="payer")
    assert payer.engine().code() == "surface"
    assert hlx.products.european_swaption(swap, EXPIRY, strike=STRIKE, side="payer", engine="hull_white").engine().code() == "hull_white"
    read = payer.underlying()
    assert read is not None and read.product() == swap.product()
    m = market()
    assert read.npv(m) == swap.npv(m)
    assert read.market_data_needs() == swap.market_data_needs()
    # A product that prices one way and is written on nothing reads back neither.
    assert swap.engine() is None and swap.underlying() is None


def test_cash_settlement_is_the_par_yield_annuity():
    """A cash-settled swaption pays on the par-yield
    annuity. On a 1Y×5Y EUR payer on 6M Euribor, 3% strike, 50bp normal vol,
    the cash value is 0.9988286727779 of the physical one.

    The figures are recorded at full precision on modified-following
    schedules with indexed coupons, which is what this library generates. The
    *at-par* coupon mode gives 0.9988307183, close enough that only a tight
    tolerance tells the two apart."""
    zeros = [(D(2027, 1, 1), 0.0280), (D(2031, 1, 1), 0.0310), (D(2036, 1, 1), 0.0330), (D(2041, 1, 1), 0.0340)]
    curve = hlx.curves.DiscountCurve(VALUATION, [(date, math.exp(-z * (date - VALUATION).days / 365.0)) for date, z in zeros])
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-6M", curve)
        .with_swaption_vols("EUR", hlx.vols.RateVolSurface([1.0], [5.0], [[0.005]]))
    )
    swap = hlx.products.vanilla_swap("EUR", EXPIRY, TERMINATION, fixed_rate=0.03, index="EUR-EURIBOR-6M", notional=NOTIONAL, side="payer")
    physical = hlx.products.european_swaption(swap, EXPIRY, strike=0.03, side="payer")
    cash = hlx.products.european_swaption(swap, EXPIRY, strike=0.03, side="payer", settlement="cash")
    # Fixed figures this test pins, to the digit.
    assert physical.npv(m) == pytest.approx(167_530.884_987_340_57, rel=1e-13)
    assert swap.par_rate(m) == pytest.approx(0.032_913_746_579_125_72, rel=1e-13)
    ratio = cash.npv(m) / physical.npv(m)
    assert abs(ratio - 0.998_828_672_777_923_5) < 1e-12, ratio
    assert cash.npv(m) < physical.npv(m)
    receiver_cash = hlx.products.european_swaption(swap, EXPIRY, strike=0.03, side="receiver", settlement="cash")
    receiver = hlx.products.european_swaption(swap, EXPIRY, strike=0.03, side="receiver")
    # Parity holds on each annuity: payer − receiver scales the same way.
    assert (cash.npv(m) - receiver_cash.npv(m)) / (physical.npv(m) - receiver.npv(m)) == pytest.approx(ratio, rel=1e-9)
    with pytest.raises(ValueError, match="swaption settlement"):
        hlx.products.european_swaption(swap, EXPIRY, strike=0.03, side="payer", settlement="collateralised")
    with pytest.raises(hlx.PricingError):
        hlx.products.european_swaption(swap, EXPIRY, strike=0.03, side="payer", engine="hull_white", settlement="cash").npv(m.with_hull_white("EUR", 0.03, 0.01))


def test_a_swaption_cube_is_read_at_the_moneyness():
    """A swaption smile is quoted at spreads to
    the forward, so two strikes either side of it read their own columns. The
    expiry columns are identical here, so only the strike axis is under test."""
    zeros = [(D(2027, 1, 1), 0.0280), (D(2031, 1, 1), 0.0310), (D(2036, 1, 1), 0.0330)]
    curve = hlx.curves.DiscountCurve(
        VALUATION, [(date, math.exp(-z * (date - VALUATION).days / 365.0)) for date, z in zeros]
    )
    cube = hlx.vols.RateVolSurface.cube(
        [1.0, 3.0],
        [5.0],
        [-0.0050, 0.0, 0.0050],
        [[[0.0120, 0.0090, 0.0130]], [[0.0120, 0.0090, 0.0130]]],
        strike_axis="spread_to_atm",
    )
    assert cube.strike_axis().code() == "spread_to_atm"
    # Read at a moneyness, not at a rate.
    assert cube.vol(1.0, 5.0, 0.0) == 0.0090
    assert cube.vol(1.0, 5.0, 0.0050) == 0.0130

    base = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-6M", curve)
    )
    swap = hlx.products.vanilla_swap(
        "EUR", EXPIRY, TERMINATION, fixed_rate=0.03, index="EUR-EURIBOR-6M", notional=NOTIONAL, side="payer"
    )
    forward = swap.par_rate(base.with_swaption_vols("EUR", hlx.vols.RateVolSurface([1.0], [5.0], [[0.009]])))

    smiled = base.with_swaption_vols("EUR", cube)
    for spread, vol in ((0.0, 0.0090), (0.0050, 0.0130)):
        option = hlx.products.european_swaption(swap, EXPIRY, strike=forward + spread, side="payer")
        flat = base.with_swaption_vols("EUR", hlx.vols.RateVolSurface([1.0], [5.0], [[vol]]))
        assert option.npv(smiled) == pytest.approx(option.npv(flat), rel=1e-6)

    # A cap cannot read a cube, and a swaption cannot read a cap's smile.
    with pytest.raises(hlx.PricingError, match="absolute strikes"):
        hlx.products.interest_rate_cap_floor(
            "EUR-EURIBOR-6M", EXPIRY, TERMINATION, notional=NOTIONAL, strike=0.03, first_caplet_excluded=False
        ).npv(base.with_cap_vols("EUR", cube))


def test_a_swaption_lists_the_surface_it_reads():
    payer = hlx.products.european_swaption(underlying(), EXPIRY, strike=STRIKE, side="payer")
    assert ("swaption_vol", "USD") in payer.market_data_needs()


def test_a_callable_swap_is_the_swap_and_its_cancellation_right():
    """A callable swap: a payer swap the holder may cancel is the swap plus a
    receiver Bermudan at its own rate; one the counterparty may cancel is the
    swap less a payer Bermudan."""
    m = market(hull_white=True)
    dates = [D(2028, 1, 5), D(2029, 1, 5), D(2030, 1, 5)]
    swap = underlying()
    held = hlx.products.callable_swap(swap, dates)
    sold = hlx.products.callable_swap(swap, dates, callable_by="counterparty")
    receiver = hlx.products.bermudan_swaption(swap, dates, strike=STRIKE, side="receiver")
    payer = hlx.products.bermudan_swaption(swap, dates, strike=STRIKE, side="payer")
    assert held.product().code() == "CallableSwap"
    assert held.npv(m) == pytest.approx(swap.npv(m) + receiver.npv(m), abs=1e-6)
    assert sold.npv(m) == pytest.approx(swap.npv(m) - payer.npv(m), abs=1e-6)
    assert held.npv(m) > swap.npv(m) > sold.npv(m)
    with pytest.raises(ValueError, match="callable by"):
        hlx.products.callable_swap(swap, dates, callable_by="nobody")


@pytest.mark.parametrize("by", ["holder", "counterparty"])
def test_callable_coupon_rebooks_and_reports_solver_details(by):
    m = market(hull_white=True)

    def book(rate):
        return hlx.products.callable_swap(underlying(rate), [D(2028, 1, 5), D(2029, 1, 5)], callable_by=by)

    trade = book(0.075)
    rate = trade.par_rate(m)
    solve = trade.callable_fair_rate(m)
    assert solve["lower"][0] <= rate <= solve["upper"][0]
    assert solve["rate"][0] == pytest.approx(rate, abs=1e-13)
    assert solve["iterations"][0] > 0 and solve["slope"][0] < 0
    assert abs(solve["residual"][0]) <= NOTIONAL * 1e-10
    assert abs(book(rate).npv(m)) <= NOTIONAL * 1e-10
    with pytest.raises(hlx.PricingError, match="par_spread"):
        trade.par_spread(m)
    with pytest.raises(hlx.PricingError):
        trade.par_rate(market())
    with pytest.raises(hlx.PricingError, match="callable_fair_rate"):
        underlying().callable_fair_rate(m)


@pytest.mark.parametrize("by", ["holder", "counterparty"])
def test_exercise_probabilities_and_boundaries(by):
    m = market(hull_white=True)
    dates = [VALUATION, D(2028, 1, 5), D(2029, 1, 5)]
    trade = hlx.products.callable_swap(underlying(), dates, callable_by=by)
    value = trade.npv(m)
    rows = trade.exercise_probabilities(m).to_records()
    assert [r["exercise_date"] for r in rows] == dates
    assert [r["status"] for r in rows] == ["expired", "live", "live"]
    assert {(r["exercised_by"], r["measure"]) for r in rows} == {(by, "risk_neutral")}
    first = [r["first_exercise_probability"] for r in rows]
    assert min(first) >= 0 and first[0] == 0 and math.isnan(rows[0]["conditional_probability"])
    assert sum(first) + rows[0]["never_exercised_probability"] == pytest.approx(1, abs=1e-10)
    edges = trade.exercise_boundaries(m, steps=200)
    side = "below" if by == "holder" else "above"
    assert edges["region"] == ["", side, side]
    assert trade.npv(m) == value
    with pytest.raises(hlx.PricingError, match="exercise_probabilities"):
        underlying().exercise_probabilities(m)
    with pytest.raises(hlx.PricingError):
        trade.exercise_boundaries(m, steps=1)


def test_callable_flat_policy_reports_the_failed_bracket():
    # At vanishing volatility the holder can walk away from the entire swap
    # on its start date. A zero-cost plateau cannot identify a unique rate.
    m = market().with_hull_white("USD", A, 1e-7)
    trade = hlx.products.callable_swap(underlying(), [EXPIRY])
    for solve in (trade.par_rate, trade.callable_fair_rate):
        with pytest.raises(hlx.SolveError, match="flat or ambiguous.*iterations.*bracket.*residual"):
            solve(m)


def test_bermudan_shared_tree_and_gaussian_engine():
    m = market(hull_white=True)
    dates = [EXPIRY, D(2028, 1, 5), D(2029, 1, 5)]
    trades = [hlx.products.bermudan_swaption(underlying(), dates, strike=STRIKE, side=k)
              for k in ("payer", "receiver")]
    tree = hlx.models.BermudanPortfolio(m, trades)
    assert tree.prices() == pytest.approx([trade.npv(m) for trade in trades], abs=1e-6)
    for i, trade in enumerate(trades):
        assert tree.npv(i) == tree.prices()[i]
        rows = tree.exercise_regions(i)
        assert [d for d, _ in rows] == dates
        assert all(low <= high for _, intervals in rows for low, high in intervals)
        assert rows[-1][1]
        assert hlx.models.bermudan_gaussian(m, trade) == pytest.approx(tree.npv(i), rel=0.01)
    assert hlx.models.BermudanPortfolio(m, trades, steps=250).n_steps == 250
    single = hlx.products.bermudan_swaption(underlying(), dates[:1], strike=STRIKE, side="payer")
    european = hlx.products.european_swaption(underlying(), EXPIRY, strike=STRIKE, side="payer", engine="hull_white")
    mixed = hlx.models.BermudanPortfolio(m, [single, *trades])
    assert mixed.prices() == pytest.approx([single.npv(m), *tree.prices()], abs=1e-6)
    assert [d for d, _ in mixed.exercise_regions(0)] == dates[:1]
    with pytest.raises(hlx.PricingError):
        hlx.models.BermudanPortfolio(m, [])
    with pytest.raises(hlx.PricingError):
        hlx.models.BermudanPortfolio(m, [single], steps=3660)
    assert hlx.models.bermudan_gaussian(m, single, 512) == pytest.approx(european.npv(m), rel=0.0001)
    with pytest.raises(IndexError):
        tree.npv(2)
    with pytest.raises(hlx.PricingError):
        hlx.models.BermudanPortfolio(m, trades, steps=1)
    with pytest.raises(hlx.PricingError):
        hlx.models.bermudan_gaussian(m, single, 0)


@pytest.mark.parametrize("shape", ["flat", "piecewise"])
def test_bermudan_quote_risk_from_strip(shape):
    dates = [EXPIRY, D(2028, 1, 5)]
    strip = [(expiry, TERMINATION) for expiry in dates]
    trade = hlx.products.bermudan_swaption(underlying(), dates, strike=STRIKE, side="payer")

    def fitted(first):
        m = market().with_flat_swaption_vol("USD", EXPIRY, TERMINATION, first)
        m = m.with_flat_swaption_vol("USD", dates[1], TERMINATION, 0.0102)
        fit = hlx.calibration.hull_white_strip(m, "USD", strip, A, shape=shape)
        return hlx.models.bermudan_quote_risk(m, trade, fit)

    price, rows = fitted(0.01)
    assert price > 0
    assert [(expiry, end) for expiry, end, _ in rows] == strip
    bump = (fitted(0.0100001)[0] - fitted(0.0099999)[0]) / 2e-7
    assert rows[0][2] == pytest.approx(bump, rel=1e-5)


def test_two_factor_bermudan_limits_and_decision_grid():
    option = hlx.products.bermudan_swaption(
        underlying(), [EXPIRY, D(2028, 1, 5), D(2029, 1, 5)], strike=STRIKE, side="payer"
    )
    m = market(hull_white=True)
    expected = hlx.models.bermudan_gaussian(m, option, 256)
    # With equal speeds, independent shocks with 3:4 loadings have a 5-unit norm.
    for model in (hlx.models.Gaussian2(A, 0.4, SIGMA, 0, 0),
                  hlx.models.Gaussian2(A, A, SIGMA * 0.6, SIGMA * 0.8, 0)):
        value, error = model.bermudan_lsm(market(), option, paths=65536, seed=1001)
        assert error > 0 and abs(expected - value) < 5 * error
        assert (value, error) == model.bermudan_lsm(market(), option, paths=65536, seed=1001)
    observations = hlx.models.bermudan_convergence(m, option, [100, 200, 400])
    assert [n for n, _, _ in observations] == [100, 200, 400]
    for _, pv, rows in observations:
        assert pv == pytest.approx(expected, rel=0.015)
        assert len(rows) == 3 and all(len(regions) == 1 for _, regions in rows)
    # The last exercise threshold is resolved to within two lattice spacings.
    assert abs(observations[-1][2][-1][1][0][0] - observations[-2][2][-1][1][0][0]) < 0.005
    ids = hlx.models.risk_coordinates(m)
    x = [float(i == "discount(USD) pillar 2031-01-01") for i in ids]
    y = [float(i == "projection(USD-SOFR) pillar 2031-01-01") for i in ids]
    val, dx, dy, xx, yy, xy = hlx.models.bermudan_cross_risk(m, option, x, y)
    assert val == pytest.approx(option.npv(m))
    assert all(math.isfinite(v) for v in (dx, dy, xx, yy, xy))
    assert dx and dy and abs(xy) > 1
    assert hlx.models.bermudan_cross_risk(m, option, y, x)[5] == pytest.approx(xy)
    with pytest.raises(hlx.PricingError):
        hlx.models.bermudan_cross_risk(m, option, [], y)


def test_least_squares_holdout_and_validation():
    # The training half sees a continuation worth 2. The unseen half pays 0.
    # A policy fitted on held-out outcomes would exercise at 1.5 instead.
    exercise = [([0., 0., 0.], 1.5, 0.)] * 64
    future = [([0., 0., 0.], None, float(i < 32) * 2) for i in range(64)]
    assert hlx.models.least_squares_mc([exercise, future]) == (0., 0.)
    with pytest.raises(hlx.PricingError):
        hlx.models.least_squares_mc([exercise, future[:-1]])
    with pytest.raises(ValueError):
        hlx.models.Gaussian2(0.03, 0.1, 0.01, 0.005, -1.01)


def test_exercise_rates_center_on_the_market_forward_across_grid_resolutions():
    # The payer and receiver exercise in opposite tails of a symmetric tree.
    # Their outer endpoints therefore isolate the deterministic HW shift.
    dates = [EXPIRY, D(2028, 1, 5), D(2029, 1, 5)]
    rate = 0.034
    c = hlx.curves.DiscountCurve.flat(VALUATION, rate)
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", c)
        .with_projection("USD-SOFR", c)
        .with_hull_white("USD", A, SIGMA)
    )
    trades = [
        hlx.products.bermudan_swaption(underlying(), dates, strike=STRIKE, side=side)
        for side in ("payer", "receiver")
    ]
    for steps in (117, 389):
        tree = hlx.models.BermudanPortfolio(m, trades, steps=steps)
        for (day, payer), (other_day, receiver) in zip(
            tree.exercise_regions(0), tree.exercise_regions(1), strict=True
        ):
            assert day == other_day
            t = (day - VALUATION).days / 365
            center = rate + 0.5 * (SIGMA * -math.expm1(-A * t) / A) ** 2
            assert (payer[-1][1] + receiver[0][0]) / 2 == pytest.approx(center, abs=1e-11)
