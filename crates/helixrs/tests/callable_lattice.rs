//! The callable-bond family, verified: degeneracy, invariants, risk axes,
//! second order, and the tie-out against recorded figures.
//!
//! # The reference fixture
//!
//! Figures recorded at full precision
//! (general-trinomial geometry, DEFAULT_STEPS_PER_YEAR = 50): valuation 2026-01-01, a 6% annual
//! 30/360 bullet issued at valuation maturing 2031-01-01, callable 2028-06-15
//! at 100 clean, flat 4.5% continuously-compounded curve, Hull-White a = 0.03.
//! Recorded figures (clean per 100, T+0 settlement):
//!
//! | σ     | callable    | option    |
//! |-------|-------------|-----------|
//! | 0.000 | 103.208745  | 2.895764  |
//! | 0.005 | 103.185017  | 2.919492  |
//! | 0.012 | 102.692541  | 3.411968  |
//! | 0.020 | 101.814940  | 4.289569  |
//! | 0.030 | 100.608686  | 5.495823  |
//!
//! with the bullet at 106.104509 and, at a 98.0 clean quote, an OAS that
//! reprices it to 1e-7.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.

use crate::common::d;
use helixrs::instruments::bonds::curve_npv;
use helixrs::{
    AnyInstrument, Book, CallKind, CallPrice, Callability, CallableBond, DayCountFraction,
    FixedRateBond, Frequency, Trade, pv_weighted_time, yield_from_dirty_price,
};
use jiff::civil::Date;

use helixrs::models::lattice::DEFAULT_STEPS_PER_YEAR;

use helixrs::qad::{Adjoint, FirstOrderForward, SecondOrderForward, Tape};
use helixrs::{
    Curve, HullWhiteParameters, MarketContext, PiecewiseDiscount, Priceable, PricingError,
    PricingRiskFactors, callable_oas_with, clean_price_at_oas_with,
    hull_white_mean_reversion_label, hull_white_sigma_label,
};
use helixrs::{HullWhiteLattice, TimeGrid, YieldCurve};

const VALUATION: (i32, u32, u32) = (2026, 1, 1);
const MATURITY: (i32, u32, u32) = (2031, 1, 1);
const CALL: (i32, u32, u32) = (2028, 6, 15);
const A: f64 = 0.03;
const SIGMA: f64 = 0.012;

fn valuation() -> Date {
    d(VALUATION.0, VALUATION.1, VALUATION.2)
}

/// The flat 4.5% continuously-compounded curve, as DF pillars (loglinear DF
/// interpolation is exact for a flat continuous zero).
fn flat_curve(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2033, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"))
}

fn bullet_host() -> FixedRateBond {
    FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        valuation(),
        d(MATURITY.0, MATURITY.1, MATURITY.2),
        0.06,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
}

fn callable() -> CallableBond {
    CallableBond::new(
        bullet_host(),
        vec![Callability::call(d(CALL.0, CALL.1, CALL.2), 100.0)],
    )
}

fn market_with(sigma: f64) -> MarketContext {
    let ccy = "USD".parse().expect("a currency");
    MarketContext::new(valuation())
        .with_discount(
            helixrs::CollateralSpec::Currency(ccy),
            std::sync::Arc::new(flat_curve(0.045)),
        )
        .with_pinned_input(hull_white_mean_reversion_label(ccy), A)
        .with_pinned_input(hull_white_sigma_label(ccy), sigma)
}

fn clean_npv(market: &MarketContext, bond: &CallableBond) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");
    let dirty: f64 = bond.npv(&resolved).expect("prices");
    dirty / (bond.bond.face / 100.0) - bond.bond.accrued(valuation())
}

// --- bullet degeneracy is an identity ----------------------------------------

#[test]
fn an_empty_schedule_is_the_bullet_bond_exactly() {
    let market = market_with(SIGMA);
    let empty = CallableBond::new(bullet_host(), Vec::new());
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&empty.risk_factors().expect("declares"))
        .expect("resolves");
    let as_callable: f64 = empty.npv(&resolved).expect("prices");
    let as_bullet: f64 = curve_npv(&bullet_host(), &resolved.disc, valuation()).expect("prices");
    assert_eq!(as_callable, as_bullet, "the degeneracy must be an identity");

    // A make-whole-only schedule is equally non-exercisable and equally exact.
    let mw = CallableBond::new(
        bullet_host(),
        vec![Callability {
            date: d(CALL.0, CALL.1, CALL.2),
            price: CallPrice::MakeWhole { spread_bp: 25.0 },
            kind: CallKind::Call,
        }],
    );
    // The declaration is honest too: nothing exercisable, no σ demanded.
    assert!(mw.risk_factors().expect("declares").hull_white.is_none());
    let resolved = view
        .resolve(&mw.risk_factors().expect("declares"))
        .expect("resolves");
    let as_mw: f64 = mw.npv(&resolved).expect("prices");
    assert_eq!(as_mw, as_bullet, "a make-whole-only schedule is a bullet");
}

// --- fail loud on a missing parameter -----------------------------------------

#[test]
fn a_missing_sigma_fails_naming_the_label() {
    let ccy = "USD".parse().expect("a currency");
    let market = MarketContext::new(valuation())
        .with_discount(
            helixrs::CollateralSpec::Currency(ccy),
            std::sync::Arc::new(flat_curve(0.045)),
        )
        .with_pinned_input(hull_white_mean_reversion_label(ccy), A); // σ absent
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let Err(err) = view.resolve(&callable().risk_factors().expect("declares")) else {
        panic!("a market with no sigma must not resolve")
    };
    match err {
        PricingError::MissingExogenous { label } => {
            assert_eq!(label, hull_white_sigma_label(ccy));
        }
        other => panic!("wrong error: {other}"),
    }
}

// --- vega and mean-reversion risk on the ordinary axes -------------------------

