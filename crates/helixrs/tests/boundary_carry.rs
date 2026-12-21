//! A floating leg evaluates each projection boundary once.
//!
//! A leg of `n` contiguous coupons reads `n + 1` discount
//! factors off its projection curve, the single-curve case reuses the carried
//! factor for discounting, and a gapped schedule — which the carry cannot
//! serve — still values bit-identically to the uncarried evaluation.

use crate::common::{d, usd};
use std::cell::Cell;

use helixrs::Direction;
use helixrs::{
    Curve, CurveError, DayCountFraction, FixingStore, Period, PeriodUnit, PiecewiseDiscount,
    Schedule, YieldCurve,
};
use jiff::civil::Date;

use helixrs::cashflows::legs::{LegTerms, OneCurve, PaymentRule, ibor_leg};

use helixrs::Leg;

use helixrs::statics::calendars::center;

use helixrs::qad::Real;

/// A curve that counts how often it is asked for a discount factor.
struct Counting<'a> {
    inner: &'a dyn YieldCurve<f64>,
    discounts: Cell<usize>,
}

impl<'a> Counting<'a> {
    fn over(inner: &'a dyn YieldCurve<f64>) -> Self {
        Counting {
            inner,
            discounts: Cell::new(0),
        }
    }
    fn count(&self) -> usize {
        self.discounts.get()
    }
}

impl YieldCurve<f64> for Counting<'_> {
    fn reference_date(&self) -> Date {
        self.inner.reference_date()
    }
    fn discount(&self, date: Date) -> Result<f64, CurveError> {
        self.discounts.set(self.discounts.get() + 1);
        self.inner.discount(date)
    }
}

fn curve() -> Curve {
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            d(2026, 1, 1),
            &[
                (d(2027, 1, 1), 0.9700),
                (d(2031, 1, 1), 0.8400),
                (d(2036, 1, 1), 0.7000),
                (d(2046, 1, 1), 0.4500),
            ],
        )
        .expect("well formed"),
    )
}

