//! A curve answers by day ordinal exactly as it answers by date.
//!
//! The ordinal time measure is an integer difference
//! in the same day numbering the date subtraction uses, so it must be
//! bit-identical over a grid chosen to break that claim if it were wrong —
//! leap days on both sides, month ends, year boundaries, multi-decade spans.
//! Coupons store their ordinals at build; those must agree with their dates.

use crate::common::d;
use helixrs::instruments::credit::protection_kernel;
use helixrs::{
    AnyCoupon, CreditDefaultSwap, Currency, Curve, CurveError, Direction, PiecewiseDiscount,
    YieldCurve,
};
use helixrs::{DayCountFraction, FlatHazard, Period, PeriodUnit, Schedule, Survival};
use jiff::civil::Date;

use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg};

use helixrs::curves::binary::FxImplied;

use helixrs::statics::calendars::center;

/// The awkward dates: leap days and their neighbours, month ends, year
/// boundaries, and spans out to forty years.
fn grid() -> Vec<Date> {
    vec![
        d(2024, 2, 28),
        d(2024, 2, 29),
        d(2024, 3, 1),
        d(2023, 2, 28),
        d(2023, 3, 1),
        d(2026, 1, 31),
        d(2026, 2, 28),
        d(2026, 4, 30),
        d(2026, 12, 31),
        d(2027, 1, 1),
        d(2025, 12, 31),
        d(2028, 2, 29),
        d(2026, 5, 20),
        d(2031, 6, 1),
        d(2046, 8, 15),
        d(2066, 5, 20),
    ]
}

