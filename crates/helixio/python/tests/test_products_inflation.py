"""The two inflation swaps from Python.

Both scale the index through the same observation an
inflation-linked bond's coupons are scaled by — same lag, same
fixings-before-curve precedence — so the checks here are about the *swap*: that
its par rate inverts its own valuation, that a side reverses the sign, that its
periods are where it says, and that a missing curve is refused by name.

The identity with the linker's own ratio is asserted in Rust
(`tests/inflation_swaps.rs`), where the two levels can be compared exactly.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import risk_pair

D = datetime.date
VALUATION = D(2026, 7, 1)
BASE_DATE = D(2026, 7, 1)
MATURITY = D(2031, 7, 1)
INDEX = "USCPI"
NOTIONAL = 10_000_000.0


def flat_curve(reference, zero, dates):
    pillars = [
        (date, math.exp(-zero * ((date - reference).days / 365.0))) for date in dates
    ]
    return hlx.curves.DiscountCurve(reference, pillars)


def inflation(growth: float) -> hlx.curves.InflationCurve:
    return hlx.curves.InflationCurve(
        VALUATION,
        [(D(2026 + i, 1, 1), 250.0 * (1.0 + growth) ** (i - 0.5)) for i in range(14)],
    )


@pytest.fixture(scope="module")
def market():
    discount = flat_curve(VALUATION, 0.04, [D(2026 + i, 7, 1) for i in range(1, 13)])
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", discount)
        .with_inflation_curve(INDEX, inflation(0.02))
    )


def zcis(rate: float, **kw) -> hlx.Instrument:
    return hlx.products.zero_coupon_inflation_swap(
        "USD", INDEX, BASE_DATE, MATURITY, notional=NOTIONAL, fixed_rate=rate, **kw
    )


def yoy(rate: float, **kw) -> hlx.Instrument:
    return hlx.products.yoy_inflation_swap(
        "USD", INDEX, BASE_DATE, MATURITY, notional=NOTIONAL, fixed_rate=rate, **kw
    )


def test_both_swaps_declare_the_index_they_are_quoted_on():
    for swap, name in [
        (zcis(0.024), "ZeroCouponInflationSwap"),
        (yoy(0.024), "YoyInflationSwap"),
    ]:
        assert swap.product().code() == name
        needs = dict(swap.market_data_needs())
        assert needs["inflation"] == INDEX
        assert needs["discount"] == "USD"
        assert "projection" not in needs, "neither swap projects a rate index"
        assert swap.final_payment_date() == MATURITY
        assert swap.legs() is None, "an index ratio is not a coupon strip"


def test_a_swap_at_its_par_rate_is_worthless(market):
    for build in (zcis, yoy):
        par = build(0.0).par_rate(market)
        assert 0.0 < par < 0.10, par
        assert abs(build(par).npv(market)) < 1e-6
        # Struck away from breakeven the sign follows the side.
        assert build(par - 0.005).npv(market) > 0.0
        assert build(par + 0.005).npv(market) < 0.0
        assert build(par - 0.005, receives="fixed").npv(market) < 0.0


def test_the_two_shapes_are_not_the_same_number(market):
    """A zero-coupon swap takes one ratio over its life; a year-on-year swap a
    strip of annual ones. They breakeven at different rates on a curve whose
    growth is not flat in time."""
    assert zcis(0.0).par_rate(market) != yoy(0.0).par_rate(market)


def test_a_missing_inflation_curve_is_refused_by_name():
    bare = hlx.MarketContext(VALUATION).with_discount(
        "USD", flat_curve(VALUATION, 0.04, [MATURITY])
    )
    for build in (zcis, yoy):
        with pytest.raises(hlx.HelixError, match=INDEX):
            build(0.024).npv(bare)


def test_a_published_fixing_displaces_the_curve(market):
    """On the lagged observation, and only there — the linker's own rule."""
    swap = zcis(0.024)
    # Three months before the base: the observation a market as of the
    # valuation date has seen printed (one dated after it is not yet published).
    observation = D(2026, 4, 1)
    printed = market.with_fixings([(INDEX, observation, 400.0)])
    assert abs(swap.npv(printed) - swap.npv(market)) > 1.0
    elsewhere = market.with_fixings([(INDEX, D(2026, 2, 17), 400.0)])
    assert swap.npv(elsewhere) == swap.npv(market)


