"""The date substrate from Python, and the engine's own dates it reproduces.

The load-bearing tests here are the two reproduction ones. A test asserting that
`hlx.Calendar` exists proves nothing about whether it computes what the engine
computes; these compose the exposed primitives and require them to land on dates
the engine produced through code paths that never touch them — the template spot
date every constructor applies internally, and the accrual boundaries a priced
instrument reports in its own cashflow table.

Delete those two and every name below is still present and importable. That is
the point: presence is not the check.
"""

import datetime

import pytest

import helixio as hlx

from support import risk_pair

import source_seam

# 2026-05-30 is a Saturday; 2026-05-31 a Sunday; 2026-05-29 the last business
# day of that May. 2026-06-17 is the third Wednesday of June 2026.
SATURDAY = datetime.date(2026, 5, 30)
SUNDAY = datetime.date(2026, 5, 31)
LAST_BUSINESS_DAY_OF_MAY = datetime.date(2026, 5, 29)
THIRD_WEDNESDAY_JUN_2026 = datetime.date(2026, 6, 17)
CHRISTMAS = datetime.date(2026, 12, 25)


# --- the reproduction gate ----------------------------------------------------


def test_the_exposed_primitives_reproduce_every_templates_spot_date():
    """Every template that carries a spot lag: composing the exposed calendar
    primitives lands on the effective date the engine takes internally.

    Swept over the whole registry rather than one family, because a wiring that
    is right for the two-business-day majority and wrong for the rest would pass
    a single-family check.
    """
    valuation = datetime.date(2026, 1, 7)
    checked = 0
    for code in hlx.templates.catalogue()["code"]:
        template = hlx.templates.get(code)
        try:
            lag = template.spot_lag()
            calendar = template.calendar()
        except ValueError:
            continue  # a family that carries no spot lag has nothing to reproduce

        engine = template.spot_date(valuation)

        # A day-unit lag counts business days and then settles; any other unit
        # is calendar arithmetic adjusted by the convention. Both are composed
        # here out of nothing but the exposed primitives.
        if lag.endswith("D"):
            stepped = calendar.add_business_days(valuation, int(lag[:-1]))
            composed = calendar.adjust(stepped, "Following")
        else:
            composed = calendar.advance(valuation, lag)

        assert composed == engine, (
            f"{code}: the exposed primitives land on {composed} and the engine "
            f"takes {engine} (lag {lag})"
        )
        checked += 1

    assert checked >= 20, (
        f"only {checked} templates carried a spot lag — the sweep is too narrow "
        "to be evidence"
    )


def test_a_generated_schedule_reproduces_an_instruments_own_boundaries():
    """The schedule generator reached from Python produces the accrual
    boundaries a priced instrument reports in its own cashflow table."""
    asof = datetime.date(2023, 1, 31)
    effective = datetime.date(2023, 2, 2)
    termination = datetime.date(2028, 2, 2)

    curve = hlx.curves.DiscountCurve(
        asof,
        [
            (datetime.date(2024, 1, 31), 0.9530),
            (datetime.date(2025, 1, 31), 0.9130),
            (datetime.date(2028, 1, 31), 0.8420),
            (datetime.date(2033, 1, 31), 0.7150),
        ],
    )
    market = (
        hlx.MarketContext(asof)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
        .with_fixings([("USD-SOFR", asof, 0.043)])
    )
    template = hlx.templates.get("USD-SOFR-OIS")
    swap = template.vanilla_swap(effective=effective, termination=termination, fixed_rate=0.03, notional=10_000_000.0, side="receiver")

    records = swap.cashflow_records(market)
    first_kind = records["kind"][0]
    fixed = [
        (start, end)
        for kind, start, end in zip(
            records["kind"], records["accrual_start"], records["accrual_end"]
        )
        if kind == first_kind
    ]

    generated = hlx.dates.schedule(
        effective,
        termination,
        "1Y",
        template.calendar(),
        "ModFollowing",
    ).periods()

    assert generated == fixed, (
        "the generated schedule and the instrument's own accrual boundaries "
        f"differ:\n  generated {generated}\n  instrument {fixed}"
    )


# --- the calendar contract ----------------------------------------------------


def test_an_expression_joins():
    joined = hlx.Calendar("GBLO,EUTA")
    london = hlx.Calendar("GBLO")
    target = hlx.Calendar("EUTA")
    # A join is the union of its members' holidays: a day either refuses is not
    # a business day on the join.
    for day in london.holidays(datetime.date(2026, 1, 1), datetime.date(2026, 12, 31)):
        assert not joined.is_business_day(day)
    for day in target.holidays(datetime.date(2026, 1, 1), datetime.date(2026, 12, 31)):
        assert not joined.is_business_day(day)

    # A second calendar is an argument of the lag, not part of a calendar:
    # 2026-07-03 is the observed US Independence Day, so a London count lands
    # on it and settling against New York rolls to Monday.
    london_count = london.settle(datetime.date(2026, 7, 1), 2)
    assert london_count == datetime.date(2026, 7, 3)
    assert london.settle(
        datetime.date(2026, 7, 1), 2, settlement=hlx.Calendar("USNY")
    ) == datetime.date(2026, 7, 6)
    # A code is one token of letters, digits and dots; anything else is refused, naming it.
    with pytest.raises(ValueError, match=r"GBLO/USNY"):
        hlx.Calendar("GBLO/USNY")


def test_the_reserved_codes_name_the_rule_based_calendars():
    assert hlx.Calendar("EVERYDAY").is_business_day(SATURDAY)
    assert hlx.Calendar("EVERYDAY").is_business_day(CHRISTMAS)
    assert not hlx.Calendar("WEEKDAYS").is_business_day(SATURDAY)
    assert hlx.Calendar("WEEKDAYS").is_business_day(CHRISTMAS)
    # Case-insensitive, like every other code in the expression language.
    assert hlx.Calendar("everyday").is_business_day(SATURDAY)
    assert not hlx.Calendar("weekdays").is_business_day(SATURDAY)


