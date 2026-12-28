//! Mode routing at the market seam: the mode a valuation runs in follows the
//! *shape* of the derivative it needs, and nothing else.
//!
//! Three shapes, three routes, one pricing body.
//!
//! - **No derivative** — value the market passively. Nothing is recorded because
//!   nothing active exists to record.
//! - **One input, one output** — seed that input and take one forward pass. This
//!   is the shape a sequential calibration solve has. In reverse mode it would
//!   mean recording the whole swap-pricing pass onto a tape and sweeping all of
//!   it to read back one number; here it costs one forward pass and no tape at
//!   all, which the statement counts below measure rather than assert.
//! - **Many inputs, one output** — record once, seed the output once, sweep once.
//!
//! And **second order** is the forward route with a second-order mode
//! substituted: the same seeded lift, the same pricing body, one more derivative
//! off the result. Nothing about the product or the market changes.
//!
//! Every route is checked to agree with the others where they overlap, and the
//! second-order route against a bump oracle.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::Direction;
use helixrs::{
    AnyInstrument, Calibrated, CalibrationInstrument, CollateralSpec, Curve, CurveId,
    DayCountFraction, JacobianEngine, MarketContext, MarketInputId, Period, PeriodUnit,
    PiecewiseDiscount, Schedule, VanillaSwap, calibrate_on, npv, risk_with,
};
use jiff::civil::Date;

use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg};

use helixrs::statics::calendars::center;

use helixrs::qad::{Adjoint, FirstOrderForward, SecondOrderForward, Tape};

const IDX: &str = "USD-SOFR";
const NOTIONAL: f64 = 10_000_000.0;

fn reference() -> Date {
    d(2026, 1, 1)
}

/// The curve's pillars and their discount factors.
const PILLARS: [(i32, u32, u32, f64); 4] = [
    (2027, 1, 1, 0.9700),
    (2029, 1, 1, 0.9000),
    (2031, 1, 1, 0.8400),
    (2036, 1, 1, 0.7000),
];

fn fixture_curve() -> Curve {
    let pillars: Vec<(Date, f64)> = PILLARS
        .iter()
        .map(|(y, m, day, df)| (d(*y, *m, *day), *df))
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(reference(), &pillars).expect("well formed"),
    )
}

/// The fixture's swap.
fn fixture_swap() -> VanillaSwap {
    let sched = Schedule::builder(
        reference(),
        d(2031, 1, 1),
        Period::new(1, PeriodUnit::Year),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule");
    let terms = |direction| LegTerms {
        notional: NOTIONAL,
        day_count: DayCountFraction::Act360,
        currency: usd(),
        direction,
        payment: PaymentRule::none(),
    };
    VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), 0.0300),
        ibor_leg(&sched, &terms(Direction::Pay), IDX, 1.0, 0.0),
        usd(),
        IDX,
        CollateralSpec::Currency(usd()),
    )
}

/// The fixture's market: **one** curve, pinned under both roles.
///
/// The fixture is single-curve — its projection falls back to its discount
/// curve — and this is what that means at the seam. One `Arc`, two roles, so a
/// stored pillar becomes two lifted parameters and moving "the pillar" means
/// moving both. That is not an artefact to work around: it is why the risk
/// ladder can tell a collateral move from a forward move even when one curve
/// answers both, and it is what [`MarketContext::lift_directional`] exists for.
fn fixture_market() -> MarketContext {
    let curve = Arc::new(fixture_curve());
    MarketContext::new(reference())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&curve))
        .with_projection(IDX, curve)
}

/// The flat indices of the lifted parameters that are pillar `i` of the one
/// stored curve — one per role it is pinned under.
fn pillar_indices(market: &MarketContext, pillar: usize) -> Vec<usize> {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let date = {
        let (y, m, day, _) = PILLARS[pillar];
        d(y, m, day)
    };
    view.input_ids()
        .into_iter()
        .enumerate()
        .filter(|(_, id)| {
            matches!(
                id,
                MarketInputId::CurveNode { curve, date: at, .. }
                    if *at == date
                        && matches!(curve, CurveId::Discount(_) | CurveId::Projection(_))
            )
        })
        .map(|(i, _)| i)
        .collect()
}