#[test]
fn sigma_and_mean_reversion_carry_risk_on_the_exogenous_axes() {
    let market = market_with(SIGMA);
    let book = Book::new().with(Trade::new(
        "CALL-001",
        AnyInstrument::Callable(Box::new(callable())),
        1.0,
    ));
    let (npv, risk) = book.risk_on(&market).expect("values and risks");
    assert!(npv.is_finite());
    let ccy = "USD".parse().expect("a currency");
    let sigma_row = risk
        .entries()
        .iter()
        .find(|e| e.id.to_string() == format!("exogenous {}", hull_white_sigma_label(ccy)))
        .expect("a vega row");
    assert!(
        sigma_row.value < 0.0,
        "an issuer call is short volatility; vega was {}",
        sigma_row.value
    );
    let a_row = risk
        .entries()
        .iter()
        .find(|e| e.id.to_string() == format!("exogenous {}", hull_white_mean_reversion_label(ccy)))
        .expect("a mean-reversion row");
    assert!(a_row.value.is_finite());

    // And the AD vega agrees with a central bump of the passive reprice.
    let h = 1e-5;
    let up = clean_npv(&market_with(SIGMA + h), &callable());
    let dn = clean_npv(&market_with(SIGMA - h), &callable());
    let fd = (up - dn) / (2.0 * h) * (callable().bond.face / 100.0);
    assert!(
        (sigma_row.value - fd).abs() <= 1e-4 * fd.abs().max(1.0),
        "AD vega {} vs FD {fd}",
        sigma_row.value
    );
}

// --- zero-vol OAS is the z-spread --------------------------------------------

#[test]
fn zero_volatility_oas_is_the_z_spread() {
    // Out-of-the-money at zero vol: a 2% coupon against a 4.5% curve is deep
    // below par, so the issuer never calls on the forwards alone.
    let discount_bond = FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        valuation(),
        d(MATURITY.0, MATURITY.1, MATURITY.2),
        0.02,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    let otm = CallableBond::new(
        discount_bond.clone(),
        vec![Callability::call(d(CALL.0, CALL.1, CALL.2), 100.0)],
    );
    let market = market_with(0.0);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&otm.risk_factors().expect("declares"))
        .expect("resolves");

    let quote = 85.0;
    let oas = callable_oas_with(&otm, &resolved, quote).expect("brackets");

    // The library's own z-spread of the same quote, not a bisection carried
    // in the test: a requirement discharged by an in-test reimplementation
    // is not discharged.
    let z = helixrs::z_spread_with(
        &discount_bond,
        &resolved,
        quote,
        helixrs::statics::securities::PriceBasis::Clean,
    )
    .expect("brackets");
    assert!(
        (oas - z).abs() < 1e-9,
        "zero-vol OAS {oas} vs z-spread {z} — the exact-dates grid should make these equal"
    );
}

// --- cross-mode bit identity -------------------------------------------------

#[test]
fn the_callable_values_identically_in_every_mode() {
    let market = market_with(SIGMA);
    let bond = callable();
    let factors = bond.risk_factors().expect("declares");

    let passive: f64 = {
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted).expect("layout");
        bond.npv(&view.resolve(&factors).expect("resolves"))
            .expect("prices")
    };
    let forward: f64 = {
        let lifted = market.lift::<FirstOrderForward<f64>>();
        let view = market.view(&lifted).expect("layout");
        let out: FirstOrderForward<f64> = bond
            .npv(&view.resolve(&factors).expect("resolves"))
            .expect("prices");
        out.value()
    };
    assert_eq!(passive, forward, "forward mode drifted");
    let reverse: f64 = {
        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let mut lifted = market.lift::<Adjoint<f64>>();
        lifted.register(&mut tape);
        let view = market.view(&lifted).expect("layout");
        let out: Adjoint<f64> = bond
            .npv(&view.resolve(&factors).expect("resolves"))
            .expect("prices");
        out.value()
    };
    assert_eq!(passive, reverse, "reverse mode drifted");
}

// --- second order via SecondOrderForward vs central differences ----------------------------

#[test]
fn second_order_forward_sigma_gamma_matches_finite_differences() {
    let bond = callable();
    // Seed σ as the SecondOrderForward direction through the market: lift, then substitute
    // the seeded parameter by rebuilding the lifted values is the store's
    // business; here the direct route is a hand-built view — the same one the
    // resolver would produce, with σ seeded.
    let price_at = |sigma: f64| clean_npv(&market_with(sigma), &bond);

    let forward_value: SecondOrderForward<f64> = {
        let market = market_with(SIGMA);
        let lifted = market.lift::<SecondOrderForward<f64>>();
        let view = market.view(&lifted).expect("layout");
        let mut resolved = view
            .resolve(&bond.risk_factors().expect("declares"))
            .expect("resolves");
        let p = resolved.hull_white.clone().expect("resolved");
        resolved.hull_white = Some(HullWhiteParameters::flat(
            p.mean_reversion,
            SecondOrderForward::with_derivatives(SIGMA, 1.0, 0.0),
        ));
        bond.npv(&resolved).expect("prices")
    };

    let h = 1e-4;
    let (up, at, dn) = (price_at(SIGMA + h), price_at(SIGMA), price_at(SIGMA - h));
    let scale = bond.bond.face / 100.0;
    let fd1 = (up - dn) / (2.0 * h) * scale;
    let fd2 = (up - 2.0 * at + dn) / (h * h) * scale;

    assert!(
        (forward_value.first_derivative() - fd1).abs() <= 1e-3 * fd1.abs().max(1.0),
        "SecondOrderForward dV/dσ {} vs FD {fd1}",
        forward_value.first_derivative()
    );
    assert!(
        (forward_value.second_derivative() - fd2).abs() <= 5e-2 * fd2.abs().max(1.0),
        "SecondOrderForward d²V/dσ² {} vs FD {fd2}",
        forward_value.second_derivative()
    );
}

// --- the reference tie-out ---------------------------------------------------

/// The tolerance is the recorded figures' printed precision (six decimals): at
/// 5e-9 the only failures are their rounding, i.e. the lattice matches the
/// fixture to every recorded digit.
#[test]
fn the_reference_figures_are_reproduced() {
    let bond = callable();
    let bullet = clean_npv(
        &market_with(SIGMA),
        &CallableBond::new(bullet_host(), Vec::new()),
    );
    assert!(
        (bullet - 106.104509).abs() < 5e-7,
        "bullet {bullet} vs reference 106.104509"
    );
    for (sigma, reference) in [
        (0.000, 103.208745),
        (0.005, 103.185017),
        (0.012, 102.692541),
        (0.020, 101.814940),
        (0.030, 100.608686),
    ] {
        let got = clean_npv(&market_with(sigma), &bond);
        assert!(
            (got - reference).abs() < 5e-7,
            "callable at σ={sigma}: {got} vs reference {reference}"
        );
    }
}

