//! Dual-curve calibration, verified: a projection curve solved against a fixed
//! discount reprices its ladder; the single-curve case is the same solve; the
//! fixed discount contributes no derivative; nothing is recorded; and a
//! recorded EUR dual curve reproduces at printed precision.
//!
//! # The reference fixture
//!
//! Figures recorded at the precision shown:
//! valuation 2026-01-02; ESTR OIS 1Y/2Y/5Y/10Y at 2.30/2.45/2.62/2.80%;
//! EURIBOR-3M IRS at 2.55/2.72/2.91/3.11%; EURIBOR-6M IRS at
//! 2.68/2.85/3.04/3.24%. Recorded: 5Y continuously-compounded projection
//! zeros **287.44 bp** (3M) and **300.05 bp** (6M); the FRA strip's simple
//! forwards **249.333 / 249.333 / 249.341 / 249.341 bp** over
//! 2026-01-06→04-07, 04-07→07-07, 07-06→10-06, 10-06→2027-01-06; the
//! telescoped accumulation `N·(DF(2026-01-06)/DF(2031-01-06) − 1)` on
//! 10,000,000, recorded beside the leg's own compounded amount.
//!
//! **The 10Y calibration instrument reads one day past the last pillar**, through its final
//! 3M index window, so the curve's extrapolation is part of the fixture: the
//! forward is held flat past the last pillar, and nothing is pinned past the
//! printed precision.
//!
//! # The by-hand bootstrap
//!
//! Beyond the printed digits the curve is checked against a bootstrap written
//! out in this file, which shares nothing with the library but the swaps'
//! dates: log-linear discount factors in days, the last segment's forward
//! held flat past the last pillar, and each calibration instrument's par condition summed term
//! by term, `Σ τⱼ·Fⱼ·D(payⱼ) = q·Σ τᵢ·D(payᵢ)` with
//! `Fⱼ = (P(startⱼ)/P(endⱼ) − 1)/τ_window`. It states the three conventions
//! the fixture turns on: the bootstrap pillar is the swap's **final payment
//! date**; the builder's IBOR coupons project over the **index window** (a
//! 90-day accrual still carries the 91-day 3M rate — the strip's pairing of
//! 249.333/249.341 is that); and a window that ends a day past its own pillar
//! couples the calibration instrument to the next, which the sequential solve settles by
//! sweeping the finished curve.
//!
//! # Oracle
//!
//! Two, each for its own figures. The figures printed above are Helixio's own
//! values, pinned to detect regressions, and nothing is held past their printed
//! precision. Beyond those digits the curve is held to an independent hand
//! calculation: the by-hand bootstrap written out in this file.

use crate::common::{d, eur, usd};
use std::sync::Arc;

use helixrs::{
    AnyCoupon, AnyInstrument, Direction, VanillaSwap, spot_effective_date, swap_builder_on_index,
};
use helixrs::{
    AnyTemplate, BusinessDayConvention, DayCountFraction, FixingStore, FxRates, Period, PeriodUnit,
};
use jiff::civil::Date;

use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg};

use helixrs::statics::calendars::center;

use helixrs::statics::templates::registry;

use helixrs::qad::Tape;
use helixrs::{
    Calibrated, CalibrationError, CalibrationInstrument, CollateralSpec, Curve, MarketContext,
    Priceable, PricingRiskFactors, Tolerance, YieldCurve, calibrate_on, calibrate_with_on,
};

const VALUATION: (i32, u32, u32) = (2026, 1, 2);
const NOTIONAL: f64 = 10_000_000.0;

/// What a solved calibration instrument may leave of its value at `NOTIONAL`: the default
/// residual tolerance asks for less money than ten million's f64 arithmetic
/// can express, so a solve runs to the arithmetic's floor — a few parts in
/// 1e10 — and the honest bound is that floor with headroom.
const NOTIONAL_FLOOR: f64 = 1e-8;
const TENORS: [i32; 4] = [1, 2, 5, 10];
const ESTR: [f64; 4] = [0.0230, 0.0245, 0.0262, 0.0280];
const EURIBOR_3M: [f64; 4] = [0.0255, 0.0272, 0.0291, 0.0311];
const EURIBOR_6M: [f64; 4] = [0.0268, 0.0285, 0.0304, 0.0324];

