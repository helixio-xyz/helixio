//! P&L attribution, verified: the layout guard, the predicted explain's exact
//! first order and one-pass quadratic, the ladder's telescoping, and the
//! reconciliation between them.
//!
//! The fixture is a EUR overnight swap reported in USD against a EUR curve and
//! the EURUSD spot — two axes (`Rate`, `Fx`) that can move independently, and
//! a value that is exactly linear in the spot, which is what makes the
//! zero-residual case a real test rather than a tolerance.

use crate::common::{d, eur, usd};
use jiff::civil::Date;

use helixrs::statics::templates::credit::cds_standard;
use helixrs::{
    Book, CreditDefaultSwap, CurrencyPair, DayCountFraction, ExplainLeg, FlatHazard, FxRates,
    PnlError, RiskAxis, Scenario, Selector, Shift, Survival, Trade, default_order, explain_pnl,
    market_diff, predicted_pnl, reconcile, swap_builder_on_index,
};

use helixrs::qad::SecondOrderForward;
use helixrs::{CollateralSpec, Curve, MarketContext, PiecewiseDiscount};

fn r() -> Date {
    d(2026, 1, 1)
}

fn curve(bump: f64) -> Curve {
    let pillars = [
        (d(2027, 1, 1), 0.9800),
        (d(2029, 1, 1), 0.9300),
        (d(2031, 1, 1), 0.8800),
        (d(2036, 1, 1), 0.7600),
    ];
    let pw = PiecewiseDiscount::from_discount_factors(r(), &pillars).expect("well formed");
    let mut p = pw.parameters().to_vec();
    for x in &mut p {
        *x += bump;
    }
    Curve::Piecewise(pw.with_parameters(&p).expect("same shape"))
}

/// A market with the EUR curve bumped by `bump` and EURUSD at `spot`.
fn market(bump: f64, spot: f64) -> MarketContext {
    let c = std::sync::Arc::new(curve(bump));
    // One curve under both currencies: the quote settles at spot and a
    // dollar report carries it through both, so today's rate is the quote.
    MarketContext::new(r())
        .with_discount(CollateralSpec::Currency(eur()), std::sync::Arc::clone(&c))
        .with_discount(CollateralSpec::Currency(usd()), std::sync::Arc::clone(&c))
        .with_projection("EUR-ESTR", c)
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), spot)]).expect("well formed"),
        )
}

fn book() -> Book {
    let swap = swap_builder_on_index(r(), d(2031, 1, 1), "EUR-ESTR")
        .expect("a registered index")
        .with_notional(10_000_000.0)
        .with_fixed_rate(0.025)
        .build()
        .expect("well specified");
    Book::new()
        .with(Trade::new("EUR-001", swap, 1.0))
        .reporting_in(usd())
}

fn value(market: &MarketContext) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    book().npv_with(&view).expect("prices")
}

// --- the diff and its guard ---------------------------------------------------

#[test]
fn identical_markets_are_still_and_a_layout_mismatch_is_named() {
    let m = market(0.0, 1.08);
    let diff = market_diff(&m, &m).expect("same layout");
    assert!(diff.is_still());
    assert!(!diff.moves.is_empty());

    // An extra curve on one side: the guard names the first position that
    // differs rather than lining the vectors up by length.
    let gbp_curve = std::sync::Arc::new(curve(0.0));
    let gbp: helixrs::Currency = "GBP".parse().expect("gbp");
    let wider = market(0.0, 1.08).with_discount(CollateralSpec::Currency(gbp), gbp_curve);
    match market_diff(&m, &wider) {
        Err(PnlError::LayoutMismatch(m)) => {
            assert!(m.before != m.after, "position {} should differ", m.index);
        }
        other => panic!("expected LayoutMismatch, got {other:?}"),
    }
}

// --- the predicted explain ----------------------------------------------------

