//! Day counts: one coupon period under twelve conventions, rebuilt by hand, in
//! eight steps — the Rust twin of `examples/python/foundations/day_counts.py`,
//! step for step on the same verbs.
//!
//! What it is: a day count turns an accrual period into a year fraction, and
//! the coupon is notional x rate x that fraction. Every fixed leg, floating
//! leg, deposit and bond names its day count, and the same two dates give a
//! different fraction (so a different cash amount) under each one.
//!
//! Convention: the original twelve conventions, by the codes trade
//! confirmations use: ACT/360 (money markets, SOFR and €STR legs),
//! ACT/365.FIXED (sterling and many curve times), NL/365 (actual days less any
//! 29 February), the 30/360 family (USD and EUR fixed legs and corporate
//! bonds, which treat each month as thirty days and differ only in how they
//! treat the 31st and February), ACT/ACT.ISDA (split at each year end),
//! ACT/ACT.ICMA (government bonds, measured against the regular coupon
//! period), ACT/ACT.AFB (the French variant), BUS/252 (Brazil, business days
//! over 252) and 1/1 (one whole period). Most need only the two dates; ICMA
//! needs the coupon schedule and BUS/252 a calendar.
//!
//! What it shows:
//!   1. one period, twelve conventions, beside its fraction worked out by hand;
//!   2. the 30/360 family differs only at month ends;
//!   3. across a leap day: ISDA splits the years, NL/365 drops 29 February;
//!   4. ACT/ACT.ICMA needs the coupon period, and so does the US February rule;
//!   5. BUS/252 counts business days on a calendar;
//!   6. a day count is named by its code, and a wrong code is refused;
//!   7. what the choice is worth on one coupon.
//!   8. inclusive counts, synthetic months, date recovery and Canadian references.
//!
//! Market: no prices; dates around the `MARKET_DATE` close from the shared
//! market in `src/lib.rs`. The bond and coupon terms are made up for
//! illustration.
//!
//! Run:  cargo run -p helixio-examples --example foundations-day_counts

#![allow(
    clippy::cast_precision_loss,
    reason = "day and business-day counts here are a few hundred at most"
)]

use helixrs::Result;
use jiff::civil::{Date, date};
use std::collections::HashMap;
use std::sync::Arc;

use helixio_examples::MARKET_DATE;
use helixrs::{
    Calendar, DayCountFraction, Frequency, Period, PeriodContext, add_period, calendar,
    last_day_of_month,
};

type Fractions = HashMap<&'static str, f64>;

/// The 30/360 family: every month thirty days, then each rule's day fix.
fn thirty_360(start: Date, end: Date, rule: &str) -> f64 {
    let (mut d1, mut d2) = (i64::from(start.day()), i64::from(end.day()));
    match rule {
        // bond basis: the 31st is the 30th, the end only if the start was
        "30/360" => {
            d1 = d1.min(30);
            if d2 == 31 && d1 == 30 {
                d2 = 30;
            }
        }
        // Eurobond basis: every 31st is the 30th
        "30E/360" => (d1, d2) = (d1.min(30), d2.min(30)),
        // 30E/360.ISDA: every month end, February's included, is the 30th
        _ => {
            if start == last_day_of_month(start) {
                d1 = 30;
            }
            if end == last_day_of_month(end) {
                d2 = 30;
            }
        }
    }
    let years = i64::from(end.year() - start.year());
    let months = i64::from(end.month()) - i64::from(start.month());
    (360 * years + 30 * months + (d2 - d1)) as f64 / 360.0
}

fn days(start: Date, end: Date) -> f64 {
    f64::from((end - start).get_days())
}

/// Actual days, each divided by the length of the year it falls in.
fn act_act_isda(start: Date, end: Date) -> f64 {
    let year_length = |year: i16| days(date(year, 1, 1), date(year + 1, 1, 1));
    let (mut total, mut day) = (0.0, start);
    while day.year() < end.year() {
        let year_end = date(day.year() + 1, 1, 1);
        total += days(day, year_end) / year_length(day.year());
        day = year_end;
    }
    total + days(day, end) / year_length(end.year())
}

fn scheduled(period_end: Date, schedule_end: Date, end_of_month: bool) -> PeriodContext {
    PeriodContext::Scheduled {
        period_end,
        frequency: Frequency::SemiAnnual,
        schedule_end,
        end_of_month,
        reference_days: None,
    }
}