fn valuation() -> Date {
    d(VALUATION.0, VALUATION.1, VALUATION.2)
}

/// A par-swap ladder for `index` from its registered template: effective at
/// the template's spot, one calibration instrument per tenor, pillar at each swap's termination.
fn ladder(index: &str, template: &str, quotes: &[f64]) -> Vec<CalibrationInstrument> {
    let (spot_lag, calendar, bdc) = match registry::lookup(template).expect("a registered template")
    {
        AnyTemplate::Ois(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        AnyTemplate::Vanilla(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        _ => panic!("a swap template"),
    };
    let spot = spot_effective_date(&calendar, valuation(), spot_lag, bdc);
    TENORS
        .iter()
        .zip(quotes)
        .map(|(years, quote)| {
            // Unadjusted: the schedule measures back from it and rolls it.
            let termination = calendar.advance(
                spot,
                Period::new(*years, PeriodUnit::Year),
                BusinessDayConvention::Unadjusted,
                false,
            );
            let swap = swap_builder_on_index(spot, termination, index)
                .expect("a registered index")
                .with_notional(NOTIONAL)
                .with_fixed_rate(*quote)
                .build()
                .expect("well specified");
            // The pillar is the swap's final payment date — the termination
            // advanced by the template's payment lag — so no coupon is ever
            // *paid* past the last pillar. The last 3M index window still ends
            // a day beyond it, into the flat-forward extrapolation.
            let pillar = last_payment_date(&swap);
            CalibrationInstrument::par(pillar, swap, *quote)
        })
        .collect()
}

/// The latest payment date across a swap's two legs.
fn last_payment_date(swap: &AnyInstrument) -> Date {
    let legs = match swap {
        AnyInstrument::Vanilla(s) => [&s.fixed, &s.floating],
        AnyInstrument::Ois(s) => [&s.fixed, &s.floating],
        _ => panic!("a swap"),
    };
    legs.iter()
        .flat_map(|leg| leg.coupons().iter().map(AnyCoupon::payment_date))
        .max()
        .expect("a coupon")
}

fn as_curve(c: &Calibrated) -> Curve {
    Curve::Piecewise(c.curve.clone())
}

/// The reference EUR set: ESTR discount, EURIBOR-3M and -6M projections.
fn eur_curves() -> (Curve, Curve, Curve) {
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let estr = calibrate_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &ladder("EUR-ESTR", "EUR-ESTR-OIS", &ESTR),
        &helixrs::CalibrationOptions::default(),
    )
    .expect("the OIS ladder");
    let disc = as_curve(&estr);
    let e3m = calibrate_with_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &ladder("EUR-EURIBOR-3M", "EUR-EURIBOR-3M-IRS", &EURIBOR_3M),
        &disc,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("the 3M ladder");
    let e6m = calibrate_with_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &ladder("EUR-EURIBOR-6M", "EUR-EURIBOR-6M-IRS", &EURIBOR_6M),
        &disc,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("the 6M ladder");
    (disc, as_curve(&e3m), as_curve(&e6m))
}

fn npv_in(product: &AnyInstrument, market: &MarketContext) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    Priceable::npv(product, &resolved).expect("prices")
}

// --- the solver ---------------------------------------------------------------

#[test]
fn the_projection_curve_reprices_its_ladder() {
    let (disc, e3m, _) = eur_curves();
    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(disc))
        .with_projection("EUR-EURIBOR-3M", Arc::new(e3m));
    for calibration_instrument in ladder("EUR-EURIBOR-3M", "EUR-EURIBOR-3M-IRS", &EURIBOR_3M) {
        let value = npv_in(&calibration_instrument.instrument, &market);
        assert!(
            value.abs() <= NOTIONAL_FLOOR,
            "calibration instrument at {} reprices to {value}",
            calibration_instrument.pillar
        );
    }
}