def test_an_unknown_centre_names_the_registry():
    with pytest.raises(ValueError) as raised:
        hlx.Calendar("XXZZ")
    message = str(raised.value)
    assert "XXZZ" in message
    for code in ("EVERYDAY", "WEEKDAYS", "GBLO", "USNY", "EUTA"):
        assert code in message, f"{code} missing from the rejection"


def test_the_binding_types_out_no_accepted_set_of_its_own():
    """Every rejection is the core's. A list on this side could disagree with
    the parser, so there must not be one — checked by the shape such a list
    takes in this binding, not by a code that legitimately appears in an
    example."""
    text = source_seam.binding_file("calendars.rs", 20_000)
    for shape in (
        "to_ascii_lowercase().as_str()",
        "to_ascii_uppercase().as_str()",
        "accepted:",
    ):
        assert shape not in text, (
            f"{shape!r} is in the binding \u2014 a hand-typed accepted set has crept "
            "in; parse through the core's own FromStr instead"
        )
    # Every convention string reaches the core through the one parse helper.
    assert text.count("fn word<") == 1


def test_a_holiday_list_needs_both_endpoints():
    calendar = hlx.Calendar("GBLO")
    with pytest.raises(TypeError):
        calendar.holidays(datetime.date(2026, 1, 1))
    listed = calendar.holidays(datetime.date(2026, 12, 20), datetime.date(2027, 1, 5))
    assert listed  # Christmas and New Year fall inside
    assert all(datetime.date(2026, 12, 20) <= d <= datetime.date(2027, 1, 5) for d in listed)


def test_a_calendar_cannot_be_authored():
    with pytest.raises((TypeError, ValueError)):
        hlx.Calendar([datetime.date(2026, 12, 25)])
    calendar = hlx.Calendar("GBLO")
    for forbidden in ("add_holiday", "remove_holiday"):
        assert not hasattr(calendar, forbidden), (
            f"{forbidden} would let a caller hold a calendar the engine does not"
        )


def test_both_month_ends_are_reachable_and_differ():
    calendar = hlx.Calendar("WEEKDAYS")
    assert hlx.dates.last_day_of_month(SATURDAY) == SUNDAY
    assert calendar.last_business_day_of_month(SATURDAY) == LAST_BUSINESS_DAY_OF_MAY
    assert calendar.is_end_of_month(LAST_BUSINESS_DAY_OF_MAY)
    # A trailing weekend day anchors the end-of-month roll without being the
    # business month end.
    assert not calendar.is_end_of_month(SATURDAY)
    assert calendar.is_month_end_anchor(SATURDAY)


def test_business_day_counting_states_its_endpoints():
    calendar = hlx.Calendar("WEEKDAYS")
    start, end = datetime.date(2026, 6, 1), datetime.date(2026, 6, 30)
    half_open = calendar.business_days_between(start, end)
    assert half_open == calendar.business_days_between(start, end, include_first=True, include_last=False)
    # Reversing the dates negates the count with the flags swapped.
    assert calendar.business_days_between(end, start, include_first=False, include_last=True) == -half_open
    assert calendar.business_days_between(end, start) == 0


# --- the roll families --------------------------------------------------------


def test_a_roll_applies_to_one_date():
    # A day-of-month roll clamps into a short month rather than spilling out.
    assert hlx.dates.roll(datetime.date(2026, 2, 11), "30") == datetime.date(2026, 2, 28)
    assert hlx.dates.roll(datetime.date(2026, 3, 11), "30") == datetime.date(2026, 3, 30)
    assert hlx.dates.roll(datetime.date(2026, 3, 11), "EOM") == datetime.date(2026, 3, 31)
    assert hlx.dates.roll(datetime.date(2026, 3, 11), "IMM20") == datetime.date(2026, 3, 20)
    assert hlx.dates.roll(datetime.date(2026, 3, 11), "None") == datetime.date(2026, 3, 11)


def test_a_roll_aware_advance_differs_from_the_plain_one():
    calendar = hlx.Calendar("WEEKDAYS")
    seed = datetime.date(2026, 2, 28)
    plain = calendar.advance(seed, "1M", "None")
    rolled = calendar.advance(seed, "1M", "None", roll_convention="EOM")
    assert plain == datetime.date(2026, 3, 28)
    assert rolled == datetime.date(2026, 3, 31)


def test_weekday_in_month_arithmetic_is_general():
    assert hlx.dates.nth_weekday(3, "Wednesday", 2026, 6) == THIRD_WEDNESDAY_JUN_2026
    assert hlx.dates.nth_weekday(5, "Wednesday", 2026, 6) is None
    assert hlx.dates.nth_weekday(5, "Monday", 2026, 6) == datetime.date(2026, 6, 29)
    # Abbreviations parse, and the rejection names the days.
    assert hlx.dates.nth_weekday(3, "wed", 2026, 6) == THIRD_WEDNESDAY_JUN_2026
    with pytest.raises(ValueError) as raised:
        hlx.dates.nth_weekday(1, "Wodensday", 2026, 6)
    assert "wednesday" in str(raised.value)
    assert hlx.dates.next_weekday(datetime.date(2026, 6, 1), "Wednesday") == datetime.date(2026, 6, 3)


def test_the_imm_families_navigate_in_both_directions():
    # The IBOR-IMM roll: the third Wednesday of a cycle month.
    june = hlx.dates.next_imm_date(datetime.date(2026, 4, 1))
    assert june == THIRD_WEDNESDAY_JUN_2026
    assert hlx.dates.is_imm_date(june)
    assert hlx.dates.imm_code_of(june) == "JUN26"
    # The rolls are strict: an IMM date rolls to its neighbours.
    assert hlx.dates.prior_imm_date(june) == datetime.date(2026, 3, 18)
    assert hlx.dates.next_imm_date(june) == datetime.date(2026, 9, 16)
    assert hlx.dates.prior_imm_date(june - datetime.timedelta(days=1)) == datetime.date(2026, 3, 18)
    # The monthly cycle admits every month; the quarterly one four.
    january = hlx.dates.next_imm_date(datetime.date(2026, 1, 1), "Monthly")
    assert january.month == 1
    assert hlx.dates.is_imm_date(january, "Monthly")
    assert not hlx.dates.is_imm_date(january, "Quarterly")
    # A date that is not a third Wednesday has no code.
    assert hlx.dates.imm_code_of(datetime.date(2026, 6, 16)) is None


