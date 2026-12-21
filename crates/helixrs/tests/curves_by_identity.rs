//! A projection curve is obtained by the index that names it.
//!
//! A pricing view answers `CurveByIndex` from the
//! declaration it was resolved for, and a leg asks that source for each
//! coupon's curve by the coupon's own index. So a leg may carry coupons on two
//! indices and price each off its own curve, and no pricer reads a projection
//! slot by position. The single-curve adapter prices a one-index leg off the
//! one curve it is handed.

use crate::common::{d, eur};
use std::sync::Arc;

use helixrs::cashflows::legs::{CurveByIndex, LegTerms, NoCurve, OneCurve, PaymentRule, ibor_leg};
use helixrs::statics::calendars::center;
use helixrs::{
    AnyCoupon, CollateralSpec, Curve, DayCountFraction, Direction, Leg, MarketContext, Period,
    PeriodUnit, PiecewiseDiscount, PricingError, PricingView, RiskFactors, Schedule,
    StubPeriodType,
};
use jiff::civil::Date;

const THREE_M: &str = "EUR-EURIBOR-3M";
const SIX_M: &str = "EUR-EURIBOR-6M";

fn asof() -> Date {
    d(2026, 1, 2)
}

/// A flat curve at `zero`, so the two projection curves differ in every rate.
fn curve(zero: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [365_i64, 1825, 3650]
        .iter()
        .map(|days| {
            let t = f64::from(i32::try_from(*days).expect("small")) / 365.0;
            (asof() + jiff::Span::new().days(*days), (-zero * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(asof(), &pillars).expect("ordered"),
    ))
}

/// Discounting at 3%, the 3M index at 2%, the 6M index at 4%.
fn market() -> MarketContext {
    MarketContext::new(asof())
        .with_discount(CollateralSpec::Currency(eur()), curve(0.03))
        .with_projection(THREE_M, curve(0.02))
        .with_projection(SIX_M, curve(0.04))
}

/// Starting a week after the valuation date, so every reset is in the future
/// and no coupon needs a published fixing.
fn quarterly(years: i32) -> Schedule {
    Schedule::builder(
        d(2026, 1, 9),
        d(2026 + years, 1, 9),
        Period::new(3, PeriodUnit::Month),
        center("EUTA").as_ref(),
    )
    .with_stub(StubPeriodType::ShortFinal)
    .build()
    .expect("a schedule")
}

fn terms() -> LegTerms {
    LegTerms {
        notional: 10_000_000.0,
        day_count: DayCountFraction::Act360,
        currency: eur(),
        direction: Direction::Receive,
        payment: PaymentRule::none(),
    }
}

fn leg_on(index: &str) -> Leg {
    ibor_leg(&quarterly(2), &terms(), index, 1.0, 0.0)
}

/// The 3M leg's first half and the 6M leg's second half, as one leg naming
/// two indices.
fn two_index_leg() -> (Leg, Leg, Leg) {
    let three = leg_on(THREE_M);
    let six = leg_on(SIX_M);
    let n = three.coupons().len();
    let mut coupons: Vec<AnyCoupon> = three.coupons()[..n / 2].to_vec();
    coupons.extend_from_slice(&six.coupons()[n / 2..]);
    let mixed = Leg::new(coupons, Direction::Receive);
    let front = Leg::new(three.coupons()[..n / 2].to_vec(), Direction::Receive);
    let back = Leg::new(six.coupons()[n / 2..].to_vec(), Direction::Receive);
    (mixed, front, back)
}

fn with_view<T>(factors: &RiskFactors<'_>, f: impl FnOnce(&PricingView<'_, f64>) -> T) -> T {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(factors).expect("resolves");
    f(&resolved)
}

fn cash() -> CollateralSpec {
    CollateralSpec::Currency(eur())
}

fn both(cash: &CollateralSpec) -> RiskFactors<'_> {
    RiskFactors::discounted_by(cash)
        .projecting(SIX_M)
        .also_projecting(THREE_M)
}

// --- the view ------------------------------------------------------------------

#[test]
fn the_view_answers_a_declared_index_from_its_slot() {
    with_view(&both(&cash()), |v| {
        let six = v.projection_of(SIX_M).expect("declared first");
        let three = v.projection_of(THREE_M).expect("declared second");
        assert!(std::ptr::addr_eq(six, v.projection()));
        assert!(std::ptr::addr_eq(
            three,
            v.second_fwd.as_ref().expect("resolved")
        ));
        // The trait answers the same curves.
        assert!(std::ptr::addr_eq(v.curve(SIX_M).expect("six"), six));
        assert!(std::ptr::addr_eq(v.curve(THREE_M).expect("three"), three));
    });
}