#[test]
fn the_single_curve_case_is_not_a_special_case() {
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    // An OIS template whose coupons pay on the pillars themselves: with a
    // payment lag the final coupon falls past the last pillar, where the
    // self-discounting solve extrapolates and the fixed-curve solve
    // interpolates to the next pillar — two different residuals with two
    // different roots, which is not the identity under test.
    let calibration_instruments = ladder("USD-EFFR", "USD-EFFR-OIS", &ESTR);
    let own = calibrate_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    let against_self = calibrate_with_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &calibration_instruments,
        &as_curve(&own),
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    // Coupons on the pillars: a triangular ladder, settled in the sequential
    // pass with no sweep moving a pillar.
    assert_eq!(own.sweeps, 0);
    assert_eq!(against_self.sweeps, 0);
    // Same root, reached along a different residual: agreement to the step
    // tolerance at every pillar, not bit identity.
    for (a, b) in own
        .curve
        .parameters()
        .iter()
        .zip(against_self.curve.parameters())
    {
        assert!(
            (a - b).abs() <= 10.0 * Tolerance::default().step,
            "{a} vs {b}"
        );
    }
    // And the second reprices the ladder under the first.
    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(as_curve(&own)))
        .with_projection("USD-EFFR", Arc::new(as_curve(&against_self)));
    for calibration_instrument in &calibration_instruments {
        assert!(npv_in(&calibration_instrument.instrument, &market).abs() <= NOTIONAL_FLOOR);
    }
}

#[test]
fn the_fixed_discount_contributes_no_derivative() {
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let (disc, _, _) = eur_curves();
    let before = match &disc {
        Curve::Piecewise(c) => c.parameters().to_vec(),
        _ => unreachable!(),
    };
    // A swap whose float leg has zero gearing pays a fixed spread against a
    // fixed rate: its value depends on the discount curve only.
    let sched = helixrs::statics::schedules::Schedule {
        dates: vec![d(2026, 1, 6), d(2027, 1, 6)],
    };
    let terms = |direction| LegTerms {
        notional: NOTIONAL,
        day_count: DayCountFraction::Act360,
        currency: eur(),
        direction,
        payment: PaymentRule::none(),
    };
    let swap = VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), 0.02),
        ibor_leg(&sched, &terms(Direction::Pay), "EUR-EURIBOR-3M", 0.0, 0.03),
        eur(),
        "EUR-EURIBOR-3M",
        CollateralSpec::Currency(eur()),
    );
    let calibration_instruments = [CalibrationInstrument::par(
        d(2027, 1, 6),
        AnyInstrument::Vanilla(swap),
        0.03,
    )];
    let err = calibrate_with_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &calibration_instruments,
        &disc,
        &helixrs::CalibrationOptions::default(),
    )
    .expect_err("nothing to solve against");
    assert!(
        matches!(err, CalibrationError::Insensitive { pillar: 0, .. }),
        "{err}"
    );
    let after = match &disc {
        Curve::Piecewise(c) => c.parameters().to_vec(),
        _ => unreachable!(),
    };
    assert_eq!(before, after);
}

#[test]
fn a_fixed_discount_solve_records_nothing() {
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let estr = calibrate_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &ladder("EUR-ESTR", "EUR-ESTR-OIS", &ESTR),
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    let disc = as_curve(&estr);
    let calibration_instruments = ladder("EUR-EURIBOR-3M", "EUR-EURIBOR-3M-IRS", &EURIBOR_3M);
    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let before = tape.statement_count();
    let out = calibrate_with_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &calibration_instruments,
        &disc,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    assert_eq!(before, tape.statement_count());
    assert_eq!(out.solves.len(), calibration_instruments.len());
}

// --- the reference dual curve -----------------------------------------------------

/// Continuously-compounded zero rate under Act/365F.
fn zero_rate(curve: &Curve, date: Date) -> f64 {
    let view = curve.view::<f64>();
    let tau = DayCountFraction::Act365Fixed.year_fraction(view.reference_date(), date);
    -view.discount(date).expect("in range").ln() / tau
}

/// The simple forward over `[start, end]` under Act/360.
fn simple_forward(curve: &Curve, start: Date, end: Date) -> f64 {
    let view = curve.view::<f64>();
    let tau = DayCountFraction::Act360.year_fraction(start, end);
    (view.discount(start).expect("in range") / view.discount(end).expect("in range") - 1.0) / tau
}

/// Calendar days from `from` to `to`, as the by-hand curve measures time.
fn days_between(from: Date, to: Date) -> f64 {
    f64::from((to - from).get_days())
}

