//! Schedules: the accrual grid every coupon sits on, in ten steps — the Rust
//! twin of `examples/python/foundations/schedules.py`, step for step.
//!
//! What it is: the dates a trade accrues and pays on are not typed in by hand:
//! they are generated from a handful of terms on the confirmation (effective
//! date, termination date, frequency, calendar, business-day convention, roll,
//! stub and end-of-month rule). This example varies one term at a time and
//! checks each grid against the rule the term names, then turns to the dates a
//! market names rather than counts: IMM dates, CDS dates and central-bank
//! meetings.
//!
//! Convention: a schedule is generated from unadjusted anchors and only then
//! adjusted to business days, so a holiday moves one date, never the grid.
//! Generated backward (the swap-market default), the termination is the seed
//! and any odd period falls at the front; generated forward, the effective date
//! is the seed and the odd period falls at the back. Payment follows accrual by
//! a lag, and a policy decision takes effect by its bank's own rule.
//!
//! What it shows:
//!   1. a regular grid is the termination stepped back whole periods, adjusted;
//!   2. a term that is not whole periods leaves a stub, short or long, front or back;
//!   3. a confirmation can state where the regular periods start and end;
//!   4. the end-of-month rule keeps a month-end grid on month ends;
//!   5. IMM dates, the futures that settle on them, and a grid rolled onto them;
//!   6. a period pays a lag after it ends;
//!   7. a CDS grid steps on the twentieth of the IMM months;
//!   8. dates stated on a confirmation are taken as they are;
//!   9. central-bank meetings: when a decision is taken and when it takes effect;
//!  10. pinning a meeting schedule of your own so a quote past the seed marks.
//!
//! Market: `MARKET_DATE` (the 2 November 2026 close), `USD_SOFR_CLOSE` and
//! `USD_SOFR_LADDER` from the shared market in `src/lib.rs`. Every trade date
//! and term below is made up for illustration; the provisional 2028 Fed
//! decision in step 10 is a desk assumption, not a published date.
//!
//! Run:  cargo run -p helixio-examples --example foundations-schedules

use helixrs::Result;
use jiff::civil::{Date, Weekday, date};
use std::sync::Arc;

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_LADDER, quote_sheet};
use helixrs::{
    AnyTemplate, BusinessDayConvention, Calendar, CentralBank, CollateralSpec, Currency,
    DateGenerationRule, DayOfWeek, Frequency, ImmCycle, LagAdjustment, MarketContext,
    MeetingSchedule, Period, QuoteSheet, RollConvention, Schedule, StubPeriodType, add_period,
    calendar, cds_standard_maturity, is_imm_date, last_day_of_month, next_imm_date, nth_weekday,
    prior_cds_imm_date, template,
};

use BusinessDayConvention::{Following, ModifiedFollowing};

const EFFECTIVE: Date = date(2026, 11, 4);

/// The boundaries: Python reads them through `Schedule.dates()`, Rust holds
/// them as the `dates` field.
fn dates(grid: &Schedule) -> &[Date] {
    &grid.dates
}

/// The Fed's effective dates in `[start, end]`: Python's `dates.meeting_dates`,
/// which Rust reads off the schedule's knots.
fn meeting_dates(schedule: &MeetingSchedule, start: Date, end: Date) -> Vec<Date> {
    schedule
        .between(start, end)
        .iter()
        .map(|knot| knot.date)
        .collect()
}

fn show(label: &str, boundaries: &[Date]) {
    let cells: Vec<String> = boundaries.iter().map(Date::to_string).collect();
    println!("{label:<15} {}", cells.join(" "));
}

fn lengths(grid: &Schedule) -> Vec<i32> {
    grid.periods()
        .iter()
        .map(|(start, end)| (*end - *start).get_days())
        .collect()
}

