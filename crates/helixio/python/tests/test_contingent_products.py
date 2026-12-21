"""Independent synthetic values, template parity and contractual limits."""

import pickle
from datetime import date
from math import exp, log, sqrt
from statistics import NormalDist

import pytest

import helixio as hlx

START = date(2030, 3, 15)
END = date(2031, 9, 15)


def market(today=START, rate=0.027, six_month=0.0325, three_month=0.031):
    flat = hlx.curves.DiscountCurve.flat
    curve = flat(today, rate)
    return (
        hlx.MarketContext(today)
        .with_discount("USD", curve)
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-3M", flat(today, three_month))
        .with_projection("EUR-EURIBOR-6M", flat(today, six_month))
    )


def assert_round_trip(trade, context):
    restored = pickle.loads(pickle.dumps(trade))
    assert restored.product() == trade.product()
    assert restored.contract_dates() == trade.contract_dates()
    assert restored.npv(context) == trade.npv(context)


@pytest.mark.parametrize(("code", "family", "frequency", "basis"), [
    ("USD-CONVERTIBLE", "convertible bond", "6M", "30/360"),
    ("USD-CATASTROPHE", "catastrophe bond", "3M", "ACT/360"),
])
def test_note_template_conventions(code, family, frequency, basis):
    template = hlx.templates.get(code)
    assert template.family() == hlx.templates.TemplateFamily.parse(family)
    assert set(template.conventions().to_rows()) == {
        ("shared", "currency", "USD"),
        ("shared", "frequency", frequency),
        ("shared", "day_count", basis),
    }


@pytest.mark.parametrize("spread", [-0.0027, 0.0, 0.0013])
def test_basis_option_sides_recover_the_delivered_swap(spread):
    effective, maturity = date(2031, 9, 22), date(2032, 9, 22)
    terms = hlx.templates.get("EUR-EURIBOR-6M-3M-SWAPTION")
    underlying = hlx.templates.get("EUR-EURIBOR-6M-3M-BASIS").tenor_basis_swap(
        effective, maturity, notional=713_500, spread=spread,
    )
    receiver = hlx.products.float_float_swaption_on(underlying, END, normal_vol=0.0047)
    context = market()
    assert_round_trip(receiver, context)
    assert receiver.product().code() == "FloatFloatSwaption"
    assert receiver.contract_dates() == [
        ("expiry", END), ("effective", effective), ("termination", maturity),
    ]
    assert receiver.npv(market(END)) == 0

    def price(receive, vol):
        return terms.float_float_swaption(
            END, effective, maturity, notional=713_500, spread=spread,
            normal_vol=vol, direction="receive" if receive else "pay",
        ).npv(context)

    swap_pv = underlying.npv(context)
    assert receiver.npv(context) == price(True, 0.0047)
    assert price(True, 0.0047) - price(False, 0.0047) == pytest.approx(swap_pv, abs=1e-8)
    for receive, signed in [(True, swap_pv), (False, -swap_pv)]:
        assert price(receive, 0) == pytest.approx(max(signed, 0), abs=1e-8)
        assert price(receive, 0.0047) > price(receive, 0)
    with pytest.raises(hlx.PricingError):
        hlx.products.float_float_swaption_on(underlying, maturity, normal_vol=0.002)
    with pytest.raises(hlx.PricingError):
        price(True, -0.01)


