//! Check Hull-White volatility against constant-sigma reference values and
//! numerical quadrature. Cover equal pieces, sensitivities, lattice pricing,
//! futures convexity and market labels for each piece.
//!
//! # Oracle
//!
//! The constant-sigma reference values are Helixio's own values, pinned to
//! detect regressions. The quadrature is written out in this file.

use crate::common::{d, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::models::analytic::OptionKind;
use helixrs::qad::{FirstOrderForward, SecondOrderForward};
use helixrs::statics::conventions::Side;
use helixrs::{
    AnyInstrument, BermudanSwaption, Callability, CallableBond, CollateralSpec, Curve,
    DayCountFraction, FixedRateBond, Frequency, HullWhite, HullWhiteLattice, MarketContext,
    PiecewiseDiscount, Priceable, PricingRiskFactors, SwaptionUnderlying, TimeGrid, YieldCurve,
    callable_oas_with, coupon_bond_option, discount_bond_affine,
    hull_white_compounded_convexity_exponent, hull_white_convexity_bias,
    hull_white_convexity_exponent, hull_white_mean_reversion_label, hull_white_sigma_label,
    payer_swaption, receiver_swaption, swap_builder_on_index, zero_bond_option,
};
use helixrs::{
    Book, DiscretizedAsset, HullWhiteParameters, PricingError, SigmaTerm, Trade,
    hull_white_sigma_piece_label, parse_hull_white_sigma_piece_label,
};

const A: f64 = 0.03;
const SIGMA: f64 = 0.012;

fn valuation() -> Date {
    d(2026, 1, 1)
}

/// A sloped curve: zero rates on Act/365F, log-linear between pillars.
fn curve() -> Curve {
    let pillars: Vec<(Date, f64)> = [
        (d(2027, 1, 1), 0.0280),
        (d(2031, 1, 1), 0.0310),
        (d(2036, 1, 1), 0.0330),
        (d(2046, 1, 1), 0.0340),
    ]
    .into_iter()
    .map(|(date, z)| {
        let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
        (date, (-z * t).exp())
    })
    .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("curve"),
    )
}

fn market(sigma: f64) -> MarketContext {
    let c = Arc::new(curve());
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&c))
        .with_projection("USD-SOFR", c)
        .with_pinned_input(hull_white_mean_reversion_label(usd()), A)
        .with_pinned_input(hull_white_sigma_label(usd()), sigma)
}

fn callable() -> CallableBond {
    let host = FixedRateBond::bullet(
        usd(),
        valuation(),
        d(2036, 1, 1),
        0.05,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    CallableBond::new(
        host,
        vec![
            Callability::call(d(2028, 6, 15), 100.0),
            Callability::call(d(2031, 6, 15), 100.0),
        ],
    )
}

fn bermudan() -> BermudanSwaption {
    let built = swap_builder_on_index(d(2027, 1, 5), d(2036, 1, 5), "USD-SOFR")
        .expect("a registered index")
        .with_notional(1_000_000.0)
        .with_fixed_rate(0.032)
        .with_side(helixrs::Side::Payer)
        .build()
        .expect("well specified");
    let underlying = match built {
        AnyInstrument::Ois(s) => SwaptionUnderlying::Ois(s),
        other => panic!("expected an OIS, got {}", other.product_name()),
    };
    BermudanSwaption::new(
        underlying,
        vec![d(2027, 1, 5), d(2029, 1, 5), d(2032, 1, 5)],
        0.032,
        Side::Payer,
    )
    .expect("well formed")
}

fn npv<P: Priceable<f64> + PricingRiskFactors>(product: &P, market: &MarketContext) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.npv(&resolved).expect("prices")
}

fn swap_schedule() -> (Vec<Date>, Vec<f64>) {
    let pay: Vec<Date> = (2029..=2034).map(|y| d(y, 1, 1)).collect();
    let mut prev = d(2028, 1, 1);
    let acc = pay
        .iter()
        .map(|p| {
            let tau = DayCountFraction::Act365Fixed.year_fraction(prev, *p);
            prev = *p;
            tau
        })
        .collect();
    (pay, acc)
}

