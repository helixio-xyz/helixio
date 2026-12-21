"""The leg and coupon layer from Python, gated on reproduction.

A `Leg` composed here is the leg the instrument prices —
the same present value and the same cashflow columns, not a second path that
agrees to a tolerance.

**Presence is not the check.** Every name this module exercises —
``hlx.Leg``, ``hlx.legs.AnyCoupon`` and the four coupon constructors — would still be
present and importable with every assertion below deleted, and the surface would
be decoration. What makes it not decoration is the reproduction: a leg built out
of a real swap's own coupons values *identically* to the leg inside that swap,
and the two legs a swap declares sum to the swap's own present value. Delete
those and nothing here is worth having.

The equality is exact. A leg composed from the instrument's own coupons runs the
same walk in the same order, so a difference of one ulp would mean a second code
path, which is the thing this gate exists to refuse.
"""

import datetime

import pytest

import helixio as hlx
from synthetic_sofr import ASOF, ON_MATURITY, ON_QUOTE, PILLARS, QUOTE_2Y

NOTIONAL = 10_000_000.0


@pytest.fixture(scope="module")
def sofr_market():
    seed = hlx.MarketContext(ASOF).with_fixings([("USD-SOFR", ASOF, ON_QUOTE)])
    calibration_instruments = [
        (
            ON_MATURITY,
            hlx.templates.get("USD-SOFR-DEPO").money_market(ASOF, ON_MATURITY, kind="deposit", direction="lend", rate=ON_QUOTE, notional=NOTIONAL),
            ON_QUOTE,
        )
    ]
    for maturity, quote in PILLARS[:6]:
        swap = hlx.products.vanilla_swap("USD", ASOF, maturity, fixed_rate=quote, index="USD-SOFR", notional=NOTIONAL, side="receiver")
        calibration_instruments.append((swap.final_payment_date(), swap, quote))
    curve = hlx.calibration.curve(ASOF, calibration_instruments, market=seed).curve()
    return (
        hlx.MarketContext(ASOF)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
        .with_fixings([("USD-SOFR", ASOF, ON_QUOTE)])
    )


def two_year(notional: float = 1_000_000.0) -> hlx.Instrument:
    return hlx.products.vanilla_swap(
        "USD", ASOF, datetime.date(2025, 1, 31), fixed_rate=QUOTE_2Y, index="USD-SOFR", notional=notional, side="receiver"
    )


def discount_of(leg: hlx.Leg) -> str:
    """The leg's own declared discount key, read rather than restated."""
    return dict(leg.market_data_needs())["discount"]


def recompose(leg: hlx.Leg) -> hlx.Leg:
    """The same leg, rebuilt from its own coupons through the public constructor."""
    return hlx.Leg(leg.coupons(), leg.direction(), discount_of(leg))


# --- the reproduction gate ------------------------------------------------------


def test_a_composed_leg_is_the_leg_the_instrument_prices(sofr_market):
    """The gate. A leg composed in Python out of a swap's own fixed-leg coupons
    values *identically* to that leg inside the swap — not to a tolerance."""
    swap = two_year()
    fixed, _floating = swap.legs()

    assert [c.kind() for c in fixed.coupons()] == ["Fixed"] * len(fixed)

    composed = recompose(fixed)
    assert composed.npv(sofr_market) == fixed.npv(sofr_market)


def test_the_composed_legs_cashflow_columns_agree_row_for_row(sofr_market):
    swap = two_year()
    fixed, _floating = swap.legs()
    composed = recompose(fixed)

    theirs = fixed.cashflow_records(sofr_market)
    ours = composed.cashflow_records(sofr_market)
    assert ours.columns == theirs.columns, "the two tables carry different columns"
    for column in theirs.columns:
        assert ours[column] == theirs[column], f"{column} differs row for row"


def test_the_legs_sum_to_the_instruments_own_npv(sofr_market):
    """The other direction of the same claim: the parts the surface hands out
    are the parts the whole is made of."""
    swap = two_year()
    total = sum(leg.npv(sofr_market) for leg in swap.legs())
    assert total == swap.npv(sofr_market)