def test_the_cds_imm_roll_is_computable_from_python():
    assert hlx.dates.next_cds_imm_date(datetime.date(2026, 1, 1)) == datetime.date(2026, 3, 20)
    assert hlx.dates.prior_cds_imm_date(datetime.date(2026, 1, 1)) == datetime.date(2025, 12, 20)
    # On a CDS-IMM date the rolls step to its neighbours.
    assert hlx.dates.next_cds_imm_date(datetime.date(2026, 3, 20)) == datetime.date(2026, 6, 20)
    assert hlx.dates.prior_cds_imm_date(datetime.date(2026, 3, 20)) == datetime.date(2025, 12, 20)
    assert hlx.dates.cds_standard_maturity(datetime.date(2026, 1, 1), "5Y") == datetime.date(2030, 12, 20)
    # One function takes any tenor of whole months: the whole-year tenor is a
    # case of the months one, and a period is taken beside its spelling.
    trade = datetime.date(2026, 1, 1)
    five = hlx.dates.cds_standard_maturity(trade, "5Y")
    assert hlx.dates.cds_standard_maturity(trade, "60M") == five
    assert hlx.dates.cds_standard_maturity(trade, hlx.dates.Period("5Y")) == five
    assert hlx.dates.cds_standard_maturity(trade_date=trade, tenor="6M") == datetime.date(2026, 6, 20)
    assert not hasattr(hlx.dates, "cds_standard_maturity_months")
    for refused in ("0Y", "-1Y", "90D", "2W"):
        with pytest.raises(ValueError, match="whole number of months"):
            hlx.dates.cds_standard_maturity(trade, refused)
    with pytest.raises(ValueError, match="200 years"):
        hlx.dates.cds_standard_maturity(trade, "201Y")
    with pytest.raises(TypeError):
        hlx.dates.cds_standard_maturity(trade, 5)


def test_year_comes_before_month_in_the_date_functions():
    third_wednesday = datetime.date(2027, 9, 15)
    assert hlx.dates.imm_date(2027, 9) == third_wednesday
    assert hlx.dates.imm_date(year=2027, month=9) == third_wednesday
    assert hlx.dates.nth_weekday(3, "Wednesday", 2027, 9) == third_wednesday
    assert hlx.dates.nth_weekday(3, "Wednesday", year=2027, month=9) == third_wednesday
    with pytest.raises(ValueError, match="month 2027"):
        hlx.dates.imm_date(9, 2027)


def test_meeting_dates_takes_a_bank_or_a_schedule_not_both():
    start, end = datetime.date(2028, 1, 1), datetime.date(2028, 12, 31)
    schedule = hlx.dates.MeetingSchedule("FED", [datetime.date(2028, 3, 15)])
    assert hlx.dates.meeting_dates(None, start, end, schedule=schedule) == [datetime.date(2028, 3, 16)]
    with pytest.raises(ValueError, match="a bank or a schedule, not both") as refused:
        hlx.dates.meeting_dates("ECB", start, end, schedule=schedule)
    assert "FED" in str(refused.value)
    with pytest.raises(ValueError, match="not both"):
        hlx.dates.meeting_dates("FED", start, end, schedule=schedule)
    with pytest.raises(ValueError, match="needs a bank"):
        hlx.dates.meeting_dates(None, start, end)


# --- tenors and day counts ----------------------------------------------------


def test_a_tenor_is_parsed_by_the_core():
    assert str(hlx.dates.Period.parse("3m")) == "3M"
    assert hlx.dates.Period.parse("3m") == hlx.dates.Period("3M")
    assert hlx.dates.Period("1Y").in_months() == 12
    assert hlx.dates.Period("7D").in_months() is None
    assert hlx.dates.Period("2W").in_days() == 14
    assert hlx.dates.add_period(datetime.date(2026, 1, 31), "1M") == datetime.date(2026, 2, 28)
    with pytest.raises(ValueError) as raised:
        hlx.dates.Period.parse("3X")
    assert "3X" in str(raised.value)


def test_a_day_count_measures_in_three_forms():
    act360 = hlx.dates.DayCountFraction("ACT/360")
    assert act360.code() == "ACT/360"
    start, end = datetime.date(2026, 1, 1), datetime.date(2026, 7, 1)
    assert act360.year_fraction(start, end) == pytest.approx(181 / 360)

    # BUS/252 is Brazil's convention: without a calendar it counts BRBD's
    # business days, and with one it counts that calendar's, so the two agree on
    # BRBD and differ on a jurisdiction with other holidays in the window.
    bus252 = hlx.dates.DayCountFraction("BUS/252")
    assert bus252.year_fraction_with_calendar(
        start, end, hlx.Calendar("BRBD")
    ) == bus252.year_fraction(start, end)
    assert bus252.year_fraction_with_calendar(
        start, end, hlx.Calendar("USNY")
    ) != bus252.year_fraction(start, end)

    with pytest.raises(ValueError) as raised:
        hlx.dates.DayCountFraction("ACT/365")
    assert "ACT/365" in str(raised.value)


# --- stated dates, and the payment projection ---------------------------------


def test_a_schedule_can_be_stated_rather_than_generated():
    """Stated boundaries are taken verbatim — including two a generator would
    never produce, because stating is how a caller overrides conventions."""
    # 2026-01-04 and 2026-01-11 are Sundays.
    stated = [
        datetime.date(2026, 1, 4),
        datetime.date(2026, 1, 11),
        datetime.date(2026, 3, 2),
    ]
    schedule = hlx.dates.Schedule.from_dates(stated)

    assert schedule.dates() == stated
    assert schedule.periods() == [
        (datetime.date(2026, 1, 4), datetime.date(2026, 1, 11)),
        (datetime.date(2026, 1, 11), datetime.date(2026, 3, 2)),
    ]
    # No calendar was consulted: both weekend boundaries survived, and the two
    # periods are of different lengths.
    assert len(schedule) == 3