/// Every constant-σ quantity the term must leave untouched, in pin order.
fn goldens() -> Vec<(&'static str, f64)> {
    let c = curve();
    let view = c.view::<f64>();
    let params = HullWhite::new(A, SIGMA).expect("valid").lift::<f64>();
    let expiry = d(2028, 1, 1);
    let (pay, acc) = swap_schedule();
    let coupons: Vec<f64> = acc
        .iter()
        .enumerate()
        .map(|(i, tau)| 0.03 * tau + if i + 1 == acc.len() { 1.0 } else { 0.0 })
        .collect();
    let (aff_a, aff_b) = discount_bond_affine(&params, &view, expiry, d(2033, 1, 1)).expect("A,B");
    let mut out = vec![
        (
            "zero_bond_option",
            zero_bond_option(
                &params,
                &view,
                expiry,
                d(2033, 1, 1),
                0.85,
                OptionKind::Call,
            )
            .expect("prices"),
        ),
        (
            "coupon_bond_option",
            coupon_bond_option(&params, &view, expiry, &pay, &coupons, 1.0, OptionKind::Put)
                .expect("prices"),
        ),
        (
            "payer_swaption",
            payer_swaption(&params, &view, expiry, &pay, &acc, 0.031).expect("prices"),
        ),
        (
            "receiver_swaption",
            receiver_swaption(&params, &view, expiry, &pay, &acc, 0.031).expect("prices"),
        ),
        ("affine_a", aff_a),
        ("affine_b", aff_b),
        ("callable", npv(&callable(), &market(SIGMA))),
        ("bermudan", npv(&bermudan(), &market(SIGMA))),
        (
            "term_exponent",
            hull_white_convexity_exponent(1.5, 1.75, SIGMA, A),
        ),
        (
            "compounded_exponent",
            hull_white_compounded_convexity_exponent(1.5, 1.75, SIGMA, A),
        ),
        (
            "convexity_bias",
            hull_white_convexity_bias(96.5, 2.0, 2.25, SIGMA, A),
        ),
    ];
    {
        let m = market(SIGMA);
        let bond = callable();
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&bond.risk_factors().expect("declares"))
            .expect("resolves");
        out.push((
            "callable_oas",
            callable_oas_with(&bond, &resolved, 101.0).expect("brackets"),
        ));
    }
    let grid = TimeGrid::build(valuation(), d(2034, 1, 1), 20).expect("grid");
    let lattice =
        HullWhiteLattice::<f64>::build(helixrs::HullWhiteParameters::flat(A, SIGMA), grid, &view)
            .expect("fits");
    for (name, step, level) in [
        ("node_10", 10, 1),
        ("node_60", 60, -3),
        ("node_150", 150, 5),
    ] {
        out.push((name, lattice.node_rate(step, level)));
    }
    out
}

/// The bits of every golden, recorded at the constant σ.
const PINNED: &[(&str, u64)] = &[
    ("zero_bond_option", 0x3f97_d416_b2ff_b340),
    ("coupon_bond_option", 0x3fa5_8863_77e5_957a),
    ("payer_swaption", 0x3fa4_06f5_2a73_b7e3),
    ("receiver_swaption", 0x3f99_4877_7e5c_0042),
    ("affine_a", 0x3fef_5762_1e27_dd08),
    ("affine_b", 0x4012_9754_7f91_4e9d),
    ("callable", 0x4059_c9a4_004d_8986),
    // The lattice strikes on the swap delivered: the SOFR underlying pays two
    // days late, so its basis spread is not zero.
    ("bermudan", 0x40ed_0e14_8c59_dbcb),
    ("term_exponent", 0x3f0a_f1eb_09d8_db26),
    ("compounded_exponent", 0x3f0b_5604_64a1_0626),
    ("convexity_bias", 0x3f36_51e9_9f43_f600),
    ("callable_oas", 0x3f76_024c_6a7b_7289),
    ("node_10", 0x3fa1_6369_fa87_44b8),
    ("node_60", 0x3f92_9e1f_cd04_7a0b),
    ("node_150", 0x3fb0_219e_160c_44a4),
];

#[test]
fn the_constant_sigma_goldens_are_pinned() {
    let values = goldens();
    assert_eq!(values.len(), PINNED.len());
    for ((name, v), (pin_name, bits)) in values.iter().zip(PINNED) {
        assert_eq!(name, pin_name);
        crate::common::assert_pinned(*v, f64::from_bits(*bits), name);
    }
}

// --- the term and its integrals ----------------------------------------------

const ENDS: [f64; 5] = [0.5, 1.5, 3.0, 5.0, 8.0];
const VALUES: [f64; 5] = [0.006, 0.009, 0.012, 0.008, 0.011];

fn five_piece(a: f64) -> HullWhiteParameters<f64> {
    HullWhiteParameters {
        mean_reversion: a,
        sigma: SigmaTerm::pieces(ENDS.to_vec(), VALUES.to_vec()).expect("well formed"),
    }
}

