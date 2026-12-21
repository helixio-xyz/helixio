//! Scenarios written in the units a market is quoted in.
//!
//! A 5Y 10M receiver swap on a self-discounting SOFR curve: adding a shift to
//! **discount** log discount factors would answer −2.11 for +1bp — a pure
//! rescale of the value, `V·(e^s − 1)`, because a constant shift preserves
//! every discount-factor ratio and so moves no forward, and because the
//! projection curve carrying 99.5% of the book's rate delta would not move at
//! all. The swap's actual +1bp exposure is **−4,747.57**. That is what a
//! parallel leg answers.

use crate::common::{d, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::{
    Book, CurveId, DayCountFraction, RiskAxis, Survival, Trade, YieldCurve, swap_builder_on_index,
};

use helixrs::curves::survival::{PiecewiseSurvival, SurvivalProbability};

use helixrs::calibration::{CurveProvenance, ProvenanceEntry};

use helixrs::market::store::PinnedCurve;

use helixrs::{
    CollateralSpec, Curve, MarketContext, PiecewiseDiscount, Scenario, ScenarioError, Selector,
    Shift, npv_under,
};

const IDX: &str = "USD-SOFR";
const NOTIONAL: f64 = 10_000_000.0;

fn reference() -> Date {
    d(2026, 1, 1)
}

fn tau(at: Date) -> f64 {
    DayCountFraction::Act365Fixed.year_fraction(reference(), at)
}

fn rate_curve() -> Arc<Curve> {
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            reference(),
            &[
                (d(2027, 1, 1), 0.9800),
                (d(2029, 1, 1), 0.9300),
                (d(2031, 1, 1), 0.8800),
                (d(2036, 1, 1), 0.7600),
            ],
        )
        .expect("well formed"),
    ))
}

/// The self-discounting market the measurement was taken on.
fn market() -> MarketContext {
    MarketContext::new(reference())
        .with_discount(CollateralSpec::Currency(usd()), rate_curve())
        .with_projection(IDX, rate_curve())
}

fn book() -> Book {
    let swap = swap_builder_on_index(reference(), d(2031, 1, 1), IDX)
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.025)
        .build()
        .expect("well specified");
    Book::new().with(Trade::new("RATES-001", swap, 1.0))
}

fn value(market: &MarketContext) -> f64 {
    let lifted = market.lift::<f64>();
    book()
        .npv_with(&market.view(&lifted).expect("layout"))
        .expect("prices")
}

/// The zero rate a market's curve `id` implies at `at`.
fn zero(market: &MarketContext, id: &CurveId, at: Date) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let df: f64 = view
        .curve(id)
        .expect("pinned")
        .discount(at)
        .expect("in range");
    -df.ln() / tau(at)
}

fn discount_id() -> CurveId {
    CurveId::Discount(CollateralSpec::Currency(usd()))
}
fn projection_id() -> CurveId {
    CurveId::Projection(IDX.to_owned())
}

// --- the parallel leg ---------------------------------------------------------------

#[test]
fn a_parallel_leg_moves_every_rate_curve_by_the_stated_amount() {
    let base = market();
    let shift = 0.0025;
    let shocked = base
        .under(&Scenario::parallel("up 25bp", shift))
        .expect("a rates scenario");
    for id in [discount_id(), projection_id()] {
        for at in [d(2027, 1, 1), d(2029, 6, 1), d(2031, 1, 1), d(2036, 1, 1)] {
            let moved = zero(&shocked, &id, at) - zero(&base, &id, at);
            assert!(
                (moved - shift).abs() < 1e-12,
                "{id} at {at}: moved {moved}, not {shift}"
            );
        }
    }
}