def test_a_legs_table_is_that_legs_rows_of_the_instruments(sofr_market):
    swap = two_year()
    whole = swap.cashflow_records(sofr_market)
    rows = []
    for position, leg in enumerate(swap.legs()):
        # A leg on its own is its table's only leg: its position is the
        # instrument's to say, so the instrument's numbering is restored here.
        table = leg.cashflow_records(sofr_market)
        at = table.columns.index("leg")
        rows.extend(row[:at] + (float(position),) + row[at + 1 :] for row in table.to_rows())
    assert rows == whole.to_rows()


# --- a leg values without an instrument to own it -------------------------------


def test_a_bare_leg_prices_with_no_instrument_wrapping_it(sofr_market):
    """Half a trade is valuable without the other half."""
    leg = hlx.Leg(
        [
            hlx.legs.fixed_rate_coupon(
                "USD",
                datetime.date(2024, 1, 31),
                datetime.date(2025, 1, 31),
                datetime.date(2025, 1, 31),
                notional=1_000_000.0,
                fixed_rate=0.04,
                day_count="ACT/360",
            )
        ],
        "receive",
        "USD",
    )
    assert len(leg) == 1
    assert leg.currency() == "USD"
    assert leg.npv(sofr_market) > 0.0
    assert leg.market_data_needs() == [("discount", "USD")]


def test_a_leg_declares_its_market_data_the_way_an_instrument_does(sofr_market):
    """The same shape — a list of identifier pairs — that `Instrument` returns,
    so a caller reads one declaration however deep they reached."""
    overnight = hlx.Leg(
        [
            hlx.legs.overnight_coupon(
                "USD",
                datetime.date(2024, 1, 31),
                datetime.date(2025, 1, 31),
                datetime.date(2025, 1, 31),
                notional=1_000_000.0,
                index="USD-SOFR",
                day_count="ACT/360",
                calendar="USNY",
                index_day_count="ACT/360",
            )
        ],
        "pay",
        "USD",
    )
    assert dict(overnight.market_data_needs()) == {
        "discount": "USD",
        "projection": "USD-SOFR",
    }
    assert overnight.npv(sofr_market) < 0.0, "a paid leg is worth less than nothing"


def test_the_sides_are_the_cores_own_words():
    """No accepted list is written here: the direction parses through the core's
    own vocabulary, aliases included."""
    coupon = hlx.legs.fixed_rate_coupon(
        "USD",
        datetime.date(2024, 1, 31),
        datetime.date(2025, 1, 31),
        datetime.date(2025, 1, 31),
        notional=1.0,
        fixed_rate=0.04,
        day_count="ACT/360",
    )
    assert hlx.Leg([coupon], "payer", "USD").direction().code() == "pay"
    assert hlx.Leg([coupon], "receive", "USD").direction().code() == "receive"
    with pytest.raises((ValueError, hlx.HelixError)) as raised:
        hlx.Leg([coupon], "sideways", "USD")
    assert "receive" in str(raised.value), "the refusal names the accepted set"


# --- the closed set stays closed ------------------------------------------------


def test_the_binding_admits_no_coupon_kind_the_core_does_not_hold():
    """There is no way into `AnyCoupon` except the four constructors, and each
    builds one variant of the core's own closed set."""
    with pytest.raises(TypeError):
        hlx.legs.AnyCoupon()

    built = {
        hlx.legs.fixed_rate_coupon(
            "USD",
            datetime.date(2024, 1, 31),
            datetime.date(2025, 1, 31),
            datetime.date(2025, 1, 31),
            notional=1.0,
            fixed_rate=0.04,
            day_count="ACT/360",
        ).kind(),
        hlx.legs.ibor_coupon(
            "USD",
            datetime.date(2024, 1, 31),
            datetime.date(2025, 1, 31),
            datetime.date(2025, 1, 31),
            notional=1.0,
            index="USD-SOFR",
            day_count="ACT/360",
        ).kind(),
        hlx.legs.overnight_coupon(
            "USD",
            datetime.date(2024, 1, 31),
            datetime.date(2025, 1, 31),
            datetime.date(2025, 1, 31),
            notional=1.0,
            index="USD-SOFR",
            day_count="ACT/360",
            calendar="USNY",
            index_day_count="ACT/360",
        ).kind(),
        hlx.legs.redemption("USD", datetime.date(2025, 1, 31), amount=1.0).kind(),
    }
    assert built == {"Fixed", "Ibor", "Overnight", "Redemption"}


