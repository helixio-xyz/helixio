//! A multi-reset coupon's short final sub-period
//! follows a stated stub rule.
//!
//! A coupon from Tuesday 6 January 2026 to Monday 8 June 2026 (6 June is a
//! Saturday) resets every 3M on EURIBOR 3M. Its first sub-period runs to 7
//! April (6 April is Easter Monday) and is regular; the second is capped at
//! 8 June — 62 days, where the index's own window from 7 April runs to 7 July
//! (91 days). That final reset reads 3M EURIBOR over its full window
//! (`IndexTenor`), the forward over its own
//! 62 days (`OwnAccrual`), or the ISDA 2006 §8.3 blend of 1M (to 7 May, 30
//! days) and 3M, `(62 − 30) / (91 − 30)` of the step (`Interpolated`).

use crate::common::{d, eur, valuation};
use std::sync::Arc;

use crate::common::Projections;
use helixrs::cashflows::coupons::FixingWindow;
use helixrs::cashflows::legs::{
    LegTerms, PaymentRule, StubInterpolationError, StubRule, fixed_rate_leg, multi_reset_leg,
};
use helixrs::qad::{SecondOrderForward, Tape};
use helixrs::statics::indices::registry as index_registry;
use helixrs::{
    AnyCoupon, AnyIndex, AnyInstrument, CollateralSpec, Curve, CurveId, DayCountFraction,
    Direction, FixingStore, IborIndex, MarketContext, MarketInputId, MultiResetCoupon, Period,
    PeriodUnit, PiecewiseDiscount, Priceable, PricingRiskFactors, ResetCompounding, Schedule,
    YieldCurve, risk_with, swap_from_legs,
};
use jiff::civil::Date;

const THREE: &str = "EUR-EURIBOR-3M";
const ONE: &str = "EUR-EURIBOR-1M";
const SPREAD: f64 = 0.0025;
const METHODS: [ResetCompounding; 4] = [
    ResetCompounding::Straight,
    ResetCompounding::Flat,
    ResetCompounding::SpreadExclusive,
    ResetCompounding::Averaged,
];

fn index(code: &str) -> IborIndex {
    let Some(AnyIndex::Ibor(index)) = index_registry::lookup(code) else {
        panic!("{code} is a registered term index")
    };
    index
}
fn flat(zero: f64) -> PiecewiseDiscount {
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 2), d(2033, 1, 2)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-zero * t).exp())
        })
        .collect();
    PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("a curve")
}
fn one_three() -> StubRule {
    StubRule::Interpolated {
        shorter: index(ONE),
        longer: index(THREE),
    }
}
fn coupon(
    end: Date,
    method: ResetCompounding,
    rule: &StubRule,
) -> Result<MultiResetCoupon, StubInterpolationError> {
    MultiResetCoupon::on_index(
        &index(THREE),
        d(2026, 1, 6),
        end,
        end,
        1_000_000.0,
        DayCountFraction::Act360,
        eur(),
        Period::new(3, PeriodUnit::Month),
        1.0,
        SPREAD,
        method,
        rule,
    )
}
fn five_months(rule: &StubRule) -> MultiResetCoupon {
    coupon(d(2026, 6, 8), ResetCompounding::Straight, rule).expect("bracketed")
}

// --- the rule --------------------------------------------------------------------

#[test]
fn a_regular_period_is_the_same_coupon_under_every_rule() {
    for method in METHODS {
        let base = coupon(d(2026, 7, 6), method, &StubRule::IndexTenor).expect("regular");
        assert_eq!(base.resets.len(), 2);
        assert!(base.stub.is_none());
        for rule in [StubRule::OwnAccrual, one_three()] {
            assert_eq!(coupon(d(2026, 7, 6), method, &rule).expect("regular"), base);
        }
    }
}