#[test]
fn first_order_rows_are_risk_times_delta_exactly() {
    let before = market(0.0, 1.08);
    let after = market(0.002, 1.10);
    let predicted = predicted_pnl(&book(), &before, &after).expect("explains");

    let (_, risk) = book().risk_on(&before).expect("risks");
    let diff = market_diff(&before, &after).expect("same layout");
    for ((id, row), mv) in predicted.rows.iter().zip(&diff.moves) {
        assert_eq!(*id, mv.input);
        let expected = risk.get(id).unwrap_or(0.0) * mv.delta();
        assert_eq!(*row, expected, "{id}: row is not risk·Δ bit for bit");
    }
    // And the directional first derivative agrees with the row sum.
    let along = before
        .lift_directional::<SecondOrderForward<f64>>(&diff.direction())
        .expect("same length");
    let view = before.view(&along).expect("layout");
    let forward_value: SecondOrderForward<f64> = book().npv_with(&view).expect("prices");
    assert!(
        (forward_value.first_derivative() - predicted.first_order()).abs()
            <= 1e-9 * predicted.first_order().abs().max(1.0),
        "directional first derivative {} vs rows {}",
        forward_value.first_derivative(),
        predicted.first_order()
    );
}

#[test]
fn the_quadratic_term_is_the_directional_second_difference() {
    let before = market(0.0, 1.08);
    let after = market(0.002, 1.10);
    let predicted = predicted_pnl(&book(), &before, &after).expect("explains");

    // Central second difference along the move: v(before + hΔ) at h = ±1e-3.
    let diff = market_diff(&before, &after).expect("same layout");
    let at = |h: f64| -> f64 {
        let mut lifted = before.lift::<f64>();
        for (slot, mv) in lifted.parameters_mut().iter_mut().zip(&diff.moves) {
            *slot = mv.from + h * mv.delta();
        }
        let view = before.view(&lifted).expect("layout");
        book().npv_with(&view).expect("prices")
    };
    let h = 1e-3;
    let second = (at(h) - 2.0 * at(0.0) + at(-h)) / (h * h);
    let quadratic_fd = 0.5 * second;
    assert!(
        (predicted.quadratic - quadratic_fd).abs() <= 1e-4 * quadratic_fd.abs().max(1.0),
        "one-pass quadratic {} vs second difference {quadratic_fd}",
        predicted.quadratic
    );
    assert!(predicted.quadratic != 0.0, "a curve move is not linear");
}

/// The value is exactly linear in the spot: reporting multiplies by it.
#[test]
fn a_spot_only_move_has_no_quadratic_and_no_residual() {
    let before = market(0.0, 1.08);
    let after = market(0.0, 1.12);
    let predicted = predicted_pnl(&book(), &before, &after).expect("explains");
    let scale = predicted.actual().abs().max(1.0);
    assert!(
        predicted.quadratic.abs() <= 1e-12 * scale,
        "quadratic {} on a linear move",
        predicted.quadratic
    );
    assert!(
        predicted.residual.abs() <= 1e-9 * scale,
        "residual {} on a linear move",
        predicted.residual
    );
    // The whole P&L sits on the FX axis.
    let by_axis = predicted.by_axis();
    let fx = by_axis
        .iter()
        .find(|(a, _)| *a == Some(RiskAxis::Fx))
        .map(|(_, v)| *v)
        .expect("an FX row");
    assert!((fx - predicted.actual()).abs() <= 1e-9 * scale);
}

// --- the ladder ---------------------------------------------------------------

#[test]
fn the_ladder_ends_at_npv_after_and_its_legs_close() {
    let before = market(0.0, 1.08);
    let after = market(0.002, 1.10);
    let report = explain_pnl(&book(), &before, &after, &default_order()).expect("explains");

    // The final step's parameters are `after`'s, so its value IS npv(after).
    assert_eq!(
        report.after,
        value(&after),
        "the final step must equal npv(after) bit for bit"
    );
    assert_eq!(report.before, value(&before));

    // The legs close to the actual P&L within summation round-off — which
    // scales with the values being differenced, not with their difference.
    let closing = (report.explained() - report.actual()).abs();
    let magnitude = report.before.abs().max(report.after.abs()).max(1.0);
    assert!(
        closing <= 8.0 * f64::EPSILON * magnitude,
        "legs {} vs actual {}",
        report.explained(),
        report.actual()
    );

    // Two axes moved; the rest are zero legs.
    let nonzero: Vec<_> = report.legs.iter().filter(|(_, v)| *v != 0.0).collect();
    assert_eq!(nonzero.len(), 2, "{:?}", report.legs);
    assert!(
        nonzero
            .iter()
            .any(|(a, _)| *a == ExplainLeg::Axis(RiskAxis::Rate))
    );
    assert!(
        nonzero
            .iter()
            .any(|(a, _)| *a == ExplainLeg::Axis(RiskAxis::Fx))
    );
    // No print became known, so there is no resets leg: the axes, then the rest.
    assert_eq!(report.legs[0].0, ExplainLeg::Axis(default_order()[0]));
    assert_eq!(report.legs.len(), default_order().len() + 1);
    assert_eq!(
        report.legs.last().map(|(l, _)| *l),
        Some(ExplainLeg::Unexplained)
    );
}