def test_an_accumulation_no_market_quotes_is_refused_by_the_core():
    """`Continuous` is turned away by the core's own checked constructor, and
    the binding forwards that refusal rather than restating it."""
    with pytest.raises((ValueError, hlx.HelixError)) as raised:
        hlx.legs.overnight_coupon(
            "USD",
            datetime.date(2024, 1, 31),
            datetime.date(2025, 1, 31),
            datetime.date(2025, 1, 31),
            notional=1.0,
            index="USD-SOFR",
            day_count="ACT/360",
            calendar="USNY",
            index_day_count="ACT/360",
            accrual_compounding="Continuous",
        )
    assert "continuous" in str(raised.value).lower()


def _ibor(index, start, end):
    return hlx.legs.ibor_coupon("USD", start, end, end, notional=1_000_000.0, index=index, day_count="ACT/360")


def _flat(zero: float) -> hlx.curves.DiscountCurve:
    """A flat curve at `zero`, so two projection curves differ in every rate."""
    import math

    return hlx.curves.DiscountCurve(
        ASOF,
        [
            (ASOF + datetime.timedelta(days=days), math.exp(-zero * days / 365.0))
            for days in (365, 1825, 3650)
        ],
    )


def test_a_leg_naming_two_indices_declares_both_and_prices_each_on_its_own_curve():
    """A declaration carries two projection keys, so a leg may name two
    indices; the view answers each coupon by the index it names, so the leg is
    worth the sum of the two single-index legs it is made of, and moving the
    second index's curve moves only the second coupon."""
    market = (
        hlx.MarketContext(ASOF)
        .with_discount("USD", _flat(0.03))
        .with_projection("USD-SOFR", _flat(0.02))
        .with_projection("USD-SOFR-TERM-3M", _flat(0.04))
    )
    first = _ibor("USD-SOFR", datetime.date(2023, 2, 1), datetime.date(2023, 8, 1))
    second = _ibor("USD-SOFR-TERM-3M", datetime.date(2023, 8, 1), datetime.date(2024, 2, 1))
    mixed = hlx.Leg([first, second], "receive", "USD")
    assert dict(mixed.market_data_needs()) == {
        "discount": "USD",
        "projection": "USD-SOFR",
        "second_projection": "USD-SOFR-TERM-3M",
    }
    alone = hlx.Leg([first], "receive", "USD").npv(market) + hlx.Leg(
        [second], "receive", "USD"
    ).npv(market)
    assert mixed.npv(market) == alone
    # The routing is observable: the two curves give different values.
    swapped = market.with_projection("USD-SOFR-TERM-3M", _flat(0.02))
    assert mixed.npv(swapped) != mixed.npv(market)
    assert hlx.Leg([first], "receive", "USD").npv(swapped) == hlx.Leg(
        [first], "receive", "USD"
    ).npv(market)
    # And the table reads each row off its own curve.
    table = mixed.cashflow_records(market).to_dict()
    assert len(table["rate"]) == 2 and table["rate"][0] != table["rate"][1]


