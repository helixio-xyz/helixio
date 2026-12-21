"""CMS spread coupons from Python.

A CMS coupon can observe the spread of two swap rates. The plain
spread is the difference of the two adjusted rates; a collar on it composes
as on any coupon; a strip books against a fixed leg.
"""

import math
import datetime

import pytest

import helixio as hlx

from support import flat_curve, risk_pair

D = datetime.date
VALUATION = D(2026, 1, 2)
TERMS = ("EUR-EURIBOR-6M-IRS", "10Y", "2Y", D(2028, 1, 3), D(2029, 1, 5))
KAPPA = 0.01


def market(vol=0.0080, convention="normal") -> hlx.MarketContext:
    pillars = [D(2027, 1, 2), D(2045, 1, 2)]
    grid = [[vol] * 2 for _ in range(3)]
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", flat_curve(VALUATION, 0.024, pillars))
        .with_projection("EUR-EURIBOR-6M", flat_curve(VALUATION, 0.027, pillars))
        .with_swaption_vols("EUR", hlx.vols.RateVolSurface([0.25, 1.0, 5.0], [1.0, 30.0], grid, convention))
    )


def test_the_plain_spread_is_the_difference_of_the_adjusted_rates():
    m = market()
    template, tenor, minus, fixing, payment = TERMS
    kappa = KAPPA
    _, ten = hlx.rates.cms_rate(template, tenor, fixing, payment, market=m, mean_reversion=kappa)
    _, two = hlx.rates.cms_rate(template, minus, fixing, payment, market=m, mean_reversion=kappa)
    plain = hlx.rates.cms_spread_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA, correlation=0.6)
    assert plain == pytest.approx(ten - two, abs=1e-15)


@pytest.mark.parametrize("vol,convention", [(0.0080, "normal"), (0.25, "lognormal")])
def test_a_cap_and_floor_on_the_spread_bracket_it(vol, convention):
    m = market(vol, convention)
    plain = hlx.rates.cms_spread_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA, correlation=0.6)
    capped = hlx.rates.cms_spread_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA, correlation=0.6, cap=plain)
    floored = hlx.rates.cms_spread_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA, correlation=0.6, floor=plain)
    assert capped < plain < floored
    # Lower correlation, more spread vol: the floor is worth more.
    looser = hlx.rates.cms_spread_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA, correlation=0.0, floor=plain)
    assert looser > floored


def test_a_spread_strip_books_against_a_fixed_leg():
    schedule = hlx.dates.Schedule.from_dates([D(2027 + y, 1, 5) for y in range(6)])
    ends = [end for _, end in schedule.periods()]
    fixed = hlx.Leg(
        hlx.legs.fixed_rate_coupons(schedule, ends, "EUR", notional=1e7, fixed_rate=0.001, day_count="30/360"),
        "pay",
        "EUR",
    )
    spread = hlx.Leg(
        hlx.legs.cms_spread_coupons(
            schedule, ends, "EUR-EURIBOR-6M-IRS", "10Y", "2Y", notional=1e7, day_count="ACT/360", correlation=0.6
        ),
        "receive",
        "EUR",
    ).with_collar(floor=0.0)
    swap = hlx.products.swap_from_legs(fixed, spread)
    assert set(spread.cashflow_records(market())["kind"]) == {"CmsSpread"}
    assert math.isfinite(swap.npv(market()))


TEN, TWO = "EUR-EURIBOR-6M-IRS-10Y", "EUR-EURIBOR-6M-IRS-2Y"


def spread_swap(correlation) -> hlx.Instrument:
    schedule = hlx.dates.Schedule.from_dates([D(2027 + y, 1, 5) for y in range(6)])
    ends = [end for _, end in schedule.periods()]
    fixed = hlx.Leg(
        hlx.legs.fixed_rate_coupons(schedule, ends, "EUR", notional=1e7, fixed_rate=0.004, day_count="ACT/360"),
        "pay",
        "EUR",
    )
    spread = hlx.Leg(
        hlx.legs.cms_spread_coupons(
            schedule, ends, "EUR-EURIBOR-6M-IRS", "10Y", "2Y", notional=1e7, day_count="ACT/360",
            correlation=correlation,
        ),
        "receive",
        "EUR",
    ).with_collar(floor=0.0)
    return hlx.products.swap_from_legs(fixed, spread)