/// A discount curve written out by hand: log-linear in days between dated
/// factors from the reference date, the last segment's forward held flat past
/// the last pillar.
struct HandCurve {
    reference: Date,
    dates: Vec<Date>,
    log_dfs: Vec<f64>,
}

impl HandCurve {
    fn discount(&self, date: Date) -> f64 {
        let days = |to: Date| days_between(self.reference, to);
        let t = days(date);
        // The segment holding `t`, or the last one extended past its end.
        let last = self.dates.len() - 1;
        let i = self
            .dates
            .iter()
            .position(|pillar| t <= days(*pillar))
            .unwrap_or(last);
        let (t0, y0) = if i == 0 {
            (0.0, 0.0)
        } else {
            (days(self.dates[i - 1]), self.log_dfs[i - 1])
        };
        let (t1, y1) = (days(self.dates[i]), self.log_dfs[i]);
        (y0 + (y1 - y0) * (t - t0) / (t1 - t0)).exp()
    }
}

/// A calibration instrument reduced to the dates and year fractions its par condition sums.
struct HandCalibrationInstrument {
    quote: f64,
    /// `(accrual, payment)` per fixed coupon.
    fixed: Vec<(f64, Date)>,
    /// `(accrual, window start, window end, window tau, payment)` per
    /// floating coupon.
    floating: Vec<(f64, Date, Date, f64, Date)>,
}

impl HandCalibrationInstrument {
    fn of(calibration_instrument: &CalibrationInstrument, quote: f64) -> Self {
        let AnyInstrument::Vanilla(swap) = &*calibration_instrument.instrument else {
            panic!("a vanilla swap");
        };
        let fixed = swap
            .fixed
            .coupons()
            .iter()
            .map(|c| (c.year_fraction(), c.payment_date()))
            .collect();
        let floating = swap
            .floating
            .coupons()
            .iter()
            .map(|c| {
                let AnyCoupon::Ibor(c) = c else {
                    panic!("a term coupon");
                };
                let window = c.fixing_window.expect("an index window");
                (
                    c.accrual,
                    window.start,
                    window.end,
                    window.tau,
                    c.payment_date,
                )
            })
            .collect();
        Self {
            quote,
            fixed,
            floating,
        }
    }

    /// Floating less fixed, per unit notional: zero at par.
    fn residual(&self, discount: &Curve, projection: &HandCurve) -> f64 {
        let view = discount.view::<f64>();
        let df = |date| view.discount(date).expect("in range");
        let floating: f64 = self
            .floating
            .iter()
            .map(|&(accrual, start, end, tau, payment)| {
                let forward = (projection.discount(start) / projection.discount(end) - 1.0) / tau;
                accrual * forward * df(payment)
            })
            .sum();
        let fixed: f64 = self
            .fixed
            .iter()
            .map(|&(accrual, payment)| accrual * df(payment))
            .sum();
        floating - self.quote * fixed
    }
}

/// The projection curve bootstrapped by hand against a fixed discount: each
/// pillar solved by secant on its own calibration instrument, the ladder swept until no pillar
/// moves.
fn hand_bootstrap(
    discount: &Curve,
    calibration_instruments: &[CalibrationInstrument],
    quotes: &[f64],
) -> HandCurve {
    let hand: Vec<HandCalibrationInstrument> = calibration_instruments
        .iter()
        .zip(quotes)
        .map(|(calibration_instrument, quote)| {
            HandCalibrationInstrument::of(calibration_instrument, *quote)
        })
        .collect();
    let mut curve = HandCurve {
        reference: valuation(),
        dates: calibration_instruments
            .iter()
            .map(|calibration_instrument| calibration_instrument.pillar)
            .collect(),
        log_dfs: calibration_instruments
            .iter()
            .zip(quotes)
            .map(|(calibration_instrument, quote)| {
                -quote * days_between(valuation(), calibration_instrument.pillar) / 365.0
            })
            .collect(),
    };
    for _ in 0..200 {
        let mut moved = 0.0_f64;
        for (i, calibration_instrument) in hand.iter().enumerate() {
            let start = curve.log_dfs[i];
            let (mut x0, mut x1) = (start, start - 1e-4);
            curve.log_dfs[i] = x0;
            let mut f0 = calibration_instrument.residual(discount, &curve);
            for _ in 0..50 {
                curve.log_dfs[i] = x1;
                let f1 = calibration_instrument.residual(discount, &curve);
                if f1 == f0 {
                    break;
                }
                let next = x1 - f1 * (x1 - x0) / (f1 - f0);
                (x0, f0, x1) = (x1, f1, next);
                if (x1 - x0).abs() < 1e-16 {
                    break;
                }
            }
            curve.log_dfs[i] = x1;
            moved = moved.max((x1 - start).abs());
        }
        if moved < 1e-15 {
            return curve;
        }
    }
    panic!("the by-hand bootstrap did not settle");
}