def stubbed(**stubs) -> hlx.dates.Schedule:
    return hlx.dates.schedule(
        datetime.date(2026, 2, 10),
        datetime.date(2030, 11, 25),
        "6M",
        hlx.Calendar("TARGET"),
        "ModFollowing",
        **stubs,
    )


def test_stated_stub_dates_give_a_double_stub():
    """Both stub dates stated: a front stub to the first regular start, June
    and December regular periods, a back stub from the last regular end — the
    double stub no generation rule produces on its own."""
    dates = stubbed(
        first_regular_start=datetime.date(2026, 6, 15),
        last_regular_end=datetime.date(2030, 6, 15),
    ).dates()
    assert dates[:3] == [
        datetime.date(2026, 2, 10),
        datetime.date(2026, 6, 15),
        datetime.date(2026, 12, 15),
    ]
    assert dates[-2:] == [datetime.date(2030, 6, 17), datetime.date(2030, 11, 25)]
    assert stubbed().dates() == stubbed(
        first_regular_start=None, last_regular_end=None
    ).dates()


@pytest.mark.parametrize(
    "stubs, fault",
    [
        ({"first_regular_start": datetime.date(2026, 2, 10)}, "inside"),
        ({"last_regular_end": datetime.date(2031, 1, 1)}, "inside"),
        (
            {
                "first_regular_start": datetime.date(2030, 6, 15),
                "last_regular_end": datetime.date(2026, 6, 15),
            },
            "2030-06-15",
        ),
        (
            {
                "first_regular_start": datetime.date(2026, 6, 15),
                "date_generation": "Cds",
            },
            "Cds",
        ),
    ],
)
def test_a_misplaced_stub_date_is_refused(stubs, fault):
    with pytest.raises(ValueError, match=fault):
        stubbed(**stubs)


def test_a_stated_schedule_restates_a_generated_one_exactly():
    """The two constructors produce the same value, so a stated schedule is the
    same kind of thing rather than a lookalike."""
    generated = hlx.dates.schedule(
        datetime.date(2026, 1, 5),
        datetime.date(2031, 1, 6),
        "6M",
        hlx.Calendar("USNY"),
        "ModFollowing",
    )
    restated = hlx.dates.Schedule.from_dates(generated.dates())
    assert restated.dates() == generated.dates()
    assert restated.periods() == generated.periods()


@pytest.mark.parametrize(
    "stated, fault",
    [
        ([], "at least two"),
        ([datetime.date(2026, 1, 5)], "at least two"),
        (
            [datetime.date(2026, 4, 6), datetime.date(2026, 3, 2)],
            "must ascend",
        ),
        (
            [
                datetime.date(2026, 1, 5),
                datetime.date(2026, 4, 6),
                datetime.date(2026, 4, 6),
            ],
            "repeated",
        ),
    ],
)
def test_an_ill_formed_date_list_raises_naming_its_fault(stated, fault):
    """Each refusal is distinguishable: a caller reading the message learns
    which of the three went wrong, not merely that something did."""
    with pytest.raises(ValueError) as raised:
        hlx.dates.Schedule.from_dates(stated)
    assert fault in str(raised.value)


def test_the_payment_projection_reproduces_an_instruments_own_payment_dates():
    """The third date set: a schedule projects when each period *pays*, and the
    dates match the ones a priced instrument reports in its cashflow table.

    This is the payment-lag analogue of the accrual reproduction above. USD SOFR
    carries a two-business-day lag, so a projection that ignored the lag would
    fail here rather than pass on a zero one.
    """
    asof = datetime.date(2023, 1, 31)
    effective = datetime.date(2023, 2, 2)
    termination = datetime.date(2028, 2, 2)

    curve = hlx.curves.DiscountCurve(
        asof,
        [
            (datetime.date(2024, 1, 31), 0.9530),
            (datetime.date(2025, 1, 31), 0.9130),
            (datetime.date(2028, 1, 31), 0.8420),
            (datetime.date(2033, 1, 31), 0.7150),
        ],
    )
    market = (
        hlx.MarketContext(asof)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
        .with_fixings([("USD-SOFR", asof, 0.043)])
    )
    template = hlx.templates.get("USD-SOFR-OIS")
    swap = template.vanilla_swap(effective=effective, termination=termination, fixed_rate=0.03, notional=10_000_000.0, side="receiver")

    records = swap.cashflow_records(market)
    first_kind = records["kind"][0]
    from_instrument = [
        payment
        for kind, payment in zip(records["kind"], records["payment_date"])
        if kind == first_kind
    ]
    accrual_ends = [
        end
        for kind, end in zip(records["kind"], records["accrual_end"])
        if kind == first_kind
    ]

    generated = hlx.dates.schedule(
        effective, termination, "1Y", template.calendar(), "ModFollowing"
    )
    projected = generated.payment_dates(2, template.calendar())

    assert projected == from_instrument, (
        "the schedule's payment projection and the instrument's own payment "
        f"dates differ:\n  projected {projected}\n  instrument {from_instrument}"
    )
    # And the lag actually moved something, so the agreement is about the lag
    # rather than about both sides ignoring it.
    assert projected != accrual_ends


def test_the_payment_projection_takes_its_lag_at_the_call():
    """The schedule stores no lag: two lags give two answers, and a lag of zero
    pays on the accrual end."""
    schedule = hlx.dates.schedule(
        datetime.date(2026, 1, 5),
        datetime.date(2028, 1, 5),
        "6M",
        hlx.Calendar("USNY"),
        "ModFollowing",
    )
    ends = [end for _, end in schedule.periods()]

    assert schedule.payment_dates(0, hlx.Calendar("USNY")) == ends
    assert len(schedule.payment_dates(2, hlx.Calendar("USNY"))) == len(schedule.dates()) - 1

    two = schedule.payment_dates(2, hlx.Calendar("USNY"))
    five = schedule.payment_dates(5, hlx.Calendar("USNY"))
    assert two != five
    assert all(b > a for a, b in zip(two, five))
    # Asking again under the first lag gives the first answer: nothing was kept.
    assert schedule.payment_dates(2, hlx.Calendar("USNY")) == two