/// `∫ₗₒʰⁱ f` by 8-point Gauss–Legendre on 400 panels, split at every piece
/// boundary so each panel's integrand is smooth.
fn quadrature(f: impl Fn(f64) -> f64, lo: f64, hi: f64) -> f64 {
    const X: [f64; 4] = [
        0.183_434_642_495_649_8,
        0.525_532_409_916_329,
        0.796_666_477_413_626_7,
        0.960_289_856_497_536_3,
    ];
    const W: [f64; 4] = [
        0.362_683_783_378_362,
        0.313_706_645_877_887_3,
        0.222_381_034_453_374_5,
        0.101_228_536_290_376_3,
    ];
    let mut cuts = vec![lo];
    cuts.extend(ENDS.iter().copied().filter(|e| *e > lo && *e < hi));
    cuts.push(hi);
    let mut total = 0.0;
    for w in cuts.windows(2) {
        let panels = 400;
        let h = (w[1] - w[0]) / f64::from(panels);
        for k in 0..panels {
            let mid = w[0] + h * (f64::from(k) + 0.5);
            for (x, wt) in X.iter().zip(&W) {
                total += wt * h * 0.5 * (f(mid + x * h * 0.5) + f(mid - x * h * 0.5));
            }
        }
    }
    total
}

fn sigma_at(t: f64) -> f64 {
    VALUES[ENDS
        .iter()
        .position(|e| t <= *e)
        .unwrap_or(VALUES.len() - 1)]
}

#[test]
fn the_integrals_match_quadrature() {
    let a = 0.04;
    let p = five_piece(a);
    let b = |u: f64, t: f64| (1.0 - (-a * (t - u)).exp()) / a;
    for (s, t) in [
        (0.0, 0.3),
        (0.2, 4.0),
        (1.5, 3.0),
        (2.0, 2.5),
        (4.0, 12.0),
        (0.0, 9.0),
    ] {
        let v = quadrature(|u| sigma_at(u).powi(2) * (-2.0 * a * (t - u)).exp(), s, t);
        let i = quadrature(|u| sigma_at(u).powi(2) * b(u, t).powi(2), s, t);
        let c = quadrature(
            |u| sigma_at(u).powi(2) * (-a * (t - u)).exp() * b(u, t),
            0.0,
            t,
        );
        for (name, got, want) in [
            ("V", p.variance(s, t), v),
            ("I", p.integrated_variance(s, t), i),
            ("C", p.drift_convexity(t), c),
        ] {
            assert!(
                (got - want).abs() <= 1e-13 * want.abs(),
                "{name}({s}, {t}): {got:e} vs quadrature {want:e}"
            );
        }
    }
}

/// Either side of a piece span's series switch (`2a·Δ = 0.5` for the 1.5-year
/// piece) and down to `a → 0`, every integral still matches quadrature: the
/// switch is a change of formula, not of value.
#[test]
fn the_integrals_are_continuous_in_the_mean_reversion() {
    let switch = 0.5 / (2.0 * 1.5);
    for a in [switch - 1e-9, switch + 1e-9, 1e-9, 1e-11, 1e-13] {
        let p = five_piece(a);
        // B by its series where `a·v` is small, so the reference is exact too.
        let b = |u: f64, t: f64| {
            let x = a * (t - u);
            if x < 1e-3 {
                (t - u) * (1.0 - x / 2.0 + x * x / 6.0 - x * x * x / 24.0)
            } else {
                (1.0 - (-x).exp()) / a
            }
        };
        let (s, t) = (0.5, 7.0);
        let v = quadrature(|u| sigma_at(u).powi(2) * (-2.0 * a * (t - u)).exp(), s, t);
        let i = quadrature(|u| sigma_at(u).powi(2) * b(u, t).powi(2), s, t);
        let c = quadrature(
            |u| sigma_at(u).powi(2) * (-a * (t - u)).exp() * b(u, t),
            0.0,
            t,
        );
        for (name, got, want) in [
            ("V", p.variance(s, t), v),
            ("I", p.integrated_variance(s, t), i),
            ("C", p.drift_convexity(t), c),
        ] {
            assert!(
                (got - want).abs() <= 1e-12 * want.abs(),
                "{name} at a = {a:e}: {got:e} vs quadrature {want:e}"
            );
        }
    }
}