@pytest.mark.parametrize("spot", [52.75, 91.125])
def test_conversion_as_discounted_cash_or_shares(spot):
    # Split the terminal distribution at the conversion threshold. Coupons
    # are paid in either state, including the last coupon on conversion.
    ratio, face, coupon, sigma, rate = 1.375, 2_750, 0.037, 0.263, 0.027
    threshold = 100 / ratio
    surface = hlx.vols.FutureOptionVolSurface(START, [END], [threshold], [[sigma]], "lognormal")
    context = market(rate=rate).with_equity_spot("FIR", spot).with_equity_vols("FIR", surface)
    straight = hlx.products.fixed_rate_bond(
        "USD", START, END, coupon=coupon, frequency="6M", day_count="30/360", face=face,
    )
    note = hlx.templates.get("USD-CONVERTIBLE").convertible_bond(
        START, END, coupon=coupon, face=face, equity="FIR", conversion_ratio=ratio,
    )
    direct = hlx.products.convertible_bond(straight, equity="FIR", conversion_ratio=ratio)
    assert_round_trip(note, context)
    assert note.product().code() == "ConvertibleBond"
    assert direct.npv(context) == note.npv(context)
    years = (END - START).days / 365
    deviation = sigma * sqrt(years)
    z = (log(spot / threshold) + rate * years) / deviation - deviation / 2
    cash = face * exp(-rate * years) * NormalDist().cdf(-z)
    shares = face / threshold * spot * NormalDist().cdf(z + deviation)
    payments = [date(2030, 9, 15), date(2031, 3, 15), END]
    coupons = face * coupon / 2 * sum(exp(-rate * (day - START).days / 365) for day in payments)
    assert note.npv(context) == pytest.approx(coupons + cash + shares, abs=1e-8)
    with pytest.raises(hlx.PricingError, match="FIR"):
        note.npv(market())
    with pytest.raises(hlx.PricingError):
        hlx.products.convertible_bond(straight, equity="FIR", conversion_ratio=0)


@pytest.mark.parametrize("today", [date(2029, 12, 10), START, date(2031, 1, 7), END])
def test_first_event_by_loss_window(today):
    # Sum mutually exclusive scenarios. If an event falls within a quarter,
    # the haircut applies to that quarter's payment and all later payments.
    face, coupon, intensity, loss = 8_125, 0.057, 0.083, 0.42
    terms = hlx.templates.get("USD-CATASTROPHE")
    note = terms.catastrophe_bond(
        START, END, coupon=coupon, face=face, intensity=intensity, loss_fraction=loss,
    )
    bond = hlx.products.fixed_rate_bond(
        "USD", START, END, coupon=coupon, face=face, frequency="3M", day_count="ACT/360",
    )
    context = market(today)
    direct = hlx.products.catastrophe_bond(bond, intensity=intensity, loss_fraction=loss)
    assert_round_trip(note, context)
    assert note.product().code() == "CatastropheBond"
    assert direct.npv(context) == note.npv(context)
    dates = [START, date(2030, 6, 15), date(2030, 9, 15), date(2030, 12, 15),
             date(2031, 3, 15), date(2031, 6, 15), END]
    remaining = []
    for start, end in zip(dates[:-1], dates[1:], strict=True):
        if end > today:
            payout = face * (coupon * (end - start).days / 360 + (end == END))
            remaining.append((end, payout * exp(-0.027 * (end - today).days / 365)))
    full = sum(pv for _, pv in remaining)
    expected, survival, paid = 0.0, 1.0, 0.0
    for day, pv in remaining:
        through = exp(-intensity * (day - max(today, START)).days / 365)
        expected += (survival - through) * (paid + (1 - loss) * (full - paid))
        survival, paid = through, paid + pv
    assert note.npv(context) == pytest.approx(expected + survival * full, abs=1e-10)
    safe = hlx.products.catastrophe_bond(bond, intensity=0, loss_fraction=1)
    assert safe.npv(context) == pytest.approx(full, abs=1e-10)


def test_invalid_event_terms_and_incompatible_template():
    bond = hlx.products.fixed_rate_bond(
        "USD", START, END, coupon=0.031, frequency="3M", day_count="ACT/360",
    )
    for intensity, loss in [(-1, 1), (0.1, 1.1), (0.02, -0.1), (float("nan"), 0)]:
        with pytest.raises(hlx.PricingError):
            hlx.products.catastrophe_bond(bond, intensity=intensity, loss_fraction=loss)
    with pytest.raises(hlx.PricingError):
        hlx.templates.get("USD-CATASTROPHE").convertible_bond(
            START, END, coupon=0.031, equity="FIR", conversion_ratio=1,
        )