// --- geometry is separable from the fit ----------------------------------------

/// One geometry, fitted against ten curves, prices each
/// exactly as a lattice built fresh against that curve would — bit for bit.
#[test]
fn reused_geometry_refits_and_prices_identically() {
    struct Unit {
        last: usize,
    }
    impl helixrs::DiscretizedAsset<f64> for Unit {
        fn last_step(&self) -> usize {
            self.last
        }
        fn adjust_values(&self, step: usize, _: &HullWhiteLattice<f64>, values: &mut [f64]) {
            if step == self.last {
                values.fill(1.0);
            }
        }
    }

    let grid = || TimeGrid::build(valuation(), d(2031, 1, 1), 50).expect("a grid");
    let mut shared =
        HullWhiteLattice::geometry(helixrs::HullWhiteParameters::flat(A, SIGMA), grid());
    for scenario in 0..10 {
        let z = 0.02 + 0.005 * f64::from(scenario);
        let storage = flat_curve(z);
        let view = storage.view::<f64>();
        let asset = Unit {
            last: shared.grid().n_steps(),
        };

        shared.fit(&view).expect("fits");
        let reused = shared.rollback(&asset, 0.0);

        let fresh =
            HullWhiteLattice::build(helixrs::HullWhiteParameters::flat(A, SIGMA), grid(), &view)
                .expect("fits");
        let built = fresh.rollback(&asset, 0.0);

        assert_eq!(
            reused, built,
            "scenario {scenario}: refit drifted from a fresh build"
        );
        // And the fit reprices the curve it was fitted to.
        let df = view.discount(d(2031, 1, 1)).expect("in range");
        assert!(
            (reused - df).abs() < 1e-6,
            "scenario {scenario}: {reused} vs {df}"
        );
    }
}

// --- the tape cost per node ---------------------------------------------------

/// The node count of the lattice the pricer builds for `bond`: the same grid
/// (flow dates and exercisable call dates as exact slices, at the default
/// density), rebuilt here and summed slice by slice.
fn pricer_node_count(bond: &CallableBond, market: &MarketContext) -> usize {
    let mut mandatory: Vec<Date> = bond
        .bond
        .dated_flows_per_100(valuation())
        .into_iter()
        .map(|(d, _)| d)
        .collect();
    mandatory.push(d(CALL.0, CALL.1, CALL.2));
    let grid = TimeGrid::build_with_mandatory(
        valuation(),
        bond.bond.maturity(),
        DEFAULT_STEPS_PER_YEAR,
        &mandatory,
    )
    .expect("a grid");
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");
    let lattice = HullWhiteLattice::build(
        helixrs::HullWhiteParameters::flat(A, SIGMA),
        grid,
        &resolved.disc,
    )
    .expect("fits");
    (0..=lattice.grid().n_steps())
        .map(|i| lattice.levels(i).count())
        .sum()
}

/// What a reverse-mode callable valuation records, per node. The lattice
/// geometry is active — σ and a on the ordinary axes — at a stated tape cost,
/// and this test holds that cost under its ceiling.
#[test]
fn reverse_mode_statements_per_node_stay_within_budget() {
    // 2,156,470 statements over 63,662 nodes = 34 per node, with the `q^j`
    // ladder in the geometry.
    const BUDGET: usize = 34;
    let bond = callable();
    let market = market_with(SIGMA);
    let factors = bond.risk_factors().expect("declares");
    let nodes = pricer_node_count(&bond, &market);

    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let before = tape.statement_count();
    let mut lifted = market.lift::<Adjoint<f64>>();
    lifted.register(&mut tape);
    let view = market.view(&lifted).expect("layout");
    let out: Adjoint<f64> = bond
        .npv(&view.resolve(&factors).expect("resolves"))
        .expect("prices");
    assert!(out.value().is_finite());
    let statements = tape.statement_count() - before;

    // Integer ceiling so the pin is exact rather than a float compare.
    let per_node = statements.div_ceil(nodes);
    assert!(
        per_node <= BUDGET,
        "{statements} statements over {nodes} nodes = {per_node} per node, over the \
         budget of {BUDGET}"
    );
}

// --- yield to call and yield to worst -----------------------------------------
//
// A call schedule is a set of redemption scenarios; each has a yield, and the
// issuer picks the one worst for the holder. These reuse the crate's yield
// solver over truncated flows — no second solver, no second pricing body.

/// A bullet has one scenario, so its worst yield is its yield to maturity and
/// the date it reports is the maturity.
#[test]
fn a_bullets_worst_yield_is_its_yield_to_maturity() {
    use helixrs::YieldBasis;

    let bullet = CallableBond::new(bullet_host(), Vec::new());
    let basis = YieldBasis::compounded(bullet.bond.frequency);
    let dirty = 104.0;
    let (date, y) = bullet
        .yield_to_worst(dirty, valuation(), basis)
        .expect("solves");
    let ytm = yield_from_dirty_price(&bullet.bond, dirty, valuation(), basis).expect("solves");
    assert_eq!(date, bullet.bond.maturity());
    assert_eq!(y, ytm);
}