/// A one-basis-point shift produces the book's DV01.
#[test]
fn the_scenario_pnl_is_the_books_dv01() {
    let base = market();
    let before = value(&base);
    let after = npv_under(&book(), &base, &Scenario::parallel("up 1bp", 0.0001)).expect("prices");
    let pnl = after - before;
    assert!(
        (pnl + 4_747.57).abs() < 0.5,
        "one basis point moved the book by {pnl}, not the −4,747.57 it is exposed to"
    );
    // A tenfold quote shift should produce ten times the P&L here.
    let ten =
        npv_under(&book(), &base, &Scenario::parallel("up 10bp", 0.001)).expect("prices") - before;
    assert!(
        (ten / pnl - 10.0).abs() < 0.05,
        "ten basis points moved {ten}, not ten times {pnl}"
    );
    assert!(
        (pnl / before).abs() > 0.2,
        "the P&L is still tracking the value: {pnl} against {before}"
    );
}

/// A shock owns no free parameters, so a shocked market lifts to its base's
/// vector — which is what lets risk, reports and attribution run under a
/// scenario and line up with the base row for row.
#[test]
fn a_shocked_market_keeps_the_bases_layout_and_leaves_it_alone() {
    let base = market();
    let before = value(&base);
    let shocked = base
        .under(&Scenario::parallel("up 25bp", 0.0025))
        .expect("a rates scenario");

    let (base_lift, shocked_lift) = (base.lift::<f64>(), shocked.lift::<f64>());
    assert_eq!(base_lift.parameters(), shocked_lift.parameters());
    assert_eq!(base.parameter_count(), shocked.parameter_count());
    let base_view = base.view(&base_lift).expect("layout");
    let shocked_view = shocked.view(&shocked_lift).expect("layout");
    assert_eq!(base_view.input_ids(), shocked_view.input_ids());

    // The scenario read the market; it did not write to it.
    assert_eq!(value(&base), before);
    // Risk under the scenario has the base's rows.
    let (_, base_risk) = book().risk_on(&base).expect("risks");
    let (_, shocked_risk) = book().risk_on(&shocked).expect("risks");
    let ids = |v: &helixrs::RiskVector| {
        v.entries()
            .iter()
            .map(|e| e.id.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&base_risk), ids(&shocked_risk));
}

// --- the dated shapes ---------------------------------------------------------------

#[test]
fn a_slope_leg_pivots_where_it_is_told() {
    let base = market();
    let scenario = Scenario::new("steepen").with(
        Selector::Axis(RiskAxis::Rate),
        Shift::Slope {
            level: 0.0,
            per_year: 0.0001,
            pivot_years: 5.0,
        },
    );
    let shocked = base.under(&scenario).expect("a rates scenario");
    // The pillars are 1y, 3y, 5y and 10y: the move is per_year·(τ − 5).
    for at in [d(2027, 1, 1), d(2029, 1, 1), d(2031, 1, 1), d(2036, 1, 1)] {
        let moved = zero(&shocked, &projection_id(), at) - zero(&base, &projection_id(), at);
        let expected = 0.0001 * (tau(at) - 5.0);
        assert!(
            (moved - expected).abs() < 1e-12,
            "at {at} (τ={:.2}) moved {moved}, not {expected}",
            tau(at)
        );
    }
    // The five-year point is the pivot and does not move.
    let at_pivot = zero(&shocked, &projection_id(), d(2031, 1, 1))
        - zero(&base, &projection_id(), d(2031, 1, 1));
    assert!(at_pivot.abs() < 1e-6, "the pivot moved {at_pivot}");
}