def test_a_bad_convention_string_is_the_cores_own_refusal():
    with pytest.raises((ValueError, hlx.HelixError), match="day count"):
        zcis(0.024, day_count="ACT/NOTHING")
    with pytest.raises((ValueError, hlx.HelixError)) as raised:
        zcis(0.024, accrual_compounding="Quarterly")
    assert "compounded" in str(raised.value), "the refusal names the accepted set"


def test_the_swaps_book_and_report_inflation_risk(market):
    book = hlx.Book().add("ZC-001", zcis(0.024), 1.0).reporting_in("USD")
    value, risk = risk_pair(book, market)
    assert value == zcis(0.024).npv(market)
    assert len(risk), "the swap reports no sensitivity at all"
    # The label carries the input the sensitivity is against; the index's own
    # name is what an inflation row is keyed by.
    assert any(INDEX in label for label in risk["input"]), (
        f"no inflation row among {risk['input']}"
    )


def test_seasonality_reshapes_the_year_and_leaves_the_anchor():
    """Seasonality is a shape, not a level.

    Twelve monthly factors redistribute the level within each year. They are
    read as a ratio against the first node's month — the level the curve is
    anchored to — so that node reads back unchanged and only the factors'
    relative shape matters. A curve built from a published print therefore
    still reproduces it.
    """
    anchor = D(2026, 4, 1)
    nodes = [(anchor, 126.05), (D(2031, 4, 1), 140.0), (D(2036, 4, 1), 155.0)]
    # Made-up factors with a winter high and a summer low.
    factors = [
        1.003, 1.002, 1.000, 1.0005, 1.001, 0.999,
        0.996, 0.995, 0.996, 1.0005, 1.0035, 1.004,
    ]
    plain = hlx.curves.InflationCurve(VALUATION, nodes, "log_linear")
    seasonal = hlx.curves.InflationCurve(
        VALUATION, nodes, "log_linear", "ACT/365.FIXED", factors
    )

    # The anchor is exact: the curve still reproduces the print it was built
    # from, which is the whole reason the factors are normalised.
    assert seasonal.index_level(anchor) == plain.index_level(anchor)
    assert abs(seasonal.index_level(anchor) - 126.05) < 1e-12

    # Every other month is its factor over April's.
    for month in range(1, 13):
        at = D(2029, month, 1)
        expected = plain.index_level(at) * factors[month - 1] / factors[anchor.month - 1]
        assert abs(seasonal.index_level(at) / expected - 1.0) < 1e-14, f"month {month}"

    # Only the shape matters: scaling every factor changes nothing anywhere.
    scaled = hlx.curves.InflationCurve(
        VALUATION, nodes, "log_linear", "ACT/365.FIXED", [f * 3.0 for f in factors]
    )
    for month in (1, 4, 8, 12):
        at = D(2029, month, 1)
        assert abs(scaled.index_level(at) / seasonal.index_level(at) - 1.0) < 1e-14

    # Anything but twelve factors is refused, naming the count it got.
    with pytest.raises(ValueError, match="twelve monthly factors, January first; got 11"):
        hlx.curves.InflationCurve(
            VALUATION, nodes, "log_linear", "ACT/365.FIXED", factors[:11]
        )


def test_an_agreed_base_index_is_the_ratios_denominator(market):
    """An agreed base level replaces the observed one, so two
    agreed bases' index ratios differ by exactly their ratio."""
    tau = (MATURITY - BASE_DATE).days / 365

    def log_ratio(base):
        return tau * math.log1p(zcis(0.0, base_index=base).par_rate(market))

    assert log_ratio(250.0) - log_ratio(260.0) == pytest.approx(math.log(260.0 / 250.0), abs=1e-12)
    assert zcis(0.0, base_index=250.0).par_rate(market) != zcis(0.0).par_rate(market)
    with pytest.raises(ValueError, match="base index"):
        zcis(0.0, base_index=0.0)


def test_the_side_is_named_by_the_leg_received(market):
    """`receives` names the leg the holder receives."""
    for build in (zcis, yoy):
        default = build(0.02).npv(market)
        assert build(0.02, receives="inflation").npv(market) == default
        assert build(0.02, receives="fixed").npv(market) == -default
        with pytest.raises(ValueError, match="inflation, fixed"):
            build(0.02, receives="floating")


def test_the_zero_coupon_swap_tables_both_payments(market):
    swap, m = zcis(0.02), market
    rows = swap.cashflow_records(m).to_dict()
    assert rows["kind"] == ["Fixed", "Indexed"]
    assert rows["leg"] == [0.0, 1.0]
    assert sum(rows["pv"]) == pytest.approx(swap.npv(m), rel=1e-12)