#[test]
fn index_tenor_reads_the_full_window_as_the_coupon_always_did() {
    let c = five_months(&StubRule::IndexTenor);
    assert_eq!(c.resets.len(), 2);
    let last = c.resets[1];
    assert_eq!(
        (last.accrual_start, last.accrual_end),
        (d(2026, 4, 7), d(2026, 6, 8))
    );
    assert_eq!(
        last.window,
        FixingWindow {
            start: d(2026, 4, 7),
            end: d(2026, 7, 7),
            tau: DayCountFraction::Act360.year_fraction(d(2026, 4, 7), d(2026, 7, 7)),
        }
    );
    assert!(c.stub.is_none());
}

/// The coupon's rate from its two resets' index rates, straight compounded.
fn straight(c: &MultiResetCoupon, r1: f64, r2: f64) -> f64 {
    let (t1, t2) = (c.resets[0].tau, c.resets[1].tau);
    ((1.0 + (r1 + SPREAD) * t1) * (1.0 + (r2 + SPREAD) * t2) - 1.0) / (t1 + t2)
}

#[test]
fn a_short_final_sub_period_reads_the_index_three_ways() {
    let (one, three) = (flat(0.019), flat(0.021));
    let (v1, v3) = (one.view::<f64>(), three.view::<f64>());
    let curves = Projections::of(ONE, &v1).and(THREE, &v3);
    let store = FixingStore::new();
    let rate = |c: &MultiResetCoupon| -> f64 {
        AnyCoupon::MultiReset(c.clone())
            .rate_with(&curves, &store.view(), valuation())
            .expect("prices")
    };
    let first: f64 = index(THREE).forecast(&v3, d(2026, 1, 6)).expect("3M");
    let three_from = |from: Date| -> f64 { index(THREE).forecast(&v3, from).expect("3M") };

    // Index tenor: 3M EURIBOR's own forecast from 7 April.
    let tenor = five_months(&StubRule::IndexTenor);
    let want = straight(&tenor, first, three_from(d(2026, 4, 7)));
    assert!(
        (rate(&tenor) - want).abs() < 1e-15,
        "{} vs {want}",
        rate(&tenor)
    );

    // Own accrual: the forward over the 62 days themselves.
    let own = five_months(&StubRule::OwnAccrual);
    assert_eq!(
        own.resets[0], tenor.resets[0],
        "the first reset is untouched"
    );
    let tau = DayCountFraction::Act360.year_fraction(d(2026, 4, 7), d(2026, 6, 8));
    let forward: f64 =
        (v3.discount(d(2026, 4, 7)).expect("df") / v3.discount(d(2026, 6, 8)).expect("df") - 1.0)
            / tau;
    let want = straight(&own, first, forward);
    assert!(
        (rate(&own) - want).abs() < 1e-15,
        "{} vs {want}",
        rate(&own)
    );

    // Interpolated: §8.3 between 1M (to 7 May) and 3M (to 7 July).
    let blend = five_months(&one_three());
    assert_eq!(blend.resets[0], tenor.resets[0]);
    let stub = blend.stub.as_ref().expect("an interpolated final reset");
    assert_eq!(stub.shorter.window.end, d(2026, 5, 7));
    assert_eq!(stub.longer.window.end, d(2026, 7, 7));
    assert!((stub.weight - 32.0 / 61.0).abs() < 1e-15, "{}", stub.weight);
    let r1: f64 = index(ONE).forecast(&v1, d(2026, 4, 7)).expect("1M");
    let r3 = three_from(d(2026, 4, 7));
    let want = straight(&blend, first, r1 + (r3 - r1) * 32.0 / 61.0);
    assert!(
        (rate(&blend) - want).abs() < 1e-15,
        "{} vs {want}",
        rate(&blend)
    );

    // The three readings differ: the rule is not decoration.
    assert!(rate(&tenor) != rate(&own) && rate(&own) != rate(&blend));
}

