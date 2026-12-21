//! Multi-reset coupons, verified.
//!
//! A coupon that resets several times and pays once combines its resets under
//! one of the ISDA 2006 compounding methods (§6.3, Supplement 16) or by
//! averaging. The formulas are checked by hand on known fixings; a single
//! reset is an IBOR coupon under every method; each reset follows the one
//! fixing rule; and a leg of them books as the floating side of a swap.

use crate::common::{d, eur};
use std::sync::Arc;

use helixrs::cashflows::coupons::FixingWindow;
use helixrs::cashflows::legs::{
    LegTerms, NoCurve, PaymentRule, StubRule, fixed_rate_leg, multi_reset_leg,
};
use helixrs::qad::FirstOrderForward;
use helixrs::statics::calendars::center;
use helixrs::statics::indices::registry;
use helixrs::{
    AnyCoupon, AnyInstrument, CollateralSpec, Curve, DayCountFraction, Direction, FixingStore,
    IborCoupon, MarketContext, MultiResetCoupon, Period, PeriodUnit, PiecewiseDiscount, Priceable,
    PricingRiskFactors, Reset, ResetCompounding, Schedule, StubPeriodType, swap_from_legs,
};
use helixrs::{AnyIndex, IborIndex};
use jiff::civil::Date;

const INDEX: &str = "EUR-EURIBOR-3M";
const METHODS: [ResetCompounding; 4] = [
    ResetCompounding::Straight,
    ResetCompounding::Flat,
    ResetCompounding::SpreadExclusive,
    ResetCompounding::Averaged,
];

fn euribor() -> IborIndex {
    let Some(AnyIndex::Ibor(index)) = registry::lookup(INDEX) else {
        panic!("{INDEX} is a registered term index")
    };
    index
}

fn asof() -> Date {
    d(2026, 3, 2)
}

fn curve() -> Curve {
    let pillars: Vec<(Date, f64)> = [
        (90_i32, 0.022_f64),
        (365, 0.024),
        (1825, 0.027),
        (3650, 0.029),
    ]
    .iter()
    .map(|(days, z)| {
        let t = f64::from(*days) / 365.0;
        (
            asof() + jiff::Span::new().days(i64::from(*days)),
            (-z * t).exp(),
        )
    })
    .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(asof(), &pillars).expect("ordered"))
}

/// A coupon of two half-year resets fixed in the past at `r1` and `r2`.
fn two_fixed(method: ResetCompounding, spread: f64) -> (MultiResetCoupon, FixingStore) {
    let reset = |start: Date, end: Date, fixing: Date| Reset {
        accrual_start: start,
        accrual_end: end,
        tau: 0.5,
        fixing_date: fixing,
        window: FixingWindow {
            start,
            end,
            tau: 0.5,
        },
    };
    let coupon = MultiResetCoupon {
        accrual_start: d(2025, 1, 1),
        accrual_end: d(2026, 1, 1),
        payment_date: d(2026, 1, 1),
        payment_ordinal: helixrs::dates::ordinal(d(2026, 1, 1)),
        notional: 1.0,
        gearing: 1.0,
        spread,
        index: INDEX.into(),
        day_count: DayCountFraction::Thirty360,
        accrual: 1.0,
        currency: eur(),
        resets: vec![
            reset(d(2025, 1, 1), d(2025, 7, 1), d(2024, 12, 30)),
            reset(d(2025, 7, 1), d(2026, 1, 1), d(2025, 6, 27)),
        ],
        method,
        stub: None,
    };
    let store = FixingStore::from_observations(&[
        (INDEX, d(2024, 12, 30), 0.04),
        (INDEX, d(2025, 6, 27), 0.05),
    ])
    .expect("well formed");
    (coupon, store)
}

fn amount(coupon: &MultiResetCoupon, store: &FixingStore) -> f64 {
    let rate: f64 = coupon.rate(None, &store.view(), asof()).expect("all fixed");
    rate * coupon.notional * coupon.accrual
}

// --- the formulas -----------------------------------------------------------------

#[test]
fn the_isda_methods_match_their_hand_computed_amounts() {
    // 4% and 5% over two half years, spread 1%, notional 1.
    let expected = [
        (ResetCompounding::Straight, 1.025 * 1.03 - 1.0),
        (ResetCompounding::Flat, 0.025 + (0.03 + 0.025 * 0.05 * 0.5)),
        (ResetCompounding::SpreadExclusive, 1.02 * 1.025 - 1.0 + 0.01),
        (ResetCompounding::Averaged, 0.02 + 0.025 + 0.01),
    ];
    for (method, want) in expected {
        let (coupon, store) = two_fixed(method, 0.01);
        let got = amount(&coupon, &store);
        assert!((got - want).abs() < 1e-15, "{method:?}: {got} vs {want}");
    }
    let (flat, store) = two_fixed(ResetCompounding::Flat, 0.01);
    assert!((amount(&flat, &store) - 0.055_625).abs() < 1e-15);
}