/// The worst is the minimum over the scenarios, and the reported date is the
/// one attaining it.
#[test]
fn the_worst_yield_is_the_minimum_over_scenarios() {
    use helixrs::YieldBasis;

    let b = CallableBond::new(
        bullet_host(),
        vec![
            Callability::call(d(2028, 6, 15), 102.0),
            Callability::call(d(2029, 6, 15), 101.0),
            Callability::call(d(2030, 6, 15), 100.0),
        ],
    );
    let basis = YieldBasis::compounded(b.bond.frequency);
    // Priced above every call price: calling early is the holder's bad case.
    let dirty = 108.0;

    let (date, worst) = b.yield_to_worst(dirty, valuation(), basis).expect("solves");

    let mut scenarios = vec![(
        b.bond.maturity(),
        b.yield_to_maturity_scenario(dirty, valuation(), basis)
            .expect("solves"),
    )];
    for entry in &b.schedule {
        scenarios.push((
            entry.date,
            b.yield_to_call(dirty, entry, valuation(), basis)
                .expect("solves"),
        ));
    }
    let (best_date, best) = scenarios
        .into_iter()
        .fold(None::<(Date, f64)>, |acc, (dt, y)| match acc {
            Some((_, cur)) if cur <= y => acc,
            _ => Some((dt, y)),
        })
        .expect("at least one scenario");

    assert_eq!(date, best_date, "the reported date must attain the minimum");
    assert!((worst - best).abs() < 1e-12, "{worst} vs {best}");
    assert!(
        worst
            < b.yield_to_maturity_scenario(dirty, valuation(), basis)
                .expect("solves"),
        "a bond above its call prices should be worst on an early call"
    );
}

/// Under ACT/ACT.ICMA a call between two coupons is timed on the bond's own
/// period axis: a par call a day before maturity yields what the maturity
/// does, and a premium bond called a quarter early yields less.
#[test]
fn an_icma_call_between_coupons_is_timed_on_the_bonds_axis() {
    use helixrs::YieldBasis;

    let host = FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        d(2023, 11, 15),
        d(2033, 11, 15),
        0.045,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("a bullet");
    let basis = YieldBasis::compounded(host.frequency);
    let settle = d(2026, 10, 2);
    let dirty = 104.711_956_518_997_23;
    let ytm = yield_from_dirty_price(&host, dirty, settle, basis).expect("solves");
    let to = |date: Date| {
        let entry = Callability::call(date, 100.0);
        CallableBond::new(host.clone(), vec![entry.clone()])
            .yield_to_call(dirty, &entry, settle, basis)
            .expect("solves")
    };
    let eve = to(d(2033, 11, 14));
    assert!(
        (eve - ytm).abs() < 2e-6,
        "a day early {eve} vs maturity {ytm}"
    );
    assert!(
        to(d(2033, 8, 15)) < ytm,
        "a premium bond called early yields less"
    );
    // Independently: the cash flows on the ICMA axis solve to 3.9963%.
    assert!((to(d(2033, 8, 15)) - 0.039_963_161).abs() < 1e-8);
}

/// Exercise dates not after settlement are not scenarios.
#[test]
fn past_exercise_dates_are_not_scenarios() {
    use helixrs::CallYieldError;
    use helixrs::YieldBasis;

    let b = callable();
    let basis = YieldBasis::compounded(b.bond.frequency);
    let after_the_call = d(2029, 1, 1);
    let dirty = 104.0;

    let (date, _) = b
        .yield_to_worst(dirty, after_the_call, basis)
        .expect("solves");
    assert_eq!(
        date,
        b.bond.maturity(),
        "the only remaining scenario is maturity"
    );

    let entry = &b.schedule[0];
    match b.yield_to_call(dirty, entry, after_the_call, basis) {
        Err(CallYieldError::Past { .. }) => {}
        other => panic!("expected a past-date error, got {other:?}"),
    }
}

/// A make-whole redemption is curve-dependent, so it has no curve-free yield:
/// a typed error, never a NaN.
#[test]
fn a_make_whole_call_has_no_curve_free_yield() {
    use helixrs::CallYieldError;
    use helixrs::YieldBasis;

    let make_whole = Callability {
        date: d(2028, 6, 15),
        price: CallPrice::MakeWhole { spread_bp: 50.0 },
        kind: CallKind::Call,
    };
    let b = CallableBond::new(bullet_host(), vec![make_whole.clone()]);
    let basis = YieldBasis::compounded(b.bond.frequency);
    let dirty = 108.0;

    match b.yield_to_call(dirty, &make_whole, valuation(), basis) {
        Err(CallYieldError::MakeWhole { date }) => assert_eq!(date, make_whole.date),
        other => panic!("expected a make-whole error, got {other:?}"),
    }

    // Yield to worst skips it rather than failing, so the schedule degrades to
    // the maturity scenario.
    let (date, y) = b.yield_to_worst(dirty, valuation(), basis).expect("solves");
    assert_eq!(date, b.bond.maturity());
    assert_eq!(
        y,
        b.yield_to_maturity_scenario(dirty, valuation(), basis)
            .expect("solves")
    );
    assert!(y.is_finite(), "no NaN may escape into a quote");
}

/// A call priced at the bond's own dirty price yields the same as holding to a
/// redemption at that price: the scenario really is "this bond, redeeming
/// early".
#[test]
fn a_call_at_par_on_a_par_bond_yields_the_coupon() {
    use helixrs::YieldBasis;

    let entry = Callability::call(d(2029, 1, 1), 100.0);
    let b = CallableBond::new(bullet_host(), vec![entry.clone()]);
    let basis = YieldBasis::compounded(b.bond.frequency);
    // At par with a coupon date falling on the call date, the yield to that
    // call is the coupon rate.
    let y = b
        .yield_to_call(100.0, &entry, valuation(), basis)
        .expect("solves");
    assert!(
        (y - b.bond.coupon).abs() < 1e-9,
        "a par redemption on a coupon date yields the coupon: {y} vs {}",
        b.bond.coupon
    );
}

// --- effective risk -----------------------------------------------------------
//
// The callable is the one product here whose cashflows depend on rates, so it
// is the one whose duration is not its yield duration. The OAS enters the
// rollback as a flat shift of the short rate at every node, and the Hull-White
// fit absorbs a parallel curve shift the same way — so seeding the OAS gives
// the parallel-shift derivative exactly, from one lattice pass.

/// A flat curve at `z` whose pillars **span** `last` — the condition the
/// seeded/bumped equivalence needs. Bumping the pillars of a curve that
/// extrapolates under the bond is not a parallel shift.
fn spanning_curve(z: f64, last: Date) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), last]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"))
}

fn market_at(z: f64, sigma: f64) -> MarketContext {
    let ccy = "USD".parse().expect("a currency");
    MarketContext::new(valuation())
        .with_discount(
            helixrs::CollateralSpec::Currency(ccy),
            std::sync::Arc::new(spanning_curve(z, d(2033, 1, 1))),
        )
        .with_pinned_input(hull_white_mean_reversion_label(ccy), A)
        .with_pinned_input(hull_white_sigma_label(ccy), sigma)
}