// --- 1. A regular grid -------------------------------------------------------
// A three-year quarterly swap starting at spot, Wednesday 4 November 2026 (two
// New York business days after the close). Generated backward, every boundary
// is the termination date stepped back a whole number of quarters, and only
// then rolled to a business day under modified following: roll forward, unless
// that crosses into the next month, then roll back. Measuring every date from
// one anchor (rather than chaining quarter on quarter) is what keeps a 31st
// from decaying to a 28th after one February.
fn regular_grid(ny: &dyn Calendar) -> Result<Schedule> {
    let (effective, termination) = (EFFECTIVE, date(2029, 11, 4));
    let grid = Schedule::builder(effective, termination, Frequency::Quarterly, ny).build()?;
    show("quarterly", dates(&grid));
    println!(
        "{} boundaries delimit {} periods",
        grid.dates.len(),
        grid.periods().len()
    );
    assert_eq!(grid.periods().len(), grid.dates.len() - 1);
    assert_eq!(
        grid.periods().len(),
        4 * usize::try_from(termination.year() - effective.year()).expect("a count of years")
    );
    for (k, boundary) in (0_i32..).zip(grid.dates.iter().rev()) {
        let unadjusted = add_period(termination, format!("{}M", -3 * k).parse::<Period>()?);
        assert_eq!(*boundary, ny.adjust(unadjusted, ModifiedFollowing));
    }
    // The spelled tenor names the same grid as the typed frequency.
    let spelled = Schedule::builder(effective, termination, "3M".parse::<Period>()?, ny).build()?;
    assert_eq!(spelled.dates, grid.dates);
    Ok(grid)
}

// --- 2. Stubs, short and long, front and back ----------------------------------
// A semiannual trade to 20 August 2029 is five whole half-years plus three and
// a half months. The odd piece is a stub, and the confirmation says where it
// goes: short at the front (the swap default), absorbed into a long first
// period, or the same at the back. A long stub swallows the short one, so it
// leaves one period fewer.
fn stubs(ny: &dyn Calendar) -> Result<()> {
    let mut stubbed = Vec::new();
    for stub in [
        StubPeriodType::ShortInitial,
        StubPeriodType::LongInitial,
        StubPeriodType::ShortFinal,
        StubPeriodType::LongFinal,
    ] {
        let grid = Schedule::builder(EFFECTIVE, date(2029, 8, 20), "6M".parse::<Period>()?, ny)
            .with_stub(stub)
            .build()?;
        show(stub.code(), dates(&grid));
        stubbed.push(lengths(&grid));
    }
    let [short_front, long_front, short_back, long_back] = &stubbed[..] else {
        unreachable!("four stub types")
    };
    assert_eq!(long_front.len(), short_front.len() - 1);
    assert_eq!(long_back.len(), short_back.len() - 1);
    assert!(short_front[0] < short_front[1] && long_front[0] > long_front[1]);
    let (n, m) = (short_back.len(), long_back.len());
    assert!(short_back[n - 1] < short_back[n - 2] && long_back[m - 1] > long_back[m - 2]);
    Ok(())
}

// --- 3. Stated stub dates -----------------------------------------------------
// A confirmation can name the first regular period start and the last regular
// period end outright. The regular periods run between the two, a front stub
// runs from the effective date and a back stub to the termination: a double
// stub. A stated date outside the term is a booking error and is refused.
fn stated_stub_dates(ny: &dyn Calendar) -> Result<()> {
    let (first_regular, last_regular, end) =
        (date(2027, 1, 15), date(2029, 1, 15), date(2029, 3, 4));
    let with_stubs = |first: Date, last: Option<Date>| -> Result<Schedule> {
        Ok(
            Schedule::builder(EFFECTIVE, end, "6M".parse::<Period>()?, ny)
                .with_business_day_convention(ModifiedFollowing)
                .with_first_regular_start(first)
                .with_last_regular_end(last)
                .build()?,
        )
    };
    let double = with_stubs(first_regular, Some(last_regular))?;
    show("double stub", dates(&double));
    let mut unadjusted = vec![EFFECTIVE];
    for k in [4, 3, 2, 1, 0] {
        unadjusted.push(add_period(
            last_regular,
            format!("{}M", -6 * k).parse::<Period>()?,
        ));
    }
    unadjusted.push(end);
    assert_eq!(unadjusted[1], first_regular);
    let expected: Vec<Date> = unadjusted
        .iter()
        .map(|d| ny.adjust(*d, ModifiedFollowing))
        .collect();
    assert_eq!(double.dates, expected);
    let refused = with_stubs(date(2026, 10, 15), None)
        .expect_err("a stated stub date outside the term must be refused");
    println!("a first regular start before the effective date: {refused}");
    Ok(())
}