#[test]
fn a_tent_leg_peaks_at_its_date_and_vanishes_at_its_corners() {
    let base = market();
    // The peak sits between the 1y and 3y pillars: the corners are sampled
    // too, so the shape is exact whatever the curve's own pillars.
    let scenario = Scenario::new("2y tent").tent(
        Selector::Axis(RiskAxis::Rate),
        Some(d(2027, 1, 1)),
        d(2028, 1, 1),
        Some(d(2029, 1, 1)),
        0.0001,
    );
    let shocked = base.under(&scenario).expect("a rates scenario");
    let moved = |at| zero(&shocked, &projection_id(), at) - zero(&base, &projection_id(), at);
    for (at, expected) in [
        (d(2027, 1, 1), 0.0),
        (d(2028, 1, 1), 0.0001),
        (d(2029, 1, 1), 0.0),
        (d(2031, 1, 1), 0.0),
    ] {
        assert!(
            (moved(at) - expected).abs() < 1e-12,
            "at {at} moved {}",
            moved(at)
        );
    }
    // Half way up the rising side, in time.
    let half = moved(d(2027, 7, 2));
    assert!((half - 0.00005).abs() < 2e-7, "half way moved {half}");

    // An open corner holds the move flat: before the first peak, after the last.
    let flat = Scenario::new("open").tent(
        Selector::Axis(RiskAxis::Rate),
        None,
        d(2027, 1, 1),
        Some(d(2029, 1, 1)),
        0.0001,
    );
    let open = base.under(&flat).expect("a rates scenario");
    let early =
        zero(&open, &projection_id(), d(2026, 7, 1)) - zero(&base, &projection_id(), d(2026, 7, 1));
    assert!(
        (early - 0.0001).abs() < 1e-12,
        "before the peak moved {early}"
    );
}

#[test]
fn buckets_partition_a_parallel_leg() {
    let base = market();
    let shift = 0.001;
    let whole = npv_under(&book(), &base, &Scenario::parallel("all", shift)).expect("prices");

    // Two buckets that between them cover every pillar, applied as two legs of
    // one scenario, reprice the parallel move.
    let split = Scenario::new("bucketed")
        .with(
            Selector::Axis(RiskAxis::Rate),
            Shift::Bucket {
                from: reference(),
                to: d(2029, 1, 1),
                shift,
            },
        )
        .with(
            Selector::Axis(RiskAxis::Rate),
            Shift::Bucket {
                from: d(2029, 1, 2),
                to: d(2036, 12, 31),
                shift,
            },
        );
    let bucketed = npv_under(&book(), &base, &split).expect("prices");
    assert!(
        (bucketed - whole).abs() < 1e-6 * whole.abs().max(1.0),
        "the buckets {bucketed} do not make the whole {whole}"
    );

    // One bucket alone moves its own pillars and leaves the others.
    let front = Scenario::new("front").with(
        Selector::Axis(RiskAxis::Rate),
        Shift::Bucket {
            from: reference(),
            to: d(2029, 1, 1),
            shift,
        },
    );
    let shocked = base.under(&front).expect("a rates scenario");
    let moved_at =
        |at: Date| zero(&shocked, &projection_id(), at) - zero(&base, &projection_id(), at);
    assert!(
        (moved_at(d(2029, 1, 1)) - shift).abs() < 1e-12,
        "inside the window"
    );
    assert!(
        moved_at(d(2036, 1, 1)).abs() < 1e-12,
        "outside the window moved {}",
        moved_at(d(2036, 1, 1))
    );
}

// --- selectors ----------------------------------------------------------------------

#[test]
fn a_curve_leg_moves_that_curve_alone() {
    let base = market();
    let shift = 0.0025;
    let scenario = Scenario::new("projection only")
        .with(Selector::Curve(projection_id()), Shift::Parallel(shift));
    let shocked = base.under(&scenario).expect("a rates scenario");
    let at = d(2031, 1, 1);
    assert!(
        (zero(&shocked, &projection_id(), at) - zero(&base, &projection_id(), at) - shift).abs()
            < 1e-12
    );
    assert!(
        (zero(&shocked, &discount_id(), at) - zero(&base, &discount_id(), at)).abs() < 1e-15,
        "the discount curve moved under a projection-only leg"
    );
    // Its identifier round-trips, which is how a caller across a boundary
    // names one curve.
    assert_eq!(
        projection_id()
            .to_string()
            .parse::<CurveId>()
            .expect("round trips"),
        projection_id()
    );
}