def test_a_leg_naming_three_indices_declares_the_third_in_the_basket():
    """A leg declares every index it reads: the first two as the projection
    and second projection, any further in the projection basket, and each
    coupon prices off its own index's curve."""
    coupons = [
        _ibor(index, datetime.date(2026, 2, 2), datetime.date(2026, 8, 3))
        for index in ("USD-SOFR", "USD-SOFR-TERM-3M", "USD-EFFR")
    ]
    leg = hlx.Leg(coupons, "receive", "USD")
    assert leg.market_data_needs() == [
        ("discount", "USD"),
        ("projection", "USD-SOFR"),
        ("second_projection", "USD-SOFR-TERM-3M"),
        ("projection_basket", "USD-EFFR"),
    ]
    two = (
        hlx.MarketContext(ASOF)
        .with_discount("USD", _flat(0.03))
        .with_projection("USD-SOFR", _flat(0.02))
        .with_projection("USD-SOFR-TERM-3M", _flat(0.04))
    )
    market = two.with_projection("USD-EFFR", _flat(0.05))
    alone = sum(hlx.Leg([c], "receive", "USD").npv(market) for c in coupons)
    assert leg.npv(market) == pytest.approx(alone, rel=1e-15)
    with pytest.raises(hlx.HelixError, match="USD-EFFR"):
        leg.npv(two)


def test_a_product_with_no_legs_reports_none():
    option = hlx.products.fx_option(
        "EUR", "USD", base_amount=1e6, kind="call", expiry=datetime.date(2023, 6, 30),
        value_date=datetime.date(2023, 7, 5), strike=1.10,
    )
    assert option.legs() is None


# --- what the coupons report ----------------------------------------------------


def test_a_coupon_reports_the_terms_it_was_built_with():
    coupon = hlx.legs.fixed_rate_coupon(
        "USD",
        datetime.date(2024, 1, 31),
        datetime.date(2025, 1, 31),
        datetime.date(2025, 2, 2),
        notional=2_500_000.0,
        fixed_rate=0.0375,
        day_count="ACT/360",
    )
    assert coupon.kind() == "Fixed"
    assert coupon.accrual_start() == datetime.date(2024, 1, 31)
    assert coupon.accrual_end() == datetime.date(2025, 1, 31)
    assert coupon.payment_date() == datetime.date(2025, 2, 2)
    assert coupon.notional() == 2_500_000.0
    assert coupon.contract_rate() == 0.0375
    assert coupon.currency() == "USD"
    assert coupon.fixing_date() is None
    # 366 days over a 360-day year, computed by the core's day count and not
    # restated here.
    assert coupon.year_fraction() == pytest.approx(366 / 360)


def test_a_redemption_accrues_over_nothing():
    paid = hlx.legs.redemption("USD", datetime.date(2025, 1, 31), amount=1_000_000.0)
    assert paid.kind() == "Redemption"
    assert paid.accrual_start() is None
    assert paid.accrual_end() is None
    assert paid.contract_rate() is None


# --- a leg is not always a sum --------------------------------------------------


def zcs() -> hlx.Instrument:
    """A five-year zero-coupon swap off the registered template."""
    return hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(
        ASOF, "5Y", notional=10_000_000.0, fixed_rate=0.029
, side="payer"    )


@pytest.fixture(scope="module")
def euribor_market():
    curve = flat_curve(ASOF, 0.03, [datetime.date(2036, 1, 2)])
    return (
        hlx.MarketContext(ASOF)
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-3M", curve)
    )


def flat_curve(reference, zero, dates):
    import math

    pillars = [
        (date, math.exp(-zero * ((date - reference).days / 365.0))) for date in dates
    ]
    return hlx.curves.DiscountCurve(reference, pillars)


def test_a_zero_coupon_swaps_legs_say_how_they_accumulate():
    fixed, floating = zcs().legs()
    assert fixed.accumulation() == "accrued_rate"
    assert floating.accumulation() == "compounded_strip"
    assert fixed.pays() == floating.pays(), "both sides settle on the one date"
    assert len(fixed) == 1, "one coupon carrying the rate over the whole life"
    assert len(floating) > 1, "a strip of resets"


def test_an_ordinary_legs_coupons_each_pay_on_their_own_date():
    swap = hlx.products.vanilla_swap(
        "USD", ASOF, datetime.date(2025, 1, 31), fixed_rate=QUOTE_2Y, index="USD-SOFR", notional=1_000_000.0, side="receiver"
    )
    for leg in swap.legs():
        assert leg.accumulation() == "per_coupon"
        assert leg.pays() is None


