//! What the coefficient seam costs, counted rather than timed.
//!
//! The seam's claim is structural, so the evidence should be too: a **local**
//! scheme solves nothing and allocates nothing when a curve is lifted, and a
//! **global** scheme pays once at the lift and nothing per query. A stopwatch
//! would answer both questions with noise on this machine; a counting
//! allocator answers them exactly.
//!
//! A global scheme solves its coefficients once per
//! lift.

use crate::common::alloc::allocations_during;
use crate::common::d;
use helixrs::{Interpolation, PiecewiseDiscount, YieldCurve};
use jiff::civil::Date;

/// A curve of `n` pillars, so cost can be watched against the pillar count.
fn curve(scheme: Interpolation, n: usize) -> PiecewiseDiscount {
    let pillars: Vec<(Date, f64)> = (1..=n)
        .map(|k| {
            let t = f64::from(u32::try_from(k).expect("small")) / 4.0;
            (
                d(2026 + i32::try_from(k).expect("small"), 1, 1),
                (-0.04 * t).exp(),
            )
        })
        .collect();
    PiecewiseDiscount::from_discount_factors(d(2026, 1, 1), &pillars)
        .expect("well formed")
        .with_interpolation(scheme)
        .expect("usable parameters")
}

fn query_dates() -> Vec<Date> {
    (0..100_i32)
        .map(|k| {
            let m = u32::try_from(1 + k % 12).expect("in range");
            let day = u32::try_from(1 + k % 28).expect("in range");
            d(2027 + k % 8, m, day)
        })
        .collect()
}

/// A local scheme is untouched by the seam: lifting allocates nothing at all.
#[test]
fn a_local_scheme_lifts_without_allocating() {
    for scheme in Interpolation::ALL {
        if scheme.is_global() {
            continue;
        }
        let c = curve(scheme, 40);
        for _ in 0..64 {
            std::hint::black_box(c.view::<f64>());
        }
        let ((), allocations) = allocations_during(|| {
            let v = c.view::<f64>();
            std::hint::black_box(v.discount(d(2030, 6, 1)).expect("prices"));
        });
        assert_eq!(
            allocations, 0,
            "{scheme} allocated {allocations} times on a lift; a local scheme must borrow"
        );
    }
}

/// A global scheme pays at the lift and nothing per query — the property that
/// keeps a spline off the hot path.
#[test]
fn a_global_scheme_pays_once_at_the_lift_and_nothing_per_query() {
    let dates = query_dates();
    for scheme in Interpolation::ALL {
        if !scheme.is_global() {
            continue;
        }
        let c = curve(scheme, 40);
        let v = c.view::<f64>();
        for at in &dates {
            std::hint::black_box(v.discount(*at).expect("prices"));
        }
        // The queries themselves: the coefficients are already solved.
        let ((), allocations) = allocations_during(|| {
            for at in &dates {
                std::hint::black_box(v.discount(*at).expect("prices"));
            }
        });
        assert_eq!(
            allocations,
            0,
            "{scheme} allocated {allocations} times across {} queries; \
             the solve belongs to the lift",
            dates.len()
        );
    }
}

/// The per-lift solve does not grow its allocation count with the pillar
/// count: it is one solve, not one per pillar.
#[test]
fn the_per_lift_solve_is_one_pass_not_one_per_pillar() {
    for scheme in Interpolation::ALL {
        if !scheme.is_global() {
            continue;
        }
        let mut counts = Vec::new();
        for n in [10_usize, 80] {
            let c = curve(scheme, n);
            for _ in 0..64 {
                std::hint::black_box(c.view::<f64>());
            }
            let ((), allocations) = allocations_during(|| {
                std::hint::black_box(c.view::<f64>());
            });
            counts.push(allocations);
        }
        assert_eq!(
            counts[0], counts[1],
            "{scheme} allocated {counts:?} for 10 and 80 pillars; the solve should be \
             a fixed number of passes over a growing vector, not more passes"
        );
    }
}

/// A mixed curve costs what a single-scheme one costs: nothing per query, and
/// a per-lift solve that does not grow with the pillar count.
///
/// The two sides are solved independently over roughly half the knots each, so
/// the work is one solve's worth split in two rather than two solves' worth.
/// That is asserted the only way it can be without a stopwatch: by counting.
#[test]
fn a_mixed_curve_allocates_nothing_per_query() {
    let dates = query_dates();
    for (short, long) in [
        (Interpolation::LogLinear, Interpolation::NaturalCubic),
        (Interpolation::NaturalCubic, Interpolation::MonotoneConvex),
        (
            Interpolation::ForwardFlat,
            Interpolation::TensionSpline { sigma: 2.0 },
        ),
    ] {
        let c = curve(short, 40);
        let changeover = c.pillar_dates()[20];
        let c = c
            .with_long_interpolation(long, changeover)
            .expect("a pillar of this curve");
        let v = c.view::<f64>();
        for at in &dates {
            std::hint::black_box(v.discount(*at).expect("prices"));
        }
        let ((), allocations) = allocations_during(|| {
            for at in &dates {
                std::hint::black_box(v.discount(*at).expect("prices"));
            }
        });
        assert_eq!(
            allocations,
            0,
            "{short}/{long} allocated {allocations} times across {} queries; \
             both sides' shifts belong to the lift",
            dates.len()
        );
    }
}

/// The per-lift cost of a mixed curve does not grow with the pillar count
/// either: still a fixed number of passes over growing vectors.
#[test]
fn a_mixed_lift_is_a_fixed_number_of_passes() {
    for (short, long) in [
        (Interpolation::LogLinear, Interpolation::NaturalCubic),
        (Interpolation::NaturalCubic, Interpolation::NaturalCubic),
    ] {
        let mut counts = Vec::new();
        for n in [10_usize, 80] {
            let c = curve(short, n);
            let changeover = c.pillar_dates()[n / 2];
            let c = c
                .with_long_interpolation(long, changeover)
                .expect("a pillar");
            for _ in 0..64 {
                std::hint::black_box(c.view::<f64>());
            }
            let ((), allocations) = allocations_during(|| {
                std::hint::black_box(c.view::<f64>());
            });
            counts.push(allocations);
        }
        assert_eq!(
            counts[0], counts[1],
            "{short}/{long} allocated {counts:?} for 10 and 80 pillars"
        );
    }
}
