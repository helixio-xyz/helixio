//! Business-day calendars around the 2 November 2026 close, in eight steps —
//! the Rust twin of `examples/python/foundations/calendars.py`, step for step
//! on the same verbs.
//!
//! What it is: every date a trade carries (spot, a coupon payment, a fixing, a
//! value date) is first worked out in calendar days and then moved onto a day
//! the market is open. A calendar is the one question "is this day a business
//! day here?" answered from published holiday lists; everything else (rolling,
//! stepping, counting, joining two centres) is arithmetic on top of it.
//!
//! Convention: calendars are named by business-centre codes, the way trade
//! confirmations name them: USNY is New York, GBLO is London. A comma joins
//! centres, and a joined calendar is open only when every centre in it is
//! open. A business-day convention (Following, Modified Following, ...) says
//! which open day replaces a closed one. A settlement lag is counted on one
//! centre and must land on a day cash can move in the settlement centre.
//!
//! What it shows:
//!   1. one centre's closure is another centre's working day;
//!   2. each business-day convention is a rule for picking between the open
//!      days either side of a closed one;
//!   3. stepping T+2 business days is not advancing two calendar days and rolling;
//!   4. a business-day count is half-open, so adjacent intervals add up;
//!   5. two centres join under either rule, and inclusion-exclusion holds;
//!   6. a value date is counted on one centre and settled on two;
//!   7. the business month end, and the end-of-month rule when advancing;
//!   8. a calendar of your own: amend a shipped one, build one, ingest one.
//!
//! Market: no prices; this example reads the shipped holiday data only, over
//! the weeks after the `MARKET_DATE` close (US Thanksgiving, the London Boxing
//! Day substitute, the 2027 year) from the shared market in `src/lib.rs`.
//!
//! Run:  cargo run -p helixio-examples --example foundations-calendars

use helixrs::Result;
use jiff::civil::{Date, Weekday, date};
use std::collections::HashSet;
use std::sync::Arc;

use helixio_examples::MARKET_DATE;
use helixrs::{
    BusinessDayConvention, Calendar, CalendarSpec, DataCalendar, DayType, JointCalendar,
    JointCalendarRule, Period, SettlementLag, add_period, amended, calendar, ingest_calendars,
    ingested_calendars, last_day_of_month,
};

type Cal = Arc<dyn Calendar>;

fn state(calendar: &dyn Calendar, day: Date) -> &'static str {
    if calendar.is_business_day(day) {
        "open"
    } else if calendar.is_holiday(day) {
        "holiday"
    } else {
        "weekend"
    }
}

/// Python's `Calendar.settle`: a business-day lag on `business`, settled on a
/// day good on both centres.
fn settle(business: &Cal, from: Date, n: i32, settlement: &Cal) -> Date {
    SettlementLag::with_settlement(
        n,
        DayType::Business,
        business.clone(),
        settlement.clone(),
        BusinessDayConvention::Following,
    )
    .apply(from)
}

/// Python's `Calendar.from_holidays`: Rust builds the `DataCalendar` directly
/// from a holiday set and a weekend mask indexed from Monday.
fn from_holidays(name: &'static str, holidays: &[Date], weekend: &[Weekday]) -> DataCalendar {
    let mut weekmask = [false; 7];
    for day in weekend {
        weekmask[usize::from(day.to_monday_zero_offset().unsigned_abs())] = true;
    }
    DataCalendar::new(
        name,
        holidays.iter().copied().collect::<HashSet<_>>(),
        weekmask,
    )
}

struct Year {
    start: Date,
    end: Date,
}

// --- 1. One centre's closure is another's working day ----------------------------
// Thursday 26 November 2026 is Thanksgiving: New York is shut, London works.
// Monday 28 December is the London substitute for Boxing Day (26 December falls
// on a Saturday), and New York works. A calendar answers for its own market
// only, which is why a USD/GBP trade has to name both. A weekend and a listed
// holiday are different reasons to be closed, and the two never overlap.
fn centres(new_york: &Cal, london: &Cal) {
    let (thanksgiving, boxing_substitute, saturday) =
        (date(2026, 11, 26), date(2026, 12, 28), date(2026, 11, 28));
    let close = MARKET_DATE;
    assert!(new_york.is_business_day(close) && london.is_business_day(close));
    println!("{:<12} {:<4} {:<8} {:<8}", "date", "day", "USNY", "GBLO");
    for day in [close, thanksgiving, saturday, boxing_substitute] {
        println!(
            "{:<12} {}  {:<8} {:<8}",
            day.to_string(),
            day.strftime("%a"),
            state(new_york.as_ref(), day),
            state(london.as_ref(), day)
        );
    }
    assert!(new_york.is_holiday(thanksgiving) && london.is_business_day(thanksgiving));
    assert!(london.is_holiday(boxing_substitute) && new_york.is_business_day(boxing_substitute));
    assert!(new_york.is_weekend(saturday) && !new_york.is_holiday(saturday));
}

