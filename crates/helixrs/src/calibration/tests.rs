use super::sensitivity::check_quotes;
use super::{CalibrationError, CalibrationInstrument, Tolerance, calibrate, calibrate_with};
use crate::curves::interp::Interpolation;

/// The product that skips zero factors is the full product bit for bit:
/// signed zeros, cancellations to zero, and rows of `b` holding an
/// infinity or a NaN (never skipped) included.
#[test]
fn skipping_zero_factors_is_the_full_product_bit_for_bit() {
    let full = |a: &[Vec<f64>], b: &[Vec<f64>]| -> Vec<Vec<f64>> {
        let m = b.first().map_or(0, Vec::len);
        a.iter()
            .map(|row| {
                let mut out = vec![0.0; m];
                for (x, brow) in row.iter().zip(b) {
                    for (o, y) in out.iter_mut().zip(brow) {
                        *o += x * y;
                    }
                }
                out
            })
            .collect()
    };
    let a = vec![
        vec![0.0, 1.5, -0.0, 2.0],
        vec![-0.0, 0.0, 0.0, 0.0],
        vec![1.0, -1.0, 0.0, 0.0],
        vec![0.0, 0.0, 3.0, -0.0],
    ];
    let b = vec![
        vec![-2.0, 0.5, -0.0],
        vec![2.0, -0.5, 0.0],
        vec![f64::INFINITY, 1.0, -1.0],
        vec![-0.0, f64::NAN, 4.0],
    ];
    let bits = |m: Vec<Vec<f64>>| -> Vec<Vec<u64>> {
        m.into_iter()
            .map(|r| r.into_iter().map(f64::to_bits).collect())
            .collect()
    };
    assert_eq!(bits(super::provenance::matmul(&a, &b)), bits(full(&a, &b)));
    let finite: Vec<Vec<f64>> = b[..2].to_vec();
    let a2: Vec<Vec<f64>> = a.iter().map(|r| r[..2].to_vec()).collect();
    assert_eq!(
        bits(super::provenance::matmul(&a2, &finite)),
        bits(full(&a2, &finite))
    );
}
use crate::cashflows::coupons::Direction;
use crate::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg};
use crate::curves::discount::YieldCurve;
use crate::curves::family::Curve;
use crate::instruments::AnyInstrument;
use crate::instruments::rates::VanillaSwap;
use crate::market::context::{CollateralSpec, Priceable, PricingView};
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::FxRates;
use crate::qad::Tape;
use crate::statics::calendars::center;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;
use crate::statics::schedules::Schedule;
use crate::statics::time::period::{Period, PeriodUnit};
use jiff::civil::Date;

const IDX: &str = "USD-SOFR";

fn d(y: i32, m: u32, day: u32) -> Date {
    crate::dates::from_ymd(y, m, day).expect("valid date")
}
pub(super) fn r() -> Date {
    d(2026, 1, 1)
}
fn usd() -> Currency {
    "USD".parse().expect("a currency")
}

/// A par swap maturing in `years`, quoted at `rate`.
fn par_swap(years: i32, rate: f64) -> (Date, AnyInstrument) {
    let maturity = d(2026 + years, 1, 1);
    let sched = Schedule::builder(
        r(),
        maturity,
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
    let swap = VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), rate),
        ibor_leg(&sched, &terms(Direction::Pay), IDX, 1.0, 0.0),
        usd(),
        IDX,
        CollateralSpec::Currency(usd()),
    );
    // The last schedule boundary is the pillar this calibration instrument determines.
    let pillar = *sched.dates.last().expect("a boundary");
    (pillar, AnyInstrument::Vanilla(swap))
}

pub(super) fn ladder(quotes: &[(i32, f64)]) -> Vec<CalibrationInstrument> {
    quotes
        .iter()
        .map(|(years, rate)| {
            let (pillar, instrument) = par_swap(*years, *rate);
            CalibrationInstrument::par(pillar, instrument, *rate)
        })
        .collect()
}

