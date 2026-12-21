//! Tenors, month arithmetic, and the dates a market names rather than counts —
//! the Rust twin of `examples/python/foundations/dates_and_periods.py`, step
//! for step on the same verbs.
//!
//! What it is: the date vocabulary every other example stands on. A desk never
//! says "the swap ends on 4 November 2031"; it says "5Y", or "5y5y", or "the
//! December contract", or "the June CDS roll", and the library turns each of
//! those names into a calendar date by a rule the market agrees on. This
//! example takes those rules one at a time, from the close of 2 November 2026.
//!
//! Convention: a tenor is a count and a unit (D, W, M, Y). Month and year
//! tenors move the month index and keep the day of the month, clamping to the
//! last day of a short month; day and week tenors count calendar days. A
//! forward tenor is a term from spot ("10Y") or a forward start then a term
//! ("5Y5Y"). An IMM date is the third Wednesday of March, June, September or
//! December; a CDS date is the twentieth of those months, and the on-the-run
//! CDS maturity rolls twice a year, on 20 March and 20 September.
//! Business-day adjustment is a separate step that belongs to calendars (see
//! foundations/calendars).
//!
//! What it shows:
//!   1. a tenor is a value: equal by duration, only partly ordered;
//!   2. month arithmetic clamps, so schedules measure from one anchor;
//!   3. the forward-tenor grammar a swap quote is spelled in;
//!   4. compound tenors read as their sum, and months never mix with days;
//!   5. IMM dates and the futures contract code that names them;
//!   6. CDS dates and the semi-annual roll of the standard maturity;
//!   7. dates named by position (nth weekday) and roll conventions.
//!
//! Market: `MARKET_DATE` (Monday 2 November 2026) from the shared market in
//! `src/lib.rs`. No prices are needed: dates are the whole subject.
//!
//! Run:  cargo run -p helixio-examples --example foundations-dates_and_periods

use helixio_examples::MARKET_DATE;
use helixrs::Result;
use helixrs::{
    AnyTemplate, DayOfWeek, ForwardTenor, ImmCycle, Period, RollConvention, add_period,
    cds_standard_maturity, imm_code_of, imm_code_to_dates, imm_date, is_imm_date,
    last_day_of_month, next_cds_imm_date, next_imm_date, next_weekday, nth_weekday,
    prior_cds_imm_date, template,
};
use jiff::civil::{Date, Weekday, date};

/// Python's `dates.roll(day, convention)`; Rust asks the convention itself.
fn roll(day: Date, convention: RollConvention) -> Date {
    convention.apply(day)
}

// --- 1. A tenor is a value ---------------------------------------------------
// A tenor is spelled loosely ("3m", "18M") and written back canonically. A
// month or year tenor has a length in months and none in days; a day or week
// tenor the reverse. Equality is by duration, so 12M is 1Y and 7D is 1W. But
// the order is only partial: a month is 28 to 31 days, so "1M" against "30D"
// has no answer, and the library refuses to guess rather than pick one.
fn tenors_are_values() -> Result<()> {
    let show = |v: Option<i32>| v.map_or_else(|| "None".to_owned(), |v| v.to_string());
    println!(
        "{:<9} {:<10} {:>6} {:>5}",
        "spelling", "canonical", "months", "days"
    );
    for spelling in ["3m", "1Y", "18M", "2w", "10D", "-6M"] {
        let period = spelling.parse::<Period>()?;
        let (months, days) = (period.in_months(), period.in_days());
        println!(
            "{spelling:<9} {:<10} {:>6} {:>5}",
            period.to_string(),
            show(months),
            show(days)
        );
        assert_ne!(
            months.is_none(),
            days.is_none(),
            "a tenor is months or days, never both"
        );
    }
    assert!(
        "12M".parse::<Period>()? == "1Y".parse::<Period>()?
            && "7D".parse::<Period>()? == "1W".parse::<Period>()?
    );
    assert!("6M".parse::<Period>()? < "1Y".parse::<Period>()?);
    assert_eq!(
        ("3M".parse::<Period>()? + "9M".parse::<Period>()?)?,
        "1Y".parse::<Period>()?,
        "addition within one unit family"
    );
    let undecided = "1M"
        .parse::<Period>()?
        .partial_cmp(&"30D".parse::<Period>()?);
    println!(
        "1M against 30D: periods 1M and 30D have no order ({undecided:?}): a month is 28 to 31 days \
         and a year 365 or 366, so neither is surely the longer"
    );
    assert!(
        undecided.is_none(),
        "a month and thirty days must not be ordered"
    );
    Ok(())
}