#[test]
fn the_reference_dual_curve_reproduces() {
    let (disc, e3m, e6m) = eur_curves();
    let five_years = d(2031, 1, 6);
    let z3 = zero_rate(&e3m, five_years) * 1e4;
    let z6 = zero_rate(&e6m, five_years) * 1e4;
    assert!((z3 - 287.44).abs() < 5e-3, "5Y 3M zero {z3} bp vs 287.44");
    assert!((z6 - 300.05).abs() < 5e-3, "5Y 6M zero {z6} bp vs 300.05");

    // Beyond the printed digits: the bootstrap written out by hand, pillar by
    // pillar, and the flat forward a day past the last of them.
    let past_the_end = d(2036, 1, 9);
    let hand_3m = hand_bootstrap(
        &disc,
        &ladder("EUR-EURIBOR-3M", "EUR-EURIBOR-3M-IRS", &EURIBOR_3M),
        &EURIBOR_3M,
    );
    let hand_6m = hand_bootstrap(
        &disc,
        &ladder("EUR-EURIBOR-6M", "EUR-EURIBOR-6M-IRS", &EURIBOR_6M),
        &EURIBOR_6M,
    );
    for (name, curve, hand) in [("3M", &e3m, &hand_3m), ("6M", &e6m, &hand_6m)] {
        let view = curve.view::<f64>();
        for date in hand.dates.iter().copied().chain([past_the_end]) {
            let (ours, theirs) = (view.discount(date).expect("in range"), hand.discount(date));
            assert!(
                (ours - theirs).abs() < 1e-12,
                "{name} factor at {date}: {ours} vs {theirs} by hand"
            );
        }
    }

    // The FRA strip: the fixture records the accrual dates, which pins the
    // spot lag and calendar as well as the rates.
    let strip = [
        (d(2026, 1, 6), d(2026, 4, 7), 249.333),
        (d(2026, 4, 7), d(2026, 7, 7), 249.333),
        (d(2026, 7, 6), d(2026, 10, 6), 249.341),
        (d(2026, 10, 6), d(2027, 1, 6), 249.341),
    ];
    for (start, end, reference) in strip {
        let fwd = simple_forward(&e3m, start, end) * 1e4;
        assert!(
            (fwd - reference).abs() < 5e-4,
            "forward {start}→{end}: {fwd} bp vs {reference}"
        );
    }

    // The zero-coupon floating accumulation over the 5Y swap's life.
    let view = e3m.view::<f64>();
    let accumulation = NOTIONAL
        * (view.discount(d(2026, 1, 6)).expect("in range")
            / view.discount(five_years).expect("in range")
            - 1.0);
    let by_hand = NOTIONAL * (hand_3m.discount(d(2026, 1, 6)) / hand_3m.discount(five_years) - 1.0);
    assert!(
        (accumulation - by_hand).abs() < 1e-4,
        "accumulation {accumulation} vs {by_hand} by hand"
    );
}

#[test]
fn a_window_past_its_pillar_is_settled_by_a_sweep() {
    // The 5Y EURIBOR-3M swap's last index window ends 2031-01-07, a day past
    // its 2031-01-06 pillar: the sequential pass prices it against a flat
    // extrapolation the 10Y pillar then replaces, and a sweep re-solves it
    // on the finished curve. The curve returned reprices every calibration instrument.
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let (disc, _, _) = eur_curves();
    let calibration_instruments = ladder("EUR-EURIBOR-3M", "EUR-EURIBOR-3M-IRS", &EURIBOR_3M);
    let out = calibrate_with_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &calibration_instruments,
        &disc,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    assert!(out.sweeps >= 1, "expected a sweep to move the 5Y pillar");
    assert!(
        out.solves
            .iter()
            .all(|s| s.residual.abs() <= NOTIONAL_FLOOR)
    );
}

