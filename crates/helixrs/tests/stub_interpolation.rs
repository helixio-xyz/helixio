//! A leg may elect ISDA 2006 §8.3 Linear Interpolation
//! for its stubs.
//!
//! A six-month EURIBOR leg from Tuesday 6 January 2026 to 6 May 2031 opens with
//! a four-month stub (120 days). Its fixing's value date is the 6th, from which
//! the 3M window runs to 7 April (6 April is Easter Monday) — 91 days — and the
//! 6M window to 6 July — 181 days. So the stub pays the 3M rate plus
//! `(120 − 91) / (181 − 91)` of the step to the 6M rate, each rate off its own
//! curve. The expected rates here are each index's own `forecast`, not this
//! file's arithmetic.
//!
//! Both tenors may be unlike the leg's own: a two-month stub on the same leg
//! reads 1M and 3M, and a swap on it declares all three projections.

use crate::common::{d, valuation};
use std::sync::Arc;

use crate::common::Projections;
use helixrs::cashflows::coupons::{IborCoupon, InterpolatedStub};
use helixrs::cashflows::legs::{
    LegTerms, OneCurve, PaymentRule, StubInterpolationError, StubRule, fixed_rate_leg,
    ibor_leg_on_index, ibor_leg_with_stubs,
};
use helixrs::qad::{SecondOrderForward, Tape};
use helixrs::statics::indices::registry as index_registry;
use helixrs::{
    AnyCoupon, AnyIndex, AnyInstrument, CollateralSpec, Curve, CurveId, DayCountFraction,
    Direction, FixingStore, IborIndex, Leg, MarketContext, MarketInputId, Period, PeriodUnit,
    PiecewiseDiscount, Priceable, PricingRiskFactors, Schedule, risk_with, swap_from_legs,
};
use jiff::civil::Date;

const THREE: &str = "EUR-EURIBOR-3M";
const SIX: &str = "EUR-EURIBOR-6M";
const ONE: &str = "EUR-EURIBOR-1M";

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
fn terms(direction: Direction) -> LegTerms {
    LegTerms {
        notional: 10_000_000.0,
        day_count: DayCountFraction::Act360,
        currency: "EUR".parse().expect("a currency"),
        direction,
        payment: PaymentRule::none(),
    }
}
/// Semiannual back from `termination`, so the stub is at the front.
fn schedule(termination: Date) -> Schedule {
    Schedule::builder(
        d(2026, 1, 6),
        termination,
        Period::new(6, PeriodUnit::Month),
        index(SIX).fixing_calendar.as_ref(),
    )
    .build()
    .expect("a schedule")
}
fn interpolated() -> StubRule {
    StubRule::Interpolated {
        shorter: index(THREE),
        longer: index(SIX),
    }
}
fn leg(termination: Date, rule: &StubRule) -> Result<Leg, StubInterpolationError> {
    ibor_leg_with_stubs(
        &schedule(termination),
        &terms(Direction::Receive),
        &index(SIX),
        1.0,
        0.0,
        rule,
    )
}
fn stub_of(leg: &Leg) -> (&AnyCoupon, &InterpolatedStub) {
    let coupon = &leg.coupons()[0];
    let AnyCoupon::Ibor(c) = coupon else {
        panic!("an IBOR coupon")
    };
    (
        coupon,
        c.interpolation
            .as_ref()
            .expect("the front stub interpolates"),
    )
}