// --- 4. The end-of-month rule ---------------------------------------------------
// A trade from 30 November 2026 to 30 November 2028 is seeded on a month end.
// With the end-of-month flag every interior boundary goes to its month's last
// calendar day before adjustment (31 August, 29 February); without it the day of
// the month is kept, so the grid sits on the 30th, a day short of a 31-day
// month end. Bond and deposit conventions set the flag; it changes accruals.
fn end_of_month(ny: &dyn Calendar) -> Result<()> {
    let eom = |flag| -> Result<Schedule> {
        Ok(Schedule::builder(
            date(2026, 11, 30),
            date(2028, 11, 30),
            "3M".parse::<Period>()?,
            ny,
        )
        .with_end_of_month(flag)
        .build()?)
    };
    let (with_flag, without_flag) = (eom(true)?, eom(false)?);
    show("end of month", dates(&with_flag));
    show("day kept", dates(&without_flag));
    for boundary in &with_flag.dates[1..with_flag.dates.len() - 1] {
        assert_eq!(
            *boundary,
            ny.adjust(last_day_of_month(*boundary), ModifiedFollowing)
        );
    }
    assert_ne!(with_flag.dates, without_flag.dates);
    assert_eq!(with_flag.dates.len(), without_flag.dates.len());
    Ok(())
}

// --- 5. IMM dates and the futures that roll on them --------------------------
// An IMM date is the third Wednesday of March, June, September or December.
// A three-month SOFR future references the quarter from its delivery month's
// IMM date to the next one, and stops trading before that quarter ends. An
// IMM-dated swap (the shape a futures strip hedges) rolls every interior
// boundary onto those Wednesdays; with no roll the start's day is kept and the
// grid drifts off them.
fn imm_dates(ny: &dyn Calendar) -> Result<()> {
    let quarterly = ImmCycle::Quarterly;
    let next_imm = next_imm_date(MARKET_DATE, quarterly);
    let AnyTemplate::Future(sr3) = template("USD-SOFR-3M-FUT")? else {
        unreachable!("USD-SOFR-3M-FUT is a futures template")
    };
    let year = i32::from(next_imm.year());
    let month = u32::from(next_imm.month().unsigned_abs());
    let (start, end) = sr3.reference_period(year, month)?;
    let last_trade = sr3
        .last_trading_day(year, month)?
        .expect("the exchange's rule is sourced");
    println!(
        "next IMM date {next_imm}; SOFR future references {start} to {end}, last trades {last_trade}"
    );
    let third_wednesday =
        |year, month| nth_weekday(3, DayOfWeek::Wednesday, year, month).expect("a third Wednesday");
    assert_eq!(next_imm, third_wednesday(year, month));
    assert_eq!((start, end), (next_imm, next_imm_date(next_imm, quarterly)));
    assert!(last_trade < end);
    let imm_end = third_wednesday(year + 1, month);
    let rolled = |roll| -> Result<Schedule> {
        Ok(
            Schedule::builder(next_imm, imm_end, "3M".parse::<Period>()?, ny)
                .with_roll_convention(roll)
                .with_stub(StubPeriodType::ShortFinal)
                .build()?,
        )
    };
    let (imm_grid, day_kept) = (
        rolled(RollConvention::Imm)?,
        rolled(RollConvention::Unadjusted)?,
    );
    show("IMM roll", dates(&imm_grid));
    show("no roll", dates(&day_kept));
    assert!(imm_grid.dates.iter().all(|d| is_imm_date(*d, quarterly)));
    assert!(!day_kept.dates.iter().all(|d| is_imm_date(*d, quarterly)));
    Ok(())
}