// --- 2. Rolling a closed day -----------------------------------------------------
// Sunday 31 January 2027. The open days either side are Friday 29 January and
// Monday 1 February, and each convention is a rule for choosing between them.
// Following takes the next open day; Modified Following does too unless that
// crosses into the next month, when it goes back instead (the swap-market
// default, so a month-end coupon never slips into the following month);
// Preceding and Modified Preceding mirror them; Nearest takes the closer;
// Unadjusted keeps the date as it stands (bond coupons often accrue this way).
fn rolling(new_york: &Cal) -> Result<()> {
    let sunday = date(2027, 1, 31);
    let (after, before) = (
        new_york.next_business_day(sunday),
        new_york.previous_business_day(sunday),
    );
    let expected = [
        (BusinessDayConvention::Following, after),
        (
            BusinessDayConvention::ModifiedFollowing,
            if after.month() == sunday.month() {
                after
            } else {
                before
            },
        ),
        (BusinessDayConvention::Preceding, before),
        (
            BusinessDayConvention::ModifiedPreceding,
            if before.month() == sunday.month() {
                before
            } else {
                after
            },
        ),
        (
            BusinessDayConvention::Nearest,
            if (after - sunday).get_days() <= (sunday - before).get_days() {
                after
            } else {
                before
            },
        ),
        (BusinessDayConvention::Unadjusted, sunday),
    ];
    println!("\nrolling {sunday} ({}) on USNY:", sunday.strftime("%a"));
    for (convention, want) in expected {
        let adjusted = new_york.adjust(sunday, convention);
        println!(
            "  {:<14} {adjusted} ({})",
            convention.code(),
            adjusted.strftime("%a")
        );
        assert_eq!(adjusted, want, "each convention is its definition");
        let parsed: BusinessDayConvention = convention.code().parse()?;
        assert_eq!(
            new_york.adjust(sunday, parsed),
            adjusted,
            "the code names the same rule"
        );
    }
    Ok(())
}

// --- 3. Stepping is not advancing --------------------------------------------------
// Wednesday 25 November 2026, the day before Thanksgiving. A T+2 spot lag
// steps two open days: Friday 27th is the first, Monday 30th the second. A
// "2D" tenor instead adds two calendar days (Friday 27th) and rolls once, which
// here needs no roll. Spot lags are business-day steps; tenors are calendar
// arithmetic followed by one adjustment. Confusing the two moves a value date.
fn stepping(new_york: &Cal) {
    let wednesday = date(2026, 11, 25);
    let stepped = new_york.add_business_days(wednesday, 2);
    let advanced = new_york.advance(
        wednesday,
        "2D".parse::<Period>().expect("a tenor"),
        BusinessDayConvention::Following,
        false,
    );
    println!(
        "\n{wednesday} T+2 business days  {stepped} ({})",
        stepped.strftime("%a")
    );
    println!(
        "{wednesday} + 2D, Following   {advanced} ({})",
        advanced.strftime("%a")
    );
    assert_eq!(new_york.business_days_between(wednesday, stepped), 2);
    assert_eq!(
        advanced,
        new_york.adjust(
            wednesday + jiff::Span::new().days(2),
            BusinessDayConvention::Following
        )
    );
    assert!(advanced < stepped);
    assert_eq!(
        new_york.add_business_days(stepped, -2),
        wednesday,
        "a backward step undoes a forward one"
    );
}