# --- the IMM code resolves, rather than being walked to -----------------------


def test_a_contract_is_addressed_by_its_code_rather_than_walked_to():
    """The IBOR-IMM family is navigable in both
    directions from a caller, not only from inside the crate.

    The walk needs a date to start from and a month pinned by hand; the code
    needs neither. Both land on the same day.
    """
    by_code = hlx.dates.imm_code_to_dates("MAR22")[0]
    walked = hlx.dates.next_imm_date(datetime.date(2022, 3, 1))

    assert by_code == walked == datetime.date(2022, 3, 16)


def test_the_code_and_the_date_are_inverse_across_the_shipped_window():
    """Over every code that exists, both cycles — not a sample.

    The crate asserts this inside its own module; this is the same property held
    across the binding, which is where a caller meets it.
    """
    months = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN",
              "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"]
    checked = 0
    for yy in range(100):
        for month in months:
            code = f"{month}{yy:02d}"
            for cycle in ("Quarterly", "Monthly"):
                try:
                    start, _ = hlx.dates.imm_code_to_dates(code, cycle)
                except ValueError:
                    continue  # the quarterly cycle admits four months only
                assert hlx.dates.imm_code_of(start) == code, f"{code} under {cycle}"
                checked += 1
    assert checked > 1000, f"the window collapsed to {checked} codes"


def test_a_code_outside_the_window_has_nothing_to_parse_back():
    """`imm_code_of` prints nothing outside 2000-2099, so the round trip is
    stated over exactly the codes that exist."""
    outside = hlx.dates.nth_weekday(3, "Wednesday", 2126, 3)
    assert hlx.dates.is_imm_date(outside)
    assert hlx.dates.imm_code_of(outside) is None


def test_the_resolved_period_agrees_with_the_engines_own_imm_machinery():
    """The reference period is reproduced, not merely returned.

    `imm_code_to_dates` has no internal caller to compare against, so the check
    is against the IMM predicate and rolls, which reach the same dates by
    different code.
    """
    start, end = hlx.dates.imm_code_to_dates("JUN27")

    assert start == datetime.date(2027, 6, 16)
    assert hlx.dates.is_imm_date(end) and hlx.dates.is_imm_date(start)
    # The end is the next quarterly IMM, so nothing lies between them.
    assert hlx.dates.next_imm_date(start + datetime.timedelta(days=1)) == end
    assert hlx.dates.prior_imm_date(end - datetime.timedelta(days=1)) == start
    # Monthly resolves one month on, quarterly three.
    assert hlx.dates.imm_code_to_dates("JUN27", "Monthly")[1] == hlx.dates.next_imm_date(
        start + datetime.timedelta(days=1), "Monthly"
    )


def test_the_period_is_the_futures_reference_period():
    """`MAR27` is the March 2027 contract's quarter, March IMM to June IMM, as a
    3M SOFR future's own reference period reads it."""
    assert hlx.dates.imm_code_to_dates("MAR27") == (datetime.date(2027, 3, 17), datetime.date(2027, 6, 16))
    template = hlx.templates.get("USD-SOFR-3M-FUT")
    assert tuple(template.reference_period(2027, 3)) == hlx.dates.imm_code_to_dates("MAR27")


# --- derivation: a new calendar from one in hand ------------------------------


def test_a_calendar_is_derived_from_one_in_hand():
    """The relative construction `from_holidays` cannot express.

    `from_holidays` takes a whole holiday set, so "GBLO plus one day" means
    enumerating a century of UK bank holidays. This takes the difference.
    """
    gblo = hlx.Calendar("GBLO")
    close = datetime.date(2026, 6, 2)
    open_ = datetime.date(2026, 8, 31)
    assert gblo.is_business_day(close), "fixture: the closing date starts open"
    assert not gblo.is_business_day(open_), "fixture: the opening date starts closed"

    derived = gblo.amended(closing=[close], opening=[open_])

    # Both halves of the delta land.
    assert not derived.is_business_day(close)
    assert derived.is_business_day(open_)
    # And the receiver is untouched — this derived, it did not amend.
    assert gblo.is_business_day(close)
    assert not gblo.is_business_day(open_)


def test_deriving_registers_nothing():
    """The guarantee the whole immutability rule exists for: nobody else moves."""
    before = hlx.Calendar("GBLO").holidays(
        datetime.date(2026, 1, 1), datetime.date(2026, 12, 31)
    )
    hlx.Calendar("GBLO").amended(closing=[datetime.date(2026, 6, 2)])
    after = hlx.Calendar("GBLO").holidays(
        datetime.date(2026, 1, 1), datetime.date(2026, 12, 31)
    )
    assert before == after


def test_a_derived_calendar_cannot_be_named_back():
    """It is reachable only as the value the caller holds, so it can never be a
    second calendar claiming a centre the registry already answers for."""
    derived = hlx.Calendar("GBLO").amended(closing=[datetime.date(2026, 6, 2)])
    name = derived.name()
    # It says what it is, and where it came from.
    assert "amended" in name
    assert "GBLO" in name
    with pytest.raises(ValueError):
        hlx.Calendar(name)


def test_a_date_cannot_be_both_closed_and_opened():
    """A refusal from the core, naming the date, rather than a silent choice."""
    clash = datetime.date(2026, 6, 2)
    with pytest.raises(ValueError) as excinfo:
        hlx.Calendar("GBLO").amended(closing=[clash], opening=[clash])
    assert "2026-06-02" in str(excinfo.value)


