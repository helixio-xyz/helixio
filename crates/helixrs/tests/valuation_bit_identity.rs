//! A value must not depend on the mode it was computed in — at product level,
//! in the **K-direction** mode, and across the pricing verbs.
//!
//! The curve layer already gates this over twelve families, four query points
//! and three modes. This is the same gate one level up, where it can catch what
//! the curve gate cannot: a pricer that branches on the mode, a leg that folds
//! differently when a tape is open, an aggregate whose dispatch loses a term.
//!
//! Exact equality detects rounding differences between division and
//! multiplication by a reciprocal, or between `powi` and `powf` in a
//! lattice discount ladder.
//!
//! The differential harness derives its NPV cases from `AnyInstrument::PRODUCT_NAMES`.
//! These tests extend coverage to additional modes and pricing operations.
//!
//! - **The K-direction mode.** `market_mode_routing`'s source scan admits `MultiDirectionForward` in
//!   two library files by name, and the differential harness — a `cfg(test)`
//!   module inside `src/` — is not one of them. A test directory is where a mode
//!   is legitimately instantiated, so the K-direction leg is swept here, against a
//!   hand-built `PricingView` rather than a market lift.
//! - **The other pricing verbs**, `par_rate` and `par_spread`, which the `npv`
//!   sweep does not call.
//! - **Yield space**, where a bond's dirty price is one body with no view at
//!   all.

use crate::common::{d, usd};
use helixrs::Direction;
use helixrs::{
    AccrualCompounding, AnyInstrument, CollateralSpec, CreditDefaultSwap, Curve, DayCountFraction,
    FixedRateBond, FixingStore, Frequency, FxRates, OvernightIndexedSwap, Period, PeriodUnit,
    PiecewiseDiscount, Priceable, PricingView, Scalar, Schedule, Survival, VanillaSwap, YieldBasis,
    dirty_price,
};
use jiff::civil::Date;

use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg, overnight_leg};

use helixrs::curves::survival::IsdaSurvival;

use helixrs::statics::calendars::center;

use helixrs::qad::{Adjoint, FirstOrderForward, MultiDirectionForward, SecondOrderForward, Tape};

const DC: DayCountFraction = DayCountFraction::Act360;
const IDX: &str = "USD-SOFR";