#[test]
fn reordering_the_axes_moves_the_split_not_the_total() {
    let before = market(0.0, 1.08);
    let after = market(0.002, 1.10);
    let rate_first =
        explain_pnl(&book(), &before, &after, &[RiskAxis::Rate, RiskAxis::Fx]).expect("explains");
    let fx_first =
        explain_pnl(&book(), &before, &after, &[RiskAxis::Fx, RiskAxis::Rate]).expect("explains");
    assert_eq!(rate_first.after, fx_first.after);
    let leg = |r: &helixrs::analytics::pnl::ExplainReport, axis: RiskAxis| {
        r.legs
            .iter()
            .find(|(a, _)| *a == ExplainLeg::Axis(axis))
            .map(|(_, v)| *v)
            .expect("a leg")
    };
    // The cross term lands on whichever axis moves second.
    assert!(
        (leg(&rate_first, RiskAxis::Rate) - leg(&fx_first, RiskAxis::Rate)).abs() > 0.0,
        "order should change the split"
    );
    assert_eq!(rate_first.order, vec![RiskAxis::Rate, RiskAxis::Fx]);
}

// --- reconciliation -----------------------------------------------------------

#[test]
fn the_reconciliation_closes_to_quadratic_plus_residual() {
    let before = market(0.0, 1.08);
    let after = market(0.002, 1.10);
    let predicted = predicted_pnl(&book(), &before, &after).expect("explains");
    let ladder = explain_pnl(&book(), &before, &after, &default_order()).expect("explains");
    let rec = reconcile(&predicted, &ladder);
    assert_eq!(rec.rows.len(), ladder.legs.len());
    // Each row names its terms: the ladder's leg is what was explained, the
    // first order from risk what was predicted.
    let rate = rec
        .rows
        .iter()
        .find(|r| r.leg == ExplainLeg::Axis(RiskAxis::Rate))
        .expect("a rate row");
    let first_rate = predicted
        .by_axis()
        .into_iter()
        .find(|(a, _)| *a == Some(RiskAxis::Rate))
        .map(|(_, v)| v)
        .expect("a rate first order");
    assert_eq!(rate.explained, leg(&ladder, Some(RiskAxis::Rate)));
    assert_eq!(rate.predicted, first_rate);
    assert_eq!(rate.difference, rate.explained - rate.predicted);
    let expected = predicted.quadratic + predicted.residual;
    // Round-off scales with the terms cancelled — the values and the
    // first-order rows are ~1e5 while their difference is ~1e2.
    let magnitude = predicted
        .rows
        .iter()
        .map(|(_, v)| v.abs())
        .sum::<f64>()
        .max(predicted.before.abs())
        .max(predicted.after.abs());
    assert!(
        (rec.total_difference() - expected).abs() <= 8.0 * f64::EPSILON * magnitude,
        "Σ differences {} vs quadratic + residual {expected}",
        rec.total_difference()
    );
}

// --- a market under a scenario -------------------------------------------------

/// The leg the ladder assigned to `axis`.
fn leg(report: &helixrs::ExplainReport, axis: Option<RiskAxis>) -> f64 {
    let wanted = axis.map_or(ExplainLeg::Unexplained, ExplainLeg::Axis);
    report
        .legs
        .iter()
        .find(|(a, _)| *a == wanted)
        .map(|(_, v)| *v)
        .expect("a leg for the axis")
}

