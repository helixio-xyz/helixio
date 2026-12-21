//! The cashflow table: what an instrument holds, row by row.
//!
//! Two properties carry the rest. The **column vocabulary** is fixed, because
//! the names become public API the moment a caller indexes one. And the `pv`
//! column sums to the instrument's own `npv`, which is what makes the table an
//! explanation of a valuation rather than a second, parallel calculation.
//!
//! The emptiness assertions compare `is_nan()` and `is_none()` rather than
//! equality: an absent number is `NaN`, and `NaN != NaN`, so an equality check
//! would pass whatever the cell held.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::FixingStore;
use helixrs::{
    AnyCoupon, AnyInstrument, Column, Direction, Records, Redemption, swap_builder_on_index,
};
use jiff::civil::Date;

use crate::common::Projections;
use helixrs::Leg;

use helixrs::leg_cashflow_records;
use helixrs::{CASHFLOW_COLUMNS, cashflow_records, instrument_cashflow_records};

use helixrs::{
    CollateralSpec, Curve, MarketContext, PiecewiseDiscount, Priceable, PricingRiskFactors,
    YieldCurve,
};

const ASOF: (i32, u32, u32) = (2023, 1, 31);
const NOTIONAL: f64 = 10_000_000.0;
const QUOTE: f64 = 0.0375;

fn asof() -> Date {
    d(ASOF.0, ASOF.1, ASOF.2)
}

fn flat_curve(rate: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [1i64, 30, 91, 365, 730, 3650]
        .iter()
        .map(|days| {
            let date = asof() + jiff::Span::new().days(*days);
            let t = f64::from(i32::try_from(*days).expect("small")) / 365.0;
            (date, (-rate * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(asof(), &pillars).expect("well ordered"),
    )
}

/// The overnight print for an OIS effective on the valuation date: its first
/// reset, read once published (and projected before).
fn published() -> FixingStore {
    FixingStore::from_observations(&[("USD-SOFR", asof(), 0.0430)]).expect("one observation")
}

fn swap(pays_fixed: bool) -> AnyInstrument {
    let mut builder = swap_builder_on_index(asof(), d(2025, 1, 31), "USD-SOFR")
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(QUOTE);
    if pays_fixed {
        builder = builder.with_side(helixrs::Side::Payer);
    }
    builder.build().expect("well specified")
}

fn market() -> MarketContext {
    let curve = flat_curve(0.0430);
    MarketContext::new(asof())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve.clone()))
        .with_projection("USD-SOFR", Arc::new(curve))
        .with_fixings(published())
}

/// The records for `instrument`, resolved through the ordinary market seam.
fn records_of(instrument: &AnyInstrument, m: &MarketContext) -> Records {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    instrument_cashflow_records(instrument, &resolved).expect("prices")
}

fn numbers<'a>(records: &'a Records, name: &str) -> &'a [f64] {
    match records.iter().find(|(n, _)| *n == name) {
        Some((_, Column::Number(v))) => v,
        _ => panic!("{name} is not a number column"),
    }
}
fn dates<'a>(records: &'a Records, name: &str) -> &'a [Option<Date>] {
    match records.iter().find(|(n, _)| *n == name) {
        Some((_, Column::Date(v))) => v,
        _ => panic!("{name} is not a date column"),
    }
}
fn text<'a>(records: &'a Records, name: &str) -> &'a [String] {
    match records.iter().find(|(n, _)| *n == name) {
        Some((_, Column::Text(v))) => v,
        _ => panic!("{name} is not a text column"),
    }
}

// --- the legs accessor ----------------------------------------------------------

/// The row order is part of the answer: a table whose legs came back in a
/// different order each call could not be reconciled against anything.
#[test]
fn the_leg_order_is_declared_and_stable() {
    let s = swap(false);
    let first = s.legs().expect("a swap has legs");
    let second = s.legs().expect("a swap has legs");
    assert_eq!(first.len(), 2);
    for (a, b) in first.iter().zip(second.iter()) {
        assert!(std::ptr::eq(*a, *b), "the same legs in the same order");
    }
    // Fixed leg first, as the product declares.
    let AnyInstrument::Ois(ois) = &s else {
        panic!("an OIS")
    };
    assert!(std::ptr::eq(first[0], &raw const ois.fixed));
    assert!(std::ptr::eq(first[1], &raw const ois.floating));
}