/// A direction that moves every index in `at` by one unit.
fn direction(market: &MarketContext, at: &[usize]) -> Vec<f64> {
    let mut v = vec![0.0; market.parameter_count()];
    for i in at {
        v[*i] = 1.0;
    }
    v
}

/// The swap's value in mode `R` under `lifted`.
macro_rules! priced {
    ($market:expr, $lifted:expr, $swap:expr) => {{
        let view = $market.view(&$lifted).expect("its own layout");
        view.npv(&$swap).expect("prices")
    }};
}

// --- the value-only route ----------------------------------------------------

/// Value-only pricing activates no tape and records nothing.
#[test]
fn a_value_only_pass_records_nothing() {
    let m = fixture_market();
    let book = [AnyInstrument::Vanilla(fixture_swap())];
    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let before = tape.statement_count();
    let npv = npv(&m, &book).expect("prices");
    assert!(npv.is_finite());
    assert_eq!(tape.statement_count(), before);
}

// --- the forward route -------------------------------------------------------

/// A one-input, one-output derivative is taken in forward mode, and **no tape
/// is recorded and no sweep runs** while it is.
///
/// Measured inside an open recording, so the claim is not "we did not call the
/// tape" but "the tape saw nothing" — a forward-mode scalar has no slot to
/// record against, which is a property of the mode rather than a discipline the
/// caller has to keep.
#[test]
fn a_seeded_forward_pass_records_no_statements() {
    let m = fixture_market();
    let swap = fixture_swap();
    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let before = tape.statement_count();

    for pillar in 0..PILLARS.len() {
        let dir = direction(&m, &pillar_indices(&m, pillar));
        let lifted = m
            .lift_directional::<FirstOrderForward<f64>>(&dir)
            .expect("its own length");
        let priced: FirstOrderForward<f64> = priced!(m, lifted, swap);
        assert!(priced.value().is_finite());
        assert!(priced.first_derivative().is_finite());
    }

    assert_eq!(
        tape.statement_count(),
        before,
        "a forward-mode solve recorded onto the open tape"
    );
}

/// The forward route and the reverse route answer the same question with the
/// same number.
///
/// The point of routing by shape is that the *answer* does not depend on the
/// route — only its cost does. A one-input derivative that disagreed with the
/// corresponding row of the gradient would mean one of the two lifts was
/// installing different parameters.
#[test]
fn the_forward_and_reverse_routes_agree() {
    let m = fixture_market();
    let swap = fixture_swap();
    let book = [AnyInstrument::Vanilla(swap.clone())];

    let mut tape = Tape::<f64>::empty();
    let (npv, risk) = risk_with(&m, &mut tape, |view| {
        let mut total = Adjoint::from(0.0);
        for trade in &book {
            total += view.npv(trade)?;
        }
        Ok(total)
    })
    .expect("prices");

    for pillar in 0..PILLARS.len() {
        let indices = pillar_indices(&m, pillar);
        assert_eq!(indices.len(), 2, "one curve, two roles");

        let lifted = m
            .lift_directional::<FirstOrderForward<f64>>(&direction(&m, &indices))
            .expect("its own length");
        let forward: FirstOrderForward<f64> = priced!(m, lifted, swap);
        assert_eq!(forward.value(), npv, "the routes priced differently");

        // The reverse route reports the pillar once per role; moving the stored
        // pillar moves both, so the directional derivative is their sum.
        let ids = {
            let l = m.lift::<f64>();
            let v = m.view(&l).expect("its own layout");
            v.input_ids()
        };
        let reverse: f64 = indices
            .iter()
            .map(|i| risk.get(&ids[*i]).unwrap_or(0.0))
            .sum();
        let tol = forward.first_derivative().abs().max(1.0) * 1e-12;
        assert!(
            (forward.first_derivative() - reverse).abs() < tol,
            "pillar {pillar}: forward {} vs reverse {reverse}",
            forward.first_derivative()
        );
    }
}