def test_the_zero_coupon_legs_reproduce_the_swap(euribor_market):
    """The gate, for the shape that does not sum: each leg values the way the
    swap uses it, and the two compose into the swap.

    They compose by **sum**, because each leg carries the direction it is
    actually on — a payer's fixed side is `Pay`. An orientation held only in
    the swap's own `side` would leave `legs()` handing out two
    receive-oriented schedules and a sign held elsewhere.
    """
    swap = zcs()
    fixed, floating = swap.legs()
    assert (fixed.direction().code(), floating.direction().code()) == ("pay", "receive")
    composed = floating.npv(euribor_market) + fixed.npv(euribor_market)
    assert composed == pytest.approx(swap.npv(euribor_market), rel=1e-9)


def test_summing_a_zero_coupon_strip_is_different_money(euribor_market):
    """The distinction the accumulation exists for. The same coupons, told to
    pay separately, are worth materially different money — which is why a leg
    has to know which rule it follows rather than the pricer knowing."""
    _fixed, floating = zcs().legs()
    compounded = floating.npv(euribor_market)
    summed = hlx.Leg(floating.coupons(), floating.direction(), "EUR").npv(
        euribor_market
    )
    assert abs(compounded - summed) > 1.0


def test_a_zero_leg_is_composable_from_python(euribor_market):
    """Both sides can be built here, not merely read off a swap."""
    swap = zcs()
    fixed, floating = swap.legs()

    rebuilt_float = hlx.legs.accumulated_float_leg(
        floating.coupons(), floating.pays(), floating.direction(), "EUR"
    )
    assert rebuilt_float.npv(euribor_market) == floating.npv(euribor_market)

    coupon = fixed.coupons()[0]
    rebuilt_fixed = hlx.legs.accumulated_fixed_leg(
        "EUR",
        coupon.accrual_start(),
        coupon.accrual_end(),
        notional=coupon.notional(),
        fixed_rate=coupon.contract_rate(),
        day_count=coupon.day_count(),
        accrual_compounding="Compounded",
        direction=fixed.direction(),
        discount="EUR",
    )
    assert rebuilt_fixed.npv(euribor_market) == fixed.npv(euribor_market)


def test_a_fixed_zero_leg_accrues_rather_than_compounding_a_strip_of_one(
    euribor_market,
):
    """`(1 + K)^tau` and `1 + K*tau` are different numbers and the market means
    the first."""
    fixed, _floating = zcs().legs()
    coupon = fixed.coupons()[0]
    as_a_strip = hlx.legs.accumulated_float_leg(
        [coupon], fixed.pays(), fixed.direction(), "EUR"
    )
    assert abs(fixed.npv(euribor_market) - as_a_strip.npv(euribor_market)) > 1.0


def test_an_accrued_rate_leg_cannot_be_given_a_coupon_with_no_rate():
    """The guarantee stays in the core by being unreachable from here.

    An accrued-rate leg needs a rate written into the trade. There is no way to
    hand `accumulated_fixed_leg` a projecting coupon — it builds its own fixed one from
    the terms — so the refusal the core carries has no Python path to it, which
    is the stronger form of the same guarantee.
    """
    leg = hlx.legs.accumulated_fixed_leg(
        "EUR", ASOF, datetime.date(2031, 1, 2), notional=1e6, fixed_rate=0.03, day_count="ACT/360"
    )
    assert leg.accumulation() == "accrued_rate"
    assert [c.kind() for c in leg.coupons()] == ["Fixed"]
    assert leg.coupons()[0].contract_rate() == 0.03
    # The float builder is the one that takes caller coupons, and it accumulates
    # rates rather than accruing one, so it needs no contract rate.
    strip = hlx.legs.accumulated_float_leg(leg.coupons(), leg.pays(), "receive", "EUR")
    assert strip.accumulation() == "compounded_strip"