const MEMBERS: [DayCountFraction; 12] = [
    DayCountFraction::Act360,
    DayCountFraction::Act365Fixed,
    DayCountFraction::Nl365,
    DayCountFraction::Thirty360,
    DayCountFraction::Thirty360Us,
    DayCountFraction::ThirtyE360,
    DayCountFraction::ThirtyE360Isda,
    DayCountFraction::ActActIsda,
    DayCountFraction::ActActIcma,
    DayCountFraction::ActActAfb,
    DayCountFraction::Bus252,
    DayCountFraction::OnePerPeriod,
];

// --- 1. One period, twelve conventions ------------------------------------------------
// A semiannual coupon accruing from Monday 31 August 2026 to Sunday 28
// February 2027: 181 actual days, one month end at each side, no leap day. The
// fraction worked out by hand from each convention's definition sits beside
// the library's. All but 1/1 sit near one half, a few days' accrual apart.
fn every_convention(start: Date, end: Date, brazil: &Arc<dyn Calendar>) -> Result<Fractions> {
    assert!(
        start < MARKET_DATE && MARKET_DATE < end,
        "a coupon period the close sits in"
    );
    let actual = days(start, end);
    let by_hand: Fractions = HashMap::from([
        ("ACT/360", actual / 360.0),
        ("ACT/365.FIXED", actual / 365.0),
        ("NL/365", actual / 365.0), // no 29 February to drop in this period
        ("30/360", thirty_360(start, end, "30/360")),
        ("30U/360", thirty_360(start, end, "30/360")), // from two dates alone, no February rule
        ("30E/360", thirty_360(start, end, "30E/360")),
        ("30E/360.ISDA", thirty_360(start, end, "30E/360.ISDA")),
        ("ACT/ACT.ISDA", act_act_isda(start, end)),
        ("ACT/ACT.ICMA", (12.0 * actual / 365.0).round() / 12.0), // two dates alone: whole months over twelve
        ("ACT/ACT.AFB", actual / 365.0), // under a year, no 29 February: actual over 365
        (
            "BUS/252",
            brazil.business_days_between(start, end) as f64 / 252.0,
        ), // Brazil's national calendar
        ("1/1", 1.0),
    ]);
    println!("{start} to {end}: {actual} actual days");
    println!("{:<14} {:>12} {:>12}", "code", "library", "by hand");
    let mut fractions = Fractions::new();
    for member in MEMBERS {
        let fraction = member.year_fraction(start, end);
        let hand = by_hand[member.code()];
        println!("{:<14} {fraction:>12.10} {hand:>12.10}", member.code());
        assert!((fraction - hand).abs() < 1e-15, "{}", member.code());
        let parsed: DayCountFraction = member.code().parse()?;
        assert_eq!(fraction, parsed.year_fraction(start, end));
        fractions.insert(member.code(), fraction);
    }
    Ok(fractions)
}

// --- 2. The 30/360 family at month ends ----------------------------------------------
// The three 30/360 rules agree mid-month and part ways only at the 31st and
// at the end of February, which is why a confirmation names the exact one.
// Read in thirty-day units: a 31st that becomes the 30th loses a day.
fn thirty_family() -> Result<()> {
    println!(
        "\n{:<11} {:<11} {:>7} {:>8} {:>9}",
        "start", "end", "30/360", "30E/360", "30E.ISDA"
    );
    let rules = ["30/360", "30E/360", "30E/360.ISDA"];
    for (start, end) in [
        (date(2026, 11, 15), date(2027, 5, 15)),
        (date(2026, 11, 30), date(2027, 3, 31)),
        (date(2026, 12, 31), date(2027, 2, 28)),
        (date(2027, 2, 28), date(2027, 8, 31)),
    ] {
        let mut counted = [0.0; 3];
        for (slot, rule) in counted.iter_mut().zip(rules) {
            *slot = 360.0 * rule.parse::<DayCountFraction>()?.year_fraction(start, end);
            assert!((*slot - 360.0 * thirty_360(start, end, rule)).abs() < 1e-9);
        }
        println!(
            "{:<11} {:<11} {:>7.0} {:>8.0} {:>9.0}",
            start.to_string(),
            end.to_string(),
            counted[0],
            counted[1],
            counted[2]
        );
        if start.day() == 15 {
            assert!(
                counted[0] == counted[1] && counted[1] == counted[2],
                "mid-month the rules agree"
            );
        }
    }
    Ok(())
}