def test_an_empty_delta_is_permitted():
    """How "this calendar under a name of my own" is said. The classification is
    untouched; only the name moves."""
    gblo = hlx.Calendar("GBLO")
    same = gblo.amended()
    span = (datetime.date(2026, 1, 1), datetime.date(2026, 12, 31))
    assert same.holidays(*span) == gblo.holidays(*span)
    assert same.name() != gblo.name()


def test_a_derived_calendar_is_not_a_second_class_value():
    """It reaches the places a constructed one already does."""
    derived = hlx.Calendar("GBLO").amended(closing=[datetime.date(2026, 6, 2)])
    index = hlx.Index.ibor("MYIBOR", "GBP", "3M", "ACT/365.FIXED", derived, 0)
    assert index.fixing_calendar().is_business_day(datetime.date(2026, 6, 1))
    assert not index.fixing_calendar().is_business_day(datetime.date(2026, 6, 2))


# --- the holiday predicate means one thing ------------------------------------


def test_a_weekend_is_not_a_holiday():
    """`is_weekend` and `is_holiday` partition the closed days rather than
    overlapping, so a caller can tell one from the other.

    The answer does not depend on which expression built the calendar: a bare
    centre code and a comma-join both say a Saturday is not a holiday.
    """
    saturday = datetime.date(2026, 5, 30)
    calendar = hlx.Calendar("GBLO")
    assert calendar.is_weekend(saturday)
    assert not calendar.is_business_day(saturday)
    assert not calendar.is_holiday(saturday)


def test_the_expression_does_not_change_the_holiday_answer():
    """One reading, whichever impl is behind the handle. `WEEKDAYS` closes only
    weekends, so `GBLO,WEEKDAYS` carries exactly `GBLO`'s closures -- any difference
    would be the implementations disagreeing, not the data."""
    saturday = datetime.date(2026, 5, 30)
    christmas = datetime.date(2026, 12, 25)
    for calendar in (hlx.Calendar("GBLO"), hlx.Calendar("GBLO,WEEKDAYS")):
        assert not calendar.is_holiday(saturday), calendar.expression()
        assert calendar.is_holiday(christmas), calendar.expression()


def test_the_listing_and_the_predicate_select_the_same_dates():
    """`holidays` and `is_holiday` must not carry two notions of a holiday."""
    start, end = datetime.date(2026, 1, 1), datetime.date(2026, 12, 31)
    for expression in ("GBLO", "GBLO,WEEKDAYS", "GBLO,EUTA", "WEEKDAYS"):
        calendar = hlx.Calendar(expression)
        listed = set(calendar.holidays(start, end))
        by_predicate = set()
        day = start
        while day <= end:
            if calendar.is_holiday(day):
                by_predicate.add(day)
            day += datetime.timedelta(days=1)
        assert listed == by_predicate, expression


def test_a_derived_calendar_carries_the_same_reading():
    """The derivation rebuilds a calendar, so it must carry the one
    listed-only reading of `is_holiday`."""
    derived = hlx.Calendar("GBLO").amended(closing=[datetime.date(2026, 6, 2)])
    assert not derived.is_holiday(datetime.date(2026, 5, 30))
    assert derived.is_holiday(datetime.date(2026, 6, 2))


def test_the_settlement_lag_is_one_primitive():
    """`settle` is the advance-then-settle every value date routes through."""
    # Counted on EUTA and settled against USNY, T+2 business days from Mon
    # 2024-06-03 over a clean week is Wed 2024-06-05.
    euta, usny = hlx.Calendar("EUTA"), hlx.Calendar("USNY")
    assert euta.settle(datetime.date(2024, 6, 3), 2, settlement=usny) == datetime.date(2024, 6, 5)
    # Two calendar days from Thu 2024-06-06 land on Saturday and settle
    # forward to Monday 2024-06-10.
    weekdays = hlx.Calendar("WEEKDAYS")
    assert weekdays.settle(datetime.date(2024, 6, 6), 2, day_type="calendar", settlement=weekdays) == datetime.date(2024, 6, 10)
    # With no settlement calendar a business-day lag is the plain advance,
    # settled where it counts: the composition of the two exposed primitives.
    start = datetime.date(2026, 5, 27)
    composed = weekdays.adjust(weekdays.add_business_days(start, 3), "Following")
    assert weekdays.settle(start, 3) == composed
    # A zero lag is the adjustment alone, and a backward lag counts down.
    assert weekdays.settle(SATURDAY, 0) == weekdays.adjust(SATURDAY, "Following")
    assert weekdays.settle(datetime.date(2024, 6, 5), -2) == datetime.date(2024, 6, 3)
    with pytest.raises(ValueError) as excinfo:
        weekdays.settle(start, 2, day_type="weeks")
    assert "business" in str(excinfo.value) and "calendar" in str(excinfo.value)


# --- the end-of-month roll ----------------------------------------------------

# 2026-01-31 is a Saturday. A quarterly schedule from Fri 2025-10-31 crosses it.
EOM_EFFECTIVE = datetime.date(2025, 10, 31)
EOM_TERMINATION = datetime.date(2026, 7, 31)


@pytest.mark.parametrize(
    ("convention", "january"),
    [
        ("Following", datetime.date(2026, 2, 2)),
        ("ModFollowing", datetime.date(2026, 1, 30)),
        ("None", datetime.date(2026, 1, 31)),
    ],
)
def test_an_end_of_month_schedule_is_the_calendar_month_end_adjusted(convention, january):
    """With `end_of_month=True` the unadjusted boundary is the calendar month
    end and the convention then decides where a weekend goes: Following crosses
    into February, ModFollowing stays in January, `None` keeps the Saturday —
    the same three answers forward and backward."""
    calendar = hlx.Calendar("EUTA")
    for stub in ("ShortFinal", "ShortInitial"):
        generated = hlx.dates.schedule(
            EOM_EFFECTIVE, EOM_TERMINATION, "3M", calendar, convention, "None", stub, True
        )
        assert generated.dates() == [
            EOM_EFFECTIVE,
            january,
            datetime.date(2026, 4, 30),
            EOM_TERMINATION,
        ], f"{convention} {stub}"


