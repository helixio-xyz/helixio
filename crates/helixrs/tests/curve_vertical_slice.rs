//! One dated-flow pricer served in passive, reverse and forward modes.
//!
//! The production curve API must serve all three modes from one generic body;
//! preserve these cases when the underlying curve interfaces change.

use crate::common::d;
use helixrs::curves::discount::PiecewiseView;
use helixrs::qad::{Adjoint, FirstOrderForward, Tape};
use helixrs::{CurveError, PiecewiseDiscount, Scalar, YieldCurve};
use jiff::civil::Date;

/// A dated cashflow. The amount is contract data and stays passive — the market
/// is active, the trade is data.
#[derive(Clone, Copy, Debug)]
struct Flow {
    /// Payment date.
    date: Date,
    /// Amount paid on `date`.
    amount: f64,
}

/// Present value of `flows` on `curve` through the public generic curve seam.
fn npv<R: Scalar>(flows: &[Flow], curve: &impl YieldCurve<R>) -> Result<R, CurveError> {
    let mut dfs = Vec::with_capacity(flows.len());
    for flow in flows {
        dfs.push(curve.discount(flow.date)?);
    }
    let amounts: Vec<f64> = flows.iter().map(|flow| flow.amount).collect();
    Ok(R::weighted_accumulate(&amounts, &dfs))
}

fn curve() -> PiecewiseDiscount {
    PiecewiseDiscount::from_discount_factors(
        d(2026, 1, 1),
        &[
            (d(2027, 1, 1), 0.970_0),
            (d(2029, 1, 1), 0.905_0),
            (d(2031, 1, 1), 0.835_0),
            (d(2036, 1, 1), 0.660_0),
        ],
    )
    .expect("well-formed curve")
}

fn flows() -> Vec<Flow> {
    vec![
        Flow {
            date: d(2027, 1, 1),
            amount: 3_000_000.0,
        },
        Flow {
            date: d(2029, 1, 1),
            amount: 3_000_000.0,
        },
        Flow {
            date: d(2031, 1, 1),
            amount: 3_000_000.0,
        },
        Flow {
            date: d(2036, 1, 1),
            amount: 103_000_000.0,
        },
    ]
}

#[test]
fn value_is_bit_identical_across_modes() {
    let c = curve();
    let fl = flows();

    let passive: f64 = npv(&fl, &c.view::<f64>()).expect("prices");

    let mut tape = Tape::<f64>::empty();
    let reverse = {
        let _rec = tape.record();
        npv(&fl, &c.view::<Adjoint<f64>>()).expect("prices").value()
    };

    let forward: f64 = npv(&fl, &c.view::<FirstOrderForward<f64>>())
        .expect("prices")
        .value();

    assert_eq!(passive, reverse, "passive vs reverse must agree exactly");
    assert_eq!(passive, forward, "passive vs forward must agree exactly");
}

#[test]
fn reverse_adjoints_match_central_differences() {
    let c = curve();
    let fl = flows();
    let n = c.parameters().len();

    let mut tape = Tape::<f64>::empty();
    let adjoints: Vec<f64> = {
        let _rec = tape.record();
        // Registering is a property of the lift, not of the curve: the storage
        // is never touched, and the registered handles live only in the view.
        let mut params: Vec<Adjoint<f64>> =
            c.parameters().iter().copied().map(Adjoint::from).collect();
        Adjoint::ensure_recorded_all(&mut params, &mut tape);
        let armed = PiecewiseView::with_parameters(&c, &params).expect("same shape");
        let mut pv = npv(&fl, &armed).expect("prices");
        Adjoint::ensure_recorded_all(std::slice::from_mut(&mut pv), &mut tape);
        pv.set_adjoint(&mut tape, 1.0);
        tape.sweep();
        params.iter().map(|p| p.adjoint(&tape)).collect()
    };

    let h = 1e-7;
    for i in 0..n {
        let bump = |sign: f64| -> f64 {
            let mut p = c.parameters().to_vec();
            p[i] += sign * h;
            let bumped = c.with_parameters(&p).expect("same shape");
            npv(&fl, &bumped.view::<f64>()).expect("prices")
        };
        let fd = (bump(1.0) - bump(-1.0)) / (2.0 * h);
        let rel = (adjoints[i] - fd).abs() / fd.abs().max(1.0);
        assert!(
            rel < 1e-6,
            "pillar {i}: adjoint {} vs central difference {fd} (rel {rel:e})",
            adjoints[i]
        );
    }
}

#[test]
fn passive_view_borrows_its_parameters() {
    let c = curve();
    let view = c.view::<f64>();
    assert!(
        std::ptr::eq(view.parameters(), c.parameters()),
        "the passive view must borrow storage, not copy it"
    );
}

#[test]
fn a_flow_before_the_reference_date_is_an_error_not_a_panic() {
    let c = curve();
    let early = vec![Flow {
        date: d(2025, 6, 1),
        amount: 1.0,
    }];
    let got = npv(&early, &c.view::<f64>());
    assert!(matches!(got, Err(CurveError::BeforeReference { .. })));
}

#[test]
fn forward_mode_seeds_one_pillar() {
    let c = curve();
    let fl = flows();
    let n = c.parameters().len();
    for i in 0..n {
        let seeded = c
            .view_seeded::<FirstOrderForward<f64>>(i)
            .expect("a pillar of this curve");
        let pv = npv(&fl, &seeded).expect("prices");
        let h = 1e-7;
        let bump = |sign: f64| -> f64 {
            let mut p = c.parameters().to_vec();
            p[i] += sign * h;
            npv(
                &fl,
                &c.with_parameters(&p).expect("same shape").view::<f64>(),
            )
            .expect("prices")
        };
        let fd = (bump(1.0) - bump(-1.0)) / (2.0 * h);
        let rel = (pv.first_derivative() - fd).abs() / fd.abs().max(1.0);
        assert!(
            rel < 1e-6,
            "pillar {i}: forward {} vs FD {fd}",
            pv.first_derivative()
        );
    }
}
