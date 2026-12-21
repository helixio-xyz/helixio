//! Range accruals by digital replication: each day still to fix is in range
//! with the probability two call-spread digitals off the cap vol surface
//! give, the replication the digital coupons use.
//!
//! There are no pinned figures for this pricer, so these hold what needs
//! none: a day's probability is exactly the naked cash digital the coupon
//! layer already prices, a range out
//! of reach pays nothing and one around every rate pays the whole rate, a
//! printed day reads its print, and the malformed ranges are refused.

use crate::common::{d, eur, valuation};
use std::sync::Arc;

use helixrs::market::store::MarketContext;
use helixrs::statics::indices::registry as index_registry;
use helixrs::{
    AnyCoupon, AnyIndex, CollateralSpec, Curve, DayCountFraction, Digital, DigitalStrike,
    Direction, FixingStore, IborCoupon, IborIndex, Leg, PayoffError, PiecewiseDiscount,
    RangeAccrualCoupon, RatePayoff, RateVolSurface, RiskFactors, VolConvention,
};
use jiff::civil::Date;

const IDX: &str = "EUR-EURIBOR-3M";

fn index() -> IborIndex {
    let Some(AnyIndex::Ibor(index)) = index_registry::lookup(IDX) else {
        panic!("{IDX} is a registered term index");
    };
    index
}
fn curve(zero: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 4), d(2031, 1, 6)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-zero * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("a curve"),
    ))
}
fn market(vol: f64, prints: &[(Date, f64)]) -> MarketContext {
    let observations: Vec<(&str, Date, f64)> = prints.iter().map(|(d, r)| (IDX, *d, *r)).collect();
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), curve(0.024))
        .with_projection(IDX, curve(0.03))
        .with_cap_vols(
            eur(),
            RateVolSurface::new(
                vec![0.25, 5.0],
                vec![0.25, 1.0],
                &[vec![vol; 2], vec![vol; 2]],
                VolConvention::Normal,
            )
            .expect("a flat surface"),
        )
        .with_fixings(FixingStore::from_observations(&observations).expect("prints"))
}

fn coupon(start: Date, end: Date, lower: Option<f64>, upper: Option<f64>) -> RangeAccrualCoupon {
    RangeAccrualCoupon::on_index(
        &index(),
        start,
        end,
        end,
        1_000_000.0,
        0.05,
        DayCountFraction::Act360,
        eur(),
        lower,
        upper,
        Digital::DEFAULT_GAP,
    )
    .expect("a range accrual")
}

/// The coupon's rate off `m`, resolved as a leg holding it would be.
fn rate(c: &AnyCoupon, m: &MarketContext) -> f64 {
    let collateral = CollateralSpec::Currency(eur());
    let factors = RiskFactors::discounted_by(&collateral)
        .projecting(IDX)
        .with_cap_vols(eur());
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(&factors).expect("resolves");
    c.rate_with(&resolved, &resolved.fixings, valuation())
        .expect("a rate")
}

#[test]
fn a_day_in_range_is_the_naked_cash_digital() {
    // One business day, a lower bound only: the rate is the fixed rate times
    // the probability the day's fixing ends above the bound — exactly the
    // naked cash-or-nothing digital call on an IBOR coupon fixing that day.
    let start = d(2026, 6, 10);
    let range = coupon(start, start.tomorrow().unwrap(), Some(0.029), None);
    assert_eq!(range.observations.len(), 1);
    let obs = range.observations[0];
    let m = market(0.0080, &[]);
    let digital = IborCoupon {
        accrual_start: start,
        accrual_end: obs.window.end,
        payment_date: obs.window.end,
        notional: 1.0,
        gearing: 1.0,
        spread: 0.0,
        index: IDX.to_owned(),
        fixing_date: Some(obs.fixing_date),
        day_count: DayCountFraction::Act360,
        accrual: 0.25,
        accrual_start_ordinal: helixrs::dates::ordinal(start),
        accrual_end_ordinal: helixrs::dates::ordinal(obs.window.end),
        payment_ordinal: helixrs::dates::ordinal(obs.window.end),
        currency: eur(),
        fixing_window: Some(obs.window),
        interpolation: None,
        payoff: Some(RatePayoff::Digital(
            Digital::new(
                Some(DigitalStrike {
                    strike: 0.029,
                    payoff: Some(0.05),
                    long: true,
                }),
                None,
                true,
                Digital::DEFAULT_GAP,
            )
            .expect("a digital"),
        )),
    };
    let ours = rate(&AnyCoupon::RangeAccrual(range), &m);
    let reference = rate(&AnyCoupon::Ibor(digital), &m);
    assert!(
        (ours - reference).abs() < 1e-15,
        "{ours} vs the digital {reference}"
    );
    assert!(ours > 0.0 && ours < 0.05);
}