def test_the_calendar_advance_keeps_the_end_end_rule():
    """The tenor advance under the same flag is the money-market end/end rule: a
    deposit from a month end matures on the last *business* day whatever the
    convention. It is a different rule from the schedule roll, and under
    Following on a weekend month end the two differ on purpose."""
    calendar = hlx.Calendar("EUTA")
    advanced = calendar.advance(EOM_EFFECTIVE, "3M", "Following", True)
    assert advanced == datetime.date(2026, 1, 30)
    boundary = hlx.dates.schedule(
        EOM_EFFECTIVE, EOM_TERMINATION, "3M", calendar, "Following", "None", "ShortFinal", True
    ).dates()[1]
    assert boundary == datetime.date(2026, 2, 2)


def test_a_two_date_icma_fraction_measures_its_own_period():
    """`ACT/ACT.ICMA` with no reference period takes the two dates as their
    own: a regular half year is a half, not the ISDA split's 181/365."""
    icma = hlx.dates.DayCountFraction("ACT/ACT.ICMA")
    assert icma.year_fraction(datetime.date(2026, 1, 15), datetime.date(2026, 7, 15)) == 0.5
    assert icma.year_fraction(datetime.date(2024, 2, 1), datetime.date(2025, 8, 1)) == 1.5
    isda = hlx.dates.DayCountFraction("ACT/ACT.ISDA")
    assert isda.year_fraction(datetime.date(2026, 1, 15), datetime.date(2026, 7, 15)) == 181 / 365


def test_a_tenor_is_a_value_a_caller_holds():
    """`dates.Period` is the core `Period`: it reads back what it is, compares
    by duration, orders where the order is decidable, adds within a unit
    family, and every tenor or frequency argument takes it beside its spelling."""
    P = hlx.dates.Period
    t = P("18M")
    assert (t.multiplier, t.unit, t.in_months(), t.in_days()) == (18, hlx.dates.PeriodUnit.Month, 18, None)
    assert P(3, "M") == P("3M") and str(P(3, "M")) == "3M" and repr(t) == 'Period("18M")'
    assert P("12M") == P("1Y") and hash(P("12M")) == hash(P("1Y"))
    assert P("14D").normalize() == P("2W") and str(P("14D").normalize()) == "2W"
    assert P("6M") + P("1Y") == P("18M") and P("1Y") - P("3M") == P("9M")
    assert P("6M") < P("1Y") <= P("12M") and P("2Y") > P("1W")
    with pytest.raises(ValueError, match="incompatible"):
        P("1M") + P("1W")
    with pytest.raises(ValueError) as raised:
        P("1M") < P("30D")
    assert "1M" in str(raised.value) and "30D" in str(raised.value)
    assert P("1M") != "1M"
    with pytest.raises(ValueError):
        P("3X")
    start = datetime.date(2026, 1, 31)
    assert hlx.dates.add_period(start, P("1M")) == hlx.dates.add_period(start, "1M")
    usny = hlx.Calendar("USNY")
    assert usny.advance(start, P("3M")) == usny.advance(start, "3M")
    by_period = hlx.dates.schedule(start, datetime.date(2028, 1, 31), P("6M"), usny)
    assert by_period.dates() == hlx.dates.schedule(start, datetime.date(2028, 1, 31), "6M", usny).dates()
    with pytest.raises(TypeError):
        hlx.dates.add_period(start, 3)


def test_a_curve_steps_on_the_feds_meetings_and_the_year_end():
    """The knot dates come from the core's schedules, a step curve carries
    their identity, and a book on it reports risk by meeting and turn."""
    reference = datetime.date(2026, 1, 1)
    meetings = hlx.dates.meeting_dates("FED", reference, datetime.date(2026, 12, 31))
    # The dates the decisions take effect: the business day after each FOMC
    # decision, where the overnight rate moves and a step curve knots.
    assert meetings[:2] == [datetime.date(2026, 1, 29), datetime.date(2026, 3, 19)]
    assert len(meetings) == 8
    turns = hlx.dates.turn_dates("YearEnd", reference, datetime.date(2026, 12, 31))
    assert turns == [datetime.date(2026, 12, 31)]
    assert hlx.dates.turn_dates("QuarterEnd", reference, datetime.date(2026, 12, 31))[0] == datetime.date(2026, 3, 31)
    knots = sorted([(d, "meeting:FED") for d in meetings] + [(d, "turn") for d in turns])
    dfs = [0.999 - 0.004 * i for i in range(len(knots))]
    curve = hlx.curves.DiscountCurve.step_forward(reference, knots, dfs)
    assert curve.knot_tags() == [tag for _, tag in knots]
    for (date, _), df in zip(knots, dfs):
        assert curve.discount(date) == pytest.approx(df, rel=1e-14)
    assert hlx.curves.DiscountCurve.flat(reference, 0.03).knot_tags() is None

    market = hlx.MarketContext(reference).with_discount("USD", curve).with_projection("USD-SOFR", curve)
    swap = hlx.products.vanilla_swap(
        "USD", datetime.date(2026, 2, 2), datetime.date(2026, 11, 2), fixed_rate=0.04, index="USD-SOFR", notional=1e6, side="receiver"
    )
    _, risk = risk_pair(hlx.Book().add("S", swap, 1.0), market)
    inputs = risk["input"]
    # A knot built by hand from a tagged date is named by that date, the
    # effective date `meeting_dates` returns; a helper-built ladder names its
    # knots by the decision instead.
    assert "projection(USD-SOFR) FED meeting 2026-03-19" in inputs, inputs
    assert not any("turn" in i for i in inputs), "the swap ends before the turn"

    with pytest.raises(ValueError, match="BOJ"):
        hlx.dates.meeting_dates("BOJ", reference, datetime.date(2026, 12, 31))
    with pytest.raises(ValueError, match="knot tag"):
        hlx.curves.DiscountCurve.step_forward(reference, [(datetime.date(2026, 6, 1), "pillar")], [0.99])