#[test]
fn the_blend_is_geared_before_the_method_adds_the_spread() {
    let (one, three) = (flat(0.019), flat(0.021));
    let (v1, v3) = (one.view::<f64>(), three.view::<f64>());
    let curves = Projections::of(ONE, &v1).and(THREE, &v3);
    let store = FixingStore::new();
    let mut c = five_months(&one_three());
    c.gearing = 2.0;
    c.method = ResetCompounding::Averaged;
    let got: f64 = AnyCoupon::MultiReset(c.clone())
        .rate_with(&curves, &store.view(), valuation())
        .expect("prices");
    let r1: f64 = index(ONE).forecast(&v1, d(2026, 4, 7)).expect("1M");
    let r3: f64 = index(THREE).forecast(&v3, d(2026, 4, 7)).expect("3M");
    let first: f64 = index(THREE).forecast(&v3, d(2026, 1, 6)).expect("3M");
    let blend = r1 + (r3 - r1) * 32.0 / 61.0;
    let (t1, t2) = (c.resets[0].tau, c.resets[1].tau);
    let want = (2.0 * first * t1 + 2.0 * blend * t2) / (t1 + t2) + SPREAD;
    assert!((got - want).abs() < 1e-15, "{got} vs {want}");
}

#[test]
fn a_published_tenor_is_read_and_the_other_projected() {
    let three = flat(0.021);
    let v3 = three.view::<f64>();
    let one = flat(0.019);
    let v1 = one.view::<f64>();
    let curves = Projections::of(ONE, &v1).and(THREE, &v3);
    let c = five_months(&one_three());
    let fixing = c.resets[1].fixing_date;
    let as_of = fixing;
    let store = FixingStore::from_observations(&[
        (THREE, c.resets[0].fixing_date, 0.02),
        (ONE, fixing, 0.015),
    ])
    .expect("well formed");
    let got: f64 = AnyCoupon::MultiReset(c.clone())
        .rate_with(&curves, &store.view(), as_of)
        .expect("prices");
    let r3: f64 = index(THREE).forecast(&v3, d(2026, 4, 7)).expect("3M");
    let want = straight(&c, 0.02, 0.015 + (r3 - 0.015) * 32.0 / 61.0);
    assert!((got - want).abs() < 1e-15, "{got} vs {want}");
}

#[test]
fn the_rule_refuses_what_it_cannot_interpolate() {
    // A 14-day final sub-period is shorter than 1M: §8.3 does not extrapolate.
    let err = coupon(d(2026, 4, 21), ResetCompounding::Straight, &one_three())
        .expect_err("not bracketed");
    assert!(
        matches!(err, StubInterpolationError::NotBracketed { .. }),
        "{err}"
    );
    let reversed = StubRule::Interpolated {
        shorter: index(THREE),
        longer: index(ONE),
    };
    assert!(matches!(
        coupon(d(2026, 6, 8), ResetCompounding::Straight, &reversed),
        Err(StubInterpolationError::TenorsOutOfOrder { .. })
    ));
    // Nothing interpolated, nothing to refuse.
    assert!(
        coupon(
            d(2026, 4, 21),
            ResetCompounding::Straight,
            &StubRule::OwnAccrual
        )
        .is_ok()
    );
}

#[test]
fn one_curve_cannot_price_two_tenors() {
    let three = flat(0.021);
    let v3 = three.view::<f64>();
    let store = FixingStore::new();
    let err = AnyCoupon::MultiReset(five_months(&one_three()))
        .rate::<f64>(Some(&v3), &store.view(), valuation())
        .expect_err("two tenors on one curve");
    let text = err.to_string();
    assert!(text.contains(ONE) && text.contains(THREE), "{text}");
}

#[test]
fn a_stub_rule_is_named_and_parsed() {
    for rule in [StubRule::OwnAccrual, StubRule::IndexTenor] {
        let name = rule.to_string();
        let back: StubRule = name.parse().expect("a named rule");
        assert_eq!(back.to_string(), name);
    }
    assert_eq!(StubRule::IndexTenor.to_string(), "index_tenor");
    assert_eq!(
        one_three().to_string(),
        "interpolated(EUR-EURIBOR-1M, EUR-EURIBOR-3M)"
    );
    let err = "interpolated"
        .parse::<StubRule>()
        .expect_err("names no tenors");
    assert!(err.to_string().contains("index_tenor"), "{err}");
}