// --- the second-order route -------------------------------------------------

/// One pricing body serves first and second order.
///
/// Checks that the *first* derivative the second-order mode reports is the
/// same number the first-order mode reports. A second-order path with its
/// own arithmetic would show up here before it showed up in a gamma nobody
/// has a fixture for.
#[test]
fn one_body_serves_both_orders() {
    let m = fixture_market();
    let swap = fixture_swap();
    for pillar in 0..PILLARS.len() {
        let dir = direction(&m, &pillar_indices(&m, pillar));
        let first: FirstOrderForward<f64> = {
            let lifted = m
                .lift_directional::<FirstOrderForward<f64>>(&dir)
                .expect("its own length");
            priced!(m, lifted, swap)
        };
        let second: SecondOrderForward<f64> = {
            let lifted = m
                .lift_directional::<SecondOrderForward<f64>>(&dir)
                .expect("its own length");
            priced!(m, lifted, swap)
        };
        // The **value** is bit-identical across modes — that is the guarantee,
        // and it is asserted exactly.
        assert_eq!(first.value(), second.value());
        // The **derivative** is not, and should not be claimed to be: a
        // second-order mode carries its first derivative through arithmetic that
        // also propagates the second, so the two agree to a few ulps rather than
        // to the bit. Asserting equality here would be asserting something the
        // design never promised, and it would fail on an unrelated reassociation.
        assert!(
            close(first.first_derivative(), second.first_derivative(), 1e-13),
            "pillar {pillar}: {} vs {}",
            first.first_derivative(),
            second.first_derivative()
        );
    }
}

/// The recorded second derivative agrees with a central difference of the first.
///
/// The fixture is anchored to this oracle, and so is the route that reproduces
/// it — checked here through the market lift rather than through a hand-built
/// pricing view, so a market that installed the wrong parameters would fail even
/// though the fixture's own test passed.
#[test]
fn the_second_derivative_agrees_with_a_bump_oracle() {
    let m = fixture_market();
    let swap = fixture_swap();
    let h = 1e-5;

    for pillar in 0..PILLARS.len() {
        let indices = pillar_indices(&m, pillar);
        let dir = direction(&m, &indices);

        let exact: SecondOrderForward<f64> = {
            let lifted = m
                .lift_directional::<SecondOrderForward<f64>>(&dir)
                .expect("its own length");
            priced!(m, lifted, swap)
        };

        // The first derivative either side, in forward mode, differenced.
        let moved = |sign: f64| -> f64 {
            let mut lifted = m
                .lift_directional::<FirstOrderForward<f64>>(&dir)
                .expect("its own length");
            for i in &indices {
                let x = lifted.parameters()[*i];
                lifted.parameters_mut()[*i] =
                    FirstOrderForward::with_derivative(x.value() + sign * h, x.first_derivative());
            }
            let priced: FirstOrderForward<f64> = priced!(m, lifted, swap);
            priced.first_derivative()
        };
        let fd = (moved(1.0) - moved(-1.0)) / (2.0 * h);
        assert!(
            close(exact.second_derivative(), fd, 1e-6),
            "pillar {pillar}: exact {} vs bumped {fd}",
            exact.second_derivative()
        );
    }
}

/// Relative agreement, floored so a genuinely small number is not compared
/// against noise.
fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() / b.abs().max(1.0) < tol
}

/// A direction of the wrong length is refused, not truncated.
#[test]
fn a_mis_sized_direction_is_refused() {
    let m = fixture_market();
    let err = m
        .lift_directional::<FirstOrderForward<f64>>(&[1.0])
        .expect_err("this market has more than one parameter");
    assert!(format!("{err}").contains("free parameter"), "{err}");
}