#[test]
fn malformed_terms_are_refused() {
    assert!(SigmaTerm::<f64>::pieces(vec![2.0, 1.0], vec![0.01, 0.01]).is_err());
    assert!(SigmaTerm::<f64>::pieces(vec![1.0, 2.0], vec![0.01, -0.01]).is_err());
    assert!(SigmaTerm::<f64>::pieces(vec![], vec![]).is_err());
    assert!(SigmaTerm::<f64>::pieces(vec![0.0, 1.0], vec![0.01, 0.01]).is_err());
    assert!(SigmaTerm::<f64>::pieces(vec![1.0], vec![0.01, 0.01]).is_err());
    // A NaN or an infinity anywhere, which no ordering comparison catches.
    for bad in [f64::NAN, f64::INFINITY] {
        assert!(SigmaTerm::<f64>::pieces(vec![1.0, bad], vec![0.01, 0.01]).is_err());
        assert!(SigmaTerm::<f64>::pieces(vec![bad, 2.0], vec![0.01, 0.01]).is_err());
        assert!(SigmaTerm::<f64>::pieces(vec![1.0, bad, 3.0], vec![0.01; 3]).is_err());
        assert!(SigmaTerm::<f64>::pieces(vec![1.0, 2.0], vec![0.01, bad]).is_err());
    }
    assert!(HullWhite::with_term(0.03, SigmaTerm::Flat(-0.01)).is_err());
    assert!(HullWhite::with_term(0.0, SigmaTerm::Flat(0.01)).is_err());
}

#[test]
fn the_last_piece_extends_flat() {
    let term = SigmaTerm::pieces(vec![1.0, 5.0], vec![0.01, 0.02]).expect("well formed");
    assert_eq!(term.value_at(0.5), 0.01);
    assert_eq!(term.value_at(1.0), 0.01);
    assert_eq!(term.value_at(3.0), 0.02);
    assert_eq!(term.value_at(10.0), 0.02);
}

#[test]
fn flat_integrals_are_the_constant_closed_forms() {
    let (a, s) = (A, SIGMA);
    let p = HullWhiteParameters::flat(a, s);
    for t in [0.25, 1.0, 7.5, 20.0] {
        let v = s * s * (1.0 - (-2.0 * a * t).exp()) / (2.0 * a);
        let c = s * s / (2.0 * a * a) * (1.0 - (-a * t).exp()).powi(2);
        assert!((p.variance(0.0, t) - v).abs() <= 1e-14 * v);
        assert!((p.drift_convexity(t) - c).abs() <= 1e-14 * c);
        let i = hull_white_compounded_convexity_exponent(t, t + 0.25, s, a)
            - hull_white_convexity_exponent(t, t + 0.25, s, a);
        let got = p.integrated_variance(t, t + 0.25);
        assert!((got - i).abs() <= 1e-12 * i, "{got:e} vs {i:e}");
    }
}

// --- the analytic engines under a term ---------------------------------------

fn date_years(date: Date) -> f64 {
    DayCountFraction::Act365Fixed.year_fraction(valuation(), date)
}

/// Piece ends as dates, then as the years the market resolves them to.
fn piece_dates() -> Vec<Date> {
    vec![d(2027, 1, 1), d(2029, 1, 1), d(2032, 1, 1), d(2036, 1, 1)]
}

fn term_params(values: &[f64]) -> HullWhiteParameters<f64> {
    HullWhiteParameters {
        mean_reversion: A,
        sigma: SigmaTerm::pieces(
            piece_dates().into_iter().map(date_years).collect(),
            values.to_vec(),
        )
        .expect("well formed"),
    }
}

fn term_market(values: &[f64]) -> MarketContext {
    let c = Arc::new(curve());
    let pieces: Vec<(Date, f64)> = piece_dates()
        .into_iter()
        .zip(values.iter().copied())
        .collect();
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&c))
        .with_projection("USD-SOFR", c)
        .with_hull_white(usd(), A, pieces)
}

/// The goldens' products under explicit parameters and a matching market.
fn priced_under(
    params: &HullWhiteParameters<f64>,
    market: &MarketContext,
) -> Vec<(&'static str, f64)> {
    let c = curve();
    let view = c.view::<f64>();
    let expiry = d(2028, 1, 1);
    let (pay, acc) = swap_schedule();
    let (aff_a, _) = discount_bond_affine(params, &view, expiry, d(2033, 1, 1)).expect("A,B");
    let grid = TimeGrid::build(valuation(), d(2034, 1, 1), 20).expect("grid");
    let lattice = HullWhiteLattice::<f64>::build(params.clone(), grid, &view).expect("fits");
    vec![
        (
            "zero_bond_option",
            zero_bond_option(params, &view, expiry, d(2033, 1, 1), 0.85, OptionKind::Call)
                .expect("prices"),
        ),
        (
            "payer_swaption",
            payer_swaption(params, &view, expiry, &pay, &acc, 0.031).expect("prices"),
        ),
        ("affine_a", aff_a),
        ("term_exponent", params.convexity_exponent(1.5, 1.75)),
        (
            "compounded_exponent",
            params.compounded_convexity_exponent(1.5, 1.75),
        ),
        ("callable", npv(&callable(), market)),
        ("bermudan", npv(&bermudan(), market)),
        ("node_60", lattice.node_rate(60, -3)),
        ("node_150", lattice.node_rate(150, 5)),
    ]
}