fn r() -> Date {
    d(2026, 1, 1)
}
fn curve() -> Curve {
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            r(),
            &[
                (d(2027, 1, 1), 0.9700),
                (d(2029, 1, 1), 0.9000),
                (d(2031, 1, 1), 0.8400),
                (d(2036, 1, 1), 0.7000),
            ],
        )
        .expect("well formed"),
    )
}
fn survival() -> Survival {
    Survival::Isda(
        IsdaSurvival::new(
            r(),
            &[(d(2029, 1, 1), 0.0120), (d(2036, 1, 1), 0.0190)],
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    )
}
fn annual(years: i32) -> Schedule {
    Schedule::builder(
        r(),
        d(2026 + years, 1, 1),
        Period::new(1, PeriodUnit::Year),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule")
}
fn terms(direction: Direction) -> LegTerms {
    LegTerms {
        notional: 10_000_000.0,
        day_count: DC,
        currency: usd(),
        direction,
        payment: PaymentRule::none(),
    }
}

/// Three products, spanning the three valuation shapes the verbs below have to
/// hold across: a discounted-forward leg pair, a compounded-overnight one, and a
/// survival-weighted one.
///
/// Not "every family" — that list is
/// derived from `AnyInstrument::PRODUCT_NAMES` beside the differential harness.
/// These three are here because the legs below need *some* product and these are
/// the ones a hand-built `PricingView` can answer without a market.
fn three_valuation_shapes() -> Vec<(&'static str, AnyInstrument)> {
    let sched = annual(5);
    vec![
        (
            "vanilla swap",
            AnyInstrument::Vanilla(VanillaSwap::new(
                fixed_rate_leg(&sched, &terms(Direction::Receive), 0.03),
                ibor_leg(&sched, &terms(Direction::Pay), IDX, 1.0, 0.0),
                usd(),
                IDX,
                CollateralSpec::Currency(usd()),
            )),
        ),
        (
            // Exercise daily overnight observations and the blend of realised
            // and projected rates in each valuation mode.
            // The differential harness carried the same fixture and the same
            // hole; a no-duplicates guard there is what found it.
            "overnight-indexed swap",
            AnyInstrument::Ois(OvernightIndexedSwap::new(
                fixed_rate_leg(&sched, &terms(Direction::Receive), 0.03),
                overnight_leg(
                    &sched,
                    &terms(Direction::Pay),
                    IDX,
                    1.0,
                    0.0,
                    center("USNY").as_ref(),
                    DayCountFraction::Act360,
                    AccrualCompounding::Compounded,
                ),
                usd(),
                IDX,
                CollateralSpec::Currency(usd()),
            )),
        ),
        (
            "credit default swap",
            AnyInstrument::Cds(CreditDefaultSwap {
                premium: fixed_rate_leg(&sched, &terms(Direction::Pay), 0.01),
                notional: 10_000_000.0,
                effective: sched.dates[0],
                protection_grid: sched.dates.clone(),
                fixed_recovery: Some(0.40),
                accrual_on_default: helixrs::instruments::credit::AccrualOnDefault::Proportional,
                upfront: 0.0,
                cash_settlement: None,
                credit: "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
                currency: usd(),
                collateral: CollateralSpec::Currency(usd()),
            }),
        ),
    ]
}

fn view<'a, R: Scalar>(
    c: &'a Curve,
    s: &'a Survival,
    f: &'a FixingStore,
    x: &'a FxRates,
) -> PricingView<'a, R> {
    PricingView::discounted_by(usd_key(), c, f, x).referencing(s, Some(0.40))
}

/// The K-direction leg: the mode reaches no market entry point, which is exactly why
/// it is swept — admission to the scalar set is checked, not declared.
///
/// The other three modes are swept here too rather than left to the derived
/// gate, because a hand-built view and a market lift are different paths to the
/// same pricing body and a disagreement between *them* would show up as a K-direction
/// failure with no passive reference to blame it against.
#[test]
fn three_valuation_shapes_value_identically_including_the_multi_direction() {
    let c = curve();
    let s = survival();
    let f = FixingStore::new();
    let x = FxRates::new();

    for (name, product) in three_valuation_shapes() {
        let passive: f64 = Priceable::npv(&product, &view::<f64>(&c, &s, &f, &x)).expect("prices");

        let mut tape = Tape::<f64>::empty();
        let reverse = {
            let _rec = tape.record();
            Priceable::npv(&product, &view::<Adjoint<f64>>(&c, &s, &f, &x))
                .expect("prices")
                .value()
        };
        let forward1 = Priceable::npv(&product, &view::<FirstOrderForward<f64>>(&c, &s, &f, &x))
            .expect("prices")
            .value();
        let forward2 = Priceable::npv(&product, &view::<SecondOrderForward<f64>>(&c, &s, &f, &x))
            .expect("prices")
            .value();
        // The K-direction mode reaches no entry point, which is exactly why it is
        // swept here: admission to the scalar set is checked, not declared.
        let forward_k = Priceable::npv(
            &product,
            &view::<MultiDirectionForward<f64, 4>>(&c, &s, &f, &x),
        )
        .expect("prices")
        .value();

        for (mode, got) in [
            ("reverse", reverse),
            ("forward, first order", forward1),
            ("forward, second order", forward2),
            ("forward, K lanes", forward_k),
        ] {
            assert_eq!(passive, got, "{name} disagreed between passive and {mode}");
        }
    }
}

