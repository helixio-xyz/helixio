//! A book's risk pass against its single-tape reference.
//!
//! The reference is [`Book::risk_with`] on one tape the test owns: one
//! recording of every trade and one sweep. Whatever the convenience entries
//! do to a large book, they are held to it here.

use crate::common::{d, usd};
use helixrs::Direction;
use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg};
use helixrs::statics::calendars::center;
use helixrs::{
    AnyInstrument, Book, CollateralSpec, Curve, DayCountFraction, MarketContext, Period,
    PeriodUnit, PiecewiseDiscount, RiskVector, Schedule, Trade, VanillaSwap,
};
use std::sync::Arc;

/// A USD market of one curve with eight pillars out to thirty years.
pub(crate) fn market() -> MarketContext {
    let reference = d(2026, 1, 1);
    let curve = Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            reference,
            &[
                (d(2027, 1, 1), 0.9700),
                (d(2028, 1, 1), 0.9350),
                (d(2029, 1, 1), 0.9000),
                (d(2031, 1, 1), 0.8400),
                (d(2033, 1, 1), 0.7800),
                (d(2036, 1, 1), 0.7000),
                (d(2046, 1, 1), 0.5000),
                (d(2056, 1, 1), 0.3600),
            ],
        )
        .expect("well formed"),
    ));
    MarketContext::new(reference)
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&curve))
        .with_projection("USD-SOFR", curve)
}

/// Trade `i` of the books below: a swap of `2 + i % longest` years, its
/// notional, rate and side varying with `i` so no two blocks sum alike.
pub(crate) fn swap(i: usize, longest: usize) -> AnyInstrument {
    let reference = d(2026, 1, 1);
    let years = 2 + i32::try_from(i % longest).expect("a short ladder");
    let sched = Schedule::builder(
        reference,
        d(2026 + years, 1, 1),
        Period::new(1, PeriodUnit::Year),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule");
    let step = f64::from(u32::try_from(i % 97).expect("below 97"));
    let (receive, pay) = if i.is_multiple_of(3) {
        (Direction::Pay, Direction::Receive)
    } else {
        (Direction::Receive, Direction::Pay)
    };
    let terms = |direction| LegTerms {
        notional: 1_000_000.0 + 1_000.0 * step,
        day_count: DayCountFraction::Act360,
        currency: usd(),
        direction,
        payment: PaymentRule::none(),
    };
    AnyInstrument::Vanilla(VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(receive), 0.02 + 0.0002 * step),
        ibor_leg(&sched, &terms(pay), "USD-SOFR", 1.0, 0.0),
        usd(),
        "USD-SOFR",
        CollateralSpec::Currency(usd()),
    ))
}

/// A book of `n` such swaps, none longer than `longest + 1` years.
pub(crate) fn book(n: usize, longest: usize) -> Book {
    Book::of(
        (0..n)
            .map(|i| Trade::new(format!("swap-{i}"), swap(i, longest), 1.0))
            .collect(),
    )
}

/// The single-tape reference: every trade on one recording, one sweep.
pub(crate) fn single_tape(book: &Book, market: &MarketContext) -> (f64, RiskVector) {
    let mut tape = helixrs::qad::Tape::<f64>::empty();
    book.risk_with(market, &mut tape).expect("risks")
}

/// Whether `a` and `b` agree to the tolerance a blocked pass is held to
/// against the single tape: twelve digits, or 1e-9 where the reference is
/// zero.
fn agree(a: f64, b: f64) -> bool {
    if b == 0.0 {
        a.abs() <= 1e-9
    } else {
        (a - b).abs() <= 1e-12 * b.abs()
    }
}

/// A book small enough for one pass is risked exactly as the reference is:
/// the same value and the same derivatives, to the bit.
#[test]
fn a_small_book_is_the_single_tape_pass() {
    let market = market();
    for n in [1, 200, 256] {
        let book = book(n, 29);
        let (value, risk) = single_tape(&book, &market);
        let (again, convenient) = book.risk_on(&market).expect("risks");
        assert_eq!(value.to_bits(), again.to_bits(), "{n} trades");
        assert_eq!(risk.entries(), convenient.entries(), "{n} trades");
    }
}

/// The value a risk pass returns is the passive value, bit for bit, on a
/// book of several thousand trades: from the single tape, and from the pass
/// split into blocks.
#[test]
fn the_value_of_a_risk_pass_is_the_passive_value() {
    let market = market();
    let book = book(5_000, 29);
    let passive = book.npv_on(&market).expect("values");
    let (value, risk) = single_tape(&book, &market);
    assert_eq!(value.to_bits(), passive.to_bits());
    assert_eq!(
        risk.len(),
        16,
        "one derivative per pillar under each of the two roles"
    );
    let (blocked, _) = book.risk_on(&market).expect("risks");
    assert_eq!(blocked.to_bits(), passive.to_bits());
}