/// A product with no schedule reports `None`, which is not the same as a leg
/// whose coupons are all in the past.
#[test]
fn a_product_with_no_schedule_reports_none_not_empty() {
    let fx = AnyInstrument::FxForward(helixrs::FxForward::new(
        "EUR".parse().expect("a currency"),
        usd(),
        1_000_000.0,
        1.10,
        d(2026, 1, 5),
    ));
    assert!(fx.legs().is_none(), "an FX forward holds no leg");

    // An empty leg is `Some(..)` holding a leg with no coupons — a different
    // answer, and the one `None` must be distinguishable from.
    let empty = Leg::new(vec![], Direction::Receive);
    assert_eq!(empty.coupons().len(), 0);
    let bare = AnyInstrument::Ois(helixrs::OvernightIndexedSwap::new(
        empty.clone(),
        empty,
        usd(),
        "USD-SOFR",
        CollateralSpec::Currency(usd()),
    ));
    let legs = bare
        .legs()
        .expect("an OIS reports its legs even when empty");
    assert!(legs.iter().all(|l| l.coupons().is_empty()));
}

// --- the table ------------------------------------------------------------------

#[test]
fn every_column_is_parallel_and_named_in_order() {
    let records = records_of(&swap(false), &market());
    let names: Vec<&str> = records.iter().map(|(n, _)| *n).collect();
    assert_eq!(names, CASHFLOW_COLUMNS.to_vec(), "the column vocabulary");

    let rows = records.len();
    assert!(rows > 0);
    for (name, column) in &records {
        assert_eq!(column.len(), rows, "{name} is a different length");
    }
}

/// `kind` is read from the coupon, not from the leg — a leg's own
/// classification is pay-or-receive and says nothing about fixed-or-floating.
#[test]
fn the_coupon_supplies_its_own_kind() {
    let records = records_of(&swap(false), &market());
    let kinds: std::collections::BTreeSet<&str> =
        text(&records, "kind").iter().map(String::as_str).collect();
    assert!(kinds.contains("Fixed"));
    assert!(kinds.contains("Overnight"));

    let directions: std::collections::BTreeSet<&str> = text(&records, "direction")
        .iter()
        .map(String::as_str)
        .collect();
    assert_eq!(directions.len(), 2, "a swap pays one leg and receives one");
}

/// The amount belongs to the coupon and the sign belongs to the leg.
#[test]
fn the_sign_lives_on_the_pv_not_the_amount() {
    let m = market();
    let receiver = records_of(&swap(false), &m);
    let payer = records_of(&swap(true), &m);

    assert_eq!(
        numbers(&receiver, "amount"),
        numbers(&payer, "amount"),
        "the amounts are the coupons' own and do not move with the side"
    );
    for (r, p) in numbers(&receiver, "pv").iter().zip(numbers(&payer, "pv")) {
        assert!(
            (r + p).abs() < 1e-9,
            "the pvs are negatives: {r} against {p}"
        );
    }
}

/// The table explains the valuation rather than recomputing it.
#[test]
fn the_pv_column_sums_to_the_instruments_npv() {
    let m = market();
    let instrument = swap(false);
    let records = records_of(&instrument, &m);
    let total: f64 = numbers(&records, "pv").iter().sum();

    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    let npv = Priceable::npv(&instrument, &resolved).expect("prices");

    assert!(
        (total - npv).abs() < 1e-6,
        "the rows sum to {total}, the instrument is worth {npv}"
    );
}

/// A cell with no value is empty, and the row is still there.
#[test]
fn absent_cells_are_empty_not_omitted() {
    let records = records_of(&swap(false), &market());
    let kinds = text(&records, "kind");
    let fixing = dates(&records, "fixing_date");
    let mut fixed_rows = 0;
    for (i, kind) in kinds.iter().enumerate() {
        if kind == "Fixed" {
            assert!(fixing[i].is_none(), "a fixed coupon has no fixing date");
            fixed_rows += 1;
        }
    }
    assert!(fixed_rows > 0, "the fixture has fixed coupons");

    // Every row carries a payment date, whatever else is empty.
    for date in dates(&records, "payment_date") {
        assert!(date.is_some());
    }
}