@pytest.mark.parametrize("vol,convention", [(0.0080, "normal"), (0.25, "lognormal")])
def test_a_spread_can_read_its_correlation_from_the_market(vol, convention):
    """`correlation="Market"` reads the market's mark for the pair
    of swap indices: it prices as the contract number, declares the pair, and
    carries a row on the correlation axis equal to the bump's first order; a
    contract correlation carries none; a scenario moves the mark."""
    base = market(vol, convention)
    at = lambda rho: base.with_cms_spread_correlation(TWO, TEN, rho)
    on_market, contract = spread_swap("Market"), spread_swap(0.6)
    assert on_market.npv(at(0.6)) == contract.npv(at(0.6))
    assert at(0.6).cms_spread_correlation(TEN, TWO).parameters() == [0.6]
    assert ("cms_spread_correlation", f"{TEN}/{TWO}") in on_market.market_data_needs()

    rate = hlx.rates.cms_spread_coupon_rate(*TERMS, market=at(0.6), mean_reversion=KAPPA, correlation="Market", floor=0.0)
    assert rate == hlx.rates.cms_spread_coupon_rate(*TERMS, market=base, mean_reversion=KAPPA, correlation=0.6, floor=0.0)

    _, risk = risk_pair(hlx.Book().add("S", on_market, 1.0), at(0.6))
    rows = {k: v for k, v in zip(risk["input"], risk["value"]) if k.startswith("cms spread correlation")}
    assert list(rows) == [f"cms spread correlation {TEN}/{TWO}"]
    h = 1e-5
    bumped = (on_market.npv(at(0.6 + h)) - on_market.npv(at(0.6 - h))) / (2 * h)
    assert rows[f"cms spread correlation {TEN}/{TWO}"] == pytest.approx(bumped, rel=1e-6)
    _, contract_risk = risk_pair(hlx.Book().add("S", contract, 1.0), at(0.6))
    assert not [k for k in contract_risk["input"] if k.startswith("cms spread correlation")]

    shocked = hlx.Scenario("corr").shift(f"cms_spread_correlation({TEN}/{TWO})", -0.1)
    assert on_market.npv(at(0.6).under(shocked)) == on_market.npv(at(0.5))


def test_a_market_spread_correlation_is_refused_where_it_is_missing():
    with pytest.raises(hlx.PricingError, match="EUR-EURIBOR-6M-IRS-10Y/EUR-EURIBOR-6M-IRS-2Y"):
        spread_swap("Market").npv(market())
    with pytest.raises(hlx.PricingError, match="IRS-2Y"):
        market().cms_spread_correlation(TEN, TWO)
    with pytest.raises(ValueError, match=r"\[-1, 1\]"):
        market().with_cms_spread_correlation(TEN, TWO, 1.2)
    # The word is read in any case; a different word is refused naming it.
    with pytest.raises(ValueError, match="Market"):
        spread_swap("mkt")


def test_a_one_pillar_term_structure_is_the_flat_mark():
    """A number is the flat mark, a one-pillar curve prices as it
    bit for bit, and the reader hands back the curve pinned."""
    swap = spread_swap("Market")
    flat = market().with_cms_spread_correlation(TEN, TWO, 0.6)
    for pillar in (0.5, 30.0):
        curve = hlx.curves.CmsSpreadCorrelationCurve([(pillar, 0.6)])
        assert swap.npv(market().with_cms_spread_correlation(TWO, TEN, curve)) == swap.npv(flat)
    read = flat.cms_spread_correlation(TWO, TEN)
    assert read.is_flat() and read.expiries() == [] and read.parameters() == [0.6]
    assert hlx.curves.CmsSpreadCorrelationCurve.flat(0.6).correlation(9.0) == 0.6