#[test]
fn equal_pieces_are_the_flat_model() {
    let flat = priced_under(&HullWhiteParameters::flat(A, SIGMA), &market(SIGMA));
    let equal = priced_under(&term_params(&[SIGMA; 4]), &term_market(&[SIGMA; 4]));
    for ((name, f), (_, e)) in flat.iter().zip(&equal) {
        // A lattice node rate is `α + j·Δx` with `Δx = √(3v)`: the flat
        // closed form `σ²(1 − e^{−2aΔt})/2a` loses ~ε/(2aΔt) ≈ 4e-14 of `v` to
        // cancellation where the term's series does not, and the node sum
        // amplifies it. Every priced quantity holds 1e-14.
        let tolerance = if name.starts_with("node_") {
            1e-12
        } else {
            1e-14
        };
        assert!(
            (f - e).abs() <= tolerance * f.abs(),
            "{name}: flat {f:e} vs equal pieces {e:e} ({:e} relative)",
            (f - e).abs() / f.abs()
        );
    }
}

#[test]
fn piece_sensitivities_match_bumps_and_stop_at_expiry() {
    let c = curve();
    let expiry = d(2028, 1, 1);
    let (pay, acc) = swap_schedule();
    let values = [0.008, 0.011, 0.013, 0.010];
    for k in 0..values.len() {
        let mut seeded: Vec<FirstOrderForward<f64>> =
            values.iter().map(|v| FirstOrderForward::from(*v)).collect();
        seeded[k] = FirstOrderForward::with_derivative(values[k], 1.0);
        let params = HullWhiteParameters {
            mean_reversion: FirstOrderForward::from(A),
            sigma: SigmaTerm::pieces(piece_dates().into_iter().map(date_years).collect(), seeded)
                .expect("well formed"),
        };
        let priced = payer_swaption(
            &params,
            &c.view::<FirstOrderForward<f64>>(),
            expiry,
            &pay,
            &acc,
            0.031,
        )
        .expect("prices");
        let at = |bump: f64| {
            let mut v = values;
            v[k] += bump;
            payer_swaption(
                &term_params(&v),
                &c.view::<f64>(),
                expiry,
                &pay,
                &acc,
                0.031,
            )
            .expect("prices")
        };
        let h = 1e-6;
        let fd = (at(h) - at(-h)) / (2.0 * h);
        if piece_dates()[k.saturating_sub(1)] >= expiry && k > 0 {
            assert_eq!(
                priced.first_derivative(),
                0.0,
                "piece {k} starts after expiry"
            );
        } else {
            assert!(
                (priced.first_derivative() - fd).abs() <= 1e-6 * fd.abs().max(1e-3),
                "piece {k}: {} vs {fd}",
                priced.first_derivative()
            );
        }
    }
}

#[test]
fn the_exponents_read_a_term() {
    let p = term_params(&[0.007, 0.012, 0.009, 0.011]);
    let a = A;
    let b = |u: f64, t: f64| (1.0 - (-a * (t - u)).exp()) / a;
    let ends: Vec<f64> = piece_dates().into_iter().map(date_years).collect();
    let sig = |u: f64| -> f64 {
        let values = [0.007_f64, 0.012, 0.009, 0.011];
        values[ends.iter().position(|e| u <= *e).unwrap_or(3)]
    };
    // Simpson on 2000 panels per smooth stretch, split at the piece ends, with
    // each stretch's σ read at its midpoint — a panel endpoint on a boundary
    // would otherwise read the neighbouring piece.
    let integrate = |f: &dyn Fn(f64, f64) -> f64, lo: f64, hi: f64| {
        let mut cuts = vec![lo];
        cuts.extend(ends.iter().copied().filter(|e| *e > lo && *e < hi));
        cuts.push(hi);
        let mut total = 0.0;
        for w in cuts.windows(2) {
            let sigma = sig(f64::midpoint(w[0], w[1]));
            let n = 2_000;
            let h = (w[1] - w[0]) / f64::from(n);
            for k in 0..n {
                let (x0, x1) = (w[0] + h * f64::from(k), w[0] + h * f64::from(k + 1));
                total +=
                    (f(x0, sigma) + 4.0 * f(f64::midpoint(x0, x1), sigma) + f(x1, sigma)) * h / 6.0;
            }
        }
        total
    };
    // Start, inside and after the boundaries at 1.0, 3.0 and 6.0 years.
    for (s, e) in [(0.8, 1.3), (2.0, 2.25), (6.5, 6.75)] {
        let bse = b(s, e);
        let term = integrate(
            &|u, sigma| {
                sigma
                    * sigma
                    * (bse * bse * (-2.0 * a * (s - u)).exp()
                        + bse * (-a * (s - u)).exp() * b(u, s))
            },
            0.0,
            s,
        );
        let in_period = integrate(&|u, sigma| sigma * sigma * b(u, e).powi(2), s, e);
        let got_term = p.convexity_exponent(s, e);
        let got_comp = p.compounded_convexity_exponent(s, e);
        assert!(
            (got_term - term).abs() <= 1e-10 * term,
            "term {got_term:e} vs {term:e}"
        );
        assert!(
            (got_comp - term - in_period).abs() <= 1e-10 * (term + in_period),
            "compounded {got_comp:e} vs {:e}",
            term + in_period
        );
    }
}

