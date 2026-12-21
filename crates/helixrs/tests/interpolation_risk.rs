//! Every interpolation scheme prices and risks.
//!
//! The linear schemes record exact adjoints, and the
//! monotone splines solve their shape in the mode, so a risk pass over any of
//! them — alone or mixed across a changeover — returns the ladder a central
//! bump of each pillar reads.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::Interpolation;
use jiff::civil::Date;

use helixrs::qad::{Adjoint, Tape};
use helixrs::{
    CollateralSpec, Curve, CurveId, MarketContext, MarketView, PiecewiseDiscount, YieldCurve,
    risk_with,
};

const PILLARS: [(i32, f64); 4] = [(2027, 0.97), (2029, 0.90), (2031, 0.84), (2036, 0.70)];

fn market(scheme: Interpolation, bump: [f64; 4]) -> MarketContext {
    let reference = d(2026, 1, 1);
    let pillars: Vec<(Date, f64)> = PILLARS
        .iter()
        .enumerate()
        .map(|(i, (y, df))| (d(*y, 1, 1), df * (bump[i]).exp()))
        .collect();
    let curve = PiecewiseDiscount::from_discount_factors(reference, &pillars)
        .expect("well formed")
        .with_interpolation(scheme)
        .expect("scheme parameters are valid");
    MarketContext::new(reference).with_discount(
        CollateralSpec::Currency(usd()),
        Arc::new(Curve::Piecewise(curve)),
    )
}

fn discount_at(view: &MarketView<'_, Adjoint<f64>>) -> Result<Adjoint<f64>, helixrs::PricingError> {
    let curve = view.curve(&CurveId::Discount(CollateralSpec::Currency(usd())))?;
    Ok(curve.discount(d(2030, 6, 1))?)
}

/// The ladder a risk pass reads over `build`'s market, beside the central
/// difference of each pillar's log discount factor.
fn ladder_and_bumps(build: impl Fn([f64; 4]) -> MarketContext) -> Vec<(f64, f64)> {
    let m = build([0.0; 4]);
    let mut tape = Tape::<f64>::empty();
    let (df, risk) = risk_with(&m, &mut tape, discount_at).expect("risks");
    assert!(df > 0.0 && df < 1.0, "priced {df}");
    let value = |bump: [f64; 4]| -> f64 {
        let m = build(bump);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("views");
        let curve = view
            .curve(&CurveId::Discount(CollateralSpec::Currency(usd())))
            .expect("resolves");
        curve.discount(d(2030, 6, 1)).expect("prices")
    };
    let h = 1e-6;
    // The vector is sparse: a pillar the query does not reach has no row.
    let at = |date: Date| -> f64 {
        risk.entries()
            .iter()
            .find(|e| e.id.date() == Some(date))
            .map_or(0.0, |e| e.value)
    };
    (0..PILLARS.len())
        .map(|i| {
            let mut up = [0.0; 4];
            let mut down = [0.0; 4];
            up[i] = h;
            down[i] = -h;
            let pillar = d(PILLARS[i].0, 1, 1);
            (at(pillar), (value(up) - value(down)) / (2.0 * h))
        })
        .collect()
}

fn agrees(ad: f64, fd: f64) -> bool {
    (ad - fd).abs() <= 1e-7 * fd.abs().max(1e-4)
}

/// Every scheme — the monotone splines included — risks, and each pillar's
/// sensitivity is the one a central bump reads.
#[test]
fn every_scheme_risks_as_it_bumps() {
    for scheme in Interpolation::ALL {
        for (i, (ad, fd)) in ladder_and_bumps(|b| market(scheme, b))
            .into_iter()
            .enumerate()
        {
            assert!(agrees(ad, fd), "{scheme} pillar {i}: AD {ad} vs bump {fd}");
        }
    }
}

/// A curve mixing a monotone spline with a linear scheme, either side of the
/// changeover, risks as it bumps.
#[test]
fn a_mixed_curve_with_a_monotone_side_risks_as_it_bumps() {
    let changeover = d(2029, 1, 1);
    for monotone in [
        Interpolation::MonotoneConvex,
        Interpolation::MonotoneCubic,
        Interpolation::Akima,
        Interpolation::Kruger,
    ] {
        for (short, long) in [
            (Interpolation::NaturalCubic, monotone),
            (monotone, Interpolation::LogLinear),
        ] {
            let pairs = ladder_and_bumps(|b| mixed_market(short, long, changeover, b));
            for (i, (ad, fd)) in pairs.into_iter().enumerate() {
                assert!(
                    agrees(ad, fd),
                    "{short}/{long} pillar {i}: AD {ad} vs bump {fd}"
                );
            }
        }
    }
}