fn quotes() -> Vec<(i32, f64)> {
    vec![
        (1, 0.0410),
        (2, 0.0395),
        (3, 0.0388),
        (5, 0.0382),
        (7, 0.0384),
        (10, 0.0390),
    ]
}

/// What a solved pillar may leave on this module's ten-million-notional
/// ladder. The default residual tolerance (per unit of the calibration instrument's money
/// scale, one for these par calibration instruments) asks for less money than ten million's
/// f64 arithmetic can express, so the solve runs to the arithmetic's
/// floor — a few parts in 1e10 — and the honest bound is that floor with
/// headroom, not the tolerance.
const TEN_MILLION_FLOOR: f64 = 1e-8;

/// A NaN in the quote block is a failed check, not a passed one: a
/// non-finite read-back is a quote mismatch and a non-finite diagonal is
/// an insensitive pillar. Under a plain comparison both would pass, and
/// the NaN ladder would come back under `Ok`.
#[test]
fn a_nan_quote_block_is_refused_by_name() {
    let calibration_instruments = ladder(&quotes());
    let n = calibration_instruments.len();
    let identity: Vec<Vec<f64>> = (0..n)
        .map(|i| (0..n).map(|j| f64::from(u8::from(i == j))).collect())
        .collect();
    let read_back: Vec<f64> = calibration_instruments.iter().map(|r| r.quote).collect();
    assert!(
        check_quotes(
            &read_back,
            &identity,
            &calibration_instruments,
            Tolerance::default()
        )
        .is_ok()
    );

    let mut nan_diagonal = identity.clone();
    nan_diagonal[2][2] = f64::NAN;
    assert!(matches!(
        check_quotes(
            &read_back,
            &nan_diagonal,
            &calibration_instruments,
            Tolerance::default()
        ),
        Err(CalibrationError::Insensitive { pillar: 2, .. })
    ));

    let mut nan_read_back = read_back.clone();
    nan_read_back[1] = f64::NAN;
    assert!(matches!(
        check_quotes(
            &nan_read_back,
            &identity,
            &calibration_instruments,
            Tolerance::default()
        ),
        Err(CalibrationError::QuoteMismatch { pillar: 1, .. })
    ));
}

/// The defining property: the solved curve reprices every calibration instrument to par.
///
/// Not "close to par" — to the solver's own tolerance, on the same seam the
/// solve used. A calibration that returned a curve failing this would have
/// converged to something, but not to the ladder it was given.
#[test]
fn the_solved_curve_reprices_every_calibration_instrument_to_par() {
    let calibration_instruments = ladder(&quotes());
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let out = calibrate(
        r(),
        &calibration_instruments,
        &fixings,
        &fx,
        Tolerance::default(),
        Interpolation::LogLinear,
    )
    .expect("a well-posed ladder");

    let curve = Curve::Piecewise(out.curve.clone());
    for (i, calibration_instrument) in calibration_instruments.iter().enumerate() {
        let view = PricingView::<f64>::discounted_by(
            crate::market::context::unresolved_collateral(),
            &curve,
            &fixings,
            &fx,
        );
        let npv: f64 = Priceable::npv(&*calibration_instrument.instrument, &view).expect("prices");
        assert!(
            npv.abs() < 1e-8,
            "calibration instrument {i} ({}) reprices to {npv}, not par",
            calibration_instrument.pillar
        );
    }
    assert_eq!(out.solves.len(), calibration_instruments.len());
}

/// The curve is monotone in the sense a positive-rate ladder implies:
/// discount factors fall with maturity.
#[test]
fn the_solved_curve_discounts_monotonically() {
    let calibration_instruments = ladder(&quotes());
    let out = calibrate(
        r(),
        &calibration_instruments,
        &FixingStore::new(),
        &FxRates::new(),
        Tolerance::default(),
        Interpolation::LogLinear,
    )
    .expect("a well-posed ladder");
    let curve = Curve::Piecewise(out.curve);
    let view = curve.view::<f64>();
    let mut prev = 1.0_f64;
    for calibration_instrument in &calibration_instruments {
        let df: f64 = view
            .discount(calibration_instrument.pillar)
            .expect("prices");
        assert!(
            df < prev && df > 0.0,
            "discount factor at {} was {df}, not below {prev}",
            calibration_instrument.pillar
        );
        prev = df;
    }
}