def test_an_accrued_rate_leg_can_count_one_per_period():
    """`frequency=` measures the accrual period by period: on `1/1` that is
    one per sub-period, as FpML's `1/1` does, so seven annual years compound
    seven times where the one-accrual reading compounds once."""
    start, end = datetime.date(2027, 3, 15), datetime.date(2034, 3, 15)
    whole = hlx.legs.accumulated_fixed_leg("EUR", start, end, notional=2.5e6, fixed_rate=0.035, day_count="1/1")
    by_year = hlx.legs.accumulated_fixed_leg(
        "EUR", start, end, notional=2.5e6, fixed_rate=0.035, day_count="1/1", frequency="1Y", discount="EUR"
    )
    assert whole.coupons()[0].year_fraction() == 1.0
    assert by_year.coupons()[0].year_fraction() == 7.0
    market = hlx.MarketContext(start).with_discount("EUR", hlx.curves.DiscountCurve(start, [(end, 1.0)], "loglinear"))
    assert by_year.npv(market) == pytest.approx(2.5e6 * (1.035**7 - 1), abs=1e-6)
    with pytest.raises(ValueError):
        hlx.legs.accumulated_fixed_leg(
            "EUR", end, start, notional=2.5e6, fixed_rate=0.035, day_count="1/1", frequency="1Y"
        )


def _sofr_coupon(**conventions):
    return hlx.legs.overnight_coupon(
        "USD",
        datetime.date(2023, 7, 31),
        datetime.date(2024, 1, 31),
        datetime.date(2024, 1, 31),
        notional=NOTIONAL,
        index="USD-SOFR",
        day_count="ACT/360",
        calendar="USNY",
        index_day_count="ACT/360",
        **conventions,
    )


def _receive(coupons):
    return hlx.Leg(coupons, "receive", "USD")


def test_an_overnight_coupon_states_its_observation_conventions(sofr_market):
    """The RFR conventions FpML states under `calculationParameters`, from
    Python: a cap bites, the defaults are the plain strip, and a shift, a
    lookback and a lockout each move the observations off the interest period,
    which on a curve that is not flat shows in the value."""
    # Put a change in forward rates inside the lockout window so the
    # final two observations are distinguishable even on a quiet market.
    projection = hlx.curves.DiscountCurve(ASOF, [
        (datetime.date(2023, 10, 2), 0.98),
        (datetime.date(2024, 1, 30), 0.97),
        (datetime.date(2024, 2, 29), 0.965),
    ], "loglinear")
    sofr_market = sofr_market.with_projection("USD-SOFR", projection)
    plain = _receive([_sofr_coupon()]).npv(sofr_market)
    assert _receive([_sofr_coupon(lookback=0, observation_shift=0, lockout=0)]).npv(sofr_market) == plain
    assert _receive([_sofr_coupon(observation_cap=0.01)]).npv(sofr_market) < plain
    assert _receive([_sofr_coupon(observation_floor=0.10)]).npv(sofr_market) > plain
    for moved in (dict(observation_shift=2), dict(lookback=5), dict(lockout=2)):
        assert _receive([_sofr_coupon(**moved)]).npv(sofr_market) != plain, moved


def test_an_overnight_leg_passes_the_conventions_to_every_coupon(sofr_market):
    sch = hlx.dates.schedule(datetime.date(2023, 7, 31), datetime.date(2024, 7, 31), "3M", hlx.Calendar("USNY"))
    pays = sch.payment_dates(2, hlx.Calendar("USNY"))
    build = lambda **c: hlx.legs.overnight_coupons(
        sch, pays, "USD", notional=NOTIONAL, index="USD-SOFR", day_count="ACT/360", calendar="USNY",
        index_day_count="ACT/360", **c
    )
    plain = _receive(build()).npv(sofr_market)
    assert _receive(build(observation_cap=0.01)).npv(sofr_market) < plain
    assert _receive(build(observation_shift=2)).npv(sofr_market) != plain