/// A non-comment line that names the K-direction mode.
fn names_the_multi_direction_mode(line: &str) -> bool {
    !line.trim_start().starts_with("//") && line.contains("MultiDirectionForward")
}

/// The K-direction forward dual evaluates a full gradient over `n` inputs in
/// `⌈n/K⌉` tape-free passes. The manifest below lists the consumers that
/// need this shape. A new consumer requires a review of mode selection.
///
/// The calibration Jacobian relates `n` quotes to `n` pillars. Small ladders
/// use the direction engine. Larger ones use one reverse recording unless a
/// recording is already open, in which case the direction engine avoids nesting.
/// The calibration's provenance reports the selected engine. In the
/// forty-pillar benchmark, eight directions added 140% to the solve time and
/// a single direction added 575%.
///
/// The scan exempts the type definition in `qad/` and the `Scalar`
/// implementation in `core/scalar.rs`.
#[test]
fn the_multi_direction_mode_reaches_exactly_the_entry_points_it_is_routed_to() {
    use std::path::{Path, PathBuf};

    fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace = manifest
        .parent()
        .and_then(Path::parent)
        .expect("the crate sits two levels below the workspace root");

    // Library sources only: `src/`, both crates. Tests and benches are where
    // the mode is legitimately instantiated, so they are not scanned.
    let mut sources = Vec::new();
    for krate in ["helixrs", "helixio"] {
        rust_sources(
            &workspace.join("crates").join(krate).join("src"),
            &mut sources,
        );
    }
    assert!(
        sources.len() > 50,
        "the walk reached {} files, which is too few to be scanning the library",
        sources.len()
    );

    // The admitting file and the defining module are exempt; every other file
    // that names the mode is a consumer.
    let definition_site = workspace.join("crates/helixrs/src/qad");
    let mentions: Vec<String> = sources
        .iter()
        .filter(|p| p.file_name().is_some_and(|n| n != "scalar.rs"))
        .filter(|p| !p.starts_with(&definition_site))
        .filter(|p| {
            std::fs::read_to_string(p)
                .is_ok_and(|text| text.lines().any(names_the_multi_direction_mode))
        })
        // Spelled with `/` whatever the platform's separator, as `routed` is.
        .map(|p| {
            p.strip_prefix(workspace)
                .unwrap_or(p)
                .display()
                .to_string()
                .replace('\\', "/")
        })
        .collect();

    // The consumers, by path. Adding to this list is a decision about the
    // mode's routing, which is what naming them here forces.
    //
    // Each presents the shape the mode exists for — many inputs, many outputs,
    // wanted as a whole matrix, with no tape to be opened. The fit's is
    // `∂price/∂β` over a form's parameters, which is the calibration Jacobian's
    // shape with the pillars swapped for coefficients. The Hull-White
    // piecewise fit's is `∂P_k/∂σ_j`, the strip's lower-triangular price
    // Jacobian, read in blocks of pieces rather than one seed per column.
    // Each SABR slice needs all strike residuals against two or three free
    // parameters. Three directions give that rectangular Jacobian in one pass,
    // including when an ATM quote fixes the volatility and one direction is idle.
    // A listed SVI slice is the same shape with five parameters, and the joint
    // SSVI fit reads each quote against the four its smile depends on.
    // The Bermudan quote vector uses two directions to carry both parameters of
    // the joint fit through one tree. Piecewise fits reuse the same tile.
    let routed = [
        "crates/helixrs/src/calibration/listed_vol.rs",
        "crates/helixrs/src/calibration/sabr.rs",
        "crates/helixrs/src/calibration/sensitivity.rs",
        "crates/helixrs/src/curves/fit.rs",
        "crates/helixrs/src/market/pricers/swaptions/portfolio.rs",
        "crates/helixrs/src/models/hw_calibration.rs",
    ];

    let unexpected: Vec<&String> = mentions
        .iter()
        .filter(|m| !routed.contains(&m.as_str()))
        .collect();
    assert!(
        unexpected.is_empty(),
        "the K-lane mode reaches an entry point it is not routed to; revisit \
         the mode split rather than adding to the list:\n  {}",
        unexpected
            .iter()
            .map(|m| m.as_str())
            .collect::<Vec<_>>()
            .join("\n  ")
    );
    for routed in routed {
        assert!(
            mentions.iter().any(|m| m == routed),
            "{routed} is listed as a K-lane consumer but no longer names the mode; \
             drop it from the list rather than leaving the manifest stale"
        );
    }
}