// --- the lattice under a term --------------------------------------------------

struct ZeroBondOption {
    expiry_step: usize,
    last: usize,
    strike: f64,
}

impl<R: helixrs::Scalar> DiscretizedAsset<R> for ZeroBondOption {
    fn last_step(&self) -> usize {
        self.last
    }
    fn adjust_values(&self, step: usize, _: &HullWhiteLattice<R>, values: &mut [R]) {
        if step == self.last {
            values.fill(R::from(1.0));
        } else if step == self.expiry_step {
            for v in values.iter_mut() {
                *v = (*v - self.strike).max(&R::additive_identity());
            }
        }
    }
}

#[test]
fn a_term_lattice_reprices_its_curve() {
    let c = curve();
    let view = c.view::<f64>();
    // Boundaries at 1.0, 3.0, 6.0 and 10.0 years fall between 7-per-year slices.
    let params = term_params(&[0.007, 0.012, 0.009, 0.011]);
    let horizon = d(2035, 1, 1);
    let grid = TimeGrid::build(valuation(), horizon, 7).expect("grid");
    let lattice = HullWhiteLattice::build(params, grid, &view).expect("fits");
    for step in [5, 20, 40, lattice.grid().n_steps()] {
        let unit = ZeroBondOption {
            expiry_step: usize::MAX,
            last: step,
            strike: 0.0,
        };
        let df = view.discount(lattice.grid().dates[step]).expect("in range");
        let got = lattice.rollback(&unit, 0.0);
        assert!((got - df).abs() < 5e-9, "step {step}: {got} vs {df}");
    }
}

#[test]
fn the_lattice_converges_to_the_analytic_option_under_a_term() {
    let c = curve();
    let view = c.view::<f64>();
    let params = term_params(&[0.007, 0.012, 0.009, 0.011]);
    let (expiry, maturity, strike) = (d(2029, 6, 15), d(2034, 1, 1), 0.80);
    let analytic = zero_bond_option(&params, &view, expiry, maturity, strike, OptionKind::Call)
        .expect("prices");
    let mut errors = Vec::new();
    for spy in [25, 50, 100, 200] {
        let grid =
            TimeGrid::build_with_mandatory(valuation(), maturity, spy, &[expiry]).expect("grid");
        let expiry_step = grid.step_of(expiry).expect("on the grid");
        let last = grid.n_steps();
        let lattice = HullWhiteLattice::build(params.clone(), grid, &view).expect("fits");
        let got = lattice.rollback(
            &ZeroBondOption {
                expiry_step,
                last,
                strike,
            },
            0.0,
        );
        errors.push((got - analytic).abs() / analytic);
    }
    assert!(errors[3] < 2e-3, "{errors:?}");
    assert!(errors[3] < errors[0], "no convergence: {errors:?}");
}

#[test]
fn a_zero_piece_stays_differentiable() {
    let c = curve();
    let params = HullWhiteParameters {
        mean_reversion: SecondOrderForward::from(A),
        sigma: SigmaTerm::pieces(
            vec![1.0, 3.0, 6.0],
            vec![
                SecondOrderForward::from(0.0),
                SecondOrderForward::from(0.01),
                SecondOrderForward::from(0.012),
            ],
        )
        .expect("well formed"),
    };
    let grid = TimeGrid::build(valuation(), d(2032, 1, 1), 12).expect("grid");
    let last = grid.n_steps();
    let lattice =
        HullWhiteLattice::build(params, grid, &c.view::<SecondOrderForward<f64>>()).expect("fits");
    let out = lattice.rollback(
        &ZeroBondOption {
            expiry_step: usize::MAX,
            last,
            strike: 0.0,
        },
        SecondOrderForward::with_derivatives(0.0, 1.0, 0.0),
    );
    assert!(out.value().is_finite());
    assert!(out.first_derivative().is_finite() && out.first_derivative() < 0.0);
    assert!(out.second_derivative().is_finite() && out.second_derivative() > 0.0);
}

