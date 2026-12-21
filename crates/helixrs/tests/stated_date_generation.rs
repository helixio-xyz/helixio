//! A swap template's schedule direction.
//!
//! The G10 templates declare `Backward` and the builder generates in the
//! declared direction, stub at the front.
//! A caller states `Forward` on the template to put the stub
//! at the back.

use crate::common::d;
use helixrs::statics::conventions::DateGenerationRule;
use helixrs::statics::templates::{AnyTemplate, registry};
use helixrs::{AnyCoupon, AnyInstrument, Termination};
use jiff::civil::Date;

fn estr(stated: Option<DateGenerationRule>) -> AnyTemplate {
    let AnyTemplate::Ois(t) = registry::lookup("EUR-ESTR-OIS").expect("registered") else {
        panic!("an OIS template")
    };
    AnyTemplate::Ois(match stated {
        Some(rule) => t.with_date_generation(rule),
        None => t,
    })
}

fn periods_to(template: &AnyTemplate, end: Termination) -> Vec<(Date, Date)> {
    let swap: AnyInstrument = template
        .swap(d(2026, 10, 1))
        .expect("a swap template")
        .with_maturity(end)
        .expect("a termination")
        .with_fixed_rate(0.02)
        .build()
        .expect("a swap");
    let legs = swap.legs().expect("a swap has legs");
    legs[0]
        .coupons()
        .iter()
        .map(|c| {
            (
                AnyCoupon::accrual_start(c).unwrap(),
                AnyCoupon::accrual_end(c).unwrap(),
            )
        })
        .collect()
}

fn periods(template: &AnyTemplate, tenor: &str) -> Vec<(Date, Date)> {
    periods_to(
        template,
        tenor.parse::<helixrs::ForwardTenor>().unwrap().into(),
    )
}

#[test]
fn the_registered_template_puts_the_stub_at_the_front() {
    let backward = periods(&estr(None), "15M");
    let forward = periods(&estr(Some(DateGenerationRule::Forward)), "15M");
    assert_eq!(backward.len(), 2);
    assert_eq!(forward.len(), 2);
    // Spot 5 Oct 2026 to 5 Jan 2028: backward three months then a year,
    // forward a year then three months.
    assert_eq!(backward[0], (d(2026, 10, 5), d(2027, 1, 5)));
    assert_eq!(backward[1], (d(2027, 1, 5), d(2028, 1, 5)));
    assert_eq!(forward[0], (d(2026, 10, 5), d(2027, 10, 5)));
    assert_eq!(forward[1], (d(2027, 10, 5), d(2028, 1, 5)));
    // A stated Backward is the declaration spelled out.
    assert_eq!(
        periods(&estr(Some(DateGenerationRule::Backward)), "15M"),
        backward
    );
}

#[test]
fn a_whole_year_swap_does_not_move() {
    assert_eq!(
        periods(&estr(None), "5Y"),
        periods(&estr(Some(DateGenerationRule::Forward)), "5Y")
    );
}

#[test]
fn a_stated_termination_anchors_the_grid_as_given() {
    // Saturday 15 Jan 2028, stated: the regular boundary a year before it is
    // 15 Jan 2027, measured from the Saturday as given rather than from the
    // business day it rolls to.
    let periods = periods_to(&estr(None), Termination::Date(d(2028, 1, 15)));
    assert_eq!(periods.len(), 2);
    assert_eq!(periods[0], (d(2026, 10, 5), d(2027, 1, 15)));
    assert_eq!(periods[1].0, d(2027, 1, 15));
}