fn piecewise(reference: Date) -> Curve {
    // Pillars by day count rather than by calendar year, so a leap-day
    // reference does not ask for a February 29th that does not exist.
    let pillars: Vec<(Date, f64)> = [1, 3, 5, 10, 20, 45]
        .into_iter()
        .map(|years| {
            let date = reference + jiff::Span::new().days(i64::from(years) * 365 + 7);
            let t = f64::from(years);
            (date, (-0.03 * t - 0.0005 * t * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(reference, &pillars).expect("flat"))
}

#[test]
fn the_ordinal_measure_equals_the_date_measure_bit_for_bit() {
    for reference in grid() {
        let storage = piecewise(reference);
        let view = storage.view::<f64>();
        for query in grid() {
            let by_date = view.discount(query);
            let by_ordinal = view.discount_at_ordinal(helixrs::dates::ordinal(query));
            match (by_date, by_ordinal) {
                (Ok(a), Ok(b)) => assert_eq!(
                    a.to_bits(),
                    b.to_bits(),
                    "{reference}..{query}: by date {a} vs by ordinal {b}"
                ),
                (
                    Err(CurveError::BeforeReference { .. }),
                    Err(CurveError::BeforeReference { .. }),
                ) => {
                    assert!(
                        query < reference,
                        "a pre-reference report on a forward query"
                    );
                }
                (a, b) => panic!("{reference}..{query}: {a:?} vs {b:?} disagree in kind"),
            }
            let log_date = view.log_discount(query);
            let log_ordinal = view.log_discount_at_ordinal(helixrs::dates::ordinal(query));
            if let (Ok(a), Ok(b)) = (log_date, log_ordinal) {
                assert_eq!(a.to_bits(), b.to_bits());
            }
        }
    }
}

#[test]
fn a_composite_composes_ordinal_queries_as_it_composes_dates() {
    let reference = d(2026, 1, 1);
    let implied = Curve::FxImplied(
        FxImplied::new(
            piecewise(reference),
            1.08,
            d(2026, 6, 15),
            &[(d(2027, 6, 15), 1.10), (d(2031, 1, 1), 1.15)],
        )
        .expect("well formed"),
    );
    let view = implied.view::<f64>();
    for query in grid().into_iter().filter(|q| *q >= d(2026, 6, 15)) {
        let a = view.discount(query).expect("in range");
        let b = view
            .discount_at_ordinal(helixrs::dates::ordinal(query))
            .expect("in range");
        assert_eq!(
            a.to_bits(),
            b.to_bits(),
            "FX-implied at {query}: {a} vs {b}"
        );
    }
}

#[test]
fn a_pre_reference_ordinal_is_the_same_typed_error() {
    let reference = d(2026, 1, 1);
    let storage = piecewise(reference);
    let view = storage.view::<f64>();
    let early = d(2025, 12, 31);
    let by_date = view.discount(early).expect_err("before the reference");
    let by_ordinal = view
        .discount_at_ordinal(helixrs::dates::ordinal(early))
        .expect_err("before the reference");
    assert_eq!(by_date, by_ordinal);
}

#[test]
fn stored_coupon_ordinals_agree_with_their_dates() {
    let sched = Schedule::builder(
        d(2026, 1, 1),
        d(2036, 1, 1),
        Period::new(3, PeriodUnit::Month),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule");
    let usd: Currency = "USD".parse().expect("a currency");
    let terms = |direction| LegTerms {
        notional: 1.0,
        day_count: DayCountFraction::Act360,
        currency: usd,
        direction,
        payment: PaymentRule::none(),
    };
    let legs = [
        fixed_rate_leg(&sched, &terms(Direction::Receive), 0.03),
        ibor_leg(&sched, &terms(Direction::Pay), "USD-SOFR", 1.0, 0.0),
    ];
    for leg in &legs {
        for c in leg.coupons() {
            assert_eq!(
                c.payment_ordinal(),
                helixrs::dates::ordinal(c.payment_date())
            );
            if let AnyCoupon::Ibor(ib) = c {
                assert_eq!(
                    ib.accrual_start_ordinal,
                    helixrs::dates::ordinal(ib.accrual_start)
                );
                assert_eq!(
                    ib.accrual_end_ordinal,
                    helixrs::dates::ordinal(ib.accrual_end)
                );
            }
        }
    }
}

// --- the credit side ---------------------------------------------------------------

use helixrs::curves::survival::{IsdaSurvival, SurvivalProbability};

fn isda(reference: Date, day_count: DayCountFraction) -> Survival {
    let segments: Vec<(Date, f64)> = [1, 3, 5, 10, 20, 45]
        .into_iter()
        .map(|years| {
            (
                reference + jiff::Span::new().days(i64::from(years) * 365 + 7),
                0.008 + 0.0015 * f64::from(years),
            )
        })
        .collect();
    Survival::Isda(IsdaSurvival::new(reference, &segments, day_count).expect("well formed"))
}

/// Under ACT/365F and ACT/360 the ordinal entry measures the open segment by
/// integer subtraction; under 30/360 it must fall back to the date path. All
/// three must be bit-identical to the date query at every grid pair.
#[test]
fn the_ordinal_survival_equals_the_date_survival_bit_for_bit() {
    for day_count in [
        DayCountFraction::Act365Fixed,
        DayCountFraction::Act360,
        DayCountFraction::Thirty360,
    ] {
        for reference in grid() {
            let storage = isda(reference, day_count);
            let view = storage.view::<f64>();
            for query in grid() {
                let by_date = view.survival_probability(query);
                let by_ordinal =
                    view.survival_probability_at_ordinal(helixrs::dates::ordinal(query));
                match (by_date, by_ordinal) {
                    (Ok(a), Ok(b)) => assert_eq!(
                        a.to_bits(),
                        b.to_bits(),
                        "{day_count:?} {reference}..{query}: by date {a} vs by ordinal {b}"
                    ),
                    (
                        Err(CurveError::BeforeReference { .. }),
                        Err(CurveError::BeforeReference { .. }),
                    ) => assert!(query < reference),
                    (a, b) => panic!("{day_count:?} {reference}..{query}: {a:?} vs {b:?}"),
                }
                if let (Ok(a), Ok(b)) = (
                    view.log_survival(query),
                    view.log_survival_at_ordinal(helixrs::dates::ordinal(query)),
                ) {
                    assert_eq!(a.to_bits(), b.to_bits());
                }
            }
        }
    }
}

#[test]
fn a_flat_hazard_answers_by_ordinal_identically() {
    for day_count in [
        DayCountFraction::Act365Fixed,
        DayCountFraction::Act360,
        DayCountFraction::Thirty360,
    ] {
        let reference = d(2026, 1, 1);
        let storage = Survival::FlatHazard(
            FlatHazard::new(reference, 0.0125, day_count).expect("well formed"),
        );
        let view = storage.view::<f64>();
        for query in grid().into_iter().filter(|q| *q >= reference) {
            let a = view.survival_probability(query).expect("in range");
            let b = view
                .survival_probability_at_ordinal(helixrs::dates::ordinal(query))
                .expect("in range");
            assert_eq!(
                a.to_bits(),
                b.to_bits(),
                "{day_count:?} at {query}: {a} vs {b}"
            );
        }
    }
}

/// The CDS walk by ordinal is the walk by date: the same union of dates, the
/// same factors, the same fused sums — computed here by date, compared with
/// the pricer's ordinal walk bit for bit.
#[test]
#[allow(clippy::too_many_lines)] // the walk is written out on purpose: it is the reference
fn the_cds_ordinal_walk_is_the_date_walk() {
    use helixrs::curves::survival::SurvivalProbability;

    use helixrs::qad::Real;
    use helixrs::{CollateralSpec, MarketContext, Priceable, PricingRiskFactors};
    use std::sync::Arc;

    let reference = d(2026, 1, 1);
    let sched = Schedule::builder(
        reference,
        d(2031, 1, 1),
        Period::new(3, PeriodUnit::Month),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule");
    let usd: Currency = "USD".parse().expect("a currency");
    let terms = LegTerms {
        notional: 10_000_000.0,
        day_count: DayCountFraction::Act360,
        currency: usd,
        direction: Direction::Pay,
        payment: PaymentRule::none(),
    };
    let cds = CreditDefaultSwap {
        premium: fixed_rate_leg(&sched, &terms, 0.01),
        notional: 10_000_000.0,
        effective: sched.dates[0],
        protection_grid: sched.dates.clone(),
        fixed_recovery: Some(0.40),
        // Accrual on default reads by date on both paths; the ordinal walk
        // this test is about is the premium leg's, so the trade carries none.
        accrual_on_default: helixrs::instruments::credit::AccrualOnDefault::None,
        upfront: 0.0,
        cash_settlement: None,
        credit: "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        currency: usd,
        collateral: CollateralSpec::Currency(usd),
    };
    let market = MarketContext::new(reference)
        .with_discount(
            CollateralSpec::Currency(usd),
            Arc::new(piecewise(reference)),
        )
        .with_credit_curve(
            "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
            Arc::new(isda(reference, DayCountFraction::Act365Fixed)),
            Some(0.40),
        );
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&cds.risk_factors().expect("declares"))
        .expect("resolves");
    let credit = resolved.credit.as_ref().expect("credit");

    // The date walk, written out as the ISDA standard model reads it:
    // premium over the coupons paying after the effective protection start,
    // each survival-weighted to the day before it pays; protection over the
    // model's grid; every factor read by date.
    let day = jiff::Span::new().days(1);
    let effective = cds.protection_observed_from(reference) + day;
    let (mut accruals, mut p_dfs, mut p_s) = (vec![], vec![], vec![]);
    for c in cds.premium.coupons() {
        if c.payment_date() <= effective {
            continue;
        }
        let accrual = c.notional() * c.year_fraction();
        accruals.push(accrual);
        p_dfs.push(resolved.disc.discount(c.payment_date()).expect("in range"));
        p_s.push(
            credit
                .survival_probability(c.payment_date() - day)
                .expect("in range"),
        );
    }
    let annuity = <f64 as Real>::weighted_inner_product(&accruals, &p_dfs, &p_s);
    // The pricer scales the unit-coupon annuity by the rate, so the premium
    // is that product — the same operations in the same order.
    let premium = annuity * 0.01;
    // The protection integral on the model's grid — every node of both
    // curves — interval by interval through the published kernel: the same
    // terms the pricer sums, read by date.
    let mut nodes = credit.storage().pillar_dates().to_vec();
    nodes.extend(resolved.disc.storage().node_dates());
    nodes.sort_unstable();
    nodes.dedup();
    let grid = cds.integration_grid(reference, &nodes);
    let mut p_terms = vec![];
    for w in grid.windows(2) {
        let (a, b) = (w[0], w[1]);
        let delta = DayCountFraction::Act365Fixed.year_fraction(a, b);
        if delta <= 0.0 {
            continue;
        }
        let df_a: f64 = resolved.disc.discount(a).expect("in range");
        let df_b: f64 = resolved.disc.discount(b).expect("in range");
        let ls_a: f64 = credit.log_survival(a).expect("in range");
        let ls_b: f64 = credit.log_survival(b).expect("in range");
        let h = (ls_a - ls_b) / delta;
        let r = (df_a.ln() - df_b.ln()) / delta;
        let s_a = ls_a.exp();
        p_terms.push(protection_kernel(h, df_a, s_a, r, delta));
    }
    let protection = <f64 as Real>::weighted_accumulate(
        &vec![10_000_000.0 * (1.0 - 0.40); p_terms.len()],
        &p_terms,
    );
    let risky_annuity = annuity;
    let by_date = -premium + protection;

    let by_ordinal: f64 = cds.npv(&resolved).expect("prices");
    assert_eq!(
        by_ordinal.to_bits(),
        by_date.to_bits(),
        "{by_ordinal} vs {by_date}"
    );
    let par: f64 = cds.par_rate(&resolved).expect("prices");
    assert_eq!(par.to_bits(), (protection / risky_annuity).to_bits());
}

#[test]
fn flat_ordinal_discount_and_log_match_dates_for_each_compounding() {
    use helixrs::curves::flat::FlatForward;
    use helixrs::statics::conventions::{Compounding, Frequency, RateConvention};

    let reference = d(2024, 2, 28);
    for dc in [
        DayCountFraction::Act360,
        DayCountFraction::Act365Fixed,
        DayCountFraction::ThirtyE360,
        DayCountFraction::ActActIsda,
    ] {
        for mode in [
            Compounding::Simple,
            Compounding::Continuous,
            Compounding::Compounded,
        ] {
            let convention = RateConvention::new(dc, mode, Frequency::Annual);
            let curve =
                Curve::Flat(FlatForward::new(reference, 0.037, convention).expect("finite rate"));
            let view = curve.view::<f64>();
            for day in grid().into_iter().map(helixrs::dates::ordinal).chain([
                i32::MIN,
                i32::MAX,
                helixrs::dates::ordinal(Date::MAX),
            ]) {
                let date = helixrs::dates::from_ordinal(day).unwrap_or(Date::MIN);
                assert_eq!(
                    view.discount_at_ordinal(day).map(f64::to_bits),
                    view.discount(date).map(f64::to_bits)
                );
                assert_eq!(
                    view.log_discount_at_ordinal(day).map(f64::to_bits),
                    view.log_discount(date).map(f64::to_bits)
                );
            }
        }
    }
}

#[test]
fn indexed_coupon_uses_the_fixing_window_even_when_only_one_boundary_rolls() {
    use helixrs::cashflows::coupons::{FixingWindow, IborCoupon};
    use helixrs::marketdata::fixings::FixingStore;
    use helixrs::statics::indices::{AnyIndex, registry};

    let Some(AnyIndex::Ibor(index)) = registry::lookup("EUR-EURIBOR-6M") else {
        panic!("missing EURIBOR index")
    };
    let reference = d(2024, 1, 2);
    let start = d(2024, 2, 29);
    let end = d(2024, 8, 29);
    let curve = Curve::flat(reference, 0.04, DayCountFraction::Act360).expect("flat curve");
    let view = curve.view::<f64>();
    let fixings = FixingStore::new();
    for dc in [
        DayCountFraction::Act360,
        DayCountFraction::Act365Fixed,
        DayCountFraction::Thirty360,
    ] {
        for pay in [end, d(2024, 9, 2)] {
            let mut coupon = IborCoupon::on_index(
                &index,
                start,
                end,
                pay,
                1.0,
                dc,
                "EUR".parse().expect("currency"),
                1.0,
                0.0,
            );
            assert_eq!(
                coupon.accrual.to_bits(),
                dc.year_fraction(start, end).to_bits()
            );
            assert_eq!(coupon.payment_ordinal, helixrs::dates::ordinal(pay));
            for (s, e) in [(start, end), (d(2024, 3, 1), end), (start, d(2024, 8, 30))] {
                let tau = DayCountFraction::Act360.year_fraction(s, e);
                coupon.fixing_window = Some(FixingWindow {
                    start: s,
                    end: e,
                    tau,
                });
                let rate = AnyCoupon::Ibor(coupon.clone())
                    .rate(Some(&view), &fixings.view(), reference)
                    .expect("forecast");
                let expected =
                    (view.discount(s).expect("start") / view.discount(e).expect("end") - 1.0) / tau;
                assert_eq!(rate.to_bits(), expected.to_bits());
            }
        }
    }
}