def test_a_zero_coupon_swap_states_its_own_interpolation():
    """`index_interpolation=` reads both observations under the trade's own
    convention: naming the index's registered one changes nothing, naming the
    other moves a swap dated mid-month, and a misspelling is refused."""
    index = "US-CPI-U"
    discount = flat_curve(VALUATION, 0.04, [D(2026 + i, 7, 1) for i in range(1, 13)])
    curve = hlx.curves.InflationCurve(
        VALUATION, [(D(2026, m, 1), 250.0 * 1.002 ** m) for m in range(1, 13)]
        + [(D(2027 + i, 1, 1), 253.0 * 1.025 ** i) for i in range(8)])
    market = hlx.MarketContext(VALUATION).with_discount("USD", discount).with_inflation_curve(index, curve)
    registered = hlx.Index(index).interpolation().code()
    other = "month" if registered == "interpolated" else "interpolated"

    def mid_month(**kw) -> hlx.Instrument:
        return hlx.products.zero_coupon_inflation_swap(
            "USD", index, D(2026, 7, 16), D(2031, 7, 16), notional=NOTIONAL,
            fixed_rate=0.024, **kw)

    assert mid_month(index_interpolation=registered).npv(market) == mid_month().npv(market)
    assert mid_month(index_interpolation=other).npv(market) != mid_month().npv(market)
    with pytest.raises(ValueError, match="index interpolation"):
        mid_month(index_interpolation="daily")


def test_a_linker_states_its_own_interpolation():
    """`index_interpolation=` on a linker, as on the zero-coupon swap: naming
    the index's registered convention changes nothing, naming the other moves
    a bond dated mid-month, and a misspelling is refused."""
    index = "US-CPI-U"
    discount = flat_curve(VALUATION, 0.04, [D(2026 + i, 7, 1) for i in range(1, 13)])
    curve = hlx.curves.InflationCurve(
        VALUATION, [(D(2026, m, 1), 250.0 * 1.002 ** m) for m in range(1, 13)]
        + [(D(2027 + i, 1, 1), 253.0 * 1.025 ** i) for i in range(8)])
    market = hlx.MarketContext(VALUATION).with_discount("USD", discount).with_inflation_curve(index, curve)

    def linker(**kw):
        return hlx.products.inflation_linked_bond(
            "USD", index, base_index=250.0, real_coupon=0.01, lag_months=3, frequency="SemiAnnual",
            day_count="ACT/ACT.ICMA", face=100.0, issue=D(2026, 1, 15), maturity=D(2031, 1, 15), **kw)

    assert linker(index_interpolation="Interpolated").npv(market) == linker().npv(market)
    assert linker(index_interpolation="Month").npv(market) != linker().npv(market)
    with pytest.raises(ValueError, match="index interpolation"):
        linker(index_interpolation="daily")


def saturday(**kw) -> hlx.Instrument:
    """A zero-coupon swap maturing on Saturday 4 October 2031."""
    return hlx.products.zero_coupon_inflation_swap(
        "USD", INDEX, D(2026, 10, 1), D(2031, 10, 4), notional=NOTIONAL, fixed_rate=0.024, **kw
    )


ROLLED = {"payment_calendar": hlx.Calendar("USNY"), "payment_convention": "following"}


def test_a_saturday_maturity_pays_monday_on_the_same_index_ratio(market):
    """The payment rolls; the observation does not."""
    plain, rolled = saturday(), saturday(**ROLLED)
    assert plain.final_payment_date() == D(2031, 10, 4)
    assert rolled.final_payment_date() == D(2031, 10, 6)
    # The par rate is the index ratio inverted, with no discount factor in it.
    assert rolled.par_rate(market) == plain.par_rate(market)
    plain_rows = plain.cashflow_records(market).to_dict()
    rows = rolled.cashflow_records(market).to_dict()
    assert rows["rate"] == plain_rows["rate"], "the same index growth"
    assert rows["payment_date"] == [D(2031, 10, 6)] * 2
    assert rows["accrual_end"] == [D(2031, 10, 4)] * 2
    assert sum(rows["pv"]) == pytest.approx(rolled.npv(market), rel=1e-12)
    # The values differ by the discount factor between the two days alone.
    moved = rows["discount_factor"][0] / plain_rows["discount_factor"][0]
    assert moved < 1.0
    assert rolled.npv(market) == pytest.approx(plain.npv(market) * moved, rel=1e-12)


