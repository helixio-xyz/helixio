//! How the calibration scales, measured.
//!
//! A reverse-mode Newton step records the swap pricing pass on a tape, sweeps
//! the tape backwards and reads one scalar, and the tape each later pillar has
//! to sweep grows with the pillars already solved.
//!
//! Forward mode has no tape to grow. The remaining cost is the pricing itself,
//! which grows because a longer ladder means more coupons, not because anything
//! is being swept: calibration instrument `j` prices a `j`-coupon swap, so the coupon work over a
//! ladder is `Σj ≈ N²/2` whatever the mode.
//!
//! Measured over 5 to 40 pillars: **exponent ≈1.8**, with Newton taking a
//! flat five steps per pillar at every length. The residual super-linearity is
//! that coupon sum; none of it is a sweep.
//!
//! # What this test does and does not assert
//!
//! Wall-clock on a shared machine is noisy, so no timing is asserted here — a
//! timing threshold in a test suite is a flake waiting to happen, and the
//! benches are where it is measured. What *is* asserted is the thing that does
//! not depend on the machine: the solve records no tape statements at any
//! ladder length, so a reverse-mode sweep term is absent by construction rather
//! than by being small.

use crate::common::{d, usd};

use jiff::civil::Date;

use helixrs::{
    AnyInstrument, CalibrationInstrument, CollateralSpec, DayCountFraction, FixingStore, FxRates,
    Period, PeriodUnit, Schedule, VanillaSwap, calibrate_on,
};

use helixrs::Direction;

use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg};

use helixrs::statics::calendars::center;

use helixrs::qad::Tape;

fn reference() -> Date {
    d(2026, 1, 1)
}

/// An `n`-pillar annual ladder — one par swap per year out to `n` years.
fn ladder(n: i32) -> Vec<CalibrationInstrument> {
    (1..=n)
        .map(|years| {
            let sched = Schedule::builder(
                reference(),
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
            // A gently humped curve, so no pillar is trivially flat.
            let rate = 0.0400 - 0.0002 * f64::from(years) + 0.000_01 * f64::from(years * years);
            let swap = VanillaSwap::new(
                fixed_rate_leg(&sched, &terms(Direction::Receive), rate),
                ibor_leg(&sched, &terms(Direction::Pay), "USD-SOFR", 1.0, 0.0),
                usd(),
                "USD-SOFR",
                CollateralSpec::Currency(usd()),
            );
            CalibrationInstrument::par(
                *sched.dates.last().expect("a boundary"),
                AnyInstrument::Vanilla(swap),
                rate,
            )
        })
        .collect()
}

/// No tape statement is recorded, however long
/// the ladder — which is the structural reason no sweep term grows with it.
///
/// A count of zero at every length is a stronger statement than any timing
/// ratio: there is no such term to grow.
#[test]
fn no_ladder_length_records_a_single_statement() {
    let fixings = FixingStore::new();
    let fx = FxRates::new();

    for n in [5, 10, 20, 40] {
        let calibration_instruments = ladder(n);
        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let before = tape.statement_count();
        let out = calibrate_on(
            &helixrs::MarketContext::new(reference())
                .with_fixings(fixings.clone())
                .with_fx_rates(fx.clone()),
            &calibration_instruments,
            &helixrs::CalibrationOptions::default(),
        )
        .expect("a well-posed ladder");
        let after = tape.statement_count();

        assert_eq!(
            before,
            after,
            "a {n}-pillar calibration recorded {} statements",
            after - before
        );
        assert_eq!(out.solves.len(), calibration_instruments.len());
    }
}

/// Newton's step count does not grow with the ladder.
///
/// This is the other half of the scaling. Even with no tape, a solver whose
/// iteration count climbed with the ladder would scale super-linearly in
/// valuations. Each pillar starts from the previous pillar's level and converges
/// in a handful of steps regardless of how many came before it.
#[test]
fn the_step_count_does_not_grow_with_the_ladder() {
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let mut worst_by_length = Vec::new();

    for n in [5, 10, 20, 40] {
        let out = calibrate_on(
            &helixrs::MarketContext::new(reference())
                .with_fixings(fixings.clone())
                .with_fx_rates(fx.clone()),
            &ladder(n),
            &helixrs::CalibrationOptions::default(),
        )
        .expect("a well-posed ladder");
        let worst = out
            .solves
            .iter()
            .map(|s| s.iterations)
            .max()
            .expect("calibration_instruments");
        let total: usize = out.solves.iter().map(|s| s.iterations).sum();
        worst_by_length.push((n, worst, total));
    }

    for (n, worst, total) in &worst_by_length {
        assert!(
            *worst <= 8,
            "a {n}-pillar ladder needed {worst} steps on its hardest pillar"
        );
        // Total work is linear in the ladder: a constant number of steps each.
        let steps = u32::try_from(*total).expect("a modest step count");
        let per_pillar = f64::from(steps) / f64::from(*n);
        assert!(
            per_pillar <= 8.0,
            "a {n}-pillar ladder averaged {per_pillar:.1} steps per pillar"
        );
    }
}