#[test]
fn a_four_month_stub_reads_three_and_six_months() {
    let leg = leg(d(2031, 5, 6), &interpolated()).expect("bracketed");
    let (coupon, stub) = stub_of(&leg);
    assert_eq!(
        stub.shorter.window.end,
        d(2026, 4, 7),
        "Easter Monday rolls"
    );
    assert_eq!(stub.longer.window.end, d(2026, 7, 6));
    assert!((stub.weight - 29.0 / 90.0).abs() < 1e-15, "{}", stub.weight);

    let (three, six) = (flat(0.021), flat(0.026));
    let (v3, v6) = (three.view::<f64>(), six.view::<f64>());
    let curves = Projections::of(THREE, &v3).and(SIX, &v6);
    let store = FixingStore::new();
    let rate: f64 = coupon
        .rate_with(&curves, &store.view(), valuation())
        .expect("both curves");
    let r3: f64 = index(THREE).forecast(&v3, d(2026, 1, 6)).expect("3M");
    let r6: f64 = index(SIX).forecast(&v6, d(2026, 1, 6)).expect("6M");
    let expected = r3 + (r6 - r3) * 29.0 / 90.0;
    assert!((rate - expected).abs() < 1e-15, "{rate} against {expected}");
    assert!(r3 < rate && rate < r6, "the blend lies between the tenors");

    // Every regular period is the builder's without a rule, coupon for coupon.
    let plain = ibor_leg_on_index(
        &schedule(d(2031, 5, 6)),
        &terms(Direction::Receive),
        &index(SIX),
        1.0,
        0.0,
    );
    assert_eq!(&leg.coupons()[1..], &plain.coupons()[1..]);
}

#[test]
fn a_stub_as_long_as_the_shorter_tenor_pays_its_rate() {
    // 6 January to 7 April is the 3M window itself: weight zero.
    let leg = leg(d(2031, 4, 7), &interpolated()).expect("bracketed");
    let (coupon, stub) = stub_of(&leg);
    assert_eq!(stub.weight, 0.0);
    let (three, six) = (flat(0.021), flat(0.026));
    let (v3, v6) = (three.view::<f64>(), six.view::<f64>());
    let curves = Projections::of(THREE, &v3).and(SIX, &v6);
    let store = FixingStore::new();
    let rate: f64 = coupon
        .rate_with(&curves, &store.view(), valuation())
        .expect("rate");
    let r3: f64 = index(THREE).forecast(&v3, d(2026, 1, 6)).expect("3M");
    assert!((rate - r3).abs() < 1e-15, "{rate} against {r3}");
}

#[test]
fn a_published_tenor_is_read_and_the_other_projected() {
    let leg = leg(d(2031, 5, 6), &interpolated()).expect("bracketed");
    let (coupon, stub) = stub_of(&leg);
    let (three, six) = (flat(0.021), flat(0.026));
    let (v3, v6) = (three.view::<f64>(), six.view::<f64>());
    let curves = Projections::of(THREE, &v3).and(SIX, &v6);
    // The stub fixes today (two TARGET days before the 6th); the 3M print is out.
    let store = FixingStore::from_observations(&[(THREE, valuation(), 0.0200)]).expect("store");
    let rate: f64 = coupon
        .rate_with(&curves, &store.view(), valuation())
        .expect("rate");
    let r6: f64 = index(SIX).forecast(&v6, d(2026, 1, 6)).expect("6M");
    let expected = 0.0200 + (r6 - 0.0200) * stub.weight;
    assert!((rate - expected).abs() < 1e-15, "{rate} against {expected}");
}

#[test]
fn the_rule_refuses_what_it_cannot_interpolate() {
    // A two-month stub is shorter than the 3M window: no extrapolation.
    assert!(matches!(
        leg(d(2031, 3, 6), &interpolated()),
        Err(StubInterpolationError::NotBracketed { stub_days: 59, .. })
    ));
    // The tenors named the wrong way round.
    let reversed = StubRule::Interpolated {
        shorter: index(SIX),
        longer: index(THREE),
    };
    assert!(matches!(
        leg(d(2031, 5, 6), &reversed),
        Err(StubInterpolationError::TenorsOutOfOrder { .. })
    ));
}

#[test]
fn one_curve_cannot_price_two_tenors() {
    let leg = leg(d(2031, 5, 6), &interpolated()).expect("bracketed");
    let (coupon, _) = stub_of(&leg);
    let six = flat(0.026);
    let v6 = six.view::<f64>();
    let store = FixingStore::new();
    let through_one = coupon.rate_with(&OneCurve(&v6), &store.view(), valuation());
    let through_rate = coupon.rate(Some(&v6), &store.view(), valuation());
    for got in [through_one, through_rate] {
        let err = got.expect_err("refused");
        let text = err.to_string();
        assert!(text.contains(THREE) && text.contains(SIX), "{text}");
    }
}