// --- in a swap ---------------------------------------------------------------------

fn schedule() -> Schedule {
    Schedule {
        dates: vec![d(2026, 1, 6), d(2026, 6, 8), d(2026, 12, 8)],
    }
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
fn swap() -> AnyInstrument {
    let floating = multi_reset_leg(
        &schedule(),
        &terms(Direction::Receive),
        &index(THREE),
        Period::new(3, PeriodUnit::Month),
        1.0,
        SPREAD,
        ResetCompounding::Straight,
        &one_three(),
    )
    .expect("bracketed");
    swap_from_legs(
        fixed_rate_leg(&schedule(), &terms(Direction::Pay), 0.022),
        floating,
        CollateralSpec::Currency(eur()),
    )
    .expect("a swap")
}

const ZEROS: [(&str, f64); 2] = [(ONE, 0.019), (THREE, 0.021)];

/// `bump` moves one pillar's stored log discount factor by `h`.
fn market(bump: Option<(&str, f64)>, held: &[&str]) -> MarketContext {
    let mut m = MarketContext::new(valuation()).with_discount(
        CollateralSpec::Currency(eur()),
        Arc::new(Curve::Piecewise(flat(0.020))),
    );
    for (code, zero) in ZEROS {
        if !held.contains(&code) {
            continue;
        }
        let pillars: Vec<(Date, f64)> = [d(2027, 1, 2), d(2033, 1, 2)]
            .into_iter()
            .enumerate()
            .map(|(i, date)| {
                let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
                let h = match bump {
                    Some((c, h)) if c == code && i == 0 => h,
                    _ => 0.0,
                };
                (date, (-zero * t + h).exp())
            })
            .collect();
        let curve =
            PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("a curve");
        m = m.with_projection(code, Arc::new(Curve::Piecewise(curve)));
    }
    m
}

fn value(m: &MarketContext) -> f64 {
    let swap = swap();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("every curve held");
    Priceable::npv(&swap, &resolved).expect("prices")
}

#[test]
fn a_swap_on_the_leg_declares_and_needs_both_tenors() {
    let swap = swap();
    let factors = swap.risk_factors().expect("declares");
    assert_eq!(factors.projection, Some(THREE));
    assert_eq!(factors.second_projection, Some(ONE));
    assert!(value(&market(None, &[ONE, THREE])).is_finite());

    let m = market(None, &[THREE]);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let err = match view.resolve(&factors) {
        Err(e) => e,
        Ok(r) => Priceable::npv(&swap, &r).expect_err("no 1M curve"),
    };
    assert!(err.to_string().contains(ONE), "{err}");

    // On the stub's own fixing date a valuation requires only the first
    // reset's print: the stub's two prints are dated today, read when
    // published and projected otherwise, so the report leaves them out.
    let c = five_months(&one_three());
    let (first, last) = (c.resets[0].fixing_date, c.resets[1].fixing_date);
    assert_eq!(swap.fixings_needed(last), vec![(THREE.to_owned(), first)]);
    // The day after, the stub has fixed: a valuation needs both tenors'
    // prints on the fixing date, and the first reset's on its own index.
    let after = last + jiff::Span::new().days(1);
    assert_eq!(
        swap.fixings_needed(after),
        vec![
            (ONE.to_owned(), last),
            (THREE.to_owned(), first),
            (THREE.to_owned(), last),
        ]
    );
}

fn input_of(m: &MarketContext, code: &str) -> (usize, MarketInputId) {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    view.input_ids()
        .into_iter()
        .enumerate()
        .find(|(_, id)| {
            matches!(id, MarketInputId::CurveNode { curve, date, .. }
                if *date == d(2027, 1, 2) && *curve == CurveId::Projection(code.to_owned()))
        })
        .expect("the pillar is lifted")
}

/// Risk lands on the 1M and 3M curves; first and second order match central
/// bumps of each.
#[test]
fn the_interpolated_reset_risks_each_tenor_as_it_bumps() {
    let all = [ONE, THREE];
    let m = market(None, &all);
    let swap = swap();
    let mut tape = Tape::<f64>::empty();
    let (npv, risk) = risk_with(&m, &mut tape, |view| {
        let resolved = view.resolve(&swap.risk_factors()?)?;
        Priceable::npv(&swap, &resolved)
    })
    .expect("risks");
    assert_eq!(npv, value(&m));
    let h = 1e-5;
    for code in all {
        let (i, id) = input_of(&m, code);
        let ad = risk.get(&id).expect("a rate row");
        assert!(ad != 0.0, "{code}");
        let up = value(&market(Some((code, h)), &all));
        let down = value(&market(Some((code, -h)), &all));
        let fd1 = (up - down) / (2.0 * h);
        assert!(
            (ad - fd1).abs() <= 1e-6 * fd1.abs(),
            "{code}: AD {ad} vs bump {fd1}"
        );
        let lifted = m
            .lift_seeded::<SecondOrderForward<f64>>(i)
            .expect("its own length");
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&swap.risk_factors().expect("declares"))
            .expect("resolves");
        let forward_value: SecondOrderForward<f64> =
            Priceable::npv(&swap, &resolved).expect("prices");
        assert_eq!(forward_value.value(), npv);
        assert!(
            (forward_value.first_derivative() - ad).abs() <= 1e-10 * ad.abs(),
            "{code}: SecondOrderForward {} vs AD {ad}",
            forward_value.first_derivative()
        );
        let fd2 = (up - 2.0 * npv + down) / (h * h);
        assert!(
            (forward_value.second_derivative() - fd2).abs() <= 1e-3 * fd2.abs().max(1.0),
            "{code}: SecondOrderForward second {} vs bump {fd2}",
            forward_value.second_derivative()
        );
    }
}