/// The seeded derivative is the one reported; the bump is only a check on it.
#[test]
fn effective_duration_matches_a_bumped_curve() {
    let bond = callable();
    let seeded = bond
        .effective_risk(&market_at(0.045, SIGMA), 0.0)
        .expect("prices");

    // A two-sided finite difference on a flat shift of the curve. The pillars
    // span the bond, so this really is a parallel shift.
    let clean_at = |z: f64| -> f64 {
        let m = market_at(z, SIGMA);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&bond.risk_factors().expect("declares"))
            .expect("resolves");
        clean_price_at_oas_with(&bond, &resolved, 0.0).expect("prices")
    };
    let h = 1e-5;
    let (up, dn) = (clean_at(0.045 + h), clean_at(0.045 - h));
    let fd_first = (up - dn) / (2.0 * h);
    let fd_second = (up - 2.0 * clean_at(0.045) + dn) / (h * h);

    assert!(
        (seeded.first - fd_first).abs() <= 1e-6 * fd_first.abs().max(1.0),
        "seeded P' {} vs bumped {fd_first}",
        seeded.first
    );
    assert!(
        (seeded.second - fd_second).abs() <= 1e-2 * fd_second.abs().max(1.0),
        "seeded P'' {} vs bumped {fd_second}",
        seeded.second
    );
    assert!(seeded.effective_duration() > 0.0);
}

/// At zero volatility with an out-of-the-money schedule the callable is the
/// bullet, and its parallel-shift sensitivity must be the one plain discounting
/// gives for the same flows — the lattice and the yield-space body meeting,
/// with neither the reference for the other.
#[test]
fn zero_volatility_effective_risk_is_the_bullets_own() {
    use helixrs::YieldBasis;
    use helixrs::YieldCurve;

    // 2% against a 4.5% curve: deep below par, so the issuer never calls.
    let host = FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        valuation(),
        d(MATURITY.0, MATURITY.1, MATURITY.2),
        0.02,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    let otm = CallableBond::new(
        host.clone(),
        vec![Callability::call(d(CALL.0, CALL.1, CALL.2), 100.0)],
    );
    // Vanishing volatility rather than exactly zero. σ = 0 differentiates
    // correctly — the lattice guards the degenerate node spacing rather
    // than taking √0, whose slope is infinite — and
    // `models::lattice`'s own test covers that directly. This one keeps the
    // limit because what it is about is the degeneracy meeting the yield-space
    // body, and σ = 1e-9 agrees with 1e-3 to every printed digit either way.
    let market = market_at(0.045, 1e-9);
    let moments = otm.effective_risk(&market, 0.0).expect("prices");

    // The same quantity by plain discounting: the PV-weighted mean time of the
    // bullet's flows, which is -(1/P) dP/ds for a flat continuous overlay.
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&otm.risk_factors().expect("declares"))
        .expect("resolves");
    let terms: Vec<(f64, f64)> = host
        .dated_flows_per_100(valuation())
        .into_iter()
        .map(|(date, amount)| {
            let tau =
                helixrs::curves::discount::year_fraction(valuation(), date).expect("in range");
            let df: f64 = resolved.disc.discount(date).expect("in range");
            (tau, amount * df)
        })
        .collect();
    let direct = pv_weighted_time(&terms, 0.0, YieldBasis::continuous());

    // Compare the sensitivity per unit of the *dirty* price: the lattice
    // reports a clean price, and accrued carries no rate sensitivity, so the
    // two duration ratios differ by exactly that and the derivative does not.
    let dirty = moments.price + host.accrued(valuation());
    let seeded = -moments.first / dirty;
    assert!(
        (seeded - direct).abs() < 1e-9,
        "lattice {seeded} vs plain discounting {direct}"
    );
}

/// The call truncates the exposure, so a callable trading above its call price
/// is shorter than the bullet it is written on. A measure that missed this
/// would be reporting the wrong bond.
#[test]
fn an_in_the_money_callable_is_shorter_than_its_host() {
    let bond = callable(); // 6% against 4.5%: above par, the call binds
    let moments = bond
        .effective_risk(&market_at(0.045, SIGMA), 0.0)
        .expect("prices");

    // The comparison bond is the same host with the call struck far out of the
    // money, not one with an empty schedule: an empty schedule *is* the bullet
    // and therefore declares no Hull-White needs, so it has no lattice to take
    // this measure on. That is correct — a bullet needs no model — and it is
    // asserted below rather than worked around silently.
    let far_otm = CallableBond::new(
        bullet_host(),
        vec![Callability::call(d(CALL.0, CALL.1, CALL.2), 130.0)],
    );
    let host_moments = far_otm
        .effective_risk(&market_at(0.045, SIGMA), 0.0)
        .expect("prices");

    assert!(
        moments.effective_duration() < host_moments.effective_duration(),
        "callable {} should be shorter than its far-OTM twin {}",
        moments.effective_duration(),
        host_moments.effective_duration()
    );
}

/// A callable with an empty schedule is the bullet bond, so it declares no
/// Hull-White inputs — and therefore has no lattice to take an effective
/// measure on. The refusal is the correct one and names what is missing.
#[test]
fn a_bullet_has_no_lattice_to_take_an_effective_measure_on() {
    let bullet = CallableBond::new(bullet_host(), Vec::new());
    match bullet.effective_risk(&market_at(0.045, SIGMA), 0.0) {
        Err(PricingError::UnsupportedForProduct { product, .. }) => {
            assert_eq!(product, "CallableBond");
        }
        other => panic!("expected a typed refusal, got {other:?}"),
    }
}