#[test]
fn nothing_elected_nothing_moves() {
    let own = leg(d(2031, 5, 6), &StubRule::OwnAccrual).expect("no rule to refuse");
    let plain = ibor_leg_on_index(
        &schedule(d(2031, 5, 6)),
        &terms(Direction::Receive),
        &index(SIX),
        1.0,
        0.0,
    );
    assert_eq!(own.coupons(), plain.coupons());
    assert_eq!(own.direction(), plain.direction());
}

fn swap() -> AnyInstrument {
    let fixed = fixed_rate_leg(&schedule(d(2031, 5, 6)), &terms(Direction::Pay), 0.025);
    let floating = leg(d(2031, 5, 6), &interpolated()).expect("bracketed");
    swap_from_legs(
        fixed,
        floating,
        CollateralSpec::Currency("EUR".parse().expect("EUR")),
    )
    .expect("a swap")
}

fn market(with_three: bool) -> MarketContext {
    let eur = CollateralSpec::Currency("EUR".parse().expect("EUR"));
    let m = MarketContext::new(valuation())
        .with_discount(eur, Arc::new(Curve::Piecewise(flat(0.020))))
        .with_projection(SIX, Arc::new(Curve::Piecewise(flat(0.026))));
    if with_three {
        m.with_projection(THREE, Arc::new(Curve::Piecewise(flat(0.021))))
    } else {
        m
    }
}

#[test]
fn a_swap_on_the_leg_declares_and_reads_both_tenors() {
    let AnyInstrument::Vanilla(swap) = swap() else {
        panic!("a fixed-float swap")
    };
    let factors = swap.risk_factors().expect("declares");
    assert_eq!(factors.projection, Some(SIX));
    assert_eq!(factors.second_projection, Some(THREE));

    let m = market(true);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(&factors).expect("both curves held");
    let with_blend: f64 = swap.npv(&resolved).expect("prices");

    // The same swap on a stub read over its own accrual is a different number:
    // the 3M curve now matters.
    let fixed = fixed_rate_leg(&schedule(d(2031, 5, 6)), &terms(Direction::Pay), 0.025);
    let own = leg(d(2031, 5, 6), &StubRule::OwnAccrual).expect("own accrual");
    let AnyInstrument::Vanilla(plain) = swap_from_legs(
        fixed,
        own,
        CollateralSpec::Currency("EUR".parse().expect("EUR")),
    )
    .expect("a swap") else {
        panic!("a fixed-float swap")
    };
    let resolved_plain = view
        .resolve(&plain.risk_factors().expect("declares"))
        .expect("resolves");
    let without: f64 = plain.npv(&resolved_plain).expect("prices");
    assert!(
        (with_blend - without).abs() > 1.0,
        "{with_blend} against {without}"
    );

    // Without the 3M curve the swap is refused, naming it.
    let bare = market(false);
    let lifted = bare.lift::<f64>();
    let view = bare.view(&lifted).expect("layout");
    let err = match view.resolve(&factors) {
        Err(e) => e,
        Ok(r) => swap.npv(&r).expect_err("no 3M curve"),
    };
    assert!(err.to_string().contains(THREE), "{err}");
}

/// A term leg's coupons are `IborCoupon::on_index` per period — the one rule
/// the Python strip builds by too — each fixing two TARGET days before its
/// start and a regular period projecting over the index's own window.
#[test]
fn a_term_leg_is_the_term_coupon_per_period() {
    let six = index(SIX);
    let sched = schedule(d(2031, 5, 6));
    let t = terms(Direction::Receive);
    let leg = ibor_leg_on_index(&sched, &t, &six, 1.0, 0.0);
    for (coupon, w) in leg.coupons().iter().zip(sched.dates.windows(2)) {
        let AnyCoupon::Ibor(c) = coupon else {
            panic!("an IBOR coupon")
        };
        let want = IborCoupon::on_index(
            &six,
            w[0],
            w[1],
            w[1],
            t.notional,
            t.day_count,
            t.currency,
            1.0,
            0.0,
        );
        assert_eq!(*c, want);
        assert_eq!(
            c.fixing_date,
            Some(six.fixing_calendar.add_business_days(w[0], -2))
        );
    }
    // Friday 6 November 2026 fixes on Wednesday the 4th.
    let AnyCoupon::Ibor(second) = &leg.coupons()[1] else {
        panic!("an IBOR coupon")
    };
    assert_eq!(second.accrual_start, d(2026, 5, 6));
    let AnyCoupon::Ibor(third) = &leg.coupons()[2] else {
        panic!("an IBOR coupon")
    };
    assert_eq!(third.accrual_start, d(2026, 11, 6));
    assert_eq!(third.fixing_date, Some(d(2026, 11, 4)));
    // The front stub projects over its accrual; a regular period does not.
    let AnyCoupon::Ibor(stub) = &leg.coupons()[0] else {
        panic!("an IBOR coupon")
    };
    assert!(stub.fixing_window.is_none());
    assert!(second.fixing_window.is_some());
}