// --- 3. Across a leap day -----------------------------------------------------------------
// 15 December 2027 to 15 June 2028 spans 29 February 2028. ACT/ACT.ISDA
// divides the 2027 days by 365 and the 2028 days by 366; ACT/365.FIXED divides
// every day by 365; NL/365 does not count 29 February at all; ACT/ACT.AFB
// divides by 366 because the period contains a 29 February.
fn leap_day() {
    let (leap_start, leap_end) = (date(2027, 12, 15), date(2028, 6, 15));
    let in_2027 = days(leap_start, date(2028, 1, 1));
    let in_2028 = days(date(2028, 1, 1), leap_end);
    let isda = DayCountFraction::ActActIsda.year_fraction(leap_start, leap_end);
    let fixed = DayCountFraction::Act365Fixed.year_fraction(leap_start, leap_end);
    let no_leap = DayCountFraction::Nl365.year_fraction(leap_start, leap_end);
    let afb = DayCountFraction::ActActAfb.year_fraction(leap_start, leap_end);
    println!("\n{leap_start} to {leap_end}: {in_2027} days in 2027, {in_2028} in 2028");
    println!(
        "ACT/ACT.ISDA {isda:.10}  ACT/365.FIXED {fixed:.10}  NL/365 {no_leap:.10}  ACT/ACT.AFB {afb:.10}"
    );
    assert!((isda - (in_2027 / 365.0 + in_2028 / 366.0)).abs() < 1e-15);
    assert!(no_leap == (in_2027 + in_2028 - 1.0) / 365.0 && no_leap < fixed);
    assert_eq!(
        DayCountFraction::ActActIsda.year_fraction(leap_end, leap_start),
        -isda
    );
    assert_eq!(
        DayCountFraction::ActActAfb.year_fraction(leap_end, leap_start),
        -afb
    );
    assert_eq!(afb, (in_2027 + in_2028) / 366.0);
}

// --- 4. Conventions that need the coupon schedule ------------------------------------------
// A government-style bond (made-up terms) issued Thursday 5 November 2026,
// paying semiannually on 15 February and 15 August to 2031. Its short first
// coupon runs from issue to 15 February 2027. ACT/ACT.ICMA measures it against
// the regular period it belongs to, 15 August 2026 to 15 February 2027: actual
// days over (frequency x days in that period). A regular period is exactly one
// half. From two dates alone the convention cannot see the schedule and reads
// whole months, which is not the accrual.
// 30U/360 has the same need: its February rule (the last day of February is
// the 30th) applies only in a schedule that rolls on month end.
fn needs_the_schedule() -> Result<()> {
    let (issue, first_coupon, maturity) = (date(2026, 11, 5), date(2027, 2, 15), date(2031, 8, 15));
    let icma = DayCountFraction::ActActIcma;
    let short_first = icma.year_fraction_with_context(
        issue,
        first_coupon,
        scheduled(first_coupon, maturity, false),
    );
    let second = date(2027, 8, 15);
    let regular =
        icma.year_fraction_with_context(first_coupon, second, scheduled(second, maturity, false));
    let notional_start = add_period(first_coupon, "-6M".parse::<Period>()?);
    let alone = icma.year_fraction(issue, first_coupon);
    println!(
        "\nshort first coupon {short_first:.10} (reference period {notional_start} to {first_coupon})"
    );
    println!("regular coupon     {regular:.10};  two dates alone {alone:.10}");
    assert_eq!(
        short_first,
        days(issue, first_coupon) / (2.0 * days(notional_start, first_coupon))
    );
    assert!(regular == 0.5 && alone != short_first);
    let (feb_end, aug_end) = (date(2027, 2, 28), date(2027, 8, 31));
    let us = DayCountFraction::Thirty360Us;
    let us_alone = us.year_fraction(feb_end, aug_end);
    let us_month_end = us.year_fraction_with_context(
        feb_end,
        aug_end,
        scheduled(aug_end, date(2031, 8, 31), true),
    );
    println!(
        "30U/360 {feb_end} to {aug_end}: two dates alone {us_alone:.10}, month-end schedule {us_month_end:.10}"
    );
    assert!(us_alone == thirty_360(feb_end, aug_end, "30/360") && us_month_end == 0.5);
    Ok(())
}