/// No tape is recorded and no reverse sweep runs during a solve.
///
/// The measurement is taken with a recording **open**, so an accidental
/// reverse-mode path inside the solver would have somewhere to record to and
/// would show up immediately. The solver puts nothing on the tape.
#[test]
fn the_solve_records_nothing() {
    let calibration_instruments = ladder(&quotes());
    let fixings = FixingStore::new();
    let fx = FxRates::new();

    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let before = tape.statement_count();
    let out = calibrate(
        r(),
        &calibration_instruments,
        &fixings,
        &fx,
        Tolerance::default(),
        Interpolation::LogLinear,
    )
    .expect("a well-posed ladder");
    let after = tape.statement_count();

    assert_eq!(
        before,
        after,
        "the calibration recorded {} statements",
        after - before
    );
    // And it did real work, so the count is not zero by doing nothing.
    assert!(out.solves.iter().all(|s| s.iterations >= 1));
}

/// Newton on a well-posed calibration instrument converges in a handful of steps. If this
/// starts creeping the solve has stopped being Newton and become bisection
/// with extra arithmetic.
#[test]
fn each_pillar_converges_in_a_few_steps() {
    let out = calibrate(
        r(),
        &ladder(&quotes()),
        &FixingStore::new(),
        &FxRates::new(),
        Tolerance::default(),
        Interpolation::LogLinear,
    )
    .expect("a well-posed ladder");
    for s in &out.solves {
        assert!(
            s.iterations <= 8,
            "pillar {} took {} steps",
            s.pillar,
            s.iterations
        );
    }
}

/// A round trip: calibrate a ladder, read the par rates back off the solved
/// curve, and get the quotes that went in.
#[test]
fn the_solved_curve_returns_the_quotes_it_was_given() {
    let quotes = quotes();
    let calibration_instruments = ladder(&quotes);
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let out = calibrate(
        r(),
        &calibration_instruments,
        &fixings,
        &fx,
        Tolerance::default(),
        Interpolation::LogLinear,
    )
    .expect("a well-posed ladder");
    let curve = Curve::Piecewise(out.curve);

    for ((_, quoted), calibration_instrument) in quotes.iter().zip(&calibration_instruments) {
        let view = PricingView::<f64>::discounted_by(
            crate::market::context::unresolved_collateral(),
            &curve,
            &fixings,
            &fx,
        );
        let par: f64 =
            Priceable::par_rate(&*calibration_instrument.instrument, &view).expect("prices");
        assert!(
            (par - quoted).abs() < 1e-10,
            "par rate {par} vs the quote {quoted}"
        );
    }
}

#[test]
fn a_malformed_ladder_is_reported() {
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    assert!(matches!(
        calibrate(
            r(),
            &[],
            &fixings,
            &fx,
            Tolerance::default(),
            Interpolation::LogLinear
        ),
        Err(CalibrationError::Malformed(_))
    ));

    // Pillars out of order.
    let mut calibration_instruments = ladder(&[(1, 0.041), (2, 0.0395)]);
    calibration_instruments.swap(0, 1);
    assert!(matches!(
        calibrate(
            r(),
            &calibration_instruments,
            &fixings,
            &fx,
            Tolerance::default(),
            Interpolation::LogLinear
        ),
        Err(CalibrationError::OverlappingPillars { .. })
    ));
}

/// A budget too small to converge is reported, naming the pillar — not
/// returned as a curve that reprices nothing.
#[test]
fn a_pillar_that_does_not_converge_is_named() {
    let tight = Tolerance {
        residual: 1e-14,
        step: 1e-18,
        max_iterations: 1,
        max_backtracks: 30,
        max_sweeps: 50,
    };
    let err = calibrate(
        r(),
        &ladder(&quotes()),
        &FixingStore::new(),
        &FxRates::new(),
        tight,
        Interpolation::LogLinear,
    )
    .expect_err("one step cannot converge from a flat start");
    match err {
        CalibrationError::NoConvergence { pillar, .. } => assert_eq!(pillar, 0),
        other => panic!("wrong error: {other}"),
    }
}