#[test]
fn a_range_around_every_rate_pays_the_rate_and_one_out_of_reach_nothing() {
    let (start, end) = (d(2026, 4, 1), d(2026, 7, 1));
    let m = market(0.0080, &[]);
    let everywhere = rate(
        &AnyCoupon::RangeAccrual(coupon(start, end, Some(-0.5), Some(0.5))),
        &m,
    );
    assert!((everywhere - 0.05).abs() < 1e-12, "{everywhere}");
    let nowhere = rate(
        &AnyCoupon::RangeAccrual(coupon(start, end, Some(0.40), Some(0.50))),
        &m,
    );
    assert!(nowhere.abs() < 1e-12, "{nowhere}");
    // Narrower is worth less, and every day counts: 91 calendar days.
    let c = coupon(start, end, Some(0.025), Some(0.035));
    assert_eq!(c.observations.iter().map(|o| o.days).sum::<u32>(), 91);
    let narrow = rate(&AnyCoupon::RangeAccrual(c), &m);
    assert!(narrow > 0.0 && narrow < everywhere);
    // With next to no vol the day is in range when its forward is.
    let still = market(1e-9, &[]);
    let around_forward = rate(
        &AnyCoupon::RangeAccrual(coupon(start, end, Some(0.02), Some(0.04))),
        &still,
    );
    assert!((around_forward - 0.05).abs() < 1e-9, "{around_forward}");
}

#[test]
fn a_printed_day_reads_its_print() {
    // Accruing from before today: the days observing a past fixing count by
    // the print, in range or not, and the rest are expected.
    let (start, end) = (d(2025, 12, 1), d(2026, 1, 5));
    let c = coupon(start, end, Some(0.02), Some(0.025));
    let prints: Vec<(Date, f64)> = c
        .observations
        .iter()
        .filter(|o| o.fixing_date < valuation())
        .map(|o| {
            (
                o.fixing_date,
                if o.fixing_date.day() % 2 == 0 {
                    0.022
                } else {
                    0.03
                },
            )
        })
        .collect();
    let in_range: u32 = c
        .observations
        .iter()
        .filter(|o| o.fixing_date < valuation() && o.fixing_date.day() % 2 == 0)
        .map(|o| o.days)
        .sum();
    let total: u32 = c.observations.iter().map(|o| o.days).sum();
    // No vol: the remaining days' forwards (about 3%) are out of range.
    let got = rate(&AnyCoupon::RangeAccrual(c), &market(1e-9, &prints));
    let want = 0.05 * f64::from(in_range) / f64::from(total);
    assert!((got - want).abs() < 1e-12, "{got} vs {want}");
}

#[test]
fn a_leg_of_range_accruals_declares_cap_vols_and_malformed_ranges_are_refused() {
    let leg = Leg::new(
        vec![AnyCoupon::RangeAccrual(coupon(
            d(2026, 4, 1),
            d(2026, 7, 1),
            Some(0.02),
            None,
        ))],
        Direction::Receive,
    );
    assert_eq!(leg.option_currency(), Some(eur()));
    let refused = |lower, upper, gap| {
        RangeAccrualCoupon::on_index(
            &index(),
            d(2026, 4, 1),
            d(2026, 7, 1),
            d(2026, 7, 1),
            1.0,
            0.05,
            DayCountFraction::Act360,
            eur(),
            lower,
            upper,
            gap,
        )
        .unwrap_err()
    };
    assert_eq!(refused(None, None, 1e-4), PayoffError::EmptyRange);
    assert_eq!(
        refused(Some(0.04), Some(0.03), 1e-4),
        PayoffError::InvertedRange {
            lower: 0.04,
            upper: 0.03
        }
    );
    assert_eq!(
        refused(Some(0.02), None, 0.0),
        PayoffError::NonPositiveGap(0.0)
    );
}

#[test]
fn stochastic_ratchet_limits_and_early_termination() {
    use helixrs::{CallableBy, Gaussian2};
    let dates = [d(2027, 1, 4), d(2028, 1, 4), d(2029, 1, 4)];
    let model = Gaussian2::new(0.03, 0.2, 0., 0., 0.).expect("deterministic");
    let c = curve(0.0);
    let view = c.view::<f64>();
    let price = |fee, owner| {
        model
            .ratchet_swap(
                &view,
                &dates,
                &[(1., 1000., 0.01, None), (1., 800., 0.01, fee)],
                (0.04, 0.005, 0.01),
                owner,
                128,
                11,
            )
            .expect("price")
    };
    let (pv, se) = price(None, CallableBy::Holder);
    assert!((pv - 28.).abs() < 1e-9 && se < 1e-10);
    assert!((price(Some(11.), CallableBy::Holder).0 - 31.).abs() < 1e-9);
    assert!((price(Some(-1.), CallableBy::Counterparty).0 - 19.).abs() < 1e-9);
    assert!(Gaussian2::new(0., 0., 0., 0., 1.1).is_err());
}