/// A scenario wraps a curve without moving a parameter; the ladder takes the
/// wrapped curve at the rate step, so the actual is the revaluation and the
/// rate leg carries it.
#[test]
fn a_rate_scenario_is_explained_on_the_rate_leg() {
    let before = market(0.0, 1.08);
    let after = before
        .under(&Scenario::parallel("UP_10BP", 0.001))
        .expect("applies");
    let report = explain_pnl(&book(), &before, &after, &default_order()).expect("explains");
    assert_eq!(report.after, value(&after));
    assert!(report.actual().abs() > 1_000.0, "{}", report.actual());
    assert!((leg(&report, Some(RiskAxis::Rate)) - report.actual()).abs() < 1e-6);
    for (axis, v) in &report.legs {
        if *axis != ExplainLeg::Axis(RiskAxis::Rate) {
            assert_eq!(*v, 0.0, "{axis:?}");
        }
    }
    // A sensitivity cannot see a move no parameter carries: refused by name.
    match predicted_pnl(&book(), &before, &after) {
        Err(PnlError::MoveOutsideParameters { .. }) => {}
        other => panic!("expected MoveOutsideParameters, got {other:?}"),
    }
}

/// A scenario on two axes splits across them and still closes.
#[test]
fn a_rate_and_fx_scenario_splits_by_axis() {
    let before = market(0.0, 1.08);
    let after = before
        .under(
            &Scenario::new("RATES_AND_SPOT")
                .with(Selector::Axis(RiskAxis::Rate), Shift::Parallel(0.001))
                .with(Selector::Axis(RiskAxis::Fx), Shift::Parallel(0.02)),
        )
        .expect("applies");
    let report = explain_pnl(&book(), &before, &after, &default_order()).expect("explains");
    assert_eq!(report.after, value(&after));
    assert!(leg(&report, Some(RiskAxis::Rate)).abs() > 1_000.0);
    assert!(leg(&report, Some(RiskAxis::Fx)).abs() > 0.0);
    assert!((report.explained() - report.actual()).abs() < 1e-6);
}

/// A credit scenario on a CDS lands on the credit leg.
#[test]
fn a_credit_scenario_is_explained_on_the_credit_leg() {
    let trade = d(2026, 5, 21);
    let hazard = Survival::FlatHazard(
        FlatHazard::new(trade, 0.02, DayCountFraction::Act365Fixed).expect("curve"),
    );
    let before = MarketContext::new(trade)
        .with_discount(
            CollateralSpec::Currency(usd()),
            std::sync::Arc::new(Curve::Piecewise(
                PiecewiseDiscount::from_discount_factors(
                    trade,
                    &[(d(2032, 6, 20), 0.84), (d(2037, 6, 20), 0.72)],
                )
                .expect("curve"),
            )),
        )
        .with_credit_curve(
            "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
            std::sync::Arc::new(hazard),
            Some(0.40),
        );
    let cds = CreditDefaultSwap::standard(&cds_standard(), trade, "ACME", usd(), 5, 10_000_000.0)
        .with_coupon(0.01)
        .build()
        .expect("a standard contract");
    let book = Book::new().with(Trade::new("CDS-001", helixrs::AnyInstrument::Cds(cds), 1.0));
    let after = before
        .under(
            &Scenario::new("WIDER").with(Selector::Axis(RiskAxis::Credit), Shift::Parallel(0.005)),
        )
        .expect("applies");
    let report = explain_pnl(&book, &before, &after, &default_order()).expect("explains");
    let lifted = after.lift::<f64>();
    let npv_after = book
        .npv_with(&after.view(&lifted).expect("layout"))
        .expect("prices");
    assert_eq!(report.after, npv_after);
    assert!(leg(&report, Some(RiskAxis::Credit)).abs() > 1_000.0);
    assert_eq!(leg(&report, Some(RiskAxis::Rate)), 0.0);
}

// --- the second-order term by axis pair ----------------------------------------

use helixrs::market::risk::axis_of;