// --- 4. Counting business days ------------------------------------------------------
// The count is half-open: it counts the start when open and never the end, so
// January-June plus July-December is the whole year with nothing counted twice.
// This is the count a BUS/252 accrual and a business-day-weighted average use.
// Every weekday that is not a business day is a listed holiday.
fn counting(new_york: &Cal, year: &Year) -> i64 {
    let mid_year = date(2027, 7, 1);
    let ny_days = new_york.business_days_between(year.start, year.end);
    let first_half = new_york.business_days_between(year.start, mid_year);
    let second_half = new_york.business_days_between(mid_year, year.end);
    let holidays = new_york.holidays(year.start, year.end - jiff::Span::new().days(1), false);
    let weekdays = year
        .start
        .series(jiff::Span::new().days(1))
        .take_while(|day| *day < year.end)
        .filter(|day| day.weekday().to_monday_zero_offset() < 5)
        .count();
    println!(
        "\nUSNY 2027: {ny_days} business days = {first_half} + {second_half}; {} holidays:",
        holidays.len()
    );
    let listed: Vec<String> = holidays
        .iter()
        .map(|h| h.strftime("%d %b").to_string())
        .collect();
    println!("  {}", listed.join(", "));
    assert_eq!(first_half + second_half, ny_days);
    let listed_count = i64::try_from(
        new_york
            .business_days(year.start, year.end - jiff::Span::new().days(1))
            .len(),
    )
    .expect("a count of days");
    assert_eq!(listed_count, ny_days);
    assert_eq!(
        new_york.business_days_between(year.end, year.start),
        0,
        "an empty interval counts nothing"
    );
    assert_eq!(
        i64::try_from(holidays.len()).expect("a count of days"),
        i64::try_from(weekdays).expect("a count of days") - ny_days
    );
    assert!(
        holidays
            .iter()
            .all(|h| h.weekday().to_monday_zero_offset() < 5 && new_york.is_holiday(*h))
    );
    ny_days
}

// --- 5. Joining two centres ---------------------------------------------------------
// A trade that pays in New York and fixes in London needs both open. The
// expression "USNY,GBLO" joins holidays: closed when either centre is closed.
// The other rule, joining business days, is open when either is open (used for
// a "notify in either centre" clause). Days open in both plus days open in
// either count each centre's open days exactly once: inclusion-exclusion.
fn joining(new_york: &Cal, london: &Cal, year: &Year, ny_days: i64) -> Result<()> {
    let both = calendar("USNY,GBLO")?;
    let members: Vec<Cal> = vec![new_york.clone(), london.clone()];
    let either = JointCalendar::new(members.clone(), JointCalendarRule::JoinBusinessDays);
    let union = JointCalendar::new(members, JointCalendarRule::JoinHolidays);
    let ldn_days = london.business_days_between(year.start, year.end);
    let both_days = both.business_days_between(year.start, year.end);
    let either_days = either.business_days_between(year.start, year.end);
    println!(
        "\n2027 open days: USNY {ny_days}, GBLO {ldn_days}, both {both_days}, either {either_days}"
    );
    assert_eq!(
        union.business_days_between(year.start, year.end),
        both_days,
        "the comma is the join-holidays rule"
    );
    assert_eq!(both_days + either_days, ny_days + ldn_days);
    assert!(both_days <= ny_days.min(ldn_days) && ny_days.max(ldn_days) <= either_days);
    let thanksgiving = date(2026, 11, 26);
    assert!(!both.is_business_day(thanksgiving) && either.is_business_day(thanksgiving));
    Ok(())
}

// --- 6. A value date on two axes ------------------------------------------------------
// Settlement has two calendars. A GBP/USD trade on Tuesday 24 November counts
// its T+2 on London (Thursday 26th), but dollars cannot move on Thanksgiving,
// so the value date rolls to the next day both centres are open.
fn value_date(new_york: &Cal, london: &Cal) {
    let tuesday = date(2026, 11, 24);
    let on_london = london.add_business_days(tuesday, 2);
    let value_date = settle(london, tuesday, 2, new_york);
    let mut rolled = on_london;
    while !(london.is_business_day(rolled) && new_york.is_business_day(rolled)) {
        rolled += jiff::Span::new().days(1);
    }
    println!("\ntrade {tuesday}: T+2 on GBLO {on_london}, value date settling USD {value_date}");
    assert!(value_date == rolled && value_date > on_london);
}