// --- 2. Month arithmetic clamps ------------------------------------------------
// Adding months keeps the day of the month unless the target month is too
// short, when it clamps to the last day. That is why a schedule measures every
// date from one anchor instead of stepping from the previous date: two
// one-month steps from 30 November lose the 30th in February, and never get
// it back; one two-month step from the anchor does not lose it.
fn month_arithmetic() -> Result<()> {
    let anchor = date(2026, 11, 30);
    for spelling in ["1M", "3M", "6M", "-1M"] {
        println!(
            "{anchor} + {spelling:<3} = {}",
            add_period(anchor, spelling.parse::<Period>()?)
        );
    }
    let one = "1M".parse::<Period>()?;
    let chained = add_period(add_period(date(2027, 1, 31), one), one);
    let anchored = add_period(date(2027, 1, 31), "2M".parse::<Period>()?);
    println!("31 Jan 2027 + 1M + 1M = {chained}; + 2M = {anchored}");
    assert!(chained < anchored);

    // The rule rebuilt by hand: move the month index, then clamp the day to the
    // target month's length. Checked against the library for every day of the
    // coming year under five tenors.
    let mut checked = 0;
    let mut day = MARKET_DATE;
    while day < add_period(MARKET_DATE, "1Y".parse::<Period>()?) {
        for spelling in ["1M", "3M", "6M", "1Y", "-1M"] {
            let months = spelling
                .parse::<Period>()?
                .in_months()
                .expect("a month tenor");
            let index = i32::from(day.year()) * 12 + i32::from(day.month() - 1) + months;
            let first = date(
                i16::try_from(index.div_euclid(12)).expect("a year"),
                i8::try_from(index.rem_euclid(12)).expect("a month") + 1,
                1,
            );
            let clamped = day.day().min(last_day_of_month(first).day());
            let by_hand = first
                .with()
                .day(clamped)
                .build()
                .expect("a day of that month");
            assert_eq!(add_period(day, spelling.parse::<Period>()?), by_hand);
            checked += 1;
        }
        day += jiff::Span::new().days(1);
    }
    println!("month arithmetic rebuilt by hand on {checked} dates");
    Ok(())
}

// --- 3. Forward tenors -------------------------------------------------------
// Swaps are quoted by a forward tenor: "10Y" runs ten years from spot, "5Y5Y"
// runs five years starting five years after spot (the classic "five-year,
// five-year forward"), "3M2Y" a two-year swap starting in three months. Both
// segments are ordinary tenors; three segments, or one that is not a tenor, is
// refused rather than guessed.
fn forward_tenors() -> Result<()> {
    println!("{:<9} {:<14} term", "spelling", "forward start");
    for spelling in ["10Y", "5y5y", "3M2Y", "1Y1Y"] {
        let parsed = ForwardTenor::parse(spelling)?;
        let start = parsed
            .forward_start
            .map_or_else(|| "spot".to_owned(), |p| p.to_string());
        println!("{spelling:<9} {start:<14} {}", parsed.tenor);
        assert_eq!(
            parsed.to_string(),
            spelling.to_uppercase(),
            "the segments, written back, are the spelling"
        );
    }
    let refused = ["1Y2Y3Y", "2Y X", "5"]
        .iter()
        .filter(|bad| ForwardTenor::parse(bad).is_err())
        .count();
    println!("refused forward tenors: {refused} of 3");
    assert_eq!(refused, 3);
    Ok(())
}

// --- 4. Compound tenors ------------------------------------------------------
// Descending segments of one family read as their sum: an eighteen-month
// tenor can be written "1Y6M", a ten-day one "1W3D". Months and days never
// mix, because the sum would have no fixed length: "1M10D" is refused.
fn compound_tenors() -> Result<()> {
    let eighteen = "1Y6M".parse::<Period>()?;
    println!(
        "1Y6M is {} months; 1W3D is {} days",
        eighteen.in_months().expect("a month tenor"),
        "1W3D".parse::<Period>()?.in_days().expect("a day tenor")
    );
    assert_eq!(eighteen, "18M".parse::<Period>()?);
    assert_eq!(
        add_period(MARKET_DATE, eighteen),
        add_period(MARKET_DATE, "18M".parse::<Period>()?)
    );
    match "1M10D".parse::<Period>() {
        Err(refused) => println!("1M10D: {refused}"),
        Ok(_) => panic!("months and days must not mix in one tenor"),
    }
    Ok(())
}

// --- 5. IMM dates and futures codes ------------------------------------------
// Listed rate futures and IMM-dated swaps roll on the third Wednesday of the
// quarterly months. A contract is named by its month and year ("DEC26"), and
// the code names a reference quarter: from that IMM date to the next one. A
// three-month SOFR future's template reads its quarter the same way. The
// monthly cycle admits every month's third Wednesday; the quarterly one does
// not, so November's third Wednesday is an IMM date only on the monthly cycle.
fn imm_dates() -> Result<()> {
    let quarterly = ImmCycle::Quarterly;
    let next_imm = next_imm_date(MARKET_DATE, quarterly);
    let code = imm_code_of(next_imm).expect("an IMM date has a code");
    let (start, end) = imm_code_to_dates(&code, quarterly).expect("a well-formed code");
    let november = nth_weekday(3, DayOfWeek::Wednesday, 2026, 11).expect("a third Wednesday");
    println!(
        "next IMM date after {MARKET_DATE}: {next_imm}, code {code}, quarter {start} to {end}"
    );
    println!(
        "third Wednesday of November {november}: monthly IMM {}, quarterly IMM {}",
        is_imm_date(november, ImmCycle::Monthly),
        is_imm_date(november, quarterly)
    );
    assert!(
        next_imm > MARKET_DATE
            && [3, 6, 9, 12].contains(&u32::from(next_imm.month().unsigned_abs()))
    );
    assert_eq!(
        Some(next_imm),
        nth_weekday(
            3,
            DayOfWeek::Wednesday,
            i32::from(next_imm.year()),
            u32::from(next_imm.month().unsigned_abs())
        )
    );
    assert_eq!(
        Some(next_imm),
        imm_date(
            i32::from(next_imm.year()),
            u32::from(next_imm.month().unsigned_abs()),
            quarterly
        )
    );
    assert!(start == next_imm && end == next_imm_date(next_imm, quarterly));
    let AnyTemplate::Future(future) = template("USD-SOFR-3M-FUT")? else {
        panic!("USD-SOFR-3M-FUT is a futures template");
    };
    assert_eq!(
        (start, end),
        future.reference_period(
            i32::from(next_imm.year()),
            u32::from(next_imm.month().unsigned_abs())
        )?
    );
    assert!(is_imm_date(november, ImmCycle::Monthly) && !is_imm_date(november, quarterly));
    Ok(())
}