#[test]
fn a_projection_curve_needs_something_to_solve() {
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let (disc, _, _) = eur_curves();
    let err = calibrate_with_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &[],
        &disc,
        &helixrs::CalibrationOptions::default(),
    )
    .expect_err("no calibration instruments");
    assert!(matches!(err, CalibrationError::Malformed(_)));
}

// --- solved together -----------------------------------------------------------

fn eur_discount_roles() -> Vec<helixrs::CurveId> {
    vec![
        helixrs::CurveId::Discount(CollateralSpec::Currency(eur())),
        helixrs::CurveId::Projection("EUR-ESTR".to_owned()),
    ]
}

/// An ordered set — the ESTR curve self-discounting, the two EURIBOR curves
/// on it — solved jointly is the sequential solve.
#[test]
fn an_ordered_set_solved_jointly_is_the_sequential_solve() {
    let (disc, e3m, e6m) = eur_curves();
    let joint = helixrs::calibrate_jointly_on(
        &helixrs::MarketContext::new(valuation()),
        &[
            helixrs::JointCurve {
                roles: eur_discount_roles(),
                calibration_instruments: ladder("EUR-ESTR", "EUR-ESTR-OIS", &ESTR),
            },
            helixrs::JointCurve {
                roles: vec![helixrs::CurveId::Projection("EUR-EURIBOR-3M".to_owned())],
                calibration_instruments: ladder(
                    "EUR-EURIBOR-3M",
                    "EUR-EURIBOR-3M-IRS",
                    &EURIBOR_3M,
                ),
            },
            helixrs::JointCurve {
                roles: vec![helixrs::CurveId::Projection("EUR-EURIBOR-6M".to_owned())],
                calibration_instruments: ladder(
                    "EUR-EURIBOR-6M",
                    "EUR-EURIBOR-6M-IRS",
                    &EURIBOR_6M,
                ),
            },
        ],
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    for ((_, solved), sequential) in joint.curves.iter().zip([disc, e3m, e6m]) {
        let Curve::Piecewise(sequential) = sequential else {
            panic!("a piecewise curve")
        };
        for (a, b) in solved.parameters().iter().zip(sequential.parameters()) {
            assert!((a - b).abs() < 1e-12, "{a} vs {b}");
        }
    }
}

/// A coupled set: the discount curve quoted only by ESTR/EURIBOR-3M basis
/// swaps and the 3M curve only by IRS. Every calibration instrument reads both curves, so no
/// order solves it — the sequential ESTR solve refuses a calibration instrument projecting two
/// indices — and the joint solve reprices every calibration instrument.
#[test]
fn a_basis_coupled_set_is_solved_together() {
    let curves = basis_coupled_set();
    assert!(
        calibrate_on(
            &helixrs::MarketContext::new(valuation()),
            &curves[0].calibration_instruments,
            &helixrs::CalibrationOptions::default()
        )
        .is_err(),
        "the basis ladder cannot be solved on its own"
    );
    let joint = helixrs::calibrate_jointly_on(
        &helixrs::MarketContext::new(valuation()),
        &curves,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves together");
    let pinned = |key: usize| Arc::new(Curve::Piecewise(joint.curves[key].1.clone()));
    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), pinned(0))
        .with_projection("EUR-ESTR", pinned(0))
        .with_projection("EUR-EURIBOR-3M", pinned(1));
    for curve in &curves {
        for calibration_instrument in &curve.calibration_instruments {
            let value = npv_in(&calibration_instrument.instrument, &market);
            assert!(
                value.abs() < 1e-6,
                "a calibration instrument does not reprice: {value}"
            );
        }
    }
    assert!(
        joint.residual <= NOTIONAL_FLOOR,
        "joint residual {} after {} iterations",
        joint.residual,
        joint.iterations
    );
}

/// A budget the coupled set cannot meet is refused by name, never handed
/// back as a curve that does not reprice.
#[test]
fn a_joint_solve_that_does_not_converge_is_refused() {
    let tolerance = Tolerance {
        max_iterations: 1,
        ..Tolerance::default()
    };
    let refused = helixrs::calibrate_jointly_on(
        &helixrs::MarketContext::new(valuation()),
        &basis_coupled_set(),
        &helixrs::CalibrationOptions {
            tolerance,
            ..Default::default()
        },
    );
    assert!(
        matches!(
            refused,
            Err(helixrs::CalibrationError::FitNotConverged { .. })
        ),
        "{refused:?}"
    );
}