// --- the Jacobian engine route -----------------------------------------------
//
// The calibration Jacobian is routed by size: at most `REVERSE_FROM` pillars
// take the K-direction engine, larger ladders one reverse recording — unless a
// recording is already open on the thread, which routes any size to the
// K-direction engine so a calibration never nests a recording. The route a ladder
// took is on its provenance, which is what these assert on.

/// An `n`-pillar annual par ladder on the fixture's conventions.
fn par_ladder(n: i32) -> Vec<CalibrationInstrument> {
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
            let rate = 0.0400 - 0.0002 * f64::from(years) + 0.000_01 * f64::from(years * years);
            let terms = |direction| LegTerms {
                notional: NOTIONAL,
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
            CalibrationInstrument::par(
                *sched.dates.last().expect("a boundary"),
                AnyInstrument::Vanilla(swap),
                rate,
            )
        })
        .collect()
}

fn calibrated(n: i32) -> Calibrated {
    calibrate_on(
        &helixrs::MarketContext::new(reference()),
        &par_ladder(n),
        &helixrs::CalibrationOptions::default(),
    )
    .expect("well posed")
}

fn engine_of(calibrated: &Calibrated) -> JacobianEngine {
    calibrated
        .provenance
        .ladder()
        .expect("a recording scheme reports one")
        .jacobian_engine()
}

/// A ladder at or below the threshold takes the K-direction engine.
#[test]
fn a_small_ladder_builds_its_jacobian_in_forward_directions() {
    assert_eq!(engine_of(&calibrated(4)), JacobianEngine::Lanes);
}

/// Inside an open recording a large ladder takes the K-direction engine, completes,
/// and leaves the recording exactly as it found it.
#[test]
fn a_calibration_inside_a_recording_uses_forward_directions_and_records_nothing() {
    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let before = tape.statement_count();
    let out = calibrated(40);
    assert_eq!(engine_of(&out), JacobianEngine::Lanes);
    assert_eq!(
        tape.statement_count(),
        before,
        "a calibration recorded onto the caller's open tape"
    );
}

/// The two engines agree: the curve is bit-identical, and the ladder's `∂z/∂q`
/// — each engine's `∂q/∂z`, inverted — to a few ulp of its scale.
#[test]
fn the_two_engines_agree_on_one_ladder() {
    let reverse = calibrated(40);
    let lanes = {
        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        calibrated(40)
    };
    assert_eq!(engine_of(&reverse), JacobianEngine::Reverse { sweeps: 40 });
    assert_eq!(engine_of(&lanes), JacobianEngine::Lanes);
    assert_eq!(
        reverse.curve.parameters(),
        lanes.curve.parameters(),
        "the engine moved the curve"
    );
    let a = reverse.provenance.ladder().expect("a ladder").jacobian();
    let b = lanes.provenance.ladder().expect("a ladder").jacobian();
    assert_eq!(a.len(), b.len());
    for (i, (ra, rb)) in a.iter().zip(b).enumerate() {
        for (j, (x, y)) in ra.iter().zip(rb).enumerate() {
            let scale = x.abs().max(1.0);
            assert!(
                (x - y).abs() <= 1e-12 * scale,
                "dz/dq[{i}][{j}]: reverse {x}, lanes {y}"
            );
        }
    }
}