#[test]
fn a_credit_leg_moves_the_hazard() {
    let survival = Arc::new(Survival::Piecewise(
        PiecewiseSurvival::new(
            reference(),
            // `PiecewiseSurvival` takes survival probabilities and stores
            // `ln S`; these are a flat 2% hazard.
            &[
                (d(2029, 1, 1), (-0.02_f64 * 3.0).exp()),
                (d(2036, 1, 1), (-0.02_f64 * 10.0).exp()),
            ],
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    ));
    let base = market().with_credit_curve(
        "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        survival,
        Some(0.40),
    );
    let shift = 0.0050;
    let shocked = base
        .under(
            &Scenario::new("credit +50bp")
                .with(Selector::Axis(RiskAxis::Credit), Shift::Parallel(shift)),
        )
        .expect("a credit scenario");

    let at = d(2031, 1, 1);
    let survival_at = |m: &MarketContext| -> f64 {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        view.credit(&"ACME/SeniorUnSec/XR14/USD".parse().unwrap())
            .expect("pinned")
            .survival_probability(at)
            .expect("in range")
    };
    // `h + Δ` over the whole life: S' = S·exp(−Δ·τ).
    let expected = survival_at(&base) * (-shift * tau(at)).exp();
    assert!(
        (survival_at(&shocked) - expected).abs() < 1e-12,
        "survival {} vs {expected}",
        survival_at(&shocked)
    );
    // And the rate curves are where they were.
    assert!((zero(&shocked, &discount_id(), at) - zero(&base, &discount_id(), at)).abs() < 1e-15);
}

// --- refusals -----------------------------------------------------------------------

#[test]
fn what_a_scenario_cannot_shift_it_refuses_by_name() {
    let base = market();
    // Every axis has a shock transform; one the market holds nothing on
    // is a no-op, like a selector that admits nothing.
    for axis in [RiskAxis::FxVol, RiskAxis::RateVol, RiskAxis::Fx] {
        let shocked = base
            .under(&Scenario::new("empty").with(Selector::Axis(axis), Shift::Parallel(0.001)))
            .expect("nothing to move");
        assert_eq!(shocked.curves().len(), base.curves().len(), "{axis}");
    }
    // An inflation curve has a shock too; a market holding none is left as
    // it was, as for any selector that admits nothing.
    let untouched = base
        .under(&Scenario::new("breakeven").with(
            Selector::Curve(CurveId::Inflation("USCPI".to_owned())),
            Shift::Parallel(0.001),
        ))
        .expect("an inflation shock applies");
    assert!(untouched.inflation_curves().is_empty());
    assert_eq!(untouched.curves().len(), base.curves().len());

    // A shape the credit family cannot carry, named with the shape.
    let with_credit_curve = base.with_credit_curve(
        "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        Arc::new(Survival::Piecewise(
            PiecewiseSurvival::new(
                reference(),
                &[(d(2031, 1, 1), 0.9)],
                DayCountFraction::Act365Fixed,
            )
            .expect("well formed"),
        )),
        Some(0.40),
    );
    let err = with_credit_curve
        .under(&Scenario::new("no").with(
            Selector::Axis(RiskAxis::Credit),
            Shift::Slope {
                level: 0.0,
                per_year: 0.0001,
                pivot_years: 5.0,
            },
        ))
        .expect_err("hazards shock in parallel");
    assert!(
        matches!(err, ScenarioError::UnsupportedShape { shape, .. } if shape == "slope"),
        "{err:?}"
    );
    assert!(err.to_string().contains("credit axis"), "{err}");
}

/// Two legs on one input compose, in the order they were added.
#[test]
fn legs_compose() {
    let base = market();
    let both = base
        .under(
            &Scenario::new("twice")
                .with(Selector::Axis(RiskAxis::Rate), Shift::Parallel(0.001))
                .with(Selector::Curve(projection_id()), Shift::Parallel(0.002)),
        )
        .expect("a rates scenario");
    let at = d(2031, 1, 1);
    assert!(
        (zero(&both, &discount_id(), at) - zero(&base, &discount_id(), at) - 0.001).abs() < 1e-12
    );
    assert!(
        (zero(&both, &projection_id(), at) - zero(&base, &projection_id(), at) - 0.003).abs()
            < 1e-12,
        "the projection leg did not compose onto the rate leg"
    );
}

// --- the delta the report answers with ------------------------------------------------