/// Both measures fall as the call moves into the money: the option takes away
/// exposure, and it takes away curvature with it.
///
/// **Not** an assertion that the convexity turns negative. It does not, at any
/// fixture reachable here — a 16× volatility range, strikes from at-the-money
/// to five points out, and a Bermudan schedule of eight annual calls all give
/// a positive number. With the calls deep in the money the bond is a *short*
/// bullet, and a short bullet is positively convex; the negative-convexity
/// region a desk quotes needs the price pinned at the call across a range of
/// rates, which this model and these fixtures do not produce. The measure is
/// checked against a curve bump above, so this is a property of the model, not
/// of the derivative.
#[test]
fn the_call_takes_away_duration_and_convexity_together() {
    let strikes = [130.0, 110.0, 100.0];
    let mut prev: Option<(f64, f64)> = None;
    for strike in strikes {
        let bond = CallableBond::new(
            bullet_host(),
            vec![Callability::call(d(CALL.0, CALL.1, CALL.2), strike)],
        );
        let m = bond
            .effective_risk(&market_at(0.045, SIGMA), 0.0)
            .expect("prices");
        assert!(
            m.effective_convexity() > 0.0,
            "strike {strike}: convexity {} — see this test's note if this ever turns negative",
            m.effective_convexity()
        );
        if let Some((d_prev, c_prev)) = prev {
            assert!(
                m.effective_duration() < d_prev,
                "strike {strike}: duration {} should be below {d_prev}",
                m.effective_duration()
            );
            assert!(
                m.effective_convexity() < c_prev,
                "strike {strike}: convexity {} should be below {c_prev}",
                m.effective_convexity()
            );
        }
        prev = Some((m.effective_duration(), m.effective_convexity()));
    }
}

/// Effective DV01 is not the sum of the zero-rate risk ladder. The sum weights
/// each pillar by what the family stores; this measure shifts the discounting
/// itself. Asserted, not tolerated.
#[test]
fn effective_dv01_is_not_the_risk_ladders_sum() {
    let bond = callable();
    let market = market_at(0.045, SIGMA);
    let moments = bond.effective_risk(&market, 0.0).expect("prices");

    let book = Book::new().with(Trade::new(
        "CALL-001",
        AnyInstrument::Callable(Box::new(bond)),
        1.0,
    ));
    let (_, risk) = book.risk_on(&market).expect("values and risks");
    let ladder_sum: f64 = risk
        .entries()
        .iter()
        .filter(|e| e.id.to_string().starts_with("discount"))
        .map(|e| e.value)
        .sum();

    let effective = moments.effective_dv01();
    assert!(effective.is_finite() && ladder_sum.is_finite());
    assert!(
        (effective - ladder_sum).abs() > 1e-6 * effective.abs().max(1.0),
        "the two are different measures, but got effective {effective} and ladder sum {ladder_sum}"
    );
}

// --- the horizon under a payment calendar ------------------------------------

/// A bullet whose maturity falls on a weekend, so a payment calendar moves its
/// **final** payment past the maturity — which is the one date a horizon set at
/// the maturity cannot hold.
///
/// 2031-01-01 is a Wednesday and a holiday under this calendar, so the roll is
/// real; asserted rather than assumed, since a maturity that happened to be a
/// business day would make every test below vacuous.
fn rolled_host() -> (FixedRateBond, Date) {
    let calendar = helixrs::statics::calendars::lookup("USNY.GOVBOND").expect("a calendar");
    let bond =
        bullet_host().with_payment_calendar(calendar, helixrs::BusinessDayConvention::Following);
    let maturity = bond.maturity();
    let paid = bond.payment_date(maturity);
    assert!(
        paid > maturity,
        "the final payment did not roll past {maturity}, so this fixture proves nothing"
    );
    (bond, paid)
}

/// The grid's anchors are kept strictly inside its horizon, so a horizon at
/// the maturity would silently drop a final payment rolled past it, and the
/// lattice could not find its slice. The horizon reads the last mandatory
/// date instead.
#[test]
fn a_final_payment_rolled_past_maturity_still_prices() {
    let (host, _) = rolled_host();
    let bond = CallableBond::new(
        host,
        vec![Callability::call(d(CALL.0, CALL.1, CALL.2), 100.0)],
    );
    let market = market_with(SIGMA);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");
    let value: f64 = bond
        .npv(&resolved)
        .expect("a callable paying on a calendar prices");
    assert!(
        value.is_finite() && value > 0.0,
        "a rolled final payment priced to {value}"
    );
}

/// Paying later is worth less, so the calendar is not inert — without this the
/// test above would pass on a build that ignored the calendar entirely.
#[test]
fn rolling_the_final_payment_is_worth_less() {
    let (host, _) = rolled_host();
    let market = market_with(SIGMA);
    let plain = clean_npv(&market, &callable());
    let rolled = clean_npv(
        &market,
        &CallableBond::new(
            host,
            vec![Callability::call(d(CALL.0, CALL.1, CALL.2), 100.0)],
        ),
    );
    assert!(
        rolled < plain,
        "paying the final flow later was not worth less: {rolled} vs {plain}"
    );
}

/// Where nothing rolls, the last mandatory date *is* the maturity, so a bond
/// without a payment calendar prices on the same grid either way. Stated here
/// as the property the horizon reads, rather than by restating a value the
/// suite pins elsewhere.
#[test]
fn without_a_payment_calendar_the_last_flow_is_the_maturity() {
    let bond = bullet_host();
    let maturity = bond.maturity();
    assert_eq!(
        bond.payment_date(maturity),
        maturity,
        "a bond with no payment calendar moved its final payment"
    );
    for (accrual_end, payment, _) in bond.accrued_flows_per_100(valuation()) {
        assert_eq!(
            accrual_end, payment,
            "a bond with no payment calendar moved a payment date"
        );
    }
}

