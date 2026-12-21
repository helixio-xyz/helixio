"""The date substrate: schedules, rolls, tenors, IMM dates, and the
convention vocabularies a dated term is written in.

Each vocabulary is a class whose members spell the core's values —
``BusinessDayConvention``, ``DayCountFraction``, ``Frequency``,
``RollConvention``, ``DateGenerationRule``, ``DayOfWeek``, ``ImmCycle`` and
``JointCalendarRule`` — and every parameter that takes one
takes the member or its string. ``members()`` lists a class in the core's
order and ``parse(spelling)`` builds a member from any string the parser
takes, or raises listing the accepted spellings.

Re-exports from the native extension and defines nothing: a behaviour defined
here would be a behaviour with no Rust twin.
"""

from helixio._core import (
    BusinessDayConvention,
    DateGenerationRule,
    DayCountFraction,
    DayOfWeek,
    DayType,
    Frequency,
    ImmCycle,
    JointCalendarRule,
    CentralBank,
    MeetingSchedule,
    Period,
    RollConvention,
    Schedule,
    add_period,
    cds_standard_maturity,
    imm_code_of,
    imm_code_to_dates,
    imm_date,
    is_imm_date,
    lagged_observation,
    last_day_of_month,
    meeting_dates,
    next_cds_imm_date,
    next_imm_date,
    next_weekday,
    parse_forward_tenor,
    nth_weekday,
    prior_cds_imm_date,
    prior_imm_date,
    roll,
    schedule,
    turn_dates,
    CalendarSpec,
    ingest_calendars,
    ingested_calendars,
    registered_calendars,
    StubPeriodType,
    TurnPeriod,
    PeriodUnit,
)

__all__ = [
    "BusinessDayConvention",
    "DateGenerationRule",
    "DayCountFraction",
    "DayOfWeek",
    "DayType",
    "Frequency",
    "ImmCycle",
    "JointCalendarRule",
    "CentralBank",
    "MeetingSchedule",
    "Period",
    "RollConvention",
    "Schedule",
    "add_period",
    "cds_standard_maturity",
    "imm_code_of",
    "imm_code_to_dates",
    "imm_date",
    "is_imm_date",
    "lagged_observation",
    "last_day_of_month",
    "meeting_dates",
    "next_cds_imm_date",
    "next_imm_date",
    "next_weekday",
    "parse_forward_tenor",
    "nth_weekday",
    "prior_cds_imm_date",
    "prior_imm_date",
    "roll",
    "schedule",
    "turn_dates",
    "CalendarSpec",
    "ingest_calendars",
    "ingested_calendars",
    "registered_calendars",
    "StubPeriodType",
    "TurnPeriod",
    "PeriodUnit",
]