// --- 6. CDS dates and the standard maturity ----------------------------------
// Single-name and index CDS pay on the twentieth of the IMM months. The
// on-the-run maturity does not move every quarter: it rolls twice a year, on
// 20 March and 20 September, to a 20 June or 20 December. Two trade dates
// either side of the September roll show the six-month step. The next CDS date
// is strictly after the trade date, and the prior one at or before it.
fn cds_dates() -> Result<()> {
    println!(
        "{:<12} {:<12} {:<12} 5Y maturity",
        "trade date", "next CDS", "prior CDS"
    );
    let mut maturities = Vec::new();
    for traded in [date(2026, 9, 18), date(2026, 9, 21), MARKET_DATE] {
        let next_cds = next_cds_imm_date(traded);
        let prior_cds = prior_cds_imm_date(next_cds);
        let maturity =
            cds_standard_maturity(traded, "5Y".parse::<Period>()?).expect("a standard maturity");
        maturities.push(maturity);
        println!(
            "{:<12} {:<12} {:<12} {maturity}",
            traded.to_string(),
            next_cds.to_string(),
            prior_cds.to_string()
        );
        assert!(
            next_cds.day() == 20 && [3, 6, 9, 12].contains(&next_cds.month()) && next_cds > traded
        );
        assert!(prior_cds <= traded && add_period(prior_cds, "3M".parse::<Period>()?) == next_cds);
        assert!(maturity.day() == 20 && [6, 12].contains(&maturity.month()));
        assert_eq!(
            Some(maturity),
            cds_standard_maturity(traded, "60M".parse::<Period>()?)
        );
    }
    assert_eq!(
        add_period(maturities[0], "6M".parse::<Period>()?),
        maturities[1],
        "crossing the roll adds six months"
    );
    assert_eq!(
        maturities[2], maturities[1],
        "no roll between 21 September and the close"
    );
    Ok(())
}

// --- 7. Weekdays and roll conventions ----------------------------------------
// Some dates are named by position: equity and FX options expire on the third
// Friday, a weekly reset happens on the next Monday (on or after the date, so
// a Monday is its own next Monday). A roll convention snaps a date to the day
// of its own month a schedule's dates fall on: month end, the IMM Wednesday,
// the CDS twentieth, or a fixed day such as the 15th. Rolling twice is rolling
// once, and the typed member is the same rule as its spelling.
fn weekdays_and_rolls() -> Result<()> {
    let close = MARKET_DATE;
    let third_friday = nth_weekday(3, DayOfWeek::Friday, 2026, 12).expect("a third Friday");
    let next_monday = next_weekday(close, DayOfWeek::Monday);
    println!(
        "third Friday of December 2026: {third_friday}; next Monday from the close: {next_monday}"
    );
    assert!(third_friday.weekday() == Weekday::Friday && (15..=21).contains(&third_friday.day()));
    let gap = (next_monday - close).get_days();
    assert!(next_monday.weekday() == Weekday::Monday && (0..7).contains(&gap));
    for (label, convention) in [
        ("EOM", RollConvention::Eom),
        ("IMM", RollConvention::Imm),
        ("IMM twentieth", RollConvention::ImmTwentieth),
        ("day 15", RollConvention::DayOfMonth(15)),
    ] {
        let rolled = roll(close, convention);
        println!("  roll {close} by {label:<14} {rolled}");
        assert_eq!(
            (rolled.year(), rolled.month()),
            (close.year(), close.month()),
            "a roll stays in its month"
        );
        assert_eq!(roll(rolled, convention), rolled);
        let spelled: RollConvention = convention.code().parse()?;
        assert_eq!(roll(close, spelled), rolled);
    }
    Ok(())
}

fn main() -> Result<()> {
    tenors_are_values()?;
    month_arithmetic()?;
    forward_tenors()?;
    compound_tenors()?;
    imm_dates()?;
    cds_dates()?;
    weekdays_and_rolls()
}