/// The ladder is recoverable from the result: one entry per calibration instrument, in solve
/// order, carrying the maturity and the quote it was built at — and as many
/// entries as the curve has parameters, which is what the pin-time check
/// relies on.
#[test]
fn a_converged_ladder_is_recoverable_from_the_result() {
    let quotes = quotes();
    let calibration_instruments = ladder(&quotes);
    let out = calibrate(
        r(),
        &calibration_instruments,
        &FixingStore::new(),
        &FxRates::new(),
        Tolerance::default(),
        Interpolation::LogLinear,
    )
    .expect("a well-posed ladder");

    let ladder = out
        .provenance
        .ladder()
        .expect("a recording scheme reports one");
    let entries = ladder.entries();
    assert_eq!(entries.len(), calibration_instruments.len());
    assert_eq!(ladder.len(), out.curve.parameters().len());
    for (entry, (calibration_instrument, (_, rate))) in entries
        .iter()
        .zip(calibration_instruments.iter().zip(quotes.iter()))
    {
        assert_eq!(entry.maturity, calibration_instrument.pillar);
        assert_eq!(entry.quote, *rate);
    }
}

/// Every scheme solves the same ladder, and the curve returned reprices
/// every calibration instrument — which is the whole claim, since a global scheme's
/// sequential pass does not solve anything.
///
/// The sweep counts are not pinned: a bound on them is a bound on the
/// solver's luck rather than on its correctness.
#[test]
fn every_scheme_solves_the_ladder_and_reprices_it() {
    use crate::curves::discount::YieldCurve;
    let calibration_instruments = ladder(&quotes());
    let (fixings, fx) = (FixingStore::new(), FxRates::new());
    let tol = Tolerance::default();
    for scheme in Interpolation::ALL {
        let solved = calibrate(r(), &calibration_instruments, &fixings, &fx, tol, scheme)
            .unwrap_or_else(|e| panic!("{scheme} did not solve: {e}"));
        assert_eq!(solved.curve.interpolation(), scheme);
        // Every calibration instrument reprices on the returned curve.
        for s in &solved.solves {
            assert!(
                s.residual.abs() <= TEN_MILLION_FLOOR,
                "{scheme} pillar {}: residual {} exceeds {}",
                s.pillar,
                s.residual,
                TEN_MILLION_FLOOR
            );
        }
        // And the curve is a curve: positive, decreasing discount factors.
        let view = solved.curve.view::<f64>();
        let mut prev = 1.0;
        for k in 1..=40 {
            let df: f64 = view
                .discount(d(2026, 1, 1) + jiff::Span::new().days(k * 90))
                .expect("prices");
            assert!(df > 0.0 && df <= prev + 1e-12, "{scheme} at {k}: {df}");
            prev = df;
        }
    }
}

/// A local scheme converges in the sequential pass, so it needs no sweeps;
/// a global one pays for the fit in sweeps.
#[test]
fn a_local_ladder_needs_no_sweeps_and_a_global_one_does() {
    let calibration_instruments = ladder(&quotes());
    let (fixings, fx) = (FixingStore::new(), FxRates::new());
    let tol = Tolerance::default();
    let local = calibrate(
        r(),
        &calibration_instruments,
        &fixings,
        &fx,
        tol,
        Interpolation::LogLinear,
    )
    .expect("solves");
    assert_eq!(
        local.sweeps, 0,
        "this ladder is triangular under a local scheme"
    );
    let global = calibrate(
        r(),
        &calibration_instruments,
        &fixings,
        &fx,
        tol,
        Interpolation::NaturalCubic,
    )
    .expect("solves");
    assert!(
        global.sweeps > 0,
        "a spline fit that took no sweep did not fit anything"
    );
}

