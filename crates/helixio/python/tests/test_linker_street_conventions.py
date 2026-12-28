"""Linker street quote conventions, through the package.

A linker's *value* comes from the index at a plainly lagged date; its *quote*
comes from a rule its market publishes. These check the second is reachable and
that the first is not disturbed by it.
"""

import datetime
import math

import pytest

import helixio as hlx

REFERENCE = datetime.date(2026, 1, 1)
INDEX = "US-CPI"
BASE = 250.0


@pytest.fixture(scope="module")
def market() -> hlx.MarketContext:
    disc = [(datetime.date(2040, 1, 1), math.exp(-0.04 * 14.0))]
    nodes = [
        (datetime.date(2025 + i, 1, 1), BASE * (1.03 ** (i - 1)))
        for i in range(14)
    ]
    return (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", hlx.curves.DiscountCurve(REFERENCE, disc))
        .with_inflation_curve(INDEX, hlx.curves.InflationCurve(REFERENCE, nodes))
    )


@pytest.fixture(scope="module")
def bond() -> hlx.Instrument:
    return hlx.products.inflation_linked_bond(
        "USD", INDEX, base_index=BASE, real_coupon=0.01875, lag_months=3, frequency="6M", day_count="ACT/ACT.ICMA", face=100.0,
        issue=datetime.date(2026, 1, 15), maturity=datetime.date(2036, 1, 15),
    )


def test_the_street_ratio_is_reachable_and_is_not_the_pricing_ratio(bond, market):
    """Both rules answer, and they answer differently — which is the point of
    there being two."""
    date = datetime.date(2029, 8, 17)
    street = hlx.linker.street_index_ratio(bond, market, "tips", date)
    pricing = hlx.linker.index_ratio(bond, market, date)
    assert math.isfinite(street) and math.isfinite(pricing)
    assert street > 1.0
    # The street rule interpolates daily and rounds; the pricing rule does
    # neither, so mid-month they need not agree.
    assert street != pricing


def test_an_unknown_convention_names_the_accepted_spellings(bond, market):
    with pytest.raises(ValueError) as excinfo:
        hlx.linker.street_index_ratio(bond, market, "no-such-market", datetime.date(2029, 8, 17))
    message = str(excinfo.value)
    assert "no-such-market" in message
    for spelling in ("tips", "gilt", "anbima", "australian"):
        assert spelling in message


def test_a_tips_quotes_its_real_yield(bond):
    """Price and yield invert.

    Asserted *relatively*, because that is what the solver promises: its
    residual tolerance is scaled by the target, so an absolute bound would be
    tighter at some prices than the contract and looser at others.
    """
    settle = datetime.date(2029, 4, 20)
    for clean in (92.0, 97.5, 105.0):
        y = hlx.linker.real_yield_from_real_price(bond, "tips", clean, settle)
        back = hlx.linker.real_price_from_real_yield(bond, "tips", y, settle, "clean")
        assert back == pytest.approx(clean, rel=1e-9)


def test_clean_and_dirty_differ_by_accrued(bond):
    settle = datetime.date(2029, 4, 20)
    clean = hlx.linker.real_price_from_real_yield(bond, "tips", 0.021, settle, "clean")
    dirty = hlx.linker.real_price_from_real_yield(bond, "tips", 0.021, settle, "dirty")
    assert dirty > clean


def test_the_wrong_family_raises(bond):
    """A real-yield quote asked of Brazil is refused by name, not approximated."""
    with pytest.raises(hlx.PricingError) as excinfo:
        hlx.linker.real_price_from_real_yield(bond, "anbima", 0.021, datetime.date(2029, 4, 20))
    assert "ANBIMA" in str(excinfo.value) or "anbima" in str(excinfo.value).lower()


def test_the_uk_money_yield_collapses_onto_real_at_zero_inflation():
    for rho in (0.0, 0.021, 0.06):
        assert hlx.linker.uk_money_yield_from_real_yield(rho, 0.0) == pytest.approx(rho, abs=1e-15)
    # And the DMO's default lifts it.
    assert hlx.linker.uk_money_yield_from_real_yield(0.021) > 0.021


def test_the_anbima_vna_is_reachable(bond, market):
    vna = hlx.linker.anbima_nominal_value(bond, market, datetime.date(2029, 7, 15))
    assert math.isfinite(vna) and vna > 1000.0


def test_the_australian_kt_accrues_above_par(bond, market):
    """The step itself is `internal` — one step of a recursion whose public
    function returns the result — and `linker_street_conventions.rs` asserts
    its two properties directly."""
    kt = hlx.linker.australian_indexation_factor(bond, market, datetime.date(2029, 4, 20))
    assert math.isfinite(kt) and kt > 100.0