// --- the term as a market input ------------------------------------------------

#[test]
fn pieces_resolve_in_date_order() {
    let values = [0.007, 0.012, 0.009, 0.011];
    let shuffled = [2usize, 0, 3, 1];
    let mut m = market(SIGMA).with_hull_white(usd(), A, Vec::new());
    for k in shuffled {
        m = m.with_pinned_input(
            hull_white_sigma_piece_label(usd(), piece_dates()[k]),
            values[k],
        );
    }
    let by_hand = term_market(&values);
    assert_eq!(npv(&callable(), &m), npv(&callable(), &by_hand));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let params = view.hull_white(usd()).expect("resolves");
    assert_eq!(params.sigma, term_params(&values).sigma);
}

#[test]
fn both_spellings_are_refused() {
    let m = term_market(&[0.01; 4]).with_pinned_input(hull_white_sigma_label(usd()), SIGMA);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    match view.hull_white(usd()) {
        Err(PricingError::AmbiguousHullWhiteSigma { flat, dated }) => {
            assert_eq!(flat, hull_white_sigma_label(usd()));
            assert_eq!(dated, hull_white_sigma_piece_label(usd(), d(2027, 1, 1)));
        }
        other => panic!("expected the ambiguity, got {other:?}"),
    }
}

#[test]
fn neither_spelling_names_the_flat_label() {
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve()))
        .with_pinned_input(hull_white_mean_reversion_label(usd()), A);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    match view.hull_white(usd()) {
        Err(PricingError::MissingExogenous { label }) => {
            assert_eq!(label, hull_white_sigma_label(usd()));
        }
        other => panic!("expected a missing sigma, got {other:?}"),
    }
}

#[test]
fn expired_pieces_fall_away() {
    let values = [0.007, 0.012, 0.009, 0.011];
    let later = |as_of: Date| {
        let rolled = MarketContext::new(as_of).with_hull_white(
            usd(),
            A,
            piece_dates().into_iter().zip(values).collect::<Vec<_>>(),
        );
        let lifted = rolled.lift::<f64>();
        let view = rolled.view(&lifted).expect("layout");
        view.hull_white(usd()).expect("resolves").sigma
    };
    // The first piece ends 2027-01-01: from 2027-06-01 the term starts at the second.
    match later(d(2027, 6, 1)) {
        SigmaTerm::Pieces { ends, values: got } => {
            assert_eq!(got, values[1..].to_vec());
            assert_eq!(ends.len(), 3);
        }
        flat @ SigmaTerm::Flat(_) => panic!("expected pieces, got {flat:?}"),
    }
    // Every piece expired: the last value is a flat tail.
    assert_eq!(later(d(2037, 1, 1)), SigmaTerm::Flat(0.011));
}

#[test]
fn a_re_pin_replaces_the_other_spelling() {
    let m = market(SIGMA).with_hull_white(
        usd(),
        A,
        piece_dates()
            .into_iter()
            .map(|d| (d, 0.01))
            .collect::<Vec<_>>(),
    );
    assert!(m.try_pinned_input(&hull_white_sigma_label(usd())).is_none());
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    assert!(view.hull_white(usd()).is_ok());
    let back = m.with_hull_white(usd(), A, SIGMA);
    assert!(
        back.watched_labels()
            .iter()
            .all(|l| parse_hull_white_sigma_piece_label(usd(), l).is_none())
    );
    assert_eq!(
        back.try_pinned_input(&hull_white_sigma_label(usd())),
        Some(SIGMA)
    );
}

#[test]
fn vega_arrives_per_piece() {
    let values = [0.007, 0.012, 0.009, 0.011];
    let book = Book::new().with(Trade::new(
        "BERM",
        AnyInstrument::BermudanSwaption(Box::new(bermudan())),
        1.0,
    ));
    let (_, risk) = book
        .risk_on(&term_market(&values))
        .expect("values and risks");
    let rows: Vec<f64> = piece_dates()
        .into_iter()
        .map(|end| {
            let id = format!("exogenous {}", hull_white_sigma_piece_label(usd(), end));
            risk.entries()
                .iter()
                .find(|e| e.id.to_string() == id)
                .map_or_else(|| panic!("no row {id}"), |e| e.value)
        })
        .collect();
    assert!(
        risk.entries()
            .iter()
            .all(|e| e.id.to_string() != format!("exogenous {}", hull_white_sigma_label(usd())))
    );
    let h = 1e-6;
    let bumped = |shift: f64| {
        let v: Vec<f64> = values.iter().map(|x| x + shift).collect();
        npv(&bermudan(), &term_market(&v))
    };
    let parallel = (bumped(h) - bumped(-h)) / (2.0 * h);
    let summed: f64 = rows.iter().sum();
    assert!(
        (summed - parallel).abs() <= 1e-4 * parallel.abs(),
        "per-piece vega sums to {summed} vs parallel bump {parallel}"
    );
}