fn basis_coupled_set() -> [helixrs::JointCurve; 2] {
    use helixrs::TenorBasisSwap;
    const BASIS: [f64; 4] = [0.0022, 0.0024, 0.0027, 0.0029];
    let AnyTemplate::TenorBasis(basis) =
        registry::lookup("EUR-ESTR-EURIBOR-BASIS").expect("registered")
    else {
        panic!("a basis template")
    };
    let calendar = center("EUTA");
    let spot = spot_effective_date(
        &calendar,
        valuation(),
        Period::new(2, PeriodUnit::Day),
        BusinessDayConvention::Following,
    );
    let basis_calibration_instruments: Vec<CalibrationInstrument> = TENORS
        .iter()
        .zip(BASIS)
        .map(|(years, spread)| {
            let termination = calendar.advance(
                spot,
                Period::new(*years, PeriodUnit::Year),
                BusinessDayConvention::ModifiedFollowing,
                false,
            );
            let swap = AnyInstrument::TenorBasis(Box::new(
                TenorBasisSwap::from_template(&basis, spot, termination, NOTIONAL, spread)
                    .expect("a basis swap"),
            ));
            let pillar = swap
                .legs()
                .expect("legs")
                .iter()
                .flat_map(|leg| leg.coupons().iter().map(AnyCoupon::payment_date))
                .max()
                .expect("a coupon");
            CalibrationInstrument::spread(pillar, swap, spread)
        })
        .collect();
    [
        helixrs::JointCurve {
            roles: eur_discount_roles(),
            calibration_instruments: basis_calibration_instruments,
        },
        helixrs::JointCurve {
            roles: vec![helixrs::CurveId::Projection("EUR-EURIBOR-3M".to_owned())],
            calibration_instruments: ladder("EUR-EURIBOR-3M", "EUR-EURIBOR-3M-IRS", &EURIBOR_3M),
        },
    ]
}

#[test]
fn a_held_overnight_curve_allows_a_single_tenor_basis_fit() {
    let (discount, _, _) = eur_curves();
    let discount = Arc::new(discount);
    let base = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), discount.clone())
        .with_projection("EUR-ESTR", discount);
    let [basis, term] = basis_coupled_set();
    let ladder = helixrs::JointCurve {
        roles: term.roles,
        calibration_instruments: basis.calibration_instruments,
    };
    let fit = |ladder: &helixrs::JointCurve| {
        helixrs::calibrate_jointly_on(
            &base,
            std::slice::from_ref(ladder),
            &helixrs::CalibrationOptions::default(),
        )
        .expect("single projection")
    };
    // Cover both a triangular ladder and one whose first reset window
    // reads the next pillar, requiring the general solver to recover.
    let mut triangular = ladder.clone();
    for calibration_instrument in &mut triangular.calibration_instruments {
        calibration_instrument.pillar += jiff::Span::new().days(7);
    }
    let mut crossing = triangular.clone();
    crossing.calibration_instruments[0].pillar -= jiff::Span::new().days(30);
    for ladder in [triangular, crossing] {
        let solved = fit(&ladder);
        let market = base.clone().with_projection(
            "EUR-EURIBOR-3M",
            Arc::new(Curve::Piecewise(solved.curves[0].1.clone())),
        );
        for calibration_instrument in &ladder.calibration_instruments {
            assert!(npv_in(&calibration_instrument.instrument, &market).abs() < 1e-6);
        }
        // A second unused role forces the general stacked Newton path.
        let mut general = ladder.clone();
        general
            .roles
            .push(helixrs::CurveId::Projection("OTHER".into()));
        let reference = fit(&general);
        for calibration_instrument in &ladder.calibration_instruments {
            let factor = |fit: &helixrs::JointCalibration| {
                fit.curves[0]
                    .1
                    .view::<f64>()
                    .discount(calibration_instrument.pillar)
                    .unwrap()
            };
            assert!((factor(&solved) - factor(&reference)).abs() < 1e-11);
        }
    }
}