#[test]
fn the_methods_order_as_isda_intends_and_meet_without_a_spread() {
    let amounts: Vec<f64> = METHODS
        .iter()
        .map(|m| {
            let (c, s) = two_fixed(*m, 0.01);
            amount(&c, &s)
        })
        .collect();
    assert!(amounts[0] >= amounts[1] && amounts[1] >= amounts[2] && amounts[2] > amounts[3]);

    let bare: Vec<f64> = METHODS[..3]
        .iter()
        .map(|m| {
            let (c, s) = two_fixed(*m, 0.0);
            amount(&c, &s)
        })
        .collect();
    assert!((bare[0] - bare[1]).abs() < 1e-15 && (bare[1] - bare[2]).abs() < 1e-15);
}

#[test]
fn one_reset_is_an_ibor_coupon_under_every_method() {
    let index = euribor();
    let (start, end) = (d(2026, 6, 15), d(2026, 9, 15));
    let storage = curve();
    let fwd = storage.view::<f64>();
    let fixings = FixingStore::new();
    for method in METHODS {
        let multi = MultiResetCoupon::on_index(
            &index,
            start,
            end,
            end,
            1_000_000.0,
            DayCountFraction::Act360,
            eur(),
            Period::new(3, PeriodUnit::Month),
            1.0,
            0.002,
            method,
            &StubRule::IndexTenor,
        )
        .expect("no stub to refuse");
        assert_eq!(
            multi.resets.len(),
            1,
            "a 3M reset over a 3M period is one reset"
        );
        let window = multi.resets[0].window;
        let ibor = AnyCoupon::Ibor(IborCoupon {
            accrual_start: start,
            accrual_end: end,
            payment_date: end,
            notional: 1_000_000.0,
            gearing: 1.0,
            spread: 0.002,
            index: INDEX.into(),
            fixing_date: Some(index.fixing_date(start)),
            day_count: DayCountFraction::Act360,
            accrual: DayCountFraction::Act360.year_fraction(start, end),
            accrual_start_ordinal: helixrs::dates::ordinal(start),
            accrual_end_ordinal: helixrs::dates::ordinal(end),
            payment_ordinal: helixrs::dates::ordinal(end),
            currency: eur(),
            fixing_window: Some(window),
            interpolation: None,
            payoff: None,
        });
        let a: f64 = AnyCoupon::MultiReset(multi)
            .rate(Some(&fwd), &fixings.view(), asof())
            .expect("projects");
        let b: f64 = ibor
            .rate(Some(&fwd), &fixings.view(), asof())
            .expect("projects");
        assert!(((a - b) / b).abs() < 1e-12, "{method:?}: {a} vs {b}");
    }
}

// --- resets and fixings -------------------------------------------------------------

#[test]
fn a_part_fixed_coupon_reads_its_past_reset_and_reports_it() {
    let index = euribor();
    let coupon = MultiResetCoupon::on_index(
        &index,
        d(2026, 1, 15),
        d(2026, 7, 15),
        d(2026, 7, 15),
        1_000_000.0,
        DayCountFraction::Act360,
        eur(),
        Period::new(3, PeriodUnit::Month),
        1.0,
        0.0,
        ResetCompounding::Straight,
        &StubRule::IndexTenor,
    )
    .expect("no stub to refuse");
    assert_eq!(coupon.resets.len(), 2);
    let past = coupon.resets[0].fixing_date;
    assert!(past < asof() && coupon.resets[1].fixing_date > asof());

    let storage = curve();
    let fwd = storage.view::<f64>();
    let low = FixingStore::from_observations(&[(INDEX, past, 0.01)]).expect("well formed");
    let high = FixingStore::from_observations(&[(INDEX, past, 0.03)]).expect("well formed");
    let any = AnyCoupon::MultiReset(coupon.clone());
    let r_low: f64 = any.rate(Some(&fwd), &low.view(), asof()).expect("prices");
    let r_high: f64 = any.rate(Some(&fwd), &high.view(), asof()).expect("prices");
    assert!(r_high > r_low, "the realised reset is read");
    assert!(
        any.rate::<f64>(Some(&fwd), &FixingStore::new().view(), asof())
            .is_err()
    );

    // The fixings a valuation reads: that one reset, under the index key.
    let leg = helixrs::Leg::new(vec![any], Direction::Receive);
    let swap = swap_from_legs(
        fixed_leg(Direction::Pay, d(2026, 1, 15), d(2026, 7, 15)),
        leg,
        CollateralSpec::Currency(eur()),
    )
    .expect("a swap");
    assert_eq!(swap.fixings_needed(asof()), vec![(INDEX.to_owned(), past)]);
}

fn semiannual(start: Date, end: Date) -> Schedule {
    Schedule::builder(
        start,
        end,
        Period::new(6, PeriodUnit::Month),
        center("EUTA").as_ref(),
    )
    .with_stub(StubPeriodType::ShortFinal)
    .build()
    .expect("a schedule")
}

fn terms(direction: Direction) -> LegTerms {
    LegTerms {
        notional: 10_000_000.0,
        day_count: DayCountFraction::Act360,
        currency: eur(),
        direction,
        payment: PaymentRule::none(),
    }
}