/// The book's value at `before` with each input moved by `scale(group)` times
/// its delta, `group` its axis or `None`.
fn value_scaled(
    before: &MarketContext,
    diff: &helixrs::MarketDiff,
    scale: impl Fn(Option<RiskAxis>) -> f64,
) -> f64 {
    let mut lifted = before.lift::<f64>();
    for (slot, mv) in lifted.parameters_mut().iter_mut().zip(&diff.moves) {
        *slot = mv.from + scale(axis_of(&mv.input)) * mv.delta();
    }
    let view = before.view(&lifted).expect("layout");
    book().npv_with(&view).expect("prices")
}

/// `d_aᵀ H d_b` by the mixed central second difference about `before`, the
/// move restricted to `a` and to `b` each scaled by `±h`.
fn mixed_difference(
    before: &MarketContext,
    diff: &helixrs::MarketDiff,
    a: RiskAxis,
    b: RiskAxis,
    h: f64,
) -> f64 {
    let at = |sa: f64, sb: f64| {
        value_scaled(before, diff, |g| {
            if g == Some(a) {
                sa
            } else if g == Some(b) {
                sb
            } else {
                0.0
            }
        })
    };
    (at(h, h) - at(h, -h) - at(-h, h) + at(-h, -h)) / (4.0 * h * h)
}

/// `½ d_aᵀ H d_a` by the plain central second difference along `a`.
fn own_difference(before: &MarketContext, diff: &helixrs::MarketDiff, a: RiskAxis, h: f64) -> f64 {
    let at = |s: f64| value_scaled(before, diff, |g| if g == Some(a) { s } else { 0.0 });
    (at(h) - 2.0 * at(0.0) + at(-h)) / (2.0 * h * h)
}

#[test]
fn the_gamma_terms_close_to_the_quadratic() {
    let before = market(0.0, 1.08);
    let after = market(0.002, 1.10);
    let predicted = predicted_pnl(&book(), &before, &after).expect("explains");
    let g = &predicted.gamma;
    assert_eq!(
        g.own.iter().map(|(a, _)| *a).collect::<Vec<_>>(),
        vec![Some(RiskAxis::Rate), Some(RiskAxis::Fx)]
    );
    assert_eq!(
        g.cross.iter().map(|(a, b, _)| (*a, *b)).collect::<Vec<_>>(),
        vec![(Some(RiskAxis::Rate), Some(RiskAxis::Fx))]
    );
    let pieces: f64 = g.own.iter().map(|(_, v)| v.abs()).sum::<f64>()
        + g.cross.iter().map(|(_, _, v)| v.abs()).sum::<f64>();
    assert!(
        g.closure.abs() <= 16.0 * f64::EPSILON * (pieces + predicted.quadratic.abs()),
        "closure {} against pieces {pieces}",
        g.closure
    );
    assert_eq!(g.total() + g.closure, predicted.quadratic);
}

#[test]
fn the_cross_term_is_the_mixed_second_difference_and_the_own_term_the_plain_one() {
    let before = market(0.0, 1.08);
    let after = market(0.002, 1.10);
    let predicted = predicted_pnl(&book(), &before, &after).expect("explains");
    let diff = market_diff(&before, &after).expect("same layout");
    // The legs are each ten million in size while the own gamma is about
    // twenty, so a step of 1e-3 leaves the central difference round-off
    // bound; at 1e-2 the round-off floor is a hundred times lower and the
    // truncation, `O(h²)` of the term, is still far inside the tolerance.
    let h = 1e-2;
    let cross = predicted
        .gamma
        .cross_between(Some(RiskAxis::Rate), Some(RiskAxis::Fx));
    let cross_fd = mixed_difference(&before, &diff, RiskAxis::Rate, RiskAxis::Fx, h);
    assert!(
        cross.abs() > 1.0,
        "the reported value is spot times a curve value"
    );
    assert!(
        (cross - cross_fd).abs() <= 1e-4 * cross_fd.abs(),
        "cross {cross} vs mixed difference {cross_fd}"
    );
    let own = predicted.gamma.own_of(Some(RiskAxis::Rate));
    let own_fd = own_difference(&before, &diff, RiskAxis::Rate, h);
    assert!(
        (own - own_fd).abs() <= 1e-4 * own_fd.abs(),
        "own {own} vs second difference {own_fd}"
    );
    // The symmetric lookup reads the same number either way round.
    assert_eq!(
        predicted
            .gamma
            .cross_between(Some(RiskAxis::Fx), Some(RiskAxis::Rate)),
        cross
    );
}