def test_the_invoice_components_reconcile(bond, market):
    invoice = hlx.linker.invoice(bond, market, "tips", 97.5, datetime.date(2029, 4, 20))
    ratio, clean, accrued, dirty = invoice.index_ratio, invoice.clean, invoice.accrued, invoice.dirty
    assert dirty == pytest.approx(clean + accrued, abs=1e-12)
    assert clean == pytest.approx(97.5 * ratio, abs=1e-12)
    assert all(math.isfinite(v) for v in (ratio, clean, accrued, dirty))


def test_no_measure_returns_a_nan(bond, market):
    """Every path either answers with a finite number or raises."""
    date = datetime.date(2029, 4, 20)
    values = [
        hlx.linker.street_index_ratio(bond, market, "tips", date),
        hlx.linker.real_price_from_real_yield(bond, "tips", 0.021, date),
        hlx.linker.real_yield_from_real_price(bond, "tips", 97.5, date),
        hlx.linker.uk_money_yield_from_real_yield(0.021),
        hlx.linker.uk_money_dirty_price_from_real_yield(bond, market, 0.021, date),
        hlx.linker.anbima_nominal_value(bond, market, date),
        hlx.linker.australian_indexation_factor(bond, market, date),
    ]
    assert all(math.isfinite(v) for v in values), values


# --- the remaining kernels: reference index, UK money inverses, ANBIMA and
# --- AOFM quotes -------------------------------------------------------------


@pytest.fixture(scope="module")
def gilt8() -> hlx.Instrument:
    """An eight-month-lag linker, which the UK convention quotes in money."""
    return hlx.products.inflation_linked_bond(
        "USD", INDEX, base_index=BASE, real_coupon=0.01875, lag_months=8, frequency="6M", day_count="ACT/ACT.ICMA", face=100.0,
        issue=datetime.date(2026, 1, 15), maturity=datetime.date(2036, 1, 15),
    )


def test_the_reference_index_reads_either_observation(bond, market):
    first = datetime.date(2029, 8, 1)
    flat = hlx.linker.reference_index(bond, market, "flat", first)
    daily = hlx.linker.reference_index(bond, market, "daily", first)
    assert flat == pytest.approx(daily, abs=1e-12)
    mid = datetime.date(2029, 8, 17)
    assert hlx.linker.reference_index(bond, market, "flat", mid) == pytest.approx(flat, abs=1e-12)
    assert hlx.linker.reference_index(bond, market, "daily", mid) != daily


def test_a_third_observation_is_refused_naming_both(bond, market):
    with pytest.raises(ValueError) as excinfo:
        hlx.linker.reference_index(bond, market, "weekly", datetime.date(2029, 8, 1))
    message = str(excinfo.value)
    assert "weekly" in message and "flat" in message and "daily" in message


def test_the_uk_money_yield_inverts():
    for rho in (0.005, 0.021, 0.045):
        money = hlx.linker.uk_money_yield_from_real_yield(rho)
        assert hlx.linker.uk_real_yield_from_money_yield(money) == pytest.approx(rho, abs=1e-15)
        assert hlx.linker.uk_real_yield_from_money_yield(rho, 0.0) == pytest.approx(rho, abs=1e-15)


def test_the_uk_money_price_inverts(gilt8, market):
    settle = datetime.date(2029, 4, 20)
    for rho in (0.005, 0.021, 0.045):
        money = hlx.linker.uk_money_dirty_price_from_real_yield(gilt8, market, rho, settle)
        assert math.isfinite(money) and money > 0.0
        back = hlx.linker.uk_real_yield_from_money_dirty_price(gilt8, market, money, settle)
        assert back == pytest.approx(rho, abs=1e-9)


def test_the_money_accrued_indexes_the_real_accrued(bond, gilt8, market):
    """At the three-month lag the money accrued is the real accrued scaled by
    the street ratio, which is exactly the invoice's accrued component. The
    eight-month gilt has no real invoice to compare against (it is refused by
    design), so there the assertion is that the projection answers."""
    settle = datetime.date(2029, 4, 20)
    invoice = hlx.linker.invoice(bond, market, "gilt", 100.0, settle)
    invoiced = invoice.accrued
    assert invoiced > 0.0, "the fixture must settle mid-period"
    assert hlx.linker.uk_money_accrued(bond, market, settle) == pytest.approx(invoiced, abs=1e-12)
    projected = hlx.linker.uk_money_accrued(gilt8, market, settle)
    assert math.isfinite(projected) and projected > 0.0
    with pytest.raises(hlx.PricingError):
        hlx.linker.invoice(gilt8, market, "gilt", 100.0, settle)


