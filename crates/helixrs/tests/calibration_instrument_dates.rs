//! Calibration instrument dates: a Days tenor or spot lag advances in business days, as
//! QuantLib's `Calendar::advance` does, and any other unit by calendar
//! arithmetic and the template's convention.
//!
//! The expected dates are QuantLib's, read from its bindings on the same
//! calendars: `UnitedStates(SOFR)`, `UnitedKingdom()`, and
//! `JointCalendar(TARGET, UnitedStates(Settlement))` for EUR/USD.

use crate::common::d;
use helixrs::statics::templates::{AnyTemplate, registry};
use helixrs::{
    ForwardTenor, FxSwapQuote, Period, deposit_calibration_instrument,
    fx_swap_calibration_instrument, swap_dates_from_tenor,
};
use jiff::civil::Date;

fn period(s: &str) -> Period {
    s.parse().expect("a period")
}

/// The pillar a `1D` deposit on `code` is noded at, dated on `valuation`.
pub(super) fn overnight_maturity(code: &str, valuation: Date) -> Date {
    let template = registry::lookup(code).expect("registered");
    deposit_calibration_instrument(code, &template, valuation, period("1D"), 0.04, 1.0)
        .expect("a deposit calibration instrument")
        .pillar
}

/// The far date of an `EUR-USD-FXSWAP` calibration instrument of `tenor`, dated on `valuation`.
fn fx_swap_pillar(valuation: Date, tenor: &str) -> Date {
    let template = registry::lookup("EUR-USD-FXSWAP").expect("registered");
    fx_swap_calibration_instrument(
        "EUR-USD-FXSWAP",
        &template,
        valuation,
        period(tenor),
        FxSwapQuote::Outright(1.0855),
        1.0,
        1.0850,
    )
    .expect("an FX swap calibration instrument")
    .pillar
}

/// The last business day of October 2026 is a Friday and October ends on a
/// Saturday: one business day on is Monday 2 November, which Modified
/// Following on the calendar day (Saturday 31 October) would have rolled
/// back to the valuation date itself.
#[test]
fn an_overnight_deposit_at_a_weekend_month_end_matures_the_next_business_day() {
    assert_eq!(
        overnight_maturity("USD-SOFR-DEPO", d(2026, 10, 30)),
        d(2026, 11, 2)
    );
}

/// Monday 31 August 2026 is a UK bank holiday, so August's last business day
/// is Friday 28 August and the next is Tuesday 1 September.
#[test]
fn an_overnight_deposit_before_a_bank_holiday_month_end_matures_after_it() {
    assert_eq!(
        overnight_maturity("GBP-SONIA-DEPO", d(2026, 8, 28)),
        d(2026, 9, 1)
    );
}

/// A Friday whose weekend is already in the next month was right before the
/// fix and stays right.
#[test]
fn an_overnight_deposit_into_a_new_month_weekend_is_unchanged() {
    assert_eq!(
        overnight_maturity("USD-SOFR-DEPO", d(2026, 7, 31)),
        d(2026, 8, 3)
    );
}

/// Every business day of 2026 and 2027 dates a `1D` deposit strictly after
/// itself, in every currency: the property the ladder check relies on.
#[test]
fn an_overnight_deposit_matures_after_its_valuation_on_every_business_day() {
    for code in ["USD-SOFR-DEPO", "EUR-ESTR-DEPO", "GBP-SONIA-DEPO"] {
        let AnyTemplate::Deposit(t) = registry::lookup(code).expect("registered") else {
            panic!("{code} is a deposit template");
        };
        let mut day = d(2026, 1, 1);
        while day.year() <= 2027 {
            if t.calendar.is_business_day(day) {
                let maturity = overnight_maturity(code, day);
                assert!(maturity > day, "{code} on {day}: matures {maturity}");
                assert!(
                    t.calendar.is_business_day(maturity),
                    "{code} on {day}: {maturity}"
                );
            }
            day += jiff::Span::new().days(1);
        }
    }
}

/// From Friday 13 November 2026 the T+2 spot is Tuesday 17 November, so the
/// 1W far date is Tuesday 24 November and the 1M Thursday 17 December.
#[test]
fn an_fx_swap_dated_on_a_friday_spots_two_business_days_on() {
    let friday = d(2026, 11, 13);
    assert_eq!(fx_swap_pillar(friday, "1W"), d(2026, 11, 24));
    assert_eq!(fx_swap_pillar(friday, "1M"), d(2026, 12, 17));
}

/// From Wednesday 11 November 2026 the spot is Friday 13 November: the 1W far
/// date is Friday 20 November, and the 1M, Sunday 13 December, rolls to
/// Monday 14 December under Modified Following.
#[test]
fn an_fx_swap_dated_midweek_spots_two_calendar_days_on() {
    let wednesday = d(2026, 11, 11);
    assert_eq!(fx_swap_pillar(wednesday, "1W"), d(2026, 11, 20));
    assert_eq!(fx_swap_pillar(wednesday, "1M"), d(2026, 12, 14));
}

/// A forward start in days walks business days from spot. From Monday 23
/// November 2026 a SOFR swap spots on Wednesday 25 November; `2D` on is
/// Monday 30 November, Thanksgiving (Thursday 26) being no business day.
/// Calendar arithmetic would have given Friday 27 November.
#[test]
fn a_forward_start_in_days_walks_business_days_from_spot() {
    let template = registry::lookup("USD-SOFR-OIS").expect("registered");
    let tenor: ForwardTenor = "2D1Y".parse().expect("a forward tenor");
    let (effective, _) = swap_dates_from_tenor(&template, d(2026, 11, 23), tenor).expect("dates");
    assert_eq!(effective, d(2026, 11, 30));
}