def test_input_that_would_overflow_the_date_arithmetic_is_refused():
    days = ["MONDAY", "TUESDAY", "WEDNESDAY", "THURSDAY", "FRIDAY", "SATURDAY", "SUNDAY"]
    with pytest.raises(ValueError, match="no business day"):
        hlx.Calendar.from_holidays("XNEVER", [], weekend=days)
    for spelling in ("99999999Y", "1000000Y", "201Y"):
        with pytest.raises(ValueError):
            hlx.dates.Period(spelling)
    sofr = hlx.templates.get("USD-SOFR-OIS")
    for lag in (2**30, -5):
        with pytest.raises(ValueError, match="lag"):
            sofr.with_payment_lag(lag)
        with pytest.raises(ValueError, match="lag"):
            sofr.with_float_payment_lag(lag)


def test_a_template_calendar_spells_itself_back():
    import datetime as dt

    days = [dt.date(2026, 10, 1) + dt.timedelta(days=i) for i in range(400)]
    for code in ("USD-SOFR-OIS", "KRW-USD-NDF", "KRW-CD-NDS"):
        cal = hlx.templates.get(code).calendar()
        assert cal.expression() == cal.name(), code
        again = hlx.Calendar(cal.expression())
        assert [again.is_business_day(d) for d in days] == [cal.is_business_day(d) for d in days], code
    joint = hlx.templates.get("KRW-USD-NDF").calendar().name()
    assert "," in joint and "USNY" in joint


def test_the_seeded_schedules_cover_2027_as_the_banks_published_it():
    import datetime as dt

    # The Fed's 26-27 October 2027 meeting is a strategy discussion with no
    # policy decision, so its 2027 has seven decisions, the last on 17 November.
    for bank, count, last in (
        ("FED", 7, dt.date(2027, 11, 18)),
        ("BOE", 8, dt.date(2027, 12, 16)),
        ("ECB", 8, dt.date(2027, 12, 22)),
    ):
        dates = hlx.dates.meeting_dates(bank, dt.date(2027, 1, 1), dt.date(2027, 12, 31))
        assert len(dates) == count, bank
        assert dates[-1] == last, bank


@pytest.mark.parametrize(
    "call",
    [
        lambda: hlx.products.credit_default_swap(
            datetime.date(2026, 5, 21), "ACME", "USD", "0Y", notional=1e7, coupon=0.01
        ),
        lambda: hlx.products.index_credit_default_swap(
            "CDX.NA.IG", datetime.date(2026, 5, 21), 45, "0Y", notional=1e7
        ),
        lambda: hlx.dates.cds_standard_maturity(datetime.date(2026, 5, 21), "2401M"),
        lambda: hlx.dates.next_imm_date(datetime.date(9999, 12, 31)),
        lambda: hlx.dates.next_cds_imm_date(datetime.date.max),
        lambda: hlx.dates.next_weekday(datetime.date.max, "MONDAY"),
        lambda: hlx.dates.cds_standard_maturity(datetime.date.max, "1Y"),
        lambda: hlx.dates.lagged_observation(datetime.date(2026, 5, 21), 2**32 - 1),
        lambda: hlx.dates.add_period(datetime.date(9900, 1, 1), "200Y"),
        lambda: hlx.dates.lagged_observation(datetime.date(2026, 5, 21), 30000),
        lambda: hlx.Calendar("USNY").settle(datetime.date(2026, 5, 21), 2**31 - 1),
    ],
)
def test_an_input_out_of_range_is_a_value_error_not_a_panic(call):
    """Each raises `ValueError`, never `PanicException`, which
    `except Exception` misses."""
    with pytest.raises(ValueError):
        call()




def test_a_business_day_tenor_is_the_business_day_step():
    """`"6B"` is six good business days, so the observed Independence Day
    holiday and the weekend push it past `"6D"`, which is calendar days
    adjusted."""
    new_york = hlx.Calendar("USNY")
    seed = datetime.date(2026, 7, 1)  # a Wednesday; Friday 3 July is the holiday
    assert new_york.advance(seed, "6b", "Following") == new_york.add_business_days(seed, 6)
    assert new_york.advance(seed, "6B", "Following") == datetime.date(2026, 7, 10)
    assert new_york.advance(seed, "-2B") == new_york.add_business_days(seed, -2)
    assert new_york.advance(seed, "6B", "Following", roll_convention="None") == new_york.add_business_days(seed, 6)
    # Six calendar days is Tuesday 7 July, a business day.
    assert new_york.advance(seed, "6D", "Following") == datetime.date(2026, 7, 7)
    with pytest.raises(ValueError):
        new_york.advance(seed, "xB")


def test_the_shipped_calendars_are_listed_with_name_and_weekend():
    """Every shipped code, its name and weekend, as
    records; an ingested code is not a shipped one."""
    rows = hlx.dates.registered_calendars()
    assert rows.columns == ["code", "name", "weekend"]
    codes = list(rows["code"])
    assert codes == sorted(codes) and "BRSP" in codes and len(codes) > 70
    by_code = dict(zip(rows["code"], rows["weekend"]))
    assert by_code["EGCA"] == "Friday, Saturday"
    assert by_code["USNY"] == "Saturday, Sunday"
    names = dict(zip(rows["code"], rows["name"]))
    assert "Sao Paulo" in names["BRSP"]
    assert not any(code in codes for code in hlx.dates.ingested_calendars())
    for code in codes:
        hlx.Calendar(code)


def test_civil_calendar_endpoints_and_clamping():
    day = datetime.date
    assert hlx.dates.last_day_of_month(day(9999, 12, 1)) == day.max
    assert hlx.dates.add_period("2024-03-31", "-1M") == day(2024, 2, 29)
    assert hlx.dates.add_period(day(2024, 2, 29), "1Y") == day(2025, 2, 28)
    assert hlx.dates.next_cds_imm_date(day(9999, 12, 19)) == day(9999, 12, 20)
    with pytest.raises(ValueError):
        hlx.dates.add_period(day.min, "-1D")
