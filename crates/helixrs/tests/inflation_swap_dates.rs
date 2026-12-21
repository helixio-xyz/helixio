//! An inflation swap observes its index on unadjusted
//! dates and pays, discounts and expires on rolled ones.
//!
//! The fixture: valuation 2026-10-01, a US-CPI-U curve with linear levels
//! between yearly nodes, read daily-interpolated as the index registers, so an
//! observation two days apart reads a different level. Flat 4% discounting.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::instruments::Product;
use helixrs::statics::calendars::center;
use helixrs::{
    AnyInstrument, BusinessDayConvention, CollateralSpec, Curve, DayCountFraction, Inflation,
    LevelInterpolation, MarketContext, PiecewiseDiscount, PiecewiseInflation, Priceable,
    PricingRiskFactors, YieldCurve, YoyInflationSwap, ZeroCouponInflationSwap,
};
use jiff::civil::Date;

const INDEX: &str = "US-CPI-U";
const NOTIONAL: f64 = 10_000_000.0;

fn market(as_of: Date) -> MarketContext {
    let pillars: Vec<(Date, f64)> = (1..=14)
        .map(|i| {
            let date = d(2026 + i, 10, 1);
            let t = DayCountFraction::Act365Fixed.year_fraction(as_of, date);
            (date, (-0.04 * t).exp())
        })
        .filter(|(date, _)| *date > as_of)
        .collect();
    // Both curves are anchored at the valuation date, as the market requires.
    let discount = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(as_of, &pillars).expect("ordered"),
    );
    let nodes: Vec<(Date, f64)> = (0..14)
        .map(|i| (d(2026 + i, 1, 1), 300.0 * 1.025_f64.powi(i)))
        .collect();
    let inflation = Inflation::Piecewise(
        PiecewiseInflation::new(
            as_of,
            &nodes,
            LevelInterpolation::Linear,
            DayCountFraction::Act365Fixed,
        )
        .expect("curve"),
    );
    MarketContext::new(as_of)
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount))
        .with_inflation_curve(INDEX, Arc::new(inflation))
}