// --- a stub on two tenors both unlike the leg's own -----------------------------

/// The front stub of a 6M leg to 6 March 2031 runs 59 days from 6 January;
/// the 1M window from the 6th ends on Friday 6 February (31 days), the 3M on
/// 7 April (91 days).
fn one_three() -> StubRule {
    StubRule::Interpolated {
        shorter: index(ONE),
        longer: index(THREE),
    }
}

fn foreign_swap() -> helixrs::VanillaSwap {
    let end = d(2031, 3, 6);
    let fixed = fixed_rate_leg(&schedule(end), &terms(Direction::Pay), 0.025);
    let floating = leg(end, &one_three()).expect("1M and 3M bracket 59 days");
    let AnyInstrument::Vanilla(swap) = swap_from_legs(
        fixed,
        floating,
        CollateralSpec::Currency("EUR".parse().expect("EUR")),
    )
    .expect("a swap") else {
        panic!("a fixed-float swap")
    };
    swap
}

/// Pillar DFs of the three projection curves; `bump` multiplies one DF by
/// `exp(h)` — a move of its stored log discount factor.
const ZEROS: [(&str, f64); 3] = [(ONE, 0.019), (THREE, 0.021), (SIX, 0.026)];

fn foreign_market(bump: Option<(&str, usize, f64)>, held: &[&str]) -> MarketContext {
    let eur = CollateralSpec::Currency("EUR".parse().expect("EUR"));
    let mut m =
        MarketContext::new(valuation()).with_discount(eur, Arc::new(Curve::Piecewise(flat(0.020))));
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
                    Some((c, at, h)) if c == code && at == i => h,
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
    let swap = foreign_swap();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("every curve held");
    swap.npv(&resolved).expect("prices")
}

#[test]
fn a_two_month_stub_reads_one_and_three_months() {
    let leg = leg(d(2031, 3, 6), &one_three()).expect("bracketed");
    let (coupon, stub) = stub_of(&leg);
    assert_eq!(stub.shorter.window.end, d(2026, 2, 6));
    assert_eq!(stub.longer.window.end, d(2026, 4, 7));
    // ISDA 2006 §8.3: (D_stub − D_short) / (D_long − D_short) in days.
    assert!((stub.weight - 28.0 / 60.0).abs() < 1e-15, "{}", stub.weight);

    let (one, three) = (flat(0.019), flat(0.021));
    let (v1, v3) = (one.view::<f64>(), three.view::<f64>());
    let curves = Projections::of(ONE, &v1).and(THREE, &v3);
    let store = FixingStore::new();
    let rate: f64 = coupon
        .rate_with(&curves, &store.view(), valuation())
        .expect("both curves");
    let r1: f64 = index(ONE).forecast(&v1, d(2026, 1, 6)).expect("1M");
    let r3: f64 = index(THREE).forecast(&v3, d(2026, 1, 6)).expect("3M");
    let expected = r1 + (r3 - r1) * 28.0 / 60.0;
    assert!((rate - expected).abs() < 1e-15, "{rate} against {expected}");
}