def test_the_anbima_quote_round_trips_on_the_price(bond, market):
    """The truncation chain makes the price a step function of the yield, so
    the round trip is asserted on the price, exactly, and never on the yield."""
    settle = datetime.date(2029, 7, 16)
    cal = hlx.Calendar("WEEKDAYS")
    vna = hlx.linker.anbima_nominal_value(bond, market, settle)
    for tir in (0.03, 0.055, 0.08):
        quote = hlx.linker.anbima_price_from_real_yield(bond, market, tir, settle, cal, vna)
        assert quote.unit_price > 0.0 and quote.parcels
        back = hlx.linker.anbima_real_yield_from_price(bond, market, quote.unit_price, settle, cal, vna)
        again = hlx.linker.anbima_price_from_real_yield(bond, market, back, settle, cal, vna)
        assert again.unit_price == quote.unit_price
        # Omitting the VNA reads the curve-based one at settlement.
        assert hlx.linker.anbima_price_from_real_yield(bond, market, tir, settle, cal).unit_price == quote.unit_price


def test_the_anbima_components_reconcile(bond, market):
    settle = datetime.date(2029, 7, 16)
    quote = hlx.linker.anbima_price_from_real_yield(bond, market, 0.055, settle, hlx.Calendar("WEEKDAYS"))
    summed = sum(pv for _, _, pv in quote.parcels)
    assert quote.cotacao == pytest.approx(summed, abs=1e-4)
    assert quote.cotacao <= summed  # truncated, never rounded up
    dus = [du for _, du, _ in quote.parcels]
    dates = [d for d, _, _ in quote.parcels]
    assert dus == sorted(dus) and dates == sorted(dates)
    assert "AnbimaQuote" in repr(quote)


def test_the_australian_p_is_two_places(bond, market):
    p = hlx.linker.australian_coupon_factor(bond, market, datetime.date(2029, 7, 15))
    assert math.isfinite(p)
    assert p == pytest.approx(round(p, 2), abs=1e-12)


def test_the_australian_quote_round_trips_on_the_price(bond, market):
    settle = datetime.date(2029, 4, 20)
    kt = 118.34
    for y in (0.01, 0.028, 0.05):
        price = hlx.linker.australian_price_from_real_yield(bond, market, y, settle, kt)
        assert math.isfinite(price) and price > 0.0
        back = hlx.linker.australian_real_yield_from_price(bond, market, price, settle, kt)
        again = hlx.linker.australian_price_from_real_yield(bond, market, back, settle, kt)
        assert again == price
    # Omitting Kt reads the curve-based factor at settlement.
    implied = hlx.linker.australian_indexation_factor(bond, market, settle)
    assert hlx.linker.australian_price_from_real_yield(bond, market, 0.028, settle) == (
        hlx.linker.australian_price_from_real_yield(bond, market, 0.028, settle, implied)
    )


def test_a_higher_yield_is_a_lower_australian_price(bond, market):
    settle = datetime.date(2029, 4, 20)
    low = hlx.linker.australian_price_from_real_yield(bond, market, 0.01, settle)
    high = hlx.linker.australian_price_from_real_yield(bond, market, 0.05, settle)
    assert low > high


def test_no_new_measure_returns_a_nan(bond, gilt8, market):
    date = datetime.date(2029, 4, 20)
    cal = hlx.Calendar("WEEKDAYS")
    values = [
        hlx.linker.reference_index(bond, market, "daily", date),
        hlx.linker.uk_money_accrued(gilt8, market, date),
        hlx.linker.uk_real_yield_from_money_yield(0.03),
        hlx.linker.uk_real_yield_from_money_dirty_price(gilt8, market, 110.0, date),
        hlx.linker.anbima_price_from_real_yield(bond, market, 0.05, date, cal).unit_price,
        hlx.linker.anbima_real_yield_from_price(bond, market, 1000.0, date, cal),
        hlx.linker.australian_coupon_factor(bond, market, date),
        hlx.linker.australian_price_from_real_yield(bond, market, 0.03, date),
        hlx.linker.australian_real_yield_from_price(bond, market, 100.0, date),
    ]
    assert all(math.isfinite(v) for v in values), values


def _sinker(**kwargs) -> hlx.Instrument:
    return hlx.products.inflation_linked_bond(
        "USD", INDEX, base_index=BASE, real_coupon=0.01875, lag_months=3, frequency="6M", day_count="ACT/ACT.ICMA", face=100.0,
        issue=datetime.date(2026, 1, 15), maturity=datetime.date(2036, 1, 15), **kwargs,
    )