/// The value is exactly linear in the spot, so the FX group has no own gamma
/// and its cross term with the curve is the curve's first order scaled by the
/// spot's relative move.
#[test]
fn a_linear_axis_has_no_own_gamma_and_a_closed_form_cross_term() {
    let (s0, s1) = (1.08, 1.10);
    let before = market(0.0, s0);
    let after = market(0.002, s1);
    let predicted = predicted_pnl(&book(), &before, &after).expect("explains");
    assert_eq!(predicted.gamma.own_of(Some(RiskAxis::Fx)), 0.0);
    let first_rate = predicted
        .by_axis()
        .into_iter()
        .find(|(a, _)| *a == Some(RiskAxis::Rate))
        .map(|(_, v)| v)
        .expect("a rate first order");
    let expected = (s1 - s0) / s0 * first_rate;
    let cross = predicted
        .gamma
        .cross_between(Some(RiskAxis::Rate), Some(RiskAxis::Fx));
    assert!(
        (cross - expected).abs() <= 1e-9 * expected.abs().max(1.0),
        "cross {cross} vs (Δs/s)·first-order rate {expected}"
    );
}

#[test]
fn a_curve_only_move_reports_one_own_term_and_no_cross() {
    let before = market(0.0, 1.08);
    let after = market(0.002, 1.08);
    let predicted = predicted_pnl(&book(), &before, &after).expect("explains");
    assert_eq!(
        predicted.gamma.own,
        vec![(Some(RiskAxis::Rate), predicted.quadratic)]
    );
    assert!(predicted.gamma.cross.is_empty());
    assert_eq!(predicted.gamma.closure, 0.0);
}

#[test]
fn a_still_move_has_empty_gamma_tables() {
    let before = market(0.0, 1.08);
    let predicted = predicted_pnl(&book(), &before, &before.clone()).expect("explains");
    assert_eq!(predicted.quadratic, 0.0);
    assert!(predicted.gamma.own.is_empty());
    assert!(predicted.gamma.cross.is_empty());
    assert_eq!(predicted.gamma.closure, 0.0);
}

// --- rate x credit on a CDS ----------------------------------------------------

/// A USD discount curve with its parameters bumped by `bump` and a flat hazard
/// at `hazard`, holding the CDS the scenario test books.
fn credit_market(bump: f64, hazard: f64) -> MarketContext {
    let trade = d(2026, 5, 21);
    let pw = PiecewiseDiscount::from_discount_factors(
        trade,
        &[(d(2032, 6, 20), 0.84), (d(2037, 6, 20), 0.72)],
    )
    .expect("curve");
    let mut p = pw.parameters().to_vec();
    for x in &mut p {
        *x += bump;
    }
    let curve = Curve::Piecewise(pw.with_parameters(&p).expect("same shape"));
    let hazard = Survival::FlatHazard(
        FlatHazard::new(trade, hazard, DayCountFraction::Act365Fixed).expect("curve"),
    );
    MarketContext::new(trade)
        .with_discount(CollateralSpec::Currency(usd()), std::sync::Arc::new(curve))
        .with_credit_curve(
            "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
            std::sync::Arc::new(hazard),
            Some(0.40),
        )
}

fn cds_book() -> Book {
    let trade = d(2026, 5, 21);
    let cds = CreditDefaultSwap::standard(&cds_standard(), trade, "ACME", usd(), 5, 10_000_000.0)
        .with_coupon(0.01)
        .build()
        .expect("a standard contract");
    Book::new().with(Trade::new("CDS-001", helixrs::AnyInstrument::Cds(cds), 1.0))
}