/// A call on a coupon date whose payment rolls — 2029-01-01 is New Year's Day,
/// so that coupon is paid on the 2nd — redeems on the day the coupon is paid,
/// and the holder keeps the coupon: its accrual ended on the call date.
/// Exercising on the unrolled date would redeem ahead of a coupon already
/// earned and drop it (a whole coupon, less its discounting).
///
/// A call far below the bond's value is exercised in every state, so the
/// callable is exactly the flows paid up to the redemption plus the call price
/// paid with them, each discounted on the curve: a closed form, not a second
/// lattice.
#[test]
fn a_call_on_a_rolled_coupon_date_keeps_that_coupon() {
    let (host, _) = rolled_host();
    let call = d(2029, 1, 1);
    let redeemed = host.payment_date(call);
    assert!(
        redeemed > call,
        "the call date's coupon did not roll, so this test proves nothing"
    );
    let price = 50.0;
    let bond = CallableBond::new(host.clone(), vec![Callability::call(call, price)]);
    let market = market_with(SIGMA);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");
    let value: f64 = bond.npv(&resolved).expect("prices");

    let df = |date: Date| -> f64 { resolved.disc.discount(date).expect("on the curve") };
    let mut expected = (price + host.accrued(call)) * df(redeemed);
    let mut kept = 0;
    for (accrual_end, payment, amount) in host.accrued_flows_per_100(valuation()) {
        if accrual_end <= call {
            expected += amount * df(payment);
            kept += 1;
        }
    }
    assert_eq!(kept, 3, "the coupons of 2027, 2028 and 2029");
    let expected = expected * host.face / 100.0;
    assert!(
        (value - expected).abs() < 1e-8,
        "called on a rolled coupon date the bond is worth {value}, not the \
         {expected} of its coupons to the call and the call price"
    );
}

/// The same call on the bond that pays on its unadjusted dates has no roll
/// to follow: the call date is its own redemption date.
#[test]
fn a_call_without_a_payment_calendar_redeems_on_its_own_date() {
    let host = bullet_host();
    let call = d(2029, 1, 1);
    assert_eq!(host.payment_date(call), call);
    let bond = CallableBond::new(host.clone(), vec![Callability::call(call, 50.0)]);
    let market = market_with(SIGMA);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");
    let value: f64 = bond.npv(&resolved).expect("prices");
    let df = |date: Date| -> f64 { resolved.disc.discount(date).expect("on the curve") };
    let mut expected = (50.0 + host.accrued(call)) * df(call);
    for (accrual_end, payment, amount) in host.accrued_flows_per_100(valuation()) {
        if accrual_end <= call {
            expected += amount * df(payment);
        }
    }
    let expected = expected * host.face / 100.0;
    assert!((value - expected).abs() < 1e-8, "{value} vs {expected}");
}

/// The bare verbs over an instrument read exactly what the typed forms read.
#[test]
fn the_bare_callable_verbs_read_as_the_typed_forms() {
    use helixrs::YieldQuoteConvention;
    let bond = callable();
    let instrument = AnyInstrument::Callable(Box::new(bond.clone()));
    let market = market_at(0.045, SIGMA);
    let clean = clean_npv(&market, &bond);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&helixrs::PricingRiskFactors::risk_factors(&bond).expect("declares"))
        .expect("resolves");
    let oas = helixrs::callable_oas(&instrument, &market, clean).expect("solves");
    assert_eq!(
        oas,
        helixrs::callable_oas_with(&bond, &resolved, clean).expect("solves")
    );
    let back = helixrs::clean_price_at_oas(&instrument, &market, oas).expect("prices");
    assert!((back - clean).abs() < 1e-8, "{back} vs {clean}");
    let moments = helixrs::effective_risk(&instrument, &market, 0.0).expect("prices");
    assert_eq!(moments, bond.effective_risk(&market, 0.0).expect("prices"));
    let dirty = 100.0;
    let (date, worst) = helixrs::yield_to_worst(
        &instrument,
        dirty,
        valuation(),
        YieldQuoteConvention::Default,
        None,
    )
    .expect("solves");
    let scenario = helixrs::yield_to_maturity_scenario(
        &instrument,
        dirty,
        valuation(),
        YieldQuoteConvention::Default,
        None,
    )
    .expect("solves");
    assert!(worst <= scenario + 1e-12, "{worst} vs {scenario}");
    assert!(date == bond.bond.maturity() || date == d(CALL.0, CALL.1, CALL.2));
    let to_call = helixrs::yield_to_call(
        &instrument,
        dirty,
        d(CALL.0, CALL.1, CALL.2),
        valuation(),
        YieldQuoteConvention::Default,
        None,
    )
    .expect("solves");
    assert!(to_call <= scenario + 1e-12 || worst == scenario);
    // Another product is refused in the core, naming the verb and the product.
    let refused = helixrs::zero_coupon_quotes(&instrument).expect_err("not a zero");
    assert!(matches!(
        refused,
        helixrs::BondReadingError::Product(helixrs::NotTheProduct {
            entry_point: "zero_coupon_quotes",
            wanted: "ZeroCouponBond",
            product: "CallableBond"
        })
    ));
    // A date with no exercise entry, and a convention with no basis, refuse by name.
    assert!(matches!(
        helixrs::yield_to_call(
            &instrument,
            dirty,
            valuation(),
            valuation(),
            YieldQuoteConvention::Default,
            None
        ),
        Err(helixrs::BondReadingError::NoExerciseOn { .. })
    ));
    assert!(matches!(
        helixrs::yield_to_worst(
            &instrument,
            dirty,
            valuation(),
            YieldQuoteConvention::Ise,
            None
        ),
        Err(helixrs::BondReadingError::Basis(_))
    ));
}

// --- American exercise ---------------------------------------------------------

/// A window from one call date to the next is worth no less to the issuer
/// than the dates alone, so the bond is worth no more; with one date it is
/// the Bermudan call, and at zero volatility both exercise at the first
/// opportunity and agree.
#[test]
fn an_american_window_is_worth_no_more_than_its_dates() {
    let dates = [d(2027, 6, 15), d(2028, 6, 15), d(2029, 6, 15)];
    let bermudan = CallableBond::new(
        bullet_host(),
        dates
            .iter()
            .map(|&on| Callability::call(on, 100.0))
            .collect(),
    );
    let american = bermudan.clone().with_american_exercise();
    let market = market_with(SIGMA);
    let (b, a) = (clean_npv(&market, &bermudan), clean_npv(&market, &american));
    assert!(a < b, "american {a} against bermudan {b}");
    let bullet = clean_npv(&market, &CallableBond::new(bullet_host(), vec![]));
    assert!(a < bullet);

    let one = callable();
    let one_american = one.clone().with_american_exercise();
    assert_eq!(clean_npv(&market, &one), clean_npv(&market, &one_american));

    let still = market_with(0.0);
    let (b, a) = (clean_npv(&still, &bermudan), clean_npv(&still, &american));
    assert!(
        (a - b).abs() < 1e-9,
        "at zero vol american {a} against bermudan {b}"
    );
}