fn valued<P: Priceable<f64> + PricingRiskFactors, T>(
    product: &P,
    market: &MarketContext,
    read: impl Fn(&P, &helixrs::PricingView<'_, f64>) -> T,
) -> T {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    read(product, &resolved)
}

fn npv<P: Priceable<f64> + PricingRiskFactors>(product: &P, market: &MarketContext) -> f64 {
    valued(product, market, |p, v| p.npv(v).expect("prices"))
}

/// Matures Saturday 4 October 2031.
fn saturday_swap() -> ZeroCouponInflationSwap {
    ZeroCouponInflationSwap::new(
        usd(),
        INDEX,
        d(2026, 10, 1),
        d(2031, 10, 4),
        NOTIONAL,
        0.024,
        3,
    )
}

fn rolled(swap: ZeroCouponInflationSwap) -> ZeroCouponInflationSwap {
    swap.with_payment_calendar(center("USNY"), BusinessDayConvention::Following)
}

#[test]
fn a_saturday_maturity_pays_monday_and_observes_saturday() {
    let plain = saturday_swap();
    let swap = rolled(saturday_swap());
    assert_eq!(plain.payment_date(), d(2031, 10, 4), "no calendar, no roll");
    assert_eq!(swap.payment_date(), d(2031, 10, 6));
    assert_eq!(swap.final_payment_date(), Some(d(2031, 10, 6)));

    let m = market(d(2026, 10, 1));
    let ratio =
        |s: &ZeroCouponInflationSwap| valued(s, &m, |p, v| p.index_ratio(v).expect("ratio"));
    assert_eq!(
        ratio(&swap),
        ratio(&plain),
        "rolling the payment moves no observation"
    );

    // Observing the rolled Monday instead would read a different level.
    let monday = ZeroCouponInflationSwap::new(
        usd(),
        INDEX,
        d(2026, 10, 1),
        d(2031, 10, 6),
        NOTIONAL,
        0.024,
        3,
    );
    assert_ne!(
        ratio(&monday),
        ratio(&plain),
        "the fixture must tell the two days apart"
    );

    // The values differ by the discount factor between the two days alone.
    let df = |date| valued(&plain, &m, |_, v| v.disc.discount(date).expect("df"));
    let expected = npv(&plain, &m) / df(d(2031, 10, 4)) * df(d(2031, 10, 6));
    let got = npv(&swap, &m);
    assert!((got - expected).abs() < 1e-6, "{got} vs {expected}");
    assert_ne!(got, npv(&plain, &m));
}

#[test]
fn a_swap_valued_between_maturity_and_payment_is_still_owed() {
    let m = market(d(2031, 10, 4));
    assert_eq!(npv(&saturday_swap(), &m), 0.0, "unrolled, it has paid");
    assert_ne!(
        npv(&rolled(saturday_swap()), &m),
        0.0,
        "rolled, it pays on Monday"
    );
    assert_eq!(npv(&rolled(saturday_swap()), &market(d(2031, 10, 6))), 0.0);
}

#[test]
fn a_year_on_year_period_end_on_a_weekend_pays_rolled_and_observes_unadjusted() {
    // Each 4 October boundary: 2031's is a Saturday.
    let plain = YoyInflationSwap::new(
        usd(),
        INDEX,
        d(2026, 10, 4),
        d(2031, 10, 4),
        NOTIONAL,
        0.024,
        3,
    );
    let swap = plain
        .clone()
        .with_payment_calendar(center("USNY"), BusinessDayConvention::Following);
    assert_eq!(swap.dates, plain.dates, "the boundaries stay unadjusted");
    assert_eq!(swap.payment_date(d(2031, 10, 4)), d(2031, 10, 6));
    assert_eq!(swap.final_payment_date(), Some(d(2031, 10, 6)));

    let m = market(d(2026, 10, 1));
    // Observing on rolled dates would move the daily-interpolated reads.
    let observed_rolled = YoyInflationSwap::from_dates(
        usd(),
        INDEX,
        plain.dates.iter().map(|&e| swap.payment_date(e)).collect(),
        NOTIONAL,
        0.024,
        3,
    );
    let par = |s: &YoyInflationSwap| valued(s, &m, |p, v| p.par_rate(v).expect("par"));
    assert_ne!(
        par(&observed_rolled),
        par(&plain),
        "the fixture must tell the days apart"
    );

    // Rolled payments with unadjusted observations: each period's amount is
    // the plain swap's, discounted to its rolled date.
    let df = |date| valued(&plain, &m, |_, v| v.disc.discount(date).expect("df"));
    let ratio = |a, b| {
        valued(&plain, &m, |p, v| {
            v.observed_index_level(&p.index, 3, b, "t").expect("level")
                / v.observed_index_level(&p.index, 3, a, "t").expect("level")
        })
    };
    let expected: f64 = plain
        .periods()
        .into_iter()
        .map(|(a, b, tau)| (ratio(a, b) - 1.0 - 0.024) * NOTIONAL * tau * df(swap.payment_date(b)))
        .sum();
    let got = npv(&swap, &m);
    assert!((got - expected).abs() < 1e-6, "{got} vs {expected}");
}

#[test]
fn without_a_payment_calendar_nothing_moves() {
    let m = market(d(2026, 10, 1));
    let zc = saturday_swap();
    let df = valued(&zc, &m, |_, v| v.disc.discount(d(2031, 10, 4)).expect("df"));
    let ratio = valued(&zc, &m, |p, v| p.index_ratio(v).expect("ratio"));
    let expected = ((ratio - 1.0) * NOTIONAL - zc.fixed_amount(0.024)) * df;
    assert_eq!(npv(&zc, &m), expected);
}

#[test]
fn both_swaps_report_their_unadjusted_contract_dates() {
    let expected = vec![("base_date", d(2026, 10, 1)), ("maturity", d(2031, 10, 4))];
    assert_eq!(saturday_swap().contract_dates(), expected);
    assert_eq!(rolled(saturday_swap()).contract_dates(), expected);

    let yoy = YoyInflationSwap::new(
        usd(),
        INDEX,
        d(2026, 10, 1),
        d(2031, 10, 4),
        NOTIONAL,
        0.024,
        3,
    );
    assert_eq!(yoy.contract_dates(), expected);
    assert_eq!(
        yoy.with_payment_calendar(center("USNY"), BusinessDayConvention::Following)
            .contract_dates(),
        expected
    );
}

#[test]
fn the_rolled_swap_tables_both_rows_on_the_payment_date() {
    let m = market(d(2026, 10, 1));
    let instrument = AnyInstrument::ZeroCouponInflationSwap(Box::new(rolled(saturday_swap())));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    let table = helixrs::instrument_cashflow_records(&instrument, &resolved).expect("a table");
    let column = |c: &str| {
        table
            .iter()
            .find(|(n, _)| *n == c)
            .map(|(_, v)| v.clone())
            .expect("a column")
    };
    let dates = |c: &str| match column(c) {
        helixrs::Column::Date(v) => v,
        _ => panic!("{c} is not a date"),
    };
    let monday = Some(d(2031, 10, 6));
    let saturday = Some(d(2031, 10, 4));
    assert_eq!(dates("payment_date"), [monday, monday]);
    assert_eq!(dates("accrual_end"), [saturday, saturday]);
    let pv: f64 = match column("pv") {
        helixrs::Column::Number(v) => v.iter().sum(),
        _ => panic!("pv is not a number"),
    };
    let value = npv(&rolled(saturday_swap()), &m);
    assert!((pv - value).abs() < 1e-6, "{pv} vs {value}");
}

#[test]
fn act_act_afb_counts_whole_years_between_anniversaries() {
    let afb = DayCountFraction::ActActAfb;
    assert_eq!(afb.year_fraction(d(2026, 10, 1), d(2031, 10, 1)), 5.0);
    assert_eq!(afb.year_fraction(d(2028, 2, 29), d(2033, 2, 28)), 5.0);
}