/// Neither the curve nor the hazard enters linearly, so both own terms and the
/// cross term are non-trivial; each is checked against central differences
/// with the move scaled by `h = 1e-2`, where the truncation is `O(h²)` of the
/// term, hence the tolerance of one part in a thousand.
#[test]
fn rate_and_credit_cross_gamma_on_a_cds_agrees_with_mixed_differences() {
    let before = credit_market(0.0, 0.02);
    let after = credit_market(0.002, 0.025);
    let book = cds_book();
    let predicted = predicted_pnl(&book, &before, &after).expect("explains");
    let diff = market_diff(&before, &after).expect("same layout");
    let value_scaled = |scale: &dyn Fn(Option<RiskAxis>) -> f64| -> f64 {
        let mut lifted = before.lift::<f64>();
        for (slot, mv) in lifted.parameters_mut().iter_mut().zip(&diff.moves) {
            *slot = mv.from + scale(axis_of(&mv.input)) * mv.delta();
        }
        let view = before.view(&lifted).expect("layout");
        book.npv_with(&view).expect("prices")
    };
    let h = 1e-2;
    let at = |sr: f64, sc: f64| {
        value_scaled(&|g| match g {
            Some(RiskAxis::Rate) => sr,
            Some(RiskAxis::Credit) => sc,
            _ => 0.0,
        })
    };
    let g = &predicted.gamma;
    assert_eq!(
        g.own.iter().map(|(a, _)| *a).collect::<Vec<_>>(),
        vec![Some(RiskAxis::Rate), Some(RiskAxis::Credit)],
        "the recovery did not move, so it is not a group"
    );
    let cross_fd = (at(h, h) - at(h, -h) - at(-h, h) + at(-h, -h)) / (4.0 * h * h);
    let cross = g.cross_between(Some(RiskAxis::Rate), Some(RiskAxis::Credit));
    assert!(cross.abs() > 1.0, "{cross}");
    assert!(
        (cross - cross_fd).abs() <= 1e-3 * cross_fd.abs(),
        "cross {cross} vs mixed difference {cross_fd}"
    );
    let own_rate_fd = (at(h, 0.0) - 2.0 * at(0.0, 0.0) + at(-h, 0.0)) / (2.0 * h * h);
    let own_credit_fd = (at(0.0, h) - 2.0 * at(0.0, 0.0) + at(0.0, -h)) / (2.0 * h * h);
    let own_rate = g.own_of(Some(RiskAxis::Rate));
    let own_credit = g.own_of(Some(RiskAxis::Credit));
    assert!(own_credit.abs() > 1.0, "{own_credit}");
    assert!(
        (own_rate - own_rate_fd).abs() <= 1e-3 * own_rate_fd.abs().max(1.0),
        "own rate {own_rate} vs {own_rate_fd}"
    );
    assert!(
        (own_credit - own_credit_fd).abs() <= 1e-3 * own_credit_fd.abs(),
        "own credit {own_credit} vs {own_credit_fd}"
    );
    let pieces = own_rate.abs() + own_credit.abs() + cross.abs();
    assert!(
        g.closure.abs() <= 16.0 * f64::EPSILON * (pieces + predicted.quadratic.abs()),
        "closure {}",
        g.closure
    );
}

// --- the decomposed reconciliation ---------------------------------------------

fn row(rec: &helixrs::Reconciliation, leg: ExplainLeg) -> &helixrs::ReconciliationRow {
    rec.rows
        .iter()
        .find(|r| r.leg == leg)
        .expect("a row for the leg")
}

#[test]
fn the_reconciliation_rows_decompose_their_differences() {
    let before = market(0.0, 1.08);
    let after = market(0.002, 1.10);
    let predicted = predicted_pnl(&book(), &before, &after).expect("explains");
    let ladder = explain_pnl(&book(), &before, &after, &default_order()).expect("explains");
    let rec = reconcile(&predicted, &ladder);
    for r in &rec.rows {
        let scale = r.difference.abs() + r.own_gamma.abs() + r.cross_gamma.abs();
        assert!(
            (r.own_gamma + r.cross_gamma + r.residual - r.difference).abs()
                <= 4.0 * f64::EPSILON * scale,
            "{:?}: {} + {} + {} vs {}",
            r.leg,
            r.own_gamma,
            r.cross_gamma,
            r.residual,
            r.difference
        );
    }
    let g = &predicted.gamma;
    let own_sum: f64 = g.own.iter().map(|(_, v)| v).sum();
    let cross_sum: f64 = g.cross.iter().map(|(_, _, v)| v).sum();
    let col = |f: fn(&helixrs::ReconciliationRow) -> f64| rec.rows.iter().map(f).sum::<f64>();
    let scale = own_sum.abs() + cross_sum.abs() + predicted.residual.abs() + 1.0;
    assert!((col(|r| r.own_gamma) - own_sum).abs() <= 8.0 * f64::EPSILON * scale);
    assert!((col(|r| r.cross_gamma) - cross_sum).abs() <= 8.0 * f64::EPSILON * scale);
    let expected = g.closure + predicted.residual;
    // The residual column cancels the first-order rows and the values, which
    // are far larger than what is left, as the closure test above allows for.
    let magnitude = predicted
        .rows
        .iter()
        .map(|(_, v)| v.abs())
        .sum::<f64>()
        .max(predicted.before.abs())
        .max(predicted.after.abs());
    assert!(
        (rec.total_residual() - expected).abs() <= 8.0 * f64::EPSILON * magnitude,
        "Σ residuals {} vs closure + residual {expected}",
        rec.total_residual()
    );
    // The first axis leg has nothing before it.
    assert_eq!(row(&rec, ExplainLeg::Axis(RiskAxis::Rate)).cross_gamma, 0.0);
}