/// A market whose discount curve reads under two schemes.
fn mixed_market(
    short: Interpolation,
    long: Interpolation,
    changeover: Date,
    bump: [f64; 4],
) -> MarketContext {
    let reference = d(2026, 1, 1);
    let pillars: Vec<(Date, f64)> = PILLARS
        .iter()
        .enumerate()
        .map(|(i, (y, df))| (d(*y, 1, 1), df * (bump[i]).exp()))
        .collect();
    let curve = PiecewiseDiscount::from_discount_factors(reference, &pillars)
        .expect("well formed")
        .with_interpolation(short)
        .expect("valid")
        .with_long_interpolation(long, changeover)
        .expect("a pillar");
    MarketContext::new(reference).with_discount(
        CollateralSpec::Currency(usd()),
        Arc::new(Curve::Piecewise(curve)),
    )
}

// --- a scheme read on knots ----------------------------------------------------

/// Every scheme, parameterised ones included.
fn all_schemes() -> Vec<Interpolation> {
    vec![
        Interpolation::LogLinear,
        Interpolation::BackwardFlat,
        Interpolation::ForwardFlat,
        Interpolation::LinearZero,
        Interpolation::NaturalCubic,
        Interpolation::NotAKnotCubic,
        Interpolation::ClampedCubic {
            left: -0.03,
            right: -0.02,
        },
        Interpolation::TensionSpline { sigma: 2.0 },
        Interpolation::MonotoneConvex,
        Interpolation::MonotoneCubic,
        Interpolation::Akima,
        Interpolation::Kruger,
    ]
}

/// `read_log_df` on a curve's own knots reads what the curve reads: the log
/// of its discount factor between pillars, on them, and past the last.
#[test]
fn a_scheme_read_on_knots_is_the_curves_reading() {
    use helixrs::YieldCurve;
    use helixrs::curves::discount::year_fraction;

    let reference = d(2026, 1, 1);
    let pillars: Vec<(Date, f64)> = PILLARS.iter().map(|(y, df)| (d(*y, 1, 1), *df)).collect();
    let taus: Vec<f64> = pillars
        .iter()
        .map(|(date, _)| year_fraction(reference, *date).expect("after the reference"))
        .collect();
    let ys: Vec<f64> = pillars.iter().map(|(_, df)| df.ln()).collect();
    for scheme in all_schemes() {
        let curve = PiecewiseDiscount::from_discount_factors(reference, &pillars)
            .expect("well formed")
            .with_interpolation(scheme)
            .expect("valid parameters");
        let view = curve.view::<f64>();
        for date in [
            d(2026, 7, 1),
            d(2028, 3, 15),
            d(2031, 1, 1),
            d(2033, 9, 9),
            d(2040, 1, 1),
        ] {
            let tau = year_fraction(reference, date).expect("after the reference");
            let read = scheme
                .read_log_df(&taus, &ys, tau)
                .expect("well formed knots");
            let curve_reads = view.discount(date).expect("reads").ln();
            assert!(
                (read - curve_reads).abs() < 1e-14,
                "{scheme} at {date}: {read} vs the curve's {curve_reads}"
            );
        }
    }
}

#[test]
fn a_scheme_refuses_malformed_knots_by_name() {
    let s = Interpolation::NaturalCubic;
    let refusal = |r: Result<f64, helixrs::CurveError>| r.expect_err("refused").to_string();
    assert!(refusal(s.read_log_df(&[], &[], 1.0)).contains("none were given"));
    assert!(refusal(s.read_log_df(&[1.0, 2.0], &[-0.01], 1.0)).contains("length"));
    assert!(refusal(s.read_log_df(&[2.0, 1.0], &[-0.01, -0.02], 1.0)).contains("increasing"));
    assert!(refusal(s.read_log_df(&[1.0], &[-0.01], -0.5)).contains("anchor"));
    assert!(refusal(s.read_log_df(&[1.0], &[f64::NAN], 0.5)).contains("finite"));
    let bad = Interpolation::TensionSpline { sigma: 0.0 };
    assert!(bad.read_log_df(&[1.0], &[-0.01], 0.5).is_err());
    // On the anchor every scheme reads zero.
    assert_eq!(s.read_log_df(&[1.0, 2.0], &[-0.01, -0.03], 0.0), Ok(0.0));
}