// --- 6. A period pays a lag after it ends -------------------------------------
// An overnight-indexed coupon is only known once the period's last print is
// published, the next business morning, so the market pays it two business
// days after the accrual end. Accrual and payment are two different dates;
// discounting uses the payment date.
fn payment_lag(grid: &Schedule, new_york: &Arc<dyn Calendar>) {
    let paid = grid.payment_dates(&LagAdjustment::business_days(
        2,
        Following,
        new_york.clone(),
    ));
    for ((_, accrual_end), pays) in grid.periods().iter().zip(&paid).take(3) {
        println!("accrual ends {accrual_end}, pays {pays}");
    }
    assert_eq!(paid.len(), grid.periods().len());
    for ((_, accrual_end), pays) in grid.periods().iter().zip(&paid) {
        assert!(*pays == new_york.add_business_days(*accrual_end, 2) && pays > accrual_end);
    }
}

// --- 7. The CDS grid -----------------------------------------------------------
// A standard CDS accrues from the CDS date on or before the trade date and
// steps quarterly on the twentieth of March, June, September and December,
// each rolled under following; the maturity itself is not rolled. A 5Y trade
// struck at the close matures on the standard date, 20 December.
fn cds_grid(ny: &dyn Calendar) -> Result<()> {
    let trade = MARKET_DATE;
    let maturity =
        cds_standard_maturity(trade, "5Y".parse::<Period>()?).expect("a standard maturity");
    let grid = Schedule::builder(trade, maturity, "3M".parse::<Period>()?, ny)
        .with_business_day_convention(Following)
        .with_stub(StubPeriodType::ShortFinal)
        .with_terminal_convention(BusinessDayConvention::Unadjusted)
        .with_date_generation(DateGenerationRule::Cds)
        .build()?;
    let cds_dates = dates(&grid);
    let n = cds_dates.len();
    show("CDS grid", &[&cds_dates[..4], &cds_dates[n - 2..]].concat());
    let on_or_before = prior_cds_imm_date(trade + jiff::Span::new().days(1));
    assert_eq!(cds_dates[0], ny.adjust(on_or_before, Following));
    assert!(
        cds_dates[n - 1] == maturity && maturity.day() == 20 && [6, 12].contains(&maturity.month())
    );
    for boundary in &cds_dates[1..n - 1] {
        assert!([3, 6, 9, 12].contains(&boundary.month()));
        assert_eq!(
            *boundary,
            ny.adjust(boundary.with().day(20).build().unwrap(), Following)
        );
    }
    Ok(())
}

// --- 8. Dates stated on a confirmation --------------------------------------
// Dates read off a legacy confirmation are stated, not generated: no calendar,
// roll or adjustment touches them, even a Saturday. A list that does not
// ascend is not a schedule and is refused.
fn stated_dates(ny: &dyn Calendar) -> Result<()> {
    let listed = vec![date(2026, 11, 16), date(2027, 5, 15), date(2027, 11, 15)];
    let stated = Schedule::from_dates(listed.clone())?;
    show("stated", dates(&stated));
    assert!(stated.dates == listed && listed[1].weekday() == Weekday::Saturday);
    assert_ne!(ny.adjust(listed[1], Following), listed[1]);
    let refused = Schedule::from_dates(listed.into_iter().rev().collect())
        .expect_err("descending dates must be refused");
    println!("descending dates: {refused}");
    Ok(())
}

// --- 9. Central-bank meetings ------------------------------------------------
// A policy rate changes on the day a decision takes effect, by the bank's own
// rule: the Fed the next New York business day, the ECB the following
// Wednesday, the Bank of England the decision day itself. A meeting-dated OIS
// accrues between two effective dates, which is how a curve's short end steps
// exactly where the market expects the rate to move.
fn meetings(ny: &dyn Calendar) -> MeetingSchedule {
    for bank in [CentralBank::Fed, CentralBank::Ecb, CentralBank::Boe] {
        let seeded = MeetingSchedule::seeded(bank.clone()).expect("a seeded bank");
        let (decisions, effective) = (seeded.decisions(), seeded.effective_dates());
        println!(
            "{}  {} decisions, {} to {}",
            bank.code(),
            decisions.len(),
            decisions[0],
            decisions[decisions.len() - 1]
        );
        assert_eq!(decisions.len(), effective.len());
        for (decided, takes_effect) in decisions.iter().zip(effective) {
            let lag = (*takes_effect - *decided).get_days();
            match bank {
                CentralBank::Fed => assert_eq!(
                    *takes_effect,
                    ny.adjust(*decided + jiff::Span::new().days(1), Following)
                ),
                CentralBank::Ecb => {
                    assert!(takes_effect.weekday() == Weekday::Wednesday && 0 < lag && lag <= 7);
                }
                _ => assert_eq!(takes_effect, decided),
            }
        }
    }
    let fed = MeetingSchedule::seeded(CentralBank::Fed).expect("a seeded bank");
    let horizon = date(2027, 6, 30);
    let knots = meeting_dates(&fed, MARKET_DATE, horizon);
    let shown: Vec<String> = knots.iter().map(Date::to_string).collect();
    println!("Fed effective dates to the horizon: {}", shown.join(", "));
    let inside: Vec<Date> = fed
        .effective_dates()
        .iter()
        .copied()
        .filter(|d| (MARKET_DATE..=horizon).contains(d))
        .collect();
    assert_eq!(knots, inside);
    fed
}

