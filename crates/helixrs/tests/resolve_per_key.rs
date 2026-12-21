//! A book resolves each distinct risk-factor key once.
//!
//! A thousand swaps on one collateral and one index resolve
//! once; two indices resolve twice; and the grouped valuation is the
//! per-trade valuation bit for bit, in the passive and the reverse mode.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::Direction;
use helixrs::{
    AnyInstrument, Curve, DayCountFraction, Period, PeriodUnit, PiecewiseDiscount, Schedule,
    VanillaSwap,
};

use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg};

use helixrs::statics::calendars::center;

use helixrs::qad::{Adjoint, Tape};
use helixrs::{Book, CollateralSpec, MarketContext, Trade};

fn curve() -> Arc<Curve> {
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            d(2026, 1, 1),
            &[
                (d(2027, 1, 1), 0.9700),
                (d(2029, 1, 1), 0.9000),
                (d(2031, 1, 1), 0.8400),
                (d(2036, 1, 1), 0.7000),
            ],
        )
        .expect("well formed"),
    ))
}

fn swap(years: i32, index: &str) -> VanillaSwap {
    let sched = Schedule::builder(
        d(2026, 1, 1),
        d(2026 + years, 1, 1),
        Period::new(1, PeriodUnit::Year),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule");
    let terms = |direction| LegTerms {
        notional: 10_000_000.0,
        day_count: DayCountFraction::Act360,
        currency: usd(),
        direction,
        payment: PaymentRule::none(),
    };
    VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), 0.03),
        ibor_leg(&sched, &terms(Direction::Pay), index, 1.0, 0.0),
        usd(),
        index,
        CollateralSpec::Currency(usd()),
    )
}

fn book(n: usize, indices: &[&str]) -> Book {
    Book::of(
        (0..n)
            .map(|i| {
                let years = 2 + i32::from(u8::try_from(i % 9).expect("below nine"));
                let index = indices[i % indices.len()];
                Trade::new(
                    format!("swap-{i}"),
                    AnyInstrument::Vanilla(swap(years, index)),
                    1.0,
                )
            })
            .collect(),
    )
}

fn market(indices: &[&str]) -> MarketContext {
    let mut m =
        MarketContext::new(d(2026, 1, 1)).with_discount(CollateralSpec::Currency(usd()), curve());
    for index in indices {
        m = m.with_projection(*index, curve());
    }
    m
}

#[test]
fn a_thousand_swaps_on_one_key_resolve_once() {
    let market = market(&["USD-SOFR"]);
    let book = book(1000, &["USD-SOFR"]);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let npv = book.npv_with(&view).expect("prices");
    assert!(npv.is_finite());
    assert_eq!(view.resolutions(), 1, "one key, one resolution");
}

#[test]
fn distinct_keys_resolve_separately() {
    let indices = ["USD-SOFR", "USD-SOFR-TERM-3M"];
    let market = market(&indices);
    let book = book(100, &indices);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let _ = book.npv_with(&view).expect("prices");
    assert_eq!(view.resolutions(), 2, "two keys, two resolutions");
}

#[test]
fn the_grouped_valuation_is_the_ungrouped_valuation() {
    let indices = ["USD-SOFR", "USD-SOFR-TERM-3M"];
    let market = market(&indices);
    let book = book(90, &indices);

    // Passive.
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let grouped: f64 = book.npv_with(&view).expect("prices");
    let mut ungrouped = 0.0_f64;
    for trade in book.trades() {
        ungrouped += view.npv(trade).expect("prices");
    }
    assert_eq!(
        grouped.to_bits(),
        ungrouped.to_bits(),
        "{grouped} vs {ungrouped}"
    );

    // Reverse mode: the same statements, the same value, the same adjoints.
    let mut tape = Tape::<f64>::empty();
    let (grouped_r, grouped_risk) = book.risk_with(&market, &mut tape).expect("risks");
    let (ungrouped_r, ungrouped_risk) = {
        let mut tape = Tape::<f64>::empty();
        helixrs::risk_with(&market, &mut tape, |view| {
            let mut total = Adjoint::<f64>::from(0.0);
            for trade in book.trades() {
                total += view.npv(trade)?;
            }
            Ok(total)
        })
        .expect("risks")
    };
    assert_eq!(grouped_r.to_bits(), ungrouped_r.to_bits());
    assert_eq!(grouped_risk.entries(), ungrouped_risk.entries());
}

/// Each entry of the book's resolution table carries the declaration it was
/// resolved for, so the table is one column rather than a key and a value kept
/// in step by hand.
///
/// The property is observable from outside the table: resolve each distinct key
/// a book declares and every resulting view reports that same key back. A table
/// that stored the key separately could disagree with its own entries; one whose
/// entries *are* their keys cannot.
#[test]
fn a_resolved_view_is_its_own_key() {
    use helixrs::PricingRiskFactors;

    let market = market(&["USD-SOFR", "USD-EFFR"]);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");

    for index in ["USD-SOFR", "USD-EFFR"] {
        let swap = swap(5, index);
        let declared = swap.risk_factors().expect("declares");
        let resolved = view.resolve(&declared).expect("resolves");
        assert_eq!(
            resolved.factors, declared,
            "a resolved view reported a declaration other than the one it was \
             resolved for, on {index}"
        );
    }
}
