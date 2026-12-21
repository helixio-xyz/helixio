"""The trading surface through the package: lenses over a rates-and-credit
book, the filtered book read back, and the measure report from one risk pass.

A book is filtered through a lens; a book reports
measures from one risk pass.
"""

import datetime

import pytest

import helixio as hlx

from support import IDX, NOTIONAL, PILLARS, REFERENCE, on, risk_pair


@pytest.fixture(scope="module")
def market() -> hlx.MarketContext:
    curve = hlx.curves.DiscountCurve(REFERENCE, PILLARS)
    return (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", curve)
        .with_projection(IDX, curve)
        .with_credit_curve("ACME/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(REFERENCE, 0.02), 0.40)
    )


@pytest.fixture(scope="module")
def book() -> hlx.Book:
    swap = lambda termination, rate: hlx.products.vanilla_swap("USD", REFERENCE, termination, fixed_rate=rate, index=IDX, notional=NOTIONAL, side="receiver")  # noqa: E731
    cds = hlx.products.credit_default_swap(REFERENCE, "ACME", "USD", "5Y", notional=NOTIONAL, coupon=0.01)
    return (
        hlx.Book()
        .add("RATES-001", swap(datetime.date(2031, 1, 1), 0.032), 1.0)
        .add("RATES-002", swap(datetime.date(2029, 1, 1), 0.030), -1.0)
        .add("CREDIT-001", cds, 1.0)
    )


def test_the_parts_make_the_whole(book, market):
    rates = hlx.Lens.id_prefix("RATES-")
    credit = rates.excluding()
    a, b = book.through(rates), book.through(credit)
    assert (len(a), len(b)) == (2, 1)
    assert abs(on(a, market).npv() + on(b, market).npv() - on(book, market).npv()) < 1e-9
    assert [id_ for id_, _, _ in b.trades()] == ["CREDIT-001"]
    _, instrument, quantity = b.trades()[0]
    assert instrument.product().code() == "CreditDefaultSwap" and quantity == 1.0
    # A lens asks what a trade is, so it needs no market.
    assert len(book.through(hlx.Lens.currency("USD"))) == 3
    assert len(book.through(hlx.Lens.currency("EUR"))) == 0
    assert len(book.through(hlx.Lens.product("CreditDefaultSwap"))) == 1
    assert len(book.through(hlx.Lens.product("VanillaSwap").or_(hlx.Lens.product("OvernightIndexedSwap")))) == 2
    assert len(book.through(hlx.Lens.all().and_(rates))) == 2
    assert len(book.through(hlx.Lens.all().excluding())) == 0
    # The operators are the methods.
    swaps = hlx.Lens.product("VanillaSwap") | hlx.Lens.product("OvernightIndexedSwap")
    assert [t[0] for t in book.through(swaps).trades()] == [
        t[0] for t in book.through(hlx.Lens.product("VanillaSwap").or_(hlx.Lens.product("OvernightIndexedSwap"))).trades()
    ]
    usd_rates = hlx.Lens.currency("USD") & rates
    assert [t[0] for t in book.through(usd_rates).trades()] == [
        t[0] for t in book.through(hlx.Lens.currency("USD").and_(rates)).trades()
    ]
    with pytest.raises(ValueError, match="CreditDefaultSwap"):
        hlx.Lens.product("Swaption")
    with pytest.raises(ValueError):
        hlx.Lens.currency("DOLLARS")


def test_the_report_comes_from_one_risk_pass(book, market):
    table = on(book, market).report(["npv", "delta:rate", "delta:credit", "delta:fx"])
    assert table.columns == ["measure", "label", "value", "scale", "curve", "date"]
    # A spelling naming a preset's point is keyed by the preset; `delta:fx` as
    # one total names none (FX_DELTA is per spot), so it keeps its spelling.
    assert table["measure"] == ["NPV", "DV01", "CS01", "delta:fx"]
    # Spelled, not asked through a preset, so nothing rescales them.
    assert set(table["scale"]) == {"unit"}
    # A single-row measure is labelled by its own name, in lower case.
    assert table["label"] == ["npv", "dv01", "cs01", "delta:fx"]
    values = dict(zip(table["measure"], table["value"]))
    values["npv"] = values["NPV"]
    values["delta:rate"] = values["DV01"]
    values["delta:credit"] = values["CS01"]
    npv, risk = risk_pair(book, market)
    assert values["npv"] == npv == on(book, market).npv()
    assert values["delta:fx"] == 0.0, "a USD book has no FX delta"
    # A delta is the P&L of a unit parallel move of that axis's quote, so it
    # is the first order of the scenario naming the same axis — not the raw
    # sum of the risk rows, which are per stored parameter.
    assert abs(values["delta:rate"] + values["delta:credit"] - sum(risk["value"])) > 1.0
    assert values["delta:credit"] != 0.0
    for axis, amount in [("rate", 0.0001), ("credit", 0.0001)]:
        up = on(book, market).under(hlx.Scenario("up").shift(axis, amount)).npv()
        down = on(book, market).under(hlx.Scenario("down").shift(axis, -amount)).npv()
        bumped = (up - down) / (2 * amount)
        assert abs(values[f"delta:{axis}"] - bumped) < 1e-3 * abs(bumped), axis
    # A filtered book's report is the filtered book's.
    rates_only = book.through(hlx.Lens.id_prefix("RATES-"))
    assert on(rates_only, market).report(["delta:credit"])["value"][0] == 0.0
    with pytest.raises(ValueError, match=r"delta:<axis>"):
        on(book, market).report(["gamma:rate"])
    with pytest.raises(ValueError):
        on(book, market).report(["delta:vega"])


# --- scenarios ------------------------------------------------------------------


def zero_rate(market: hlx.MarketContext, at: datetime.date) -> float:
    """The zero rate a market's USD discount curve implies — read through a
    zero-coupon flow, since a curve is not handed back off a market."""
    import math

    from support import REFERENCE

    bond = hlx.products.fixed_rate_bond("USD", REFERENCE, at, coupon=0.0, frequency="Annual", day_count="ACT/365.FIXED", face=100.0)
    df = hlx.products.callable_bond(bond, []).npv(market) / 100.0
    return -math.log(df) / ((at - REFERENCE).days / 365.0)


def test_a_scenario_moves_the_quote_it_names(book, market):
    at = datetime.date(2031, 1, 1)
    up = hlx.Scenario("up 25bp").shift("rate", 0.0025)
    assert up.label() == "up 25bp" and len(up) == 1
    before = zero_rate(market, at)
    shocked = market.under(up)
    moved = zero_rate(shocked, at) - before
    assert abs(moved - 0.0025) < 1e-12, f"the zero rate moved {moved}"
    # The base market is untouched, and the shocked one is a market like any
    # other: it values, risks and reports with the base's rows.
    assert zero_rate(market, at) == before
    npv, risk = risk_pair(book, shocked)
    base_npv, base_risk = risk_pair(book, market)
    assert risk["input"] == base_risk["input"]
    assert npv != base_npv
    assert on(book, shocked).report(["npv"])["value"][0] == npv
    assert on(book, market).under(up).npv() == on(book, shocked).npv()


def test_the_scenario_pnl_is_rate_exposure_not_a_rescale(book, market):
    base = on(book, market).npv()
    one = on(book, market).under(hlx.Scenario("1bp").shift("rate", 0.0001)).npv() - base
    ten = on(book, market).under(hlx.Scenario("10bp").shift("rate", 0.001)).npv() - base
    assert abs(ten / one - 10.0) < 0.05, "the P&L is not proportional to the shift"
    # It is not a rescaling of the value: that would give exactly (e^s − 1)·V.
    import math

    assert abs(one - (math.exp(0.0001) - 1) * base) > abs(one) * 0.5


def test_tents_on_a_grid_sum_to_the_parallel_delta(book, market):
    """A triangular ladder: each tent peaks at one grid date and vanishes
    at its neighbours, the ends held flat, so together they are parallel."""
    grid = [datetime.date(2026 + y, 1, 1) for y in (1, 2, 3, 5, 7, 10, 15)]
    base = on(book, market).npv()
    parallel = on(book, market).under(hlx.Scenario("1bp").shift("rate", 0.0001)).npv() - base
    total = 0.0
    for i, peak in enumerate(grid):
        tent = hlx.Scenario(f"{peak}").tent(
            "rate", peak, 0.0001,
            left=grid[i - 1] if i > 0 else None,
            right=grid[i + 1] if i + 1 < len(grid) else None,
        )
        total += on(book, market).under(tent).npv() - base
    assert abs(total - parallel) < 1e-3 * abs(parallel)
    with pytest.raises(ValueError, match="left corner"):
        hlx.Scenario("bad").tent("rate", grid[1], 0.0001, left=grid[2])


def test_the_shapes_and_the_curve_selector(book, market):
    at_5y, at_10y = datetime.date(2031, 1, 1), datetime.date(2036, 1, 1)
    steepen = hlx.Scenario("steepen").slope("rate", 0.0, 0.0001, 5.0)
    shocked = market.under(steepen)
    assert abs(zero_rate(shocked, at_5y) - zero_rate(market, at_5y)) < 1e-6
    moved_10y = zero_rate(shocked, at_10y) - zero_rate(market, at_10y)
    assert abs(moved_10y - 0.0001 * ((at_10y - datetime.date(2026, 1, 1)).days / 365.0 - 5.0)) < 1e-9

    front = hlx.Scenario("front").bucket(
        "rate", datetime.date(2026, 1, 1), datetime.date(2029, 1, 1), 0.001
    )
    shocked = market.under(front)
    assert abs(zero_rate(shocked, at_10y) - zero_rate(market, at_10y)) < 1e-9, "outside the bucket"

    # A curve-selected leg moves that curve alone: the projection curve carries
    # the swap's forwards, the discount curve its discounting.
    projection_only = hlx.Scenario("projection").shift("projection(USD-SOFR)", 0.0025)
    whole = hlx.Scenario("both").shift("rate", 0.0025)
    assert on(book, market).under(projection_only).npv() != on(book, market).under(whole).npv()
    assert abs(zero_rate(market.under(projection_only), at_5y) - zero_rate(market, at_5y)) < 1e-12

    # Legs compose.
    twice = hlx.Scenario("twice").shift("rate", 0.001).shift("rate", 0.002)
    assert abs(zero_rate(market.under(twice), at_5y) - zero_rate(market, at_5y) - 0.003) < 1e-12
    assert len(twice) == 2


def test_a_scenario_refuses_what_it_cannot_shift(market):
    with pytest.raises(ValueError, match="fx_vol"):
        market.under(hlx.Scenario("no").shift("fx_vol", -1.0))
    with pytest.raises(ValueError, match="discount\\(KEY\\)"):
        hlx.Scenario("no").shift("vega", 0.001)
    with pytest.raises(ValueError, match="discount\\(KEY\\)"):
        hlx.Scenario("no").shift("projection USD-SOFR", 0.001)
    with pytest.raises(ValueError, match="slope"):
        market.under(hlx.Scenario("no").slope("credit", 0.0, 0.0001, 5.0))


def test_a_books_missing_curve_names_the_trade_and_what_it_needs():
    """A book that cannot be valued says which trade failed and what that
    trade needs, not only the key the market lacked."""
    v = datetime.date(2026, 1, 1)
    curve = hlx.curves.DiscountCurve.flat(v, 0.04)
    discount_only = hlx.MarketContext(v).with_discount("USD", curve)
    swap = hlx.products.vanilla_swap("USD", v, datetime.date(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver")
    book = hlx.Book().add("SWAP-001", swap, 1.0)
    for reading in (
        lambda m: on(book, m).npv(),
        lambda m: on(book, m).risk(),
        lambda m: on(book, m).report([hlx.risk.NPV]),
    ):
        with pytest.raises(hlx.HelixError) as e:
            reading(discount_only)
        message = str(e.value)
        assert "trade SWAP-001" in message and "projection(USD-SOFR)" in message, message
        assert "the valuation needs discount(USD), projection(USD-SOFR)" in message
    with pytest.raises(hlx.PricingError):
        on(book, discount_only).npv()