#[test]
fn a_callable_under_dated_labels_has_no_flat_row() {
    let book = Book::new().with(Trade::new(
        "CALL",
        AnyInstrument::Callable(Box::new(callable())),
        1.0,
    ));
    let (_, risk) = book
        .risk_on(&term_market(&[0.007, 0.012, 0.009, 0.011]))
        .expect("values and risks");
    let ids: Vec<String> = risk.entries().iter().map(|e| e.id.to_string()).collect();
    assert!(!ids.contains(&format!("exogenous {}", hull_white_sigma_label(usd()))));
    assert!(ids.contains(&format!(
        "exogenous {}",
        hull_white_sigma_piece_label(usd(), d(2029, 1, 1))
    )));
}

// --- struck on the swap delivered ---------------------------------------------

/// A SOFR swap pays two days after each accrual end, so the discount par leg
/// `P(S) − P(tₙ)` is not its floating leg; struck on the swap delivered, a
/// payer less a receiver under Hull-White — European exactly, a one-date
/// Bermudan within the lattice — is the swap's own value.
#[test]
fn hull_white_parity_is_the_delivered_swap() {
    use helixrs::{EuropeanSwaption, SwaptionEngine};
    let m = market(SIGMA);
    let ois = |side| match swap_builder_on_index(d(2027, 1, 5), d(2036, 1, 5), "USD-SOFR")
        .expect("a registered index")
        .with_notional(1_000_000.0)
        .with_fixed_rate(0.032)
        .with_side(side)
        .build()
        .expect("well specified")
    {
        AnyInstrument::Ois(s) => s,
        other => panic!("expected an OIS, got {}", other.product_name()),
    };
    let swap = npv(&ois(helixrs::Side::Payer), &m);
    let expiry = d(2027, 1, 5);
    let european = |side, kind| {
        let option = EuropeanSwaption::new(SwaptionUnderlying::Ois(ois(side)), expiry, 0.032, kind)
            .expect("well formed")
            .with_engine(SwaptionEngine::HullWhite);
        npv(&option, &m)
    };
    let bermudan = |side, kind| {
        let option = BermudanSwaption::new(
            SwaptionUnderlying::Ois(ois(side)),
            vec![expiry],
            0.032,
            kind,
        )
        .expect("well formed");
        npv(&option, &m)
    };
    let e = european(helixrs::Side::Payer, Side::Payer)
        - european(helixrs::Side::Receiver, Side::Receiver);
    assert!((e - swap).abs() < 1e-9 * 1_000_000.0, "{e} vs {swap}");
    let b = bermudan(helixrs::Side::Payer, Side::Payer)
        - bermudan(helixrs::Side::Receiver, Side::Receiver);
    // The lattice's own discretisation, about a basis point of notional.
    assert!((b - swap).abs() < 1e-4 * 1_000_000.0, "{b} vs {swap}");
}

/// The market path holds the constructors' rules: `B = (1 − e^{−aτ})/a` is
/// 0/0 at a = 0, where every exercise value goes NaN and is never taken, so a
/// Bermudan would price at exactly zero; a negative σ would price as |σ| on
/// the lattice and as intrinsic in Jamshidian. Each is refused by name instead.
#[test]
fn a_degenerate_hull_white_pin_is_refused_not_priced() {
    for (a, sigma, label) in [
        (0.0, SIGMA, "HW-USD"),
        (-0.01, SIGMA, "HW-USD"),
        (f64::NAN, SIGMA, "HW-USD"),
        (A, -0.01, "SIGMA"),
        (A, f64::NAN, "SIGMA"),
    ] {
        let c = Arc::new(curve());
        let m = MarketContext::new(valuation())
            .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&c))
            .with_projection("USD-SOFR", c)
            .with_pinned_input(hull_white_mean_reversion_label(usd()), a)
            .with_pinned_input(hull_white_sigma_label(usd()), sigma);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("its own layout");
        let option = bermudan();
        let priced = view
            .resolve(&option.risk_factors().expect("declares"))
            .and_then(|r| option.npv(&r));
        let err = priced.expect_err("refused, not priced");
        assert!(
            matches!(err, helixrs::PricingError::MalformedDeclaration { .. }),
            "{a} {sigma}: {err}"
        );
        assert!(err.to_string().contains(label), "{err}");
    }
}