// --- 5. BUS/252 counts on a calendar --------------------------------------------------------
// Brazil's convention: business days in the period over 252. From two dates
// alone it counts the national calendar (BRBD); given a calendar it counts that
// one, so a city's extra closures (São Paulo, BRSP, closes on 24 and 31
// December too) can only make it smaller. Every other convention ignores the
// calendar it is handed.
fn business_days(
    brazil: &Arc<dyn Calendar>,
    fractions: &Fractions,
    start: Date,
    end: Date,
) -> Result<()> {
    let (ye_start, ye_end) = (date(2026, 12, 1), date(2027, 2, 1));
    let sao_paulo = calendar("BRSP")?;
    let national = DayCountFraction::Bus252.year_fraction(ye_start, ye_end);
    let city =
        DayCountFraction::Bus252.year_fraction_with_calendar(ye_start, ye_end, sao_paulo.as_ref());
    println!("\nBUS/252 {ye_start} to {ye_end}: BRBD {national:.10}, BRSP {city:.10}");
    assert_eq!(
        national,
        brazil.business_days_between(ye_start, ye_end) as f64 / 252.0
    );
    assert!(
        city == sao_paulo.business_days_between(ye_start, ye_end) as f64 / 252.0
            && city <= national
    );
    assert_eq!(
        DayCountFraction::Act360.year_fraction_with_calendar(start, end, sao_paulo.as_ref()),
        fractions["ACT/360"]
    );
    Ok(())
}

// --- 6. Naming a day count ------------------------------------------------------------------
// Every slot that takes a day count takes the typed member or its code. A code
// is matched ignoring case, and a spelling that is no code is refused with the
// list of codes that are: "ACT/365" is ambiguous (fixed or actual?) and is
// not accepted for ACT/365.FIXED. A member is not equal to its string;
// compare codes.
fn naming() -> Result<()> {
    let folded: DayCountFraction = "act/360".parse()?;
    println!("\n'act/360' -> {}", folded.code());
    match "ACT/365".parse::<DayCountFraction>() {
        Err(refused) => {
            println!("'ACT/365' -> refused: {refused}");
            assert!(refused.to_string().contains("ACT/365.FIXED"));
        }
        Ok(_) => panic!("an ambiguous code must be refused"),
    }
    assert!(folded == DayCountFraction::Act360 && DayCountFraction::Act360.code() == "ACT/360");
    Ok(())
}

// --- 7. What the choice is worth on one coupon ----------------------------------------------
// A 50 million USD coupon at 3.80% (made-up terms) over the step 1 period.
// The cash is notional x rate x fraction, so the conventions rank exactly as
// their fractions do; ACT/360 pays most because it counts actual days over a
// short year.
fn one_coupon(fractions: &Fractions, actual: f64) {
    let (notional, rate) = (50e6, 0.038);
    let coupons: Vec<(&str, f64)> = ["ACT/360", "ACT/365.FIXED", "30/360", "30E/360.ISDA"]
        .into_iter()
        .map(|code| (code, notional * rate * fractions[code]))
        .collect();
    println!();
    for (code, amount) in &coupons {
        println!("{code:<14} {amount:>14.2}");
    }
    let richest = coupons
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|c| c.0);
    assert_eq!(richest, Some("ACT/360"));
    let gap = coupons[0].1 - coupons[1].1;
    assert!(
        (gap - notional * rate * actual * (1.0 / 360.0 - 1.0 / 365.0)).abs() < 1e-6,
        "the gap is the denominators' gap"
    );
}

fn main() -> Result<()> {
    let (start, end) = (date(2026, 8, 31), date(2027, 2, 28));
    let brazil = calendar("BRBD")?;
    let fractions = every_convention(start, end, &brazil)?;
    thirty_family()?;
    leap_day();
    needs_the_schedule()?;
    business_days(&brazil, &fractions, start, end)?;
    naming()?;
    one_coupon(&fractions, days(start, end));
    // --- 8. Counts, date recovery and Canadian references ---------------------------------------
    // NASD uses bond basis. Only scheduled US month ends apply the February adjustment.
    // Italian treats 28 and 29 February as 30. Simple uses whole months at month end.
    let (left, right) = (date(2031, 2, 28), date(2031, 3, 31));
    for code in [
        "ACT/364",
        "ACT/365.25",
        "ACT/366",
        "ACT/360.INC",
        "ACT/365.25.INC",
        "ACT/366.INC",
        "30/360.ITALIAN",
        "30/365",
        "SIMPLE",
        "NASD",
        "1/1.INCLUSIVE",
    ] {
        let basis = code.parse::<DayCountFraction>()?;
        println!(
            "{code} {} {:.10}",
            basis.days_between(left, right),
            basis.year_fraction(left, right)
        );
    }
    assert_eq!(
        DayCountFraction::Act364.year_fraction_to_date(left, 31.0 / 364.0)?,
        right
    );
    // Canadian accrual needs the regular coupon reference even for a short first coupon.
    let canadian = DayCountFraction::canadian_year_fraction(
        left,
        right,
        Some(date(2031, 1, 1)),
        Some(date(2031, 7, 1)),
    )?;
    println!("ACT/365.CANADIAN {canadian:.10}");
    Ok(())
}