/// A book of several blocks is risked to the single tape's derivatives: the
/// same labelled inputs, each derivative within rounding of the reference.
#[test]
fn a_blocked_pass_agrees_with_the_single_tape() {
    let market = market();
    for n in [257, 1_025, 5_000] {
        let book = book(n, 29);
        let (_, reference) = single_tape(&book, &market);
        let (_, blocked) = book.risk_on(&market).expect("risks");
        assert_eq!(blocked.len(), reference.len(), "{n} trades");
        for (ours, theirs) in blocked.entries().iter().zip(reference.entries()) {
            assert_eq!(ours.id, theirs.id, "{n} trades");
            assert!(
                agree(ours.value, theirs.value),
                "{n} trades, {:?}: {:e} against the single tape's {:e}",
                ours.id,
                ours.value,
                theirs.value
            );
        }
    }
}

/// The same pass twice is the same bits.
#[test]
fn a_blocked_pass_repeats_to_the_bit() {
    let market = market();
    let book = book(5_000, 29);
    let (first_value, first) = book.risk_on(&market).expect("risks");
    let (second_value, second) = book.risk_on(&market).expect("risks");
    assert_eq!(first_value.to_bits(), second_value.to_bits());
    assert_eq!(first.entries(), second.entries());
}

/// No trade reaches past its last cashflow: a pillar no block touched is
/// reported with no risk at all, as the single tape reports it, not with a
/// sum of rounding.
#[test]
fn a_pillar_no_trade_reaches_has_no_row() {
    let market = market();
    // Swaps of two to five years: nothing past the 2031 pillar but the
    // bracket's far end, 2033.
    let book = book(5_000, 4);
    let (_, reference) = single_tape(&book, &market);
    let (_, blocked) = book.risk_on(&market).expect("risks");
    let ids =
        |risk: &RiskVector| -> Vec<_> { risk.entries().iter().map(|e| e.id.clone()).collect() };
    assert_eq!(ids(&blocked), ids(&reference));
    assert!(blocked.len() < 16, "the long pillars carry no row");
}

/// A report's rows on a large book are the blocked pass's, and a report of
/// values alone is the passive value with no pass at all.
#[test]
fn a_report_of_values_alone_is_the_passive_value() {
    use helixrs::presets::{DV01, NPV};
    let market = market();
    for n in [200, 5_000] {
        let book = book(n, 29);
        let passive = book.npv_on(&market).expect("values");
        let only = book.report_on(&market, &[NPV]).expect("reports");
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].value.to_bits(), passive.to_bits(), "{n} trades");
        // Beside a derivative the value comes from the risk pass, and is the
        // same number.
        let both = book.report_on(&market, &[NPV, DV01]).expect("reports");
        assert_eq!(both[0].value.to_bits(), passive.to_bits(), "{n} trades");
        assert!(both.len() >= 2);
        // Through a tape the caller owns, too.
        let mut tape = helixrs::qad::Tape::<f64>::empty();
        let taped = helixrs::report(&book, &market, &mut tape, &[NPV]).expect("reports");
        assert_eq!(taped, only);
    }
    let empty = Book::default();
    let rows = empty.report_on(&market, &[NPV]).expect("reports");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].value.to_bits(), 0.0_f64.to_bits());
}

/// A swap projecting off an index the market does not hold.
fn unpriceable(index: &str) -> AnyInstrument {
    let AnyInstrument::Vanilla(good) = swap(1, 9) else {
        unreachable!("the fixture builds vanilla swaps");
    };
    AnyInstrument::Vanilla(VanillaSwap::new(
        good.fixed.clone(),
        good.floating.clone(),
        usd(),
        index,
        CollateralSpec::Currency(usd()),
    ))
}

/// Two trades fail, one in the first block and one in the last: the pass
/// fails with the first block's, the earliest in booking order, as the
/// single tape does.
#[test]
fn a_blocked_pass_fails_with_the_earliest_trades_error() {
    let market = market();
    let mut trades: Vec<Trade> = (0..5_000)
        .map(|i| Trade::new(format!("swap-{i}"), swap(i, 29), 1.0))
        .collect();
    trades[700] = Trade::new("early", unpriceable("USD-ABSENT-EARLY"), 1.0);
    trades[4_900] = Trade::new("late", unpriceable("USD-ABSENT-LATE"), 1.0);
    let book = Book::of(trades);
    let mut tape = helixrs::qad::Tape::<f64>::empty();
    let reference = book.risk_with(&market, &mut tape).unwrap_err().to_string();
    assert!(reference.contains("USD-ABSENT-EARLY"), "{reference}");
    for _ in 0..8 {
        let blocked = book.risk_on(&market).unwrap_err().to_string();
        assert_eq!(blocked, reference);
    }
}