def test_an_amortising_linker_indexes_each_paydown(bond, market):
    """`outstanding` amortises the real twin: each paydown is indexed at its
    period's ratio, the table carries a redemption row for each, and its
    `pv` sums to the value. A profile of ones is the bullet, and a street
    quote — a sovereign bullet convention — refuses the amortiser by name."""
    profile = [1.0] * 12 + [0.8, 0.8, 0.6, 0.6, 0.4, 0.4, 0.2, 0.2]
    sinker = _sinker(outstanding=profile)
    table = sinker.cashflow_records(market)
    assert sum(table["pv"]) == pytest.approx(sinker.npv(market), abs=1e-9)
    redemptions = [a for k, a in zip(table["kind"], table["amount"]) if k == "Redemption"]
    assert len(redemptions) == 5 and all(a > 20.0 for a in redemptions)
    assert _sinker(outstanding=[1.0] * 20).npv(market) == bond.npv(market)
    with pytest.raises(hlx.PricingError, match="amortising"):
        hlx.linker.uk_money_dirty_price_from_real_yield(sinker, market, 0.021, datetime.date(2029, 4, 20))
    with pytest.raises(ValueError):
        _sinker(outstanding=[1.0, 1.1] + [1.0] * 18)


def test_published_months_need_no_inflation_curve():
    """A reading whose months are all published reads the prints; one past
    them refuses by saying the print and the curve are both missing."""
    INDEX = "US-CPI-U"
    bond = hlx.products.inflation_linked_bond(
        "USD", INDEX, base_index=BASE, real_coupon=0.01875, lag_months=3, frequency="6M",
        day_count="ACT/ACT.ICMA", face=100.0,
        issue=datetime.date(2025, 1, 15), maturity=datetime.date(2035, 1, 15),
    )
    disc = [(datetime.date(2040, 1, 1), math.exp(-0.04 * 14.0))]
    prints = [(datetime.date(2025, m, 1), BASE + m) for m in range(1, 13)]
    printed = (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", hlx.curves.DiscountCurve(REFERENCE, disc))
        .with_fixings([(INDEX, at, level) for at, level in prints])
    )
    curved = printed.with_inflation_curve(INDEX, hlx.curves.InflationCurve(REFERENCE, prints))
    # Three months back from mid-October 2025 reads July and August's prints.
    date = datetime.date(2025, 10, 17)
    assert hlx.linker.reference_index(bond, printed, "daily", date) == hlx.linker.reference_index(
        bond, curved, "daily", date
    )
    with pytest.raises(ValueError, match="no published print"):
        hlx.linker.reference_index(bond, printed, "flat", datetime.date(2026, 6, 1))


def _missing_may_market() -> hlx.MarketContext:
    """US-CPI-U valued 2026-07-01: prints for March, April and June 2026 with
    May missing, and a curve whose first node is April 2026."""
    valuation = datetime.date(2026, 7, 1)
    disc = [(datetime.date(2040, 1, 1), math.exp(-0.04 * 14.0))]
    prints = [
        (datetime.date(2026, 3, 1), 300.0),
        (datetime.date(2026, 4, 1), 301.0),
        (datetime.date(2026, 6, 1), 303.0),
    ]
    # Monthly nodes from April 2026, strictly increasing in date and level.
    nodes = [
        (datetime.date(2026 + (3 + j) // 12, (3 + j) % 12 + 1, 1), 301.0 + 0.5 * j)
        for j in range(40)
    ]
    return (
        hlx.MarketContext(valuation)
        .with_discount("USD", hlx.curves.DiscountCurve(valuation, disc))
        .with_fixings([("US-CPI-U", at, level) for at, level in prints])
        .with_inflation_curve("US-CPI-U", hlx.curves.InflationCurve(valuation, nodes))
    )


def _missing_may_linker() -> hlx.Instrument:
    return hlx.products.inflation_linked_bond(
        "USD", "US-CPI-U", base_index=BASE, real_coupon=0.01875, lag_months=3, frequency="6M",
        day_count="ACT/ACT.ICMA", face=100.0,
        issue=datetime.date(2026, 1, 15), maturity=datetime.date(2036, 1, 15),
    )


def test_a_street_quote_refuses_a_missing_print_as_the_pricing_path_does():
    """A street quote over a missing published print raises the missing-input
    class the pricing path raises, with `kind` and `key` set, not a plain
    PricingError."""
    bond = _missing_may_linker()
    market = _missing_may_market()
    read = datetime.date(2026, 8, 15)
    with pytest.raises(hlx.MissingMarketInputError, match="US-CPI-U") as street:
        hlx.linker.street_index_ratio(bond, market, "tips", read)
    assert (street.value.kind, street.value.key) == ("fixing", "US-CPI-U@2026-05-01")
    with pytest.raises(hlx.MissingMarketInputError) as pricing:
        hlx.linker.index_ratio(bond, market, read)
    assert (pricing.value.kind, pricing.value.key) == ("fixing", "US-CPI-U@2026-05-01")


def test_npv_refuses_the_same_missing_print_with_the_same_kind_and_key():
    bond = _missing_may_linker()
    market = _missing_may_market()
    with pytest.raises(hlx.MissingMarketInputError) as npv:
        bond.npv(market)
    assert (npv.value.kind, npv.value.key) == ("fixing", "US-CPI-U@2026-05-01")