/// The dual-curve form solves under a spline too: the projection curve is
/// the one under solve, and the caller's discount curve is passive
/// whatever scheme it happens to carry.
#[test]
fn the_dual_curve_form_solves_under_a_spline() {
    let calibration_instruments = ladder(&quotes());
    let (fixings, fx) = (FixingStore::new(), FxRates::new());
    let tol = Tolerance::default();
    let disc = calibrate(
        r(),
        &calibration_instruments,
        &fixings,
        &fx,
        tol,
        Interpolation::LogLinear,
    )
    .expect("the discount ladder");
    let discount = Curve::Piecewise(disc.curve.clone());
    for scheme in [Interpolation::NaturalCubic, Interpolation::MonotoneConvex] {
        let proj = calibrate_with(
            r(),
            &calibration_instruments,
            &discount,
            &fixings,
            &fx,
            tol,
            scheme,
        )
        .unwrap_or_else(|e| panic!("{scheme} did not solve: {e}"));
        assert_eq!(proj.curve.interpolation(), scheme);
        for s in &proj.solves {
            assert!(
                s.residual.abs() <= TEN_MILLION_FLOOR,
                "{scheme} pillar {}: residual {}",
                s.pillar,
                s.residual
            );
        }
    }
}

/// A fit that will not settle fails by name, and returns no curve.
///
/// A spline ladder is squeezed to one sweep, which it cannot finish in.
/// The point is the shape of the failure: it names the scheme and the
/// sweep count, because under a global scheme the fit is what failed —
/// not one pillar's Newton solve, which is what `NoConvergence` reports.
#[test]
fn a_fit_that_will_not_settle_fails_by_name() {
    let calibration_instruments = ladder(&quotes());
    let (fixings, fx) = (FixingStore::new(), FxRates::new());
    // Squeeze the *fit*, not the pillar solves: `max_sweeps` alone.
    let squeezed = Tolerance {
        max_sweeps: 1,
        ..Tolerance::default()
    };
    let err = calibrate(
        r(),
        &calibration_instruments,
        &fixings,
        &fx,
        squeezed,
        Interpolation::NaturalCubic,
    )
    .expect_err("one sweep cannot settle a spline fit");
    let CalibrationError::SweepsExhausted {
        scheme,
        sweeps,
        residual,
        ..
    } = err
    else {
        panic!("expected a sweep failure, got {err}");
    };
    assert_eq!(scheme, Interpolation::NaturalCubic);
    assert_eq!(sweeps, 1);
    assert!(residual.abs() > 0.0);
    assert!(err.to_string().contains("naturalcubic"), "{err}");
    assert!(err.to_string().contains("did not settle"), "{err}");
}

/// A refusing scheme solves and withholds; a recording one solves and
/// reports. The curve is sound either way — the residual that produced it
/// was exact — and only what it implies for par risk is unstatable. No
/// scheme currently refuses, so today every scheme takes the reporting arm.
#[test]
fn a_scheme_reports_its_jacobian_or_its_refusal() {
    let calibration_instruments = ladder(&quotes());
    let (fixings, fx) = (FixingStore::new(), FxRates::new());
    let tol = Tolerance::default();
    for scheme in Interpolation::ALL {
        let solved = calibrate(r(), &calibration_instruments, &fixings, &fx, tol, scheme)
            .unwrap_or_else(|e| panic!("{scheme} did not solve: {e}"));
        if let Some(reason) = scheme.adjoint_refusal() {
            assert!(
                solved.provenance.ladder().is_none(),
                "{scheme} reported a Jacobian it cannot compute"
            );
            assert_eq!(solved.provenance.refusal(), Some(reason));
            // The curve itself is whole: it reprices its ladder.
            for s in &solved.solves {
                assert!(s.residual.abs() <= tol.residual);
            }
        } else {
            let ladder = solved
                .provenance
                .ladder()
                .unwrap_or_else(|| panic!("{scheme} withheld a Jacobian it can compute"));
            assert_eq!(ladder.len(), solved.curve.parameters().len());
            assert!(solved.provenance.refusal().is_none());
        }
    }
}