/// A ten-year quarterly IBOR leg: forty contiguous coupons, each resetting at
/// its own start, all in the future as of the curve's anchor.
fn quarterly_leg() -> Leg {
    let sched = Schedule::builder(
        d(2026, 1, 1),
        d(2036, 1, 1),
        Period::new(3, PeriodUnit::Month),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule");
    let terms = LegTerms {
        notional: 10_000_000.0,
        day_count: DayCountFraction::Act360,
        currency: usd(),
        direction: Direction::Receive,
        payment: PaymentRule::none(),
    };
    ibor_leg(&sched, &terms, "USD-SOFR", 1.0, 0.0)
}

#[test]
fn a_contiguous_leg_reads_n_plus_one_projection_factors() {
    let leg = quarterly_leg();
    let n = leg.coupons().len();
    assert_eq!(n, 40, "the fixture is forty coupons");

    let storage = curve();
    let fwd_view = storage.view::<f64>();
    let disc_view = storage.view::<f64>();
    let fwd = Counting::over(&fwd_view);
    let disc = Counting::over(&disc_view);
    let fixings = FixingStore::new();

    let npv: f64 = leg
        .npv(&disc, &OneCurve(&fwd), &fixings.view())
        .expect("prices");
    assert!(npv.is_finite());
    assert_eq!(fwd.count(), n + 1, "projection factors read");
    assert_eq!(disc.count(), n, "one discount factor per payment");
}

#[test]
fn the_single_curve_case_reuses_the_carried_factor_for_discounting() {
    let leg = quarterly_leg();
    let n = leg.coupons().len();

    let storage = curve();
    let view = storage.view::<f64>();
    let one = Counting::over(&view);
    let fixings = FixingStore::new();

    let npv: f64 = leg
        .npv(&one, &OneCurve(&one), &fixings.view())
        .expect("prices");
    assert!(npv.is_finite());
    assert_eq!(
        one.count(),
        n + 1,
        "with projection and discounting on one curve, no payment date is read separately"
    );
}

#[test]
fn a_gapped_schedule_is_still_correct_and_bit_identical() {
    let full = quarterly_leg();
    // Drop every other coupon: no accrual end meets the next accrual start.
    let gapped = Leg::new(
        full.coupons().iter().step_by(2).cloned().collect(),
        Direction::Receive,
    );
    let n = gapped.coupons().len();

    let storage = curve();
    let fwd_view = storage.view::<f64>();
    let disc_view = storage.view::<f64>();
    let fwd = Counting::over(&fwd_view);
    let disc = Counting::over(&disc_view);
    let fixings = FixingStore::new();

    let carried: f64 = gapped
        .npv(&disc, &OneCurve(&fwd), &fixings.view())
        .expect("prices");
    assert_eq!(
        fwd.count(),
        2 * n,
        "every start and end is read: no carry applies"
    );

    // The uncarried evaluation: project each coupon on its own, discount each
    // payment, and fuse — the same aggregate the leg uses.
    let flows = gapped
        .cashflows::<f64, _>(
            &OneCurve(&fwd_view),
            &fixings.view(),
            disc_view.reference_date(),
        )
        .expect("projects");
    let amounts: Vec<f64> = flows.iter().map(|f| f.amount).collect();
    let dfs: Vec<f64> = flows
        .iter()
        .map(|f| disc_view.discount(f.date).expect("prices"))
        .collect();
    let uncarried = <f64 as Real>::inner_product(&amounts, &dfs);
    assert_eq!(
        carried, uncarried,
        "the carry changed a value it must not touch"
    );
}

// --- stored accruals -------------------------------------------------------------

/// The accrual fraction is stored at build and read at
/// valuation. Stored and recomputed agree bit for bit, and a coupon whose
/// stored field is deliberately wrong values off the field — which is the only
/// way to show that no day-count convention runs during a valuation.
#[test]
fn the_accrual_is_stored_at_build_and_read_at_valuation() {
    use helixrs::AnyCoupon;

    let leg = quarterly_leg();
    for c in leg.coupons() {
        let AnyCoupon::Ibor(ib) = c else {
            panic!("an IBOR leg")
        };
        let recomputed = ib.day_count.year_fraction(ib.accrual_start, ib.accrual_end);
        assert_eq!(
            ib.accrual, recomputed,
            "stored accrual drifted from the convention"
        );
        assert_eq!(c.year_fraction(), ib.accrual);
    }

    // Now lie to one coupon. Its amount must follow the lie.
    let storage = curve();
    let view = storage.view::<f64>();
    let fixings = FixingStore::new();
    let mut coupons: Vec<AnyCoupon> = leg.coupons().to_vec();
    let AnyCoupon::Ibor(ib) = &mut coupons[5] else {
        panic!("an IBOR leg")
    };
    let honest = ib.accrual;
    ib.accrual = 2.0 * honest;
    let doctored = Leg::new(coupons, Direction::Receive);

    let honest_flows = leg
        .cashflows::<f64, _>(&OneCurve(&view), &fixings.view(), view.reference_date())
        .expect("projects");
    let doctored_flows = doctored
        .cashflows::<f64, _>(&OneCurve(&view), &fixings.view(), view.reference_date())
        .expect("projects");
    // Rate = (DF ratio − 1)/accrual, amount = rate·N·accrual: the accruals
    // cancel in the amount, so the doctored coupon's *rate* halves while its
    // amount is unchanged — proving both reads came off the field.
    assert_eq!(honest_flows[5].amount, doctored_flows[5].amount);
    let honest_rate = leg.coupons()[5]
        .rate::<f64>(Some(&view), &fixings.view(), view.reference_date())
        .expect("projects");
    let doctored_rate = doctored.coupons()[5]
        .rate::<f64>(Some(&view), &fixings.view(), view.reference_date())
        .expect("projects");
    assert!(
        (doctored_rate * 2.0 - honest_rate).abs() < 1e-15,
        "the rate did not follow the stored accrual: {honest_rate} vs {doctored_rate}"
    );
}

#[test]
fn the_carried_value_is_the_uncarried_value_bit_for_bit() {
    let leg = quarterly_leg();
    let storage = curve();
    let view = storage.view::<f64>();
    let fixings = FixingStore::new();

    let carried: f64 = leg
        .npv(&view, &OneCurve(&view), &fixings.view())
        .expect("prices");
    let flows = leg
        .cashflows::<f64, _>(&OneCurve(&view), &fixings.view(), view.reference_date())
        .expect("projects");
    let amounts: Vec<f64> = flows.iter().map(|f| f.amount).collect();
    let dfs: Vec<f64> = flows
        .iter()
        .map(|f| view.discount(f.date).expect("prices"))
        .collect();
    let uncarried = <f64 as Real>::inner_product(&amounts, &dfs);
    assert_eq!(carried, uncarried);
}