/// The two halves of the surface describe one move: a delta measure is the
/// first order of the scenario that names the same axis.
///
/// The plain sum of `∂V/∂p` over rate entries, where `p` is a log discount
/// factor, is the constant-shape direction that moves no forward: on this book
/// it would answer +995 per basis point against a −4,747.57 exposure.
#[test]
fn a_rate_delta_is_the_scenarios_first_order() {
    use helixrs::Measure;

    let m = market();
    let rows = book()
        .report_on(&m, &[Measure::delta(RiskAxis::Rate)])
        .expect("reports");
    let per_bp = rows[0].value * 1e-4;

    // A central difference of the same move, applied as a scenario.
    let h = 0.0001;
    let up = npv_under(&book(), &m, &Scenario::parallel("up", h)).expect("prices");
    let down = npv_under(&book(), &m, &Scenario::parallel("down", -h)).expect("prices");
    let bumped = (up - down) / 2.0;
    assert!(
        (per_bp - bumped).abs() < 1e-3 * bumped.abs(),
        "the delta {per_bp} is not the scenario's first order {bumped}"
    );
    // The derivative is −4,748.74; the scenario's one-sided P&L at the same
    // basis point is −4,747.57. The gap is the second order that separates
    // them — not the three orders of magnitude and the sign that separated
    // this measure from the move before.
    assert!(
        (per_bp + 4_748.74).abs() < 0.05,
        "one basis point of delta is {per_bp}"
    );

    // The raw parameter sum is still there, still different, and still what a
    // per-parameter check reads.
    let (_, risk) = book().risk_on(&m).expect("risks");
    assert!(
        (risk.total_on(RiskAxis::Rate) * 1e-4 - per_bp).abs() > 1.0,
        "the quote delta and the parameter sum are the same number"
    );
}