#[test]
fn a_swap_on_the_stub_declares_all_three_projections() {
    let swap = foreign_swap();
    let factors = swap.risk_factors().expect("declares");
    assert_eq!(factors.projection, Some(SIX));
    assert_eq!(factors.second_projection, Some(ONE));
    assert_eq!(factors.projection_basket, Some(&[THREE.to_owned()][..]));
    let curves: Vec<CurveId> = factors.curves().into_iter().map(|(_, id)| id).collect();
    for code in [ONE, THREE, SIX] {
        assert!(curves.contains(&CurveId::Projection(code.to_owned())));
    }
    let v = value(&foreign_market(None, &[ONE, THREE, SIX]));
    assert!(v.is_finite());

    // A market missing either stub tenor is refused, naming it.
    for missing in [ONE, THREE] {
        let held: Vec<&str> = [ONE, THREE, SIX]
            .into_iter()
            .filter(|c| *c != missing)
            .collect();
        let m = foreign_market(None, &held);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let err = match view.resolve(&factors) {
            Err(e) => e,
            Ok(r) => swap.npv(&r).expect_err("a missing tenor"),
        };
        assert!(err.to_string().contains(missing), "{err}");
    }
}

/// The flat position of `code`'s pillar `at` among the lifted parameters.
fn input_of(m: &MarketContext, code: &str, at: Date) -> (usize, MarketInputId) {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    view.input_ids()
        .into_iter()
        .enumerate()
        .find(|(_, id)| {
            matches!(id, MarketInputId::CurveNode { curve, date, .. }
                if *date == at && *curve == CurveId::Projection(code.to_owned()))
        })
        .expect("the pillar is lifted")
}

/// Risk lands on the 1M and 3M curves, and its first and second order match
/// central bumps of each pillar.
#[test]
fn the_stub_risks_each_tenor_as_it_bumps() {
    let all = [ONE, THREE, SIX];
    let m = foreign_market(None, &all);
    let swap = foreign_swap();
    let mut tape = Tape::<f64>::empty();
    let (npv, risk) = risk_with(&m, &mut tape, |view| {
        let resolved = view.resolve(&swap.risk_factors()?)?;
        swap.npv(&resolved)
    })
    .expect("risks");
    assert_eq!(npv, value(&m));
    let h = 1e-5;
    for code in [ONE, THREE] {
        let at = d(2027, 1, 2);
        let (i, id) = input_of(&m, code, at);
        let ad = risk.get(&id).expect("a rate row on the stub tenor");
        assert!(ad != 0.0, "{code}");
        let up = value(&foreign_market(Some((code, 0, h)), &all));
        let down = value(&foreign_market(Some((code, 0, -h)), &all));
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
        let forward_value: SecondOrderForward<f64> = swap.npv(&resolved).expect("prices");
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

/// `IborCoupon::with_stub` is the one seam the leg builder (and the Python
/// strip) read a stub through: coupon by coupon it gives the stubbed leg's
/// coupon under every rule, and leaves a regular period alone.
#[test]
fn with_stub_is_the_stubbed_legs_coupon_under_every_rule() {
    let plain = ibor_leg_on_index(
        &schedule(d(2031, 5, 6)),
        &terms(Direction::Receive),
        &index(SIX),
        1.0,
        0.0,
    );
    for rule in [StubRule::OwnAccrual, StubRule::IndexTenor, interpolated()] {
        let stubbed = leg(d(2031, 5, 6), &rule).expect("bracketed");
        for (bare, want) in plain.coupons().iter().zip(stubbed.coupons()) {
            let AnyCoupon::Ibor(c) = bare else {
                panic!("an IBOR coupon")
            };
            let got = c.clone().with_stub(&index(SIX), &rule).expect("bracketed");
            assert_eq!(&AnyCoupon::Ibor(got), want, "{rule}");
        }
        // Every regular period is the plain leg's under every rule.
        assert_eq!(plain.coupons()[1..], stubbed.coupons()[1..], "{rule}");
    }
    let tenor = leg(d(2031, 5, 6), &StubRule::IndexTenor).expect("nothing to bracket");
    let AnyCoupon::Ibor(stub) = &tenor.coupons()[0] else {
        panic!("an IBOR coupon")
    };
    let window = stub.fixing_window.expect("the index's own window");
    assert_eq!((window.start, window.end), (d(2026, 1, 6), d(2026, 7, 6)));
}