def test_a_year_on_year_swap_rolls_its_payments_only(market):
    plain = hlx.products.yoy_inflation_swap(
        "USD", INDEX, D(2026, 10, 4), D(2031, 10, 4), notional=NOTIONAL, fixed_rate=0.024
    )
    rolled = hlx.products.yoy_inflation_swap(
        "USD", INDEX, D(2026, 10, 4), D(2031, 10, 4), notional=NOTIONAL, fixed_rate=0.024, **ROLLED
    )
    assert plain.final_payment_date() == D(2031, 10, 4)
    assert rolled.final_payment_date() == D(2031, 10, 6)
    assert rolled.npv(market) != plain.npv(market)


def test_both_swaps_report_their_unadjusted_contract_dates():
    expected = [("base_date", D(2026, 10, 1)), ("maturity", D(2031, 10, 4))]
    assert saturday().contract_dates() == expected
    assert saturday(**ROLLED).contract_dates() == expected
    yoy_swap = hlx.products.yoy_inflation_swap(
        "USD", INDEX, D(2026, 10, 1), D(2031, 10, 4), notional=NOTIONAL, fixed_rate=0.024, **ROLLED
    )
    assert yoy_swap.contract_dates() == expected


def test_a_whole_year_breakeven_on_act_act_afb(market):
    """Five years on ACT/ACT AFB is exactly 5, so the
    par rate's annual fifth power is the index ratio."""
    swap = hlx.products.zero_coupon_inflation_swap(
        "USD", INDEX, D(2026, 10, 1), D(2031, 10, 1), notional=NOTIONAL, fixed_rate=0.024,
        day_count="ACT/ACT.AFB",
    )
    growth = swap.cashflow_records(market).to_dict()["rate"][1]
    assert (1.0 + swap.par_rate(market)) ** 5 == pytest.approx(1.0 + growth, rel=1e-14)


@pytest.mark.parametrize(
    "kwargs, term",
    [
        (dict(base_date=MATURITY, maturity=BASE_DATE, notional=NOTIONAL, fixed_rate=0.02), "base date"),
        (dict(base_date=BASE_DATE, maturity=BASE_DATE, notional=NOTIONAL, fixed_rate=0.02), "base date"),
        (dict(base_date=BASE_DATE, maturity=MATURITY, notional=float("nan"), fixed_rate=0.02), "notional"),
        (dict(base_date=BASE_DATE, maturity=MATURITY, notional=NOTIONAL, fixed_rate=float("inf")), "fixed rate"),
    ],
)
def test_degenerate_terms_are_refused_at_construction(kwargs, term):
    """Both constructors refuse a maturity not after
    the base date and a non-finite notional or fixed rate, naming the term."""
    for build in (hlx.products.zero_coupon_inflation_swap, hlx.products.yoy_inflation_swap):
        with pytest.raises(ValueError, match=term):
            build("USD", INDEX, **kwargs)


def test_a_year_on_year_swap_states_its_own_interpolation():
    """As the zero-coupon swap, naming the
    index's registered interpolation changes nothing, naming the other moves a
    swap dated mid-month, and a misspelling is refused."""
    index = "US-CPI-U"
    discount = flat_curve(VALUATION, 0.04, [D(2026 + i, 7, 1) for i in range(1, 13)])
    curve = hlx.curves.InflationCurve(
        VALUATION, [(D(2026, m, 1), 250.0 * 1.002 ** m) for m in range(1, 13)]
        + [(D(2027 + i, 1, 1), 253.0 * 1.025 ** i) for i in range(8)])
    market = hlx.MarketContext(VALUATION).with_discount("USD", discount).with_inflation_curve(index, curve)
    registered = hlx.Index(index).interpolation().code()
    other = "month" if registered == "interpolated" else "interpolated"

    def mid_month(**kw) -> hlx.Instrument:
        return hlx.products.yoy_inflation_swap(
            "USD", index, D(2026, 7, 16), D(2031, 7, 16), notional=NOTIONAL,
            fixed_rate=0.024, **kw)

    assert mid_month(index_interpolation=registered).npv(market) == mid_month().npv(market)
    assert mid_month(index_interpolation=other).npv(market) != mid_month().npv(market)
    with pytest.raises(ValueError, match="index interpolation"):
        mid_month(index_interpolation="daily")