#[test]
fn a_credit_delta_is_its_own_scenarios_first_order() {
    use helixrs::Measure;

    let survival = Arc::new(Survival::Piecewise(
        PiecewiseSurvival::new(
            reference(),
            // `PiecewiseSurvival` takes survival probabilities and stores
            // `ln S`; these are a flat 2% hazard.
            &[
                (d(2029, 1, 1), (-0.02_f64 * 3.0).exp()),
                (d(2036, 1, 1), (-0.02_f64 * 10.0).exp()),
            ],
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    ));
    let cds = helixrs::CreditDefaultSwap::standard(
        &helixrs::statics::templates::credit::cds_standard(),
        reference(),
        "ACME",
        usd(),
        5,
        NOTIONAL,
    )
    .with_coupon(0.01)
    .build()
    .expect("a standard contract");
    let credit_book = Book::new().with(Trade::new(
        "CREDIT-001",
        helixrs::AnyInstrument::Cds(cds),
        1.0,
    ));
    let m = market().with_credit_curve(
        "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        survival,
        Some(0.40),
    );

    let rows = credit_book
        .report_on(
            &m,
            &[
                Measure::delta(RiskAxis::Credit),
                Measure::delta(RiskAxis::Rate),
            ],
        )
        .expect("reports");
    let (credit, rate) = (rows[0].value, rows[1].value);

    let h = 0.0001;
    let leg = |shift: f64| {
        Scenario::new("hazard").with(Selector::Axis(RiskAxis::Credit), Shift::Parallel(shift))
    };
    let bumped = (npv_under(&credit_book, &m, &leg(h)).expect("prices")
        - npv_under(&credit_book, &m, &leg(-h)).expect("prices"))
        / (2.0 * h);
    assert!(
        (credit - bumped).abs() < 1e-3 * bumped.abs(),
        "the credit delta {credit} is not its scenario's first order {bumped}"
    );
    // The axes stay apart: a hazard move is not a rate move.
    assert!(credit.abs() > 0.0 && rate.abs() > 0.0);
    let rate_only = Scenario::parallel("rates", h);
    let rate_bumped = (npv_under(&credit_book, &m, &rate_only).expect("prices")
        - npv_under(&credit_book, &m, &Scenario::parallel("rates", -h)).expect("prices"))
        / (2.0 * h);
    assert!(
        (rate - rate_bumped).abs() < 1e-2 * rate_bumped.abs(),
        "the rate delta {rate} is not the rate scenario's first order {rate_bumped}"
    );
}

/// The other branch of the weight, measured rather than assumed: a repo curve
/// stores its quotes, so its entries carry weight one. A security spread and
/// an inflation level take the same branch.
#[test]
fn a_repo_delta_is_its_own_scenarios_first_order() {
    use helixrs::Frequency;
    use helixrs::{BondForward, FixedRateBond, Measure};

    let bond = FixedRateBond::bullet(
        usd(),
        reference(),
        d(2031, 1, 1),
        0.05,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    let forward = BondForward::new(bond, 1_000_000.0, 99.0, d(2027, 1, 1), d(2027, 1, 1), "UST")
        .expect("well formed");
    let repo_book = Book::new().with(Trade::new(
        "FWD-001",
        helixrs::AnyInstrument::BondForward(Box::new(forward)),
        1.0,
    ));
    let m = market().with_repo_curve("UST", rate_curve());

    let rows = repo_book
        .report_on(&m, &[Measure::delta(RiskAxis::Repo)])
        .expect("reports");
    let h = 0.0001;
    let leg = |shift: f64| {
        Scenario::new("repo").with(Selector::Axis(RiskAxis::Repo), Shift::Parallel(shift))
    };
    let bumped = (npv_under(&repo_book, &m, &leg(h)).expect("prices")
        - npv_under(&repo_book, &m, &leg(-h)).expect("prices"))
        / (2.0 * h);
    assert!(
        bumped.abs() > 1.0,
        "the fixture has no repo exposure to measure"
    );
    assert!(
        (rows[0].value - bumped).abs() < 1e-3 * bumped.abs(),
        "the repo delta {} is not its scenario's first order {bumped}",
        rows[0].value
    );
}

/// A shocked curve carries no ladder, and an untouched one keeps its own.
///
/// The scenario code says nothing about provenance: a shock re-pins a bare
/// curve, and a bare curve pins with no ladder. That is the whole mechanism —
/// what matters is that a par measure under a scenario will refuse rather than
/// flip risk through a Jacobian describing a curve that is no longer there.
#[test]
fn a_shocked_curve_drops_its_ladder_and_an_untouched_one_keeps_it() {
    let shocked_curve = rate_curve();
    let untouched_curve = rate_curve();
    let ladder = |curve: &Arc<Curve>| {
        let n = curve.parameter_count();
        let entries = (0..n)
            .map(|i| ProvenanceEntry {
                maturity: d(2027 + i32::try_from(i).expect("a small ladder"), 1, 1),
                quote: 0.03,
                tenor: None,
                label: None,
            })
            .collect();
        let jacobian = (0..n)
            .map(|i| (0..n).map(|j| f64::from(u8::from(i == j))).collect())
            .collect();
        Arc::new(CurveProvenance::from_parts(entries, jacobian).expect("a square ladder"))
    };
    let base = MarketContext::new(reference())
        .with_discount(
            CollateralSpec::Currency(usd()),
            PinnedCurve::from(Arc::clone(&shocked_curve))
                .with_provenance(ladder(&shocked_curve))
                .expect("a matching ladder"),
        )
        .with_repo_curve(
            "REPO",
            PinnedCurve::from(Arc::clone(&untouched_curve))
                .with_provenance(ladder(&untouched_curve))
                .expect("a matching ladder"),
        );
    let repo_id = CurveId::Repo("REPO".into());
    assert!(base.provenance(&discount_id()).is_some());
    assert!(base.provenance(&repo_id).is_some());

    // A leg naming the rate axis reaches the discount curve and not the repo one.
    let shifted = base
        .under(&Scenario::new("1bp").with(Selector::Axis(RiskAxis::Rate), Shift::Parallel(0.0001)))
        .expect("a supported scenario");

    assert!(
        shifted.provenance(&discount_id()).is_none(),
        "the shocked curve kept a ladder that does not reprice it"
    );
    assert!(
        shifted.provenance(&repo_id).is_some(),
        "an untouched curve lost the ladder it was pinned with"
    );
}