// --- the same rule on a term leg ---------------------------------------------------

#[test]
fn a_term_leg_stub_under_index_tenor_reads_the_full_window() {
    use helixrs::cashflows::legs::ibor_leg_with_stubs;
    let build = |rule: &StubRule| {
        ibor_leg_with_stubs(
            &Schedule {
                dates: vec![d(2026, 1, 6), d(2026, 3, 6), d(2026, 6, 8)],
            },
            &terms(Direction::Receive),
            &index(THREE),
            1.0,
            0.0,
            rule,
        )
        .expect("nothing to bracket")
    };
    let own = build(&StubRule::OwnAccrual);
    let tenor = build(&StubRule::IndexTenor);
    let (AnyCoupon::Ibor(own_stub), AnyCoupon::Ibor(tenor_stub)) =
        (&own.coupons()[0], &tenor.coupons()[0])
    else {
        panic!("term coupons")
    };
    assert_eq!(
        own_stub.fixing_window, None,
        "own accrual projects over the stub"
    );
    let window = tenor_stub.fixing_window.expect("the index window");
    assert_eq!((window.start, window.end), (d(2026, 1, 6), d(2026, 4, 7)));
    // The regular period is the same coupon under both.
    assert_eq!(own.coupons()[1], tenor.coupons()[1]);
}

#[test]
fn an_interpolated_rule_blends_the_final_sub_period_alone() {
    // 4M resets on 3M EURIBOR from 6 January to 6 August 2026: the first
    // sub-period (to 6 May) is longer than the index's window, the final one
    // (6 May to 6 August) is the index's own 3M. The rule is the final
    // sub-period's, so nothing is blended — and the longer earlier sub-period,
    // which 1M and 3M cannot bracket, is not refused for it.
    let c = MultiResetCoupon::on_index(
        &index(THREE),
        d(2026, 1, 6),
        d(2026, 8, 6),
        d(2026, 8, 6),
        1_000_000.0,
        DayCountFraction::Act360,
        eur(),
        Period::new(4, PeriodUnit::Month),
        1.0,
        SPREAD,
        ResetCompounding::Straight,
        &one_three(),
    )
    .expect("the final sub-period fits its window");
    assert_eq!(c.resets.len(), 2);
    assert!(c.stub.is_none());
}