/// No two of the three are the same product.
///
/// This is the guard whose absence let an `ibor_leg` overnight fixture sit here
/// as a second vanilla swap. Bit-identity, not a tolerance: a compounded
/// overnight leg *telescopes* to the simple forward over the same window, so the
/// corrected fixture sits within a rounding of the swap above it while computing
/// a daily strip where the other does one division. Any tolerance loose enough
/// to call the broken fixture a duplicate would reject the correct one.
#[test]
fn no_two_of_the_three_shapes_are_the_same_product() {
    let c = curve();
    let s = survival();
    let f = FixingStore::new();
    let x = FxRates::new();

    let valued: Vec<(&str, f64)> = three_valuation_shapes()
        .into_iter()
        .map(|(name, product)| {
            (
                name,
                Priceable::npv(&product, &view::<f64>(&c, &s, &f, &x)).expect("prices"),
            )
        })
        .collect();

    for (i, (a, va)) in valued.iter().enumerate() {
        for (b, vb) in &valued[i + 1..] {
            assert!(
                va != vb,
                "{a} and {b} value bit-identically at {va:.17e} — one of them is \
                 the other under a different tag, and the modes below sweep it twice"
            );
        }
    }
}

/// The other pricing verbs too — a par rate that agreed only in the passive
/// mode would be a pricer that branches somewhere `npv` does not.
#[test]
fn every_pricing_verb_agrees_across_modes() {
    let c = curve();
    let s = survival();
    let f = FixingStore::new();
    let x = FxRates::new();

    for (name, product) in three_valuation_shapes() {
        let passive = view::<f64>(&c, &s, &f, &x);
        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let active = view::<Adjoint<f64>>(&c, &s, &f, &x);

        for verb in ["par_rate", "par_spread"] {
            let p = match verb {
                "par_rate" => Priceable::par_rate(&product, &passive),
                _ => Priceable::par_spread(&product, &passive),
            };
            let a = match verb {
                "par_rate" => Priceable::par_rate(&product, &active),
                _ => Priceable::par_spread(&product, &active),
            };
            match (p, a) {
                (Ok(pv), Ok(av)) => {
                    assert_eq!(pv, av.value(), "{name}::{verb} disagreed across modes");
                }
                (Err(_), Err(_)) => {}
                (p, a) => panic!(
                    "{name}::{verb} succeeded in one mode and not the other: \
                     {:?} / {:?}",
                    p.is_ok(),
                    a.is_ok()
                ),
            }
        }
    }
}

/// Yield space too: a bond's dirty price is one body, and it must not move
/// between modes either.
#[test]
fn a_bond_prices_identically_in_every_mode() {
    let bond = FixedRateBond::bullet(
        usd(),
        d(2020, 6, 15),
        d(2030, 6, 15),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed");
    let settle = d(2026, 3, 4);
    let comp = YieldBasis::compounded(bond.frequency);
    let y = 0.0432;

    let passive: f64 = dirty_price(&bond, y, settle, comp);
    let mut tape = Tape::<f64>::empty();
    let reverse = {
        let _rec = tape.record();
        dirty_price(&bond, Adjoint::from(y), settle, comp).value()
    };
    let forward1 = dirty_price(&bond, FirstOrderForward::from(y), settle, comp).value();
    let forward2 = dirty_price(&bond, SecondOrderForward::from(y), settle, comp).value();
    let forward_k = dirty_price(
        &bond,
        MultiDirectionForward::<f64, 4>::from(y),
        settle,
        comp,
    )
    .value();
    assert_eq!(passive, reverse);
    assert_eq!(passive, forward1);
    assert_eq!(passive, forward2);
    assert_eq!(passive, forward_k);
}

/// The collateral key a directly-built pricing view declares. `'static` because
/// the view borrows it.
fn usd_key() -> &'static helixrs::CollateralSpec {
    static KEY: std::sync::OnceLock<helixrs::CollateralSpec> = std::sync::OnceLock::new();
    KEY.get_or_init(|| "USD".parse().expect("total"))
}