/// The undamped reference path fixes the parameters and iteration counts.
/// Zero backtracks confirm that the solver takes every step in full.
#[test]
fn a_converging_ladder_is_untouched_by_damping() {
    let calibration_instruments = ladder(&quotes());
    let (fixings, fx) = (FixingStore::new(), FxRates::new());
    // Use the reference tolerance. Below the rounding floor the solver can
    // legitimately damp the last step.
    let tol = Tolerance {
        residual: 1e-8,
        ..Tolerance::default()
    };
    // Reference parameters for full Newton steps.
    let recorded: [(&str, [f64; 6]); 2] = [
        (
            "loglinear",
            [
                -0.041_058_893_079_041_585,
                -0.078_692_845_140_222_19,
                -0.115_829_964_192_058_34,
                -0.189_897_360_067_766_28,
                -0.267_607_604_555_316_46,
                -0.388_834_164_625_320_3,
            ],
        ),
        (
            "linearzero",
            [
                -0.041_058_893_079_041_585,
                -0.078_692_845_140_222_19,
                -0.115_829_964_192_058_34,
                // The last bit of these three moved when a converged
                // pillar took one polishing step; the path to them did not.
                -0.189_885_898_435_958_4,
                -0.267_600_538_620_765_55,
                -0.388_862_410_407_721_74,
            ],
        ),
    ];
    for (code, want) in recorded {
        let scheme = Interpolation::ALL
            .into_iter()
            .find(|s| s.code() == code)
            .expect("a known scheme");
        let solved =
            calibrate(r(), &calibration_instruments, &fixings, &fx, tol, scheme).expect("solves");
        // Recorded on macOS, where the release gates run, and held to
        // the bit there. Another platform's `exp` and `ln` round the
        // last digits differently, and there the path is held to eleven
        // digits, which a damped step would still move.
        if cfg!(target_os = "macos") {
            assert_eq!(solved.curve.parameters(), &want, "{code} moved");
        } else {
            assert_eq!(solved.curve.parameters().len(), want.len(), "{code} moved");
            for (got, want) in solved.curve.parameters().iter().zip(want) {
                assert!(
                    (got - want).abs() <= 1e-11 * want.abs(),
                    "{code} moved: {got} vs {want}"
                );
            }
        }
        assert_eq!(solved.sweeps, 0, "{code} swept");
        for s in &solved.solves {
            assert_eq!(s.iterations, 4, "{code} pillar {} moved", s.pillar);
            assert_eq!(
                s.backtracks, 0,
                "{code} pillar {} damped a step it should have taken whole",
                s.pillar
            );
        }
    }
}

/// Every scheme solves this ladder with full Newton steps: none of them
/// backtracks.
#[test]
fn no_scheme_damps_a_step_on_this_ladder() {
    let calibration_instruments = ladder(&quotes());
    let (fixings, fx) = (FixingStore::new(), FxRates::new());
    // Keep the tolerance above the ladder's rounding noise so that the
    // final full step does not trigger damping solely from rounding.
    let tol = Tolerance {
        residual: 1e-8,
        ..Tolerance::default()
    };
    // Every interpolation scheme should solve this ladder without backtracking.
    for scheme in Interpolation::ALL {
        let solved = calibrate(r(), &calibration_instruments, &fixings, &fx, tol, scheme)
            .unwrap_or_else(|e| panic!("{scheme} does not carry its ladder: {e}"));
        let taken: usize = solved.solves.iter().map(|s| s.backtracks).sum();
        assert_eq!(
            taken, 0,
            "{scheme} damped a step on a ladder that never needed it"
        );
    }
}

#[test]
fn requoting_requires_one_quote_per_calibration_instrument() {
    let inputs = ladder(&[(1, 0.03), (2, 0.04)]);
    let result = super::bootstrap::requoted_calibration_instruments(&inputs, &[0.03]);
    assert!(matches!(
        result,
        Err(CalibrationError::Malformed(
            "each calibration instrument needs one quote"
        ))
    ));
}