/// Swapping the two moved axes moves their cross term from the row that was
/// later to the row that is now later; the own terms do not move. On this
/// fixture the FX row's residual under the rate-first order is the spot's
/// relative move times the rate row's own gamma and residual, exactly, since
/// the value is the spot times a curve value.
#[test]
fn the_step_order_effect_is_the_cross_term() {
    let (s0, s1) = (1.08, 1.10);
    let before = market(0.0, s0);
    let after = market(0.002, s1);
    let predicted = predicted_pnl(&book(), &before, &after).expect("explains");
    let cross = predicted
        .gamma
        .cross_between(Some(RiskAxis::Rate), Some(RiskAxis::Fx));
    let rate_first = reconcile(
        &predicted,
        &explain_pnl(&book(), &before, &after, &[RiskAxis::Rate, RiskAxis::Fx]).expect("explains"),
    );
    let fx_first = reconcile(
        &predicted,
        &explain_pnl(&book(), &before, &after, &[RiskAxis::Fx, RiskAxis::Rate]).expect("explains"),
    );
    let (rate, fx) = (
        ExplainLeg::Axis(RiskAxis::Rate),
        ExplainLeg::Axis(RiskAxis::Fx),
    );
    assert_eq!(row(&rate_first, rate).cross_gamma, 0.0);
    assert_eq!(row(&rate_first, fx).cross_gamma, cross);
    assert_eq!(row(&fx_first, fx).cross_gamma, 0.0);
    assert_eq!(row(&fx_first, rate).cross_gamma, cross);
    assert_eq!(
        row(&rate_first, rate).own_gamma,
        row(&fx_first, rate).own_gamma
    );
    assert_eq!(row(&rate_first, fx).own_gamma, 0.0);
    assert_eq!(row(&fx_first, fx).own_gamma, 0.0);

    let rate_row = row(&rate_first, rate);
    let expected = (s1 - s0) / s0 * (rate_row.own_gamma + rate_row.residual);
    let fx_residual = row(&rate_first, fx).residual;
    assert!(
        (fx_residual - expected).abs() <= 1e-8 * rate_row.explained.abs().max(1.0),
        "fx residual {fx_residual} vs (Δs/s)·(own + residual of the rate leg) {expected}"
    );
}

/// A final leg moving several groups at once counts the pairs among them as
/// own gamma and the pairs with earlier legs as cross gamma.
#[test]
fn the_final_leg_takes_its_cross_terms_with_earlier_legs() {
    let before = market(0.0, 1.08);
    let after = market(0.002, 1.10);
    let predicted = predicted_pnl(&book(), &before, &after).expect("explains");
    let rec = reconcile(
        &predicted,
        &explain_pnl(&book(), &before, &after, &[RiskAxis::Rate]).expect("explains"),
    );
    let last = row(&rec, ExplainLeg::Unexplained);
    let cross = predicted
        .gamma
        .cross_between(Some(RiskAxis::Rate), Some(RiskAxis::Fx));
    assert_eq!(last.cross_gamma, cross);
    assert_eq!(
        last.own_gamma, 0.0,
        "the spot is linear and nothing else moved"
    );
}
