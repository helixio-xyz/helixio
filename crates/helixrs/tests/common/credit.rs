//! Credit fixtures with a 3% discount curve. Bare entities use the
//! North American USD contract and bare indices use version one.
use super::d;
use helixrs::{Curve, DayCountFraction, PiecewiseDiscount};
use jiff::civil::Date;

pub(crate) fn cid(name: &str) -> helixrs::CreditCurveId {
    if let Ok(id) = name.parse::<helixrs::CreditCurveId>() {
        return id;
    }
    let spelled = if name.contains('.') {
        format!("{name}v1")
    } else {
        format!("{name}/SeniorUnSec/XR14/USD")
    };
    spelled.parse().expect("a credit identity")
}

pub(crate) fn trade_date() -> Date {
    d(2026, 5, 21)
}

pub(crate) fn discount() -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2032, 6, 20), d(2037, 6, 20)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(trade_date(), date);
            (date, (-0.03 * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(trade_date(), &pillars).expect("curve"),
    )
}