// --- 10. Pinning a meeting schedule of your own -------------------------------
// The shared USD ladder quotes the 9 December 2026 meeting, whose window is
// closed by the next decision, so it marks one pillar like every other quote.
// A quote on the last seeded decision has no later decision to close its
// window and is refused, naming it. Pinning a provisional decision after the
// seed (the desk's assumption) closes the window, and the same sheet marks.
fn pin_meetings(fed: &MeetingSchedule, ny: &dyn Calendar) -> Result<()> {
    let usd = CollateralSpec::from(Currency::USD);
    let pillars = |market: &MarketContext| -> Result<usize> {
        let (curve, _) = market
            .curve(&"discount(USD)".parse()?)
            .expect("the USD discount curve");
        Ok(curve.parameter_count())
    };
    let ladder = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_LADDER])?)?;
    assert_eq!(
        pillars(&ladder)?,
        USD_SOFR_LADDER.len(),
        "one pillar per quote"
    );
    let last = fed.decisions()[fed.decisions().len() - 1];
    let spelled = last.to_string();
    let sheet = QuoteSheet::from_rows(
        std::iter::once(("USD-SOFR-MeetingOIS", spelled.as_str(), 0.0352))
            .chain(USD_SOFR_CLOSE.iter().copied()),
    )?;
    let refused = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(&usd, &sheet)
        .expect_err("a meeting window with no closing decision must be refused");
    println!("a quote on the last seeded decision: {refused}");
    assert!(refused.to_string().contains(&spelled));
    let provisional = date(2028, 3, 15);
    let mut decisions = fed.decisions().to_vec();
    decisions.push(provisional);
    let extended = MeetingSchedule::new(CentralBank::Fed, &decisions);
    let last_effective = extended.effective_dates()[extended.effective_dates().len() - 1];
    let pinned = MarketContext::new(MARKET_DATE)
        .with_meetings(extended)
        .with_recipe_quotes(&usd, &sheet)?;
    let count = pillars(&pinned)?;
    println!("with a provisional {provisional} decision pinned: {count} pillars");
    // The policy segment comes before the swaps, so the swaps maturing inside
    // the meeting's window, which now runs to the provisional decision, give
    // way to it.
    let dropped: Vec<String> = pinned
        .dropped_quotes()
        .iter()
        .map(|(_, q)| q.locator.to_string())
        .collect();
    println!("swaps inside the meeting's window, dropped: {dropped:?}");
    assert_eq!(dropped, ["1M", "3M", "6M", "1Y"]);
    assert_eq!(count, 1 + USD_SOFR_CLOSE.len() - dropped.len());
    assert_eq!(
        last_effective,
        ny.adjust(provisional + jiff::Span::new().days(1), Following)
    );
    Ok(())
}

fn main() -> Result<()> {
    let new_york: Arc<dyn Calendar> = calendar("USNY")?;
    let ny = new_york.as_ref();
    let grid = regular_grid(ny)?;
    stubs(ny)?;
    stated_stub_dates(ny)?;
    end_of_month(ny)?;
    imm_dates(ny)?;
    payment_lag(&grid, &new_york);
    cds_grid(ny)?;
    stated_dates(ny)?;
    let fed = meetings(ny);
    pin_meetings(&fed, ny)
}