fn fixed_leg(direction: Direction, start: Date, end: Date) -> helixrs::Leg {
    fixed_rate_leg(&semiannual(start, end), &terms(direction), 0.025)
}

// --- a swap -----------------------------------------------------------------------------

#[test]
fn a_leg_of_them_books_as_a_swap_and_its_par_rate_zeroes_it() {
    let (start, end) = (d(2026, 4, 15), d(2031, 4, 15));
    let floating = multi_reset_leg(
        &semiannual(start, end),
        &terms(Direction::Receive),
        &euribor(),
        Period::new(3, PeriodUnit::Month),
        1.0,
        0.0,
        ResetCompounding::Straight,
        &StubRule::IndexTenor,
    )
    .expect("no stub to refuse");
    let fixed = fixed_leg(Direction::Pay, start, end);
    let swap = swap_from_legs(
        fixed.clone(),
        floating.clone(),
        CollateralSpec::Currency(eur()),
    )
    .expect("a swap");
    assert!(matches!(swap, AnyInstrument::Vanilla(_)));

    let c = Arc::new(curve());
    let m = MarketContext::new(asof())
        .with_discount(CollateralSpec::Currency(eur()), c.clone())
        .with_projection(INDEX, c);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves");
    // The view answers each floating coupon's curve by the index it names.
    let legs = fixed
        .npv(&resolved.disc, &NoCurve, &resolved.fixings)
        .expect("prices")
        + floating
            .npv(&resolved.disc, &resolved, &resolved.fixings)
            .expect("prices");
    assert_eq!(Priceable::npv(&swap, &resolved).expect("prices"), legs);

    let par = Priceable::par_rate(&swap, &resolved).expect("par");
    let at_par = swap_from_legs(
        fixed_rate_leg(&semiannual(start, end), &terms(Direction::Pay), par),
        floating,
        CollateralSpec::Currency(eur()),
    )
    .expect("a swap");
    assert!(Priceable::npv(&at_par, &resolved).expect("prices").abs() < 1e-6);

    // Forward mode reproduces the passive value.
    let forward_value_lift = m.lift::<FirstOrderForward<f64>>();
    let forward_value_view = m.view(&forward_value_lift).expect("layout");
    let forward_value_resolved = forward_value_view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves");
    let forward_value: FirstOrderForward<f64> =
        Priceable::npv(&swap, &forward_value_resolved).expect("prices");
    assert!((forward_value.value() - legs).abs() < 1e-9 * legs.abs().max(1.0));
}

/// The builder's `resetting_every` is the template's `float_reset`: a
/// semiannual EURIBOR-6M swap resetting every three months pays one coupon a
/// half-year, each compounding two resets.
#[test]
fn a_drafted_swap_resets_as_often_as_it_is_told() {
    let built = helixrs::swap_builder_on_index(d(2026, 1, 15), d(2028, 1, 15), "EUR-EURIBOR-6M")
        .expect("registered")
        .with_notional(1_000_000.0)
        .with_fixed_rate(0.025)
        .with_reset_tenor(Period::new(3, PeriodUnit::Month))
        .build()
        .expect("well specified");
    let resets: Vec<usize> = built
        .legs()
        .expect("a swap has legs")
        .iter()
        .flat_map(|leg| leg.coupons().iter())
        .filter_map(|c| match c {
            AnyCoupon::MultiReset(m) => Some(m.resets.len()),
            _ => None,
        })
        .collect();
    assert_eq!(resets, vec![2; 4], "{resets:?}");
}

#[test]
fn the_reset_rates_are_the_ones_the_coupon_compounds() {
    // 4% and 5% fixed, geared by 2 and spread 1%: the parts come back before
    // gearing and spread, and recombine to the coupon's own rate.
    for method in METHODS {
        let (mut coupon, store) = two_fixed(method, 0.01);
        coupon.gearing = 2.0;
        let rates: Vec<f64> = coupon
            .reset_rates_with(&NoCurve, &store.view(), asof())
            .expect("all fixed");
        assert_eq!(rates, vec![0.04, 0.05], "{method:?}");
        let whole: f64 = coupon
            .rate_with(&NoCurve, &store.view(), asof())
            .expect("all fixed");
        let (g, s) = (coupon.gearing, coupon.spread);
        let (a, b) = (rates[0] * g, rates[1] * g);
        let rebuilt = match method {
            ResetCompounding::Straight => {
                (1.0 + f64::midpoint(a, s)) * (1.0 + f64::midpoint(b, s)) - 1.0
            }
            ResetCompounding::SpreadExclusive => (1.0 + a * 0.5) * (1.0 + b * 0.5) - 1.0 + s,
            ResetCompounding::Flat => {
                let first = f64::midpoint(a, s);
                first + f64::midpoint(b, s) + first * b * 0.5
            }
            ResetCompounding::Averaged => f64::midpoint(a, b) + s,
        };
        assert!(
            (whole - rebuilt).abs() < 1e-15,
            "{method:?}: {whole} vs {rebuilt}"
        );
    }
}