// --- credit on the lattice ------------------------------------------------------

const ISSUER: &str = "ACME/SeniorUnSec/XR14/USD";

fn issuer() -> helixrs::CreditCurveId {
    ISSUER.parse().expect("an identity")
}

fn flat_survival(hazard: f64) -> helixrs::Survival {
    let pillars: Vec<(Date, f64)> = (1..=10)
        .map(|i| (d(2026 + i, 1, 1), (-hazard * f64::from(i)).exp()))
        .collect();
    helixrs::Survival::Piecewise(
        helixrs::curves::survival::PiecewiseSurvival::new(
            valuation(),
            &pillars,
            DayCountFraction::Act365Fixed,
        )
        .expect("survival"),
    )
}

fn credit_market(hazard: f64) -> MarketContext {
    market_with(SIGMA).with_credit_curve(
        issuer(),
        std::sync::Arc::new(flat_survival(hazard)),
        Some(0.4),
    )
}

fn dirty(market: &MarketContext, bond: &CallableBond) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");
    bond.npv(&resolved).expect("prices")
}

#[test]
fn a_tagged_callable_prices_on_the_lattice() {
    let tagged = callable().issued_by(issuer());
    let value = dirty(&credit_market(0.02), &tagged);
    assert!(value.is_finite() && value < dirty(&credit_market(0.02), &callable()));
    // Sure survival is the riskless lattice.
    let at_zero = dirty(&credit_market(0.0), &tagged);
    let riskless = dirty(&credit_market(0.0), &callable());
    assert!(
        ((at_zero - riskless) / riskless).abs() < 1e-12,
        "{at_zero} vs {riskless}"
    );
}

#[test]
fn far_out_of_the_money_calls_are_the_tagged_bullet() {
    let host = bullet_host();
    let unreachable = CallableBond::new(
        host.clone(),
        vec![Callability::call(d(CALL.0, CALL.1, CALL.2), 1000.0)],
    )
    .issued_by(issuer());
    let bullet = CallableBond::new(host, Vec::new()).issued_by(issuer());
    let m = credit_market(0.02);
    let (lattice, walk) = (dirty(&m, &unreachable), dirty(&m, &bullet));
    assert!(
        ((lattice - walk) / walk).abs() < 1e-4,
        "{lattice} vs {walk}"
    );
}

#[test]
fn credit_cheapens_a_call_and_a_put_holds_its_floor() {
    let tagged = callable().issued_by(issuer());
    let (low, high) = (
        dirty(&credit_market(0.01), &tagged),
        dirty(&credit_market(0.03), &tagged),
    );
    assert!(high < low, "{high} vs {low}");

    let puttable = CallableBond::new(
        bullet_host(),
        vec![Callability::put(d(CALL.0, CALL.1, CALL.2), 100.0)],
    )
    .issued_by(issuer());
    let bullet = CallableBond::new(bullet_host(), Vec::new()).issued_by(issuer());
    let m = credit_market(0.03);
    assert!(dirty(&m, &puttable) >= dirty(&m, &bullet) * (1.0 - 1e-4));
}

#[test]
fn a_tagged_callable_declares_its_model_and_credit() {
    let tagged = callable().issued_by(issuer());
    let factors = tagged.risk_factors().expect("declares");
    assert!(factors.hull_white.is_some());
    assert_eq!(factors.credit_entity, Some(&issuer()));
    assert!(factors.needs_market_recovery);

    let m = credit_market(0.02);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(&factors).expect("resolves");
    assert!(matches!(
        callable_oas_with(&tagged, &resolved, 98.0),
        Err(PricingError::UnsupportedForProduct { .. })
    ));
    assert!(matches!(
        clean_price_at_oas_with(&tagged, &resolved, 0.0),
        Err(PricingError::UnsupportedForProduct { .. })
    ));
}

#[test]
fn a_tagged_callable_differentiates_as_it_bumps() {
    let tagged = callable().issued_by(issuer());
    let market = |hazard: f64, recovery: f64| {
        market_with(SIGMA).with_credit_curve(
            issuer(),
            std::sync::Arc::new(helixrs::Survival::FlatHazard(
                helixrs::FlatHazard::new(valuation(), hazard, DayCountFraction::Act365Fixed)
                    .expect("curve"),
            )),
            Some(recovery),
        )
    };
    let book = Book::new().with(Trade::new(
        "T",
        AnyInstrument::Callable(Box::new(tagged.clone())),
        1.0,
    ));
    let (_, risk) = book.risk_on(&market(0.02, 0.4)).expect("risks");
    let sum_on = |pred: &dyn Fn(&helixrs::MarketInputId) -> bool| -> f64 {
        risk.entries()
            .iter()
            .filter(|e| pred(&e.id))
            .map(|e| e.value)
            .sum()
    };
    let credit = helixrs::CurveId::Credit(issuer());
    let d_hazard_ad = sum_on(&|id| id.curve() == Some(&credit));
    let d_recovery_ad = sum_on(&|id| matches!(id, helixrs::MarketInputId::Recovery { .. }));
    let h = 1e-6;
    let value = |hazard, recovery| dirty(&market(hazard, recovery), &tagged);
    let d_hazard_fd = (value(0.02 + h, 0.4) - value(0.02 - h, 0.4)) / (2.0 * h);
    let d_recovery_fd = (value(0.02, 0.4 + h) - value(0.02, 0.4 - h)) / (2.0 * h);
    assert!(
        d_hazard_fd < 0.0 && d_recovery_fd > 0.0,
        "{d_hazard_fd}, {d_recovery_fd}"
    );
    assert!(
        (d_hazard_ad - d_hazard_fd).abs() <= 1e-6 * d_hazard_fd.abs(),
        "hazard: AD {d_hazard_ad} vs bump {d_hazard_fd}"
    );
    assert!(
        (d_recovery_ad - d_recovery_fd).abs() <= 1e-6 * d_recovery_fd.abs(),
        "recovery: AD {d_recovery_ad} vs bump {d_recovery_fd}"
    );
}