def test_a_term_structure_reads_at_the_fixing_with_a_row_per_pillar():
    """A coupon between pillars reads the linear interpolate at its
    fixing's expiry; each pillar carries its own row, the bump of that pillar;
    a bucket scenario moves only the pillar in its window."""
    pillars = [(1.5, 0.7), (3.5, 0.55), (8.0, 0.4)]
    curve = hlx.curves.CmsSpreadCorrelationCurve(pillars)
    assert curve.expiries() == [1.5, 3.5, 8.0] and not curve.is_flat()
    fixing_years = (TERMS[3] - VALUATION).days / 365.0
    at_fixing = curve.correlation(fixing_years)
    term = market().with_cms_spread_correlation(TEN, TWO, curve)
    assert term.cms_spread_correlation(TWO, TEN).parameters() == [0.7, 0.55, 0.4]
    rate = hlx.rates.cms_spread_coupon_rate(*TERMS, market=term, mean_reversion=KAPPA, correlation="Market", floor=0.0)
    contract = hlx.rates.cms_spread_coupon_rate(*TERMS, market=market(), mean_reversion=KAPPA, correlation=at_fixing, floor=0.0)
    assert rate == pytest.approx(contract, rel=1e-15, abs=0.0)

    swap = spread_swap("Market")
    _, risk = risk_pair(hlx.Book().add("S", swap, 1.0), term)
    rows = {k: v for k, v in zip(risk["input"], risk["value"]) if k.startswith("cms spread correlation")}
    names = [f"cms spread correlation {TEN}/{TWO} {t}y" for t in ("1.5", "3.5", "8")]
    assert list(rows) == names

    def at(i, h):
        moved = [(t, r + h if k == i else r) for k, (t, r) in enumerate(pillars)]
        return market().with_cms_spread_correlation(TEN, TWO, hlx.curves.CmsSpreadCorrelationCurve(moved))

    h = 1e-5
    for i, name in enumerate(names):
        bumped = (swap.npv(at(i, h)) - swap.npv(at(i, -h))) / (2 * h)
        assert rows[name] == pytest.approx(bumped, rel=1e-6)

    bucket = hlx.Scenario("corr").bucket(f"cms_spread_correlation({TEN}/{TWO})", D(2029, 1, 2), D(2030, 1, 2), 0.05)
    shocked = term.under(bucket)
    assert shocked.cms_spread_correlation(TEN, TWO).parameters() == [0.7, 0.55 + 0.05, 0.4]
    assert swap.npv(shocked) == swap.npv(at(1, 0.05))


def test_a_malformed_term_structure_is_refused():
    for bad in ([], [(1.0, 0.5), (1.0, 0.6)], [(-1.0, 0.5)], [(1.0, 1.5)]):
        with pytest.raises(ValueError):
            hlx.curves.CmsSpreadCorrelationCurve(bad)
    with pytest.raises(ValueError, match=r"\[-1, 1\]"):
        market().with_cms_spread_correlation(TEN, TWO, hlx.curves.CmsSpreadCorrelationCurve.flat(1.5))


@pytest.mark.parametrize("vol,convention", [(0.0080, "normal"), (0.25, "lognormal")])
def test_the_spread_option_is_what_the_collar_adds(vol, convention):
    m = market(vol, convention)
    plain = hlx.rates.cms_spread_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA, correlation=0.6)
    strike = plain + 0.001
    floored = hlx.rates.cms_spread_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA, correlation=0.6, floor=strike)
    capped = hlx.rates.cms_spread_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA, correlation=0.6, cap=strike)
    put = hlx.rates.cms_spread_option(*TERMS, market=m, mean_reversion=KAPPA, correlation=0.6, strike=strike, kind="put")
    call = hlx.rates.cms_spread_option(*TERMS, market=m, mean_reversion=KAPPA, correlation=0.6, strike=strike, kind="call")
    assert put == pytest.approx(floored - plain, abs=1e-12)
    assert call == pytest.approx(plain - capped, abs=1e-12)


@pytest.mark.parametrize("rho", [-0.95, 0.0, 0.95])
@pytest.mark.parametrize("strike", [-0.005, 0.0, 0.005])
def test_normal_spread_against_independent_gaussian_integral(rho, strike):
    from statistics import NormalDist

    m = market()
    forward = hlx.rates.cms_spread_coupon_rate(*TERMS, market=m, mean_reversion=KAPPA, correlation=rho)
    width = 0.008 * math.sqrt((TERMS[3] - VALUATION).days / 365 * 2 * (1-rho))
    z = (forward - strike) / width
    normal = NormalDist()
    expected = (forward - strike) * normal.cdf(z) + width * normal.pdf(z)
    call, put = [hlx.rates.cms_spread_option(*TERMS, market=m, mean_reversion=KAPPA, correlation=rho, strike=strike, kind=k)
                 for k in ("call", "put")]
    assert call == pytest.approx(expected, abs=1e-11)
    assert call - put == pytest.approx(forward - strike, abs=1e-11)