// --- 7. The business month end ------------------------------------------------------------
// January 2027 ends on a Sunday, so the business month end is Friday 29th.
// Swaps rolling on month end keep to month ends: advancing one month with the
// end-of-month flag lands on February's business month end. Without the flag
// the day of the month is kept, clamped and then rolled.
fn month_end(new_york: &Cal) {
    let sunday = date(2027, 1, 31);
    let calendar_end = last_day_of_month(sunday);
    let business_end = new_york.last_business_day_of_month(sunday);
    let with_flag = new_york.advance(
        business_end,
        "1M".parse::<Period>().expect("a tenor"),
        BusinessDayConvention::Following,
        true,
    );
    let without_flag = new_york.advance(
        business_end,
        "1M".parse::<Period>().expect("a tenor"),
        BusinessDayConvention::Following,
        false,
    );
    println!(
        "\nJanuary 2027 ends {calendar_end} ({}); business month end {business_end}",
        calendar_end.strftime("%a")
    );
    println!("+1M with end-of-month flag {with_flag}, without {without_flag}");
    assert!(business_end <= calendar_end && new_york.is_end_of_month(business_end));
    assert!(
        new_york.is_month_end_anchor(date(2027, 1, 30)),
        "past the last open day still anchors the month end"
    );
    assert_eq!(with_flag, new_york.last_business_day_of_month(with_flag));
    assert_eq!(
        without_flag,
        new_york.adjust(
            add_period(business_end, "1M".parse::<Period>().expect("a tenor")),
            BusinessDayConvention::Following
        )
    );
}

// --- 8. A calendar of your own -------------------------------------------------------------
// Shipped calendars are never edited. Three routes for a closure the shipped
// data lacks (an exchange closing early on 24 December, a desk in a
// Friday-Saturday weekend jurisdiction):
//   amend: a new calendar derived from a shipped one, the source untouched;
//   build: a calendar outright from its holidays and weekend, passed by value;
//   ingest: a calendar stated as data and bound to a code process-wide, so
//           every later lookup of that code (alone or joined) reads it.
// Made-up closures for illustration, not a market record.
fn your_own(new_york: &Cal, year: &Year, ny_days: i64) -> Result<()> {
    let desk_closure = date(2026, 12, 24);
    let derived = amended(new_york.as_ref(), &[desk_closure], &[])?;
    let desk = from_holidays(
        "GULF-DESK",
        &[date(2026, 12, 3)],
        &[Weekday::Friday, Weekday::Saturday],
    );
    ingest_calendars(&[CalendarSpec::new("XFDN", vec![desk_closure])])?;
    let ingested = calendar("XFDN")?;
    println!(
        "\n{desk_closure}: {} {}, {} {}",
        derived.name(),
        state(derived.as_ref(), desk_closure),
        new_york.name(),
        state(new_york.as_ref(), desk_closure)
    );
    println!(
        "GULF-DESK after its 3 December closure opens {}",
        desk.next_business_day(date(2026, 12, 3))
    );
    println!("ingested codes: {}", ingested_calendars().join(", "));
    assert!(!derived.is_business_day(desk_closure) && new_york.is_business_day(desk_closure));
    assert_eq!(
        derived.business_days_between(year.start, year.end),
        ny_days,
        "the closure is in 2026, not 2027"
    );
    assert!(desk.is_weekend(date(2026, 12, 4)) && !desk.is_weekend(date(2026, 12, 6)));
    assert_eq!(desk.next_business_day(date(2026, 12, 3)), date(2026, 12, 6));
    assert!(ingested_calendars().contains(&"XFDN".to_owned()) && ingested.is_holiday(desk_closure));
    let joined = calendar("XFDN,USNY")?;
    assert!(!joined.is_business_day(desk_closure));
    assert!(!joined.is_business_day(date(2026, 11, 26)));
    Ok(())
}

fn main() -> Result<()> {
    let new_york = calendar("USNY")?;
    let london = calendar("GBLO")?;
    let year = Year {
        start: date(2027, 1, 1),
        end: date(2028, 1, 1),
    };
    centres(&new_york, &london);
    rolling(&new_york)?;
    stepping(&new_york);
    let ny_days = counting(&new_york, &year);
    joining(&new_york, &london, &year, ny_days)?;
    value_date(&new_york, &london);
    month_end(&new_york);
    your_own(&new_york, &year, ny_days)
}