/// A redemption accrues over nothing and pays no rate, so four of its cells are
/// empty — and `NaN != NaN`, so this checks `is_nan` rather than equality.
#[test]
fn a_redemption_row_is_present_with_empty_accrual_and_rate() {
    let leg = Leg::new(
        vec![AnyCoupon::Redemption(Redemption {
            payment_date: d(2025, 1, 31),
            payment_ordinal: helixrs::dates::ordinal(d(2025, 1, 31)),
            amount: NOTIONAL,
            currency: usd(),
        })],
        Direction::Receive,
    );
    let curve = flat_curve(0.0430);
    let store = FixingStore::new();
    let records = cashflow_records::<f64>(
        &[&leg],
        &curve.view::<f64>(),
        &Projections::none(),
        &store.view::<f64>(),
        asof(),
    )
    .expect("a redemption needs no projection");

    assert_eq!(records.len(), 1, "the row is present");
    assert_eq!(text(&records, "kind")[0], "Redemption");
    assert!(dates(&records, "accrual_start")[0].is_none());
    assert!(dates(&records, "accrual_end")[0].is_none());
    assert!(
        numbers(&records, "rate")[0].is_nan(),
        "a redemption pays an amount, not a rate — reporting 0 would read as a 0% coupon"
    );
    assert!((numbers(&records, "amount")[0] - NOTIONAL).abs() < 1e-9);
}

/// A missing historical fixing fails the whole table.
///
/// A partial table with one silently projected rate in it is a wrong number
/// presented as a right one.
#[test]
fn a_missing_historical_fixing_fails_the_whole_table() {
    // Effective the business day before valuation, so its first reset is
    // history rather than today's (which projects until it prints).
    let instrument = swap_builder_on_index(d(2023, 1, 30), d(2025, 1, 30), "USD-SOFR")
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(QUOTE)
        .build()
        .expect("well specified");
    let m = market().with_fixings(FixingStore::new());
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    let outcome = instrument_cashflow_records(&instrument, &resolved);
    assert!(
        outcome.is_err(),
        "a reset that has passed and was never published is reported, not projected"
    );
}

// --- one writer, two entry points --------------------------------------------

/// The leg-level entry point emits the same columns, in the same order, as the
/// instrument-level one — because it *is* the instrument-level one.
///
/// Read off two live tables rather than off `CASHFLOW_COLUMNS` twice: comparing
/// the constant to itself would pass however the producer had forked.
#[test]
fn the_leg_and_instrument_tables_are_one_column_definition() {
    let instrument = swap(false);
    let m = market();
    let instrument_table = records_of(&instrument, &m);

    let legs = instrument.legs().expect("a swap has legs");
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    let leg_table = leg_cashflow_records(
        legs[0],
        &resolved.disc,
        &Projections::of("USD-SOFR", resolved.projection() as &dyn YieldCurve<f64>),
        &resolved.fixings,
        resolved.as_of,
    )
    .expect("prices");

    let names = |r: &Records| r.iter().map(|(n, _)| (*n).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        names(&leg_table),
        names(&instrument_table),
        "the two entry points emit different columns"
    );
    assert_eq!(
        names(&leg_table),
        CASHFLOW_COLUMNS
            .iter()
            .map(|n| (*n).to_owned())
            .collect::<Vec<_>>(),
        "neither table is the declared column vocabulary"
    );
}

/// The leg-level table over one leg is that leg's rows out of the whole
/// instrument's table — the same numbers, not merely the same headings.
#[test]
fn the_leg_table_is_that_legs_rows_of_the_instruments() {
    let instrument = swap(false);
    let m = market();
    let whole = records_of(&instrument, &m);

    let legs = instrument.legs().expect("a swap has legs");
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    let first = leg_cashflow_records(
        legs[0],
        &resolved.disc,
        &Projections::of("USD-SOFR", resolved.projection() as &dyn YieldCurve<f64>),
        &resolved.fixings,
        resolved.as_of,
    )
    .expect("prices");

    let rows = first.len();
    assert!(rows > 0, "the first leg has coupons");
    assert!(
        rows < whole.len(),
        "the fixture's instrument must carry more than one leg, or this asserts nothing"
    );
    // The leading rows of the whole table are the first leg's, in order.
    for column in ["notional", "year_fraction", "rate", "amount", "pv"] {
        let (whole_col, leg_col) = (numbers(&whole, column), numbers(&first, column));
        for (i, value) in leg_col.iter().enumerate() {
            assert!(
                value.to_bits() == whole_col[i].to_bits(),
                "{column} row {i} differs between the leg table and the instrument's"
            );
        }
    }
}