#[test]
fn an_undeclared_index_is_refused_by_name() {
    with_view(&both(&cash()), |v| {
        let err = v.projection_of("USD-SOFR").expect_err("undeclared");
        assert!(
            matches!(&err, PricingError::UndeclaredProjection { index } if index == "USD-SOFR"),
            "{err:?}"
        );
        assert!(err.to_string().contains("USD-SOFR"));
        assert!(v.curve("USD-SOFR").is_none());
    });
}

#[test]
fn a_view_declaring_no_projection_projects_every_index_off_its_discount_curve() {
    let cash = cash();
    let only_discount = RiskFactors::discounted_by(&cash);
    with_view(&only_discount, |v| {
        let curve = v.projection_of(THREE_M).expect("the single-curve fallback");
        assert!(std::ptr::addr_eq(curve, std::ptr::from_ref(&v.disc)));
        assert!(std::ptr::addr_eq(curve, v.projection()));
    });
}

// --- the leg -------------------------------------------------------------------

#[test]
fn a_two_index_leg_prices_each_coupon_on_its_own_curve() {
    let (mixed, front, back) = two_index_leg();
    with_view(&both(&cash()), |v| {
        let whole = mixed.npv(&v.disc, v, &v.fixings).expect("prices");
        let parts = front.npv(&v.disc, v, &v.fixings).expect("prices")
            + back.npv(&v.disc, v, &v.fixings).expect("prices");
        assert_eq!(whole, parts);
        // And each part is what that index's curve alone gives it.
        let three = v.projection_of(THREE_M).expect("declared");
        let six = v.projection_of(SIX_M).expect("declared");
        assert_eq!(
            front
                .npv(&v.disc, &OneCurve(three), &v.fixings)
                .expect("prices"),
            front.npv(&v.disc, v, &v.fixings).expect("prices")
        );
        assert_eq!(
            back.npv(&v.disc, &OneCurve(six), &v.fixings)
                .expect("prices"),
            back.npv(&v.disc, v, &v.fixings).expect("prices")
        );
        // The two curves give different values, so the routing is observable.
        assert_ne!(
            front
                .npv(&v.disc, &OneCurve(three), &v.fixings)
                .expect("prices"),
            front
                .npv(&v.disc, &OneCurve(six), &v.fixings)
                .expect("prices")
        );
    });
}

#[test]
fn the_single_curve_adapter_is_the_declared_curve_for_a_one_index_leg() {
    let leg = leg_on(SIX_M);
    let cashflows_agree = |v: &PricingView<'_, f64>| {
        let six = v.projection_of(SIX_M).expect("declared");
        let through_view = leg.cashflows(v, &v.fixings, v.as_of).expect("projects");
        let through_one = leg
            .cashflows(&OneCurve(six), &v.fixings, v.as_of)
            .expect("projects");
        assert_eq!(through_view, through_one);
        assert_eq!(
            leg.npv(&v.disc, v, &v.fixings).expect("prices"),
            leg.npv(&v.disc, &OneCurve(six), &v.fixings)
                .expect("prices")
        );
        let (a, a_bpv) = leg.npv_and_bpv(&v.disc, v, &v.fixings).expect("prices");
        let (b, b_bpv) = leg
            .npv_and_bpv(&v.disc, &OneCurve(six), &v.fixings)
            .expect("prices");
        assert_eq!((a, a_bpv), (b, b_bpv));
    };
    with_view(&both(&cash()), cashflows_agree);
}

#[test]
fn a_projected_coupon_with_no_curve_is_refused_by_index() {
    let leg = leg_on(THREE_M);
    with_view(&both(&cash()), |v| {
        let err = leg
            .npv(&v.disc, &NoCurve, &v.fixings)
            .expect_err("no curve");
        assert!(err.to_string().contains(THREE_M), "{err}");
        // Through a view that declared only the other index, the refusal is
        // the same, and it crosses to the pricing error by name.
        let cash = cash();
        let only_six = RiskFactors::discounted_by(&cash).projecting(SIX_M);
        with_view(&only_six, |w| {
            let err = leg.npv(&w.disc, w, &w.fixings).expect_err("undeclared");
            let pricing: PricingError = err.into();
            assert!(
                matches!(&pricing, PricingError::UndeclaredProjection { index } if index == THREE_M),
                "{pricing:?}"
            );
        });
    });
}

#[test]
fn a_fixed_leg_needs_no_curve_at_all() {
    let leg = helixrs::cashflows::legs::fixed_rate_leg(&quarterly(2), &terms(), 0.03);
    with_view(&both(&cash()), |v| {
        assert_eq!(
            leg.npv(&v.disc, &NoCurve, &v.fixings).expect("prices"),
            leg.npv(&v.disc, v, &v.fixings).expect("prices")
        );
    });
}
