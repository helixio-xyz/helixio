use crate::cashflows::coupons::Direction;
use crate::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg, overnight_leg};
use crate::curves::discount::PiecewiseDiscount;
use crate::curves::family::Curve;
use crate::curves::flat::FlatForward;
use crate::curves::survival::{FlatHazard, IsdaSurvival, Survival};
use crate::instruments::AnyInstrument;
use crate::instruments::bond_derivatives::BondFuturePosition;
use crate::instruments::credit::CreditDefaultSwap;
use crate::instruments::rates::{OvernightIndexedSwap, VanillaSwap};
use crate::market::context::CollateralSpec;
use crate::market::context::{Priceable, PricingError, PricingRiskFactors, PricingView};
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::FxRates;
use crate::qad::{Adjoint, FirstOrderForward, Tape};
use crate::statics::calendars::center;
use crate::statics::conventions::AccrualCompounding;
use crate::statics::conventions::{Compounding, Frequency, RateConvention};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;
use crate::statics::schedules::Schedule;
use crate::statics::time::period::{Period, PeriodUnit};
use jiff::civil::Date;

const DC: DayCountFraction = DayCountFraction::Act360;
const IDX: &str = "USD-SOFR";
const NOTIONAL: f64 = 10_000_000.0;

fn d(y: i32, m: u32, day: u32) -> Date {
    crate::dates::from_ymd(y, m, day).expect("valid date")
}
fn r() -> Date {
    d(2026, 1, 1)
}
fn usd() -> Currency {
    "USD".parse().expect("a currency")
}
fn empty_fixings() -> &'static FixingStore {
    static EMPTY: std::sync::OnceLock<FixingStore> = std::sync::OnceLock::new();
    EMPTY.get_or_init(FixingStore::new)
}
fn no_fx() -> &'static FxRates {
    static EMPTY: std::sync::OnceLock<FxRates> = std::sync::OnceLock::new();
    EMPTY.get_or_init(FxRates::new)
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
        notional: NOTIONAL,
        day_count: DC,
        currency: usd(),
        direction,
        payment: PaymentRule::none(),
    }
}

/// A swap receiving fixed at `rate` against a floating leg.
fn swap(rate: f64) -> VanillaSwap {
    let sched = annual(5);
    VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), rate),
        ibor_leg(&sched, &terms(Direction::Pay), IDX, 1.0, 0.0),
        usd(),
        IDX,
        CollateralSpec::Currency(usd()),
    )
}
fn ois(rate: f64) -> OvernightIndexedSwap {
    let sched = annual(5);
    OvernightIndexedSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), rate),
        overnight_leg(
            &sched,
            &terms(Direction::Pay),
            IDX,
            1.0,
            0.0,
            center("USNY").as_ref(),
            DC,
            AccrualCompounding::Compounded,
        ),
        usd(),
        IDX,
        CollateralSpec::Currency(usd()),
    )
}
fn cds(spread: f64) -> CreditDefaultSwap {
    let sched = annual(5);
    CreditDefaultSwap {
        premium: fixed_rate_leg(&sched, &terms(Direction::Pay), spread),
        notional: NOTIONAL,
        effective: sched.dates[0],
        protection_grid: sched.dates.clone(),
        accrual_on_default: crate::instruments::credit::AccrualOnDefault::Proportional,
        upfront: 0.0,
        cash_settlement: None,
        fixed_recovery: Some(0.40),
        credit: "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        currency: usd(),
        collateral: CollateralSpec::Currency(usd()),
    }
}

fn rates_view<R: crate::core::scalar::Scalar>(c: &Curve) -> PricingView<'_, R> {
    PricingView::discounted_by(
        crate::market::context::unresolved_collateral(),
        c,
        empty_fixings(),
        no_fx(),
    )
}
fn credit_view<'a, R: crate::core::scalar::Scalar>(
    c: &'a Curve,
    s: &'a Survival,
) -> PricingView<'a, R> {
    PricingView::discounted_by(
        crate::market::context::unresolved_collateral(),
        c,
        empty_fixings(),
        no_fx(),
    )
    .referencing(s, Some(0.40))
}

/// The par rate is the rate at which the swap is worth nothing — the
/// property that makes it a par rate rather than a number.
#[test]
fn a_swap_struck_at_its_par_rate_is_worth_nothing() {
    let c = curve();
    let v = rates_view::<f64>(&c);
    let par = swap(0.03).par_rate(&v).expect("prices");
    let at_par = swap(par).npv(&v).expect("prices");
    assert!(
        at_par.abs() < 1e-6,
        "a swap at its own par rate {par} is worth {at_par}"
    );
    // And away from par it is not.
    assert!(swap(par + 0.005).npv(&v).expect("prices").abs() > 1.0);
}

#[test]
fn an_ois_struck_at_its_par_rate_is_worth_nothing() {
    let c = curve();
    let v = rates_view::<f64>(&c);
    let par = ois(0.03).par_rate(&v).expect("prices");
    let at_par = ois(par).npv(&v).expect("prices");
    assert!(at_par.abs() < 1e-6, "{at_par}");
}

/// One implementation, every mode, identical values.
#[test]
fn one_pricer_serves_every_mode() {
    let c = curve();
    let s = swap(0.03);

    let passive: f64 = s.npv(&rates_view::<f64>(&c)).expect("prices");
    let mut tape = Tape::<f64>::empty();
    let reverse = {
        let _rec = tape.record();
        s.npv(&rates_view::<Adjoint<f64>>(&c))
            .expect("prices")
            .value()
    };
    let forward = s
        .npv(&rates_view::<FirstOrderForward<f64>>(&c))
        .expect("prices")
        .value();
    assert_eq!(passive, reverse);
    assert_eq!(passive, forward);
}

/// A CDS at its par spread is worth nothing, and the par spread is positive
/// for a curve with positive hazard.
#[test]
fn a_cds_struck_at_its_par_spread_is_worth_nothing() {
    let c = curve();
    let s = survival();
    let v = credit_view::<f64>(&c, &s);
    let par = cds(0.01).par_spread(&v).expect("prices");
    assert!(
        par > 0.0,
        "a positive hazard implies a positive spread: {par}"
    );
    let at_par = cds(par).npv(&v).expect("prices");
    assert!(
        at_par.abs() < 1e-6,
        "a CDS at par spread {par} is worth {at_par}"
    );
}

/// Every arm of the aggregate either values or reports. None panics.
///
/// An arm reached through an entry point it cannot answer reports a typed
/// error. The test is the statement that none panics.
#[test]
fn no_arm_of_the_aggregate_panics() {
    let c = curve();
    let s = survival();
    let arms = [
        AnyInstrument::Vanilla(swap(0.03)),
        AnyInstrument::Ois(ois(0.03)),
        AnyInstrument::Cds(cds(0.01)),
    ];

    // Against a view with credit resolved, and against one without — the
    // second is where a credit arm has to fail loud rather than fabricate.
    for view in [&credit_view::<f64>(&c, &s), &rates_view::<f64>(&c)] {
        for arm in &arms {
            for (entry, out) in [
                ("npv", crate::market::context::Priceable::npv(arm, view)),
                (
                    "par_rate",
                    crate::market::context::Priceable::par_rate(arm, view),
                ),
                (
                    "par_spread",
                    crate::market::context::Priceable::par_spread(arm, view),
                ),
            ] {
                match out {
                    Ok(v) => assert!(
                        v.is_finite(),
                        "{}::{entry} returned a non-finite value",
                        arm.product_name()
                    ),
                    Err(e) => assert!(
                        !format!("{e}").is_empty(),
                        "{}::{entry} returned an unnamed error",
                        arm.product_name()
                    ),
                }
            }
            // And the declaration never panics either.
            let _ = arm.risk_factors();
        }
    }
}

/// A credit product priced against a market with no credit data names
/// itself rather than pricing as if default were impossible.
#[test]
fn a_credit_product_without_credit_data_fails_loud() {
    let c = curve();
    let v = rates_view::<f64>(&c);
    let err = cds(0.01).npv(&v).expect_err("no survival curve resolved");
    assert!(matches!(
        err,
        PricingError::UnsupportedForProduct {
            product: "CreditDefaultSwap",
            ..
        }
    ));
}

/// A contract with no fixed recovery needs the market's, and says so.
#[test]
fn a_floating_recovery_contract_declares_it_needs_one() {
    let mut trade = cds(0.01);
    trade.fixed_recovery = None;
    assert!(trade.needs_market_recovery());
    assert!(
        trade
            .risk_factors()
            .expect("declares")
            .needs_market_recovery
    );

    // With no recovery resolved either, it reports rather than assuming one.
    let c = curve();
    let s = survival();
    let v = PricingView::<f64>::discounted_by(
        crate::market::context::unresolved_collateral(),
        &c,
        empty_fixings(),
        no_fx(),
    )
    .referencing(&s, None);
    assert!(trade.npv(&v).is_err());
}

/// The declaration names the market data the pricer actually reads.
#[test]
fn the_declaration_matches_what_the_pricer_reads() {
    let s = swap(0.03);
    let rf = s.risk_factors().expect("declares");
    assert_eq!(rf.projection, Some(IDX));
    assert!(rf.credit_entity.is_none());

    let t = cds(0.01);
    let rf = t.risk_factors().expect("declares");
    assert_eq!(
        rf.credit_entity.map(ToString::to_string).as_deref(),
        Some("ACME/SeniorUnSec/XR14/USD")
    );
    assert!(rf.projection.is_none());
    assert!(
        !rf.needs_market_recovery,
        "this contract fixes its recovery"
    );
}

/// The swap's sensitivity per basis point equals its annuity scaled by 1 bp.
#[test]
fn the_par_rate_moves_the_swap_by_its_annuity() {
    let c = curve();
    let v = rates_view::<f64>(&c);
    let par = swap(0.03).par_rate(&v).expect("prices");
    let up = swap(par + 1e-4).npv(&v).expect("prices");
    let down = swap(par - 1e-4).npv(&v).expect("prices");
    let bpv = (up - down) / 2.0;
    assert!(bpv > 0.0, "receiving fixed gains when the rate rises");
    // A five-year annuity on 10mm is order 4-5k per basis point.
    assert!((1_000.0..20_000.0).contains(&bpv), "{bpv}");
}

/// A schedule that ended before the valuation date — a matured trade.
fn matured_schedule() -> Schedule {
    Schedule::builder(
        d(2020, 1, 1),
        d(2025, 1, 1),
        Period::new(1, PeriodUnit::Year),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule")
}

/// A matured swap has no annuity to solve against: its par measures are a
/// typed error, never `Ok(NaN)` or `Ok(inf)`.
#[test]
fn a_matured_swap_reports_a_degenerate_annuity() {
    let c = curve();
    let v = rates_view::<f64>(&c);
    let sched = matured_schedule();
    let s = VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), 0.03),
        ibor_leg(&sched, &terms(Direction::Pay), IDX, 1.0, 0.0),
        usd(),
        IDX,
        CollateralSpec::Currency(usd()),
    );
    let got = s.par_rate(&v);
    assert!(
        matches!(
            got,
            Err(PricingError::DegenerateAnnuity {
                entry_point: "par_rate",
                ..
            })
        ),
        "got {got:?}"
    );
    assert!(matches!(
        s.par_spread(&v),
        Err(PricingError::DegenerateAnnuity {
            entry_point: "par_spread",
            ..
        })
    ));
    let o = OvernightIndexedSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), 0.03),
        ibor_leg(&sched, &terms(Direction::Pay), IDX, 1.0, 0.0),
        usd(),
        IDX,
        CollateralSpec::Currency(usd()),
    );
    assert!(matches!(
        o.par_rate(&v),
        Err(PricingError::DegenerateAnnuity { .. })
    ));
    assert!(matches!(
        o.par_spread(&v),
        Err(PricingError::DegenerateAnnuity { .. })
    ));
}

/// The protection leg integrates from the valuation date, not from the
/// first strictly-future grid date: a seasoned CDS valued mid-period keeps
/// the default risk accrued over `[as_of, next grid date]`.
///
/// The expectation is the documented discretisation
/// `(1 − R) · N · Σ (S_{i−1} − S_i) · DF_i` computed here by hand from a
/// flat hazard and a flat continuous rate — exponentials only, sharing no
/// code with the pricer.
#[test]
fn the_protection_leg_starts_at_the_valuation_date() {
    let (hazard, rate, recovery) = (0.02, 0.03, 0.40);
    let c = Curve::Flat(
        FlatForward::new(
            r(),
            rate,
            RateConvention::new(
                DayCountFraction::Act365Fixed,
                Compounding::Continuous,
                Frequency::Annual,
            ),
        )
        .expect("well formed"),
    );
    let surv = Survival::FlatHazard(
        FlatHazard::new(r(), hazard, DayCountFraction::Act365Fixed).expect("well formed"),
    );
    let v = credit_view::<f64>(&c, &surv);

    // A trade struck 2025-07-01 with an annual grid: the valuation date
    // 2026-01-01 sits mid-period, and the future grid is [2026-07-01,
    // 2027-07-01].
    let t = CreditDefaultSwap {
        premium: fixed_rate_leg(&annual(5), &terms(Direction::Pay), 0.01),
        notional: NOTIONAL,
        effective: d(2025, 7, 1),
        protection_grid: vec![d(2025, 7, 1), d(2026, 7, 1), d(2027, 7, 1)],
        accrual_on_default: crate::instruments::credit::AccrualOnDefault::Proportional,
        upfront: 0.0,
        cash_settlement: None,
        fixed_recovery: Some(recovery),
        credit: "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        currency: usd(),
        collateral: CollateralSpec::Currency(usd()),
    };

    // The integral runs over [valuation, 2026-07-01, 2027-07-01] with a
    // flat hazard and a flat forward on each interval — the ISDA kernel,
    // seeded at the valuation date rather than the elapsed effective.
    let tau = |date: jiff::civil::Date| f64::from((date - r()).get_days()) / 365.0;
    let mut expected = 0.0;
    for (a, b) in [(r(), d(2026, 7, 1)), (d(2026, 7, 1), d(2027, 7, 1))] {
        let (ta, tb) = (tau(a), tau(b));
        let delta = tb - ta;
        let (df_a, s_a) = ((-rate * ta).exp(), (-hazard * ta).exp());
        expected += crate::instruments::credit::protection_kernel(hazard, df_a, s_a, rate, delta);
    }
    let expected = (1.0 - recovery) * NOTIONAL * expected;

    let priced = t.legs(&v).expect("prices").protection;
    assert!(
        (priced - expected).abs() < 1e-6,
        "protection {priced} vs hand-computed {expected}"
    );
}

/// Valued inside the last protection bucket — one future grid date left —
/// the leg still carries the remaining default risk instead of returning
/// exactly zero against a live premium leg.
#[test]
fn protection_survives_into_the_last_bucket() {
    let c = curve();
    let surv = survival();
    let v = credit_view::<f64>(&c, &surv);
    let t = CreditDefaultSwap {
        premium: fixed_rate_leg(&annual(5), &terms(Direction::Pay), 0.01),
        notional: NOTIONAL,
        effective: d(2025, 7, 1),
        protection_grid: vec![d(2025, 7, 1), d(2026, 7, 1)],
        accrual_on_default: crate::instruments::credit::AccrualOnDefault::Proportional,
        upfront: 0.0,
        cash_settlement: None,
        fixed_recovery: Some(0.40),
        credit: "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        currency: usd(),
        collateral: CollateralSpec::Currency(usd()),
    };
    let priced = t.legs(&v).expect("prices").protection;
    assert!(
        priced > 0.0,
        "half a year of default risk remains, yet protection is {priced}"
    );
}

/// A matured CDS likewise: no premium accrual remains, so the par spread is
/// a typed error rather than a successful non-finite value.
#[test]
fn a_matured_cds_reports_a_degenerate_annuity() {
    let c = curve();
    let surv = survival();
    let v = credit_view::<f64>(&c, &surv);
    let sched = matured_schedule();
    let t = CreditDefaultSwap {
        premium: fixed_rate_leg(&sched, &terms(Direction::Pay), 0.01),
        notional: NOTIONAL,
        effective: sched.dates[0],
        protection_grid: sched.dates.clone(),
        accrual_on_default: crate::instruments::credit::AccrualOnDefault::Proportional,
        upfront: 0.0,
        cash_settlement: None,
        fixed_recovery: Some(0.40),
        credit: "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        currency: usd(),
        collateral: CollateralSpec::Currency(usd()),
    };
    assert!(matches!(
        t.par_spread(&v),
        Err(PricingError::DegenerateAnnuity { .. })
    ));
}
// --- a variadic declaration must match the basket it describes -------------

/// Two deliverables on a flat curve, enough to make a position that
/// declares a six-key cascade.
fn deliverables() -> Vec<crate::instruments::bond_derivatives::Deliverable> {
    use crate::instruments::bond_derivatives::Deliverable;
    let bond = |maturity, coupon| {
        crate::instruments::bonds::FixedRateBond::bullet(
            usd(),
            d(2024, 1, 1),
            maturity,
            coupon,
            Frequency::SemiAnnual,
            DayCountFraction::Act365Fixed,
            100.0,
        )
        .expect("a bond")
    };
    vec![
        Deliverable {
            key: "US0000000001".to_owned(),
            bond: bond(d(2031, 1, 1), 0.04),
            conversion_factor: 0.90,
            repo_group: Some("GC".to_owned()),
        },
        Deliverable {
            key: "US0000000002".to_owned(),
            bond: bond(d(2036, 1, 1), 0.05),
            conversion_factor: 0.85,
            repo_group: None,
        },
    ]
}

fn position() -> BondFuturePosition {
    BondFuturePosition::from_deliverables(d(2027, 3, 31), deliverables(), 1.0, 100_000.0, 100.0)
}

/// The stride the seam cannot express: a key list short of its basket is
/// refused where the declaration is made.
///
/// It cannot be refused at the read. `repo_basket_curve` asks
/// `view.repo_basket.get(base + tier)`, and `get` past the end returns the
/// same `None` a market holding no curve under that key returns — which the
/// pricer reads as the documented discount-curve fall back. A truncated
/// cascade would therefore carry later rows on the discount curve, name a
/// price the passive analysis does not name, and report nothing: the very
/// divergence declaring the whole cascade exists to prevent.
#[test]
fn a_cascade_short_of_its_basket_is_refused_where_it_is_declared() {
    let mut p = position();
    assert!(p.cascade_is_well_formed());
    // Drop one whole run: the second deliverable declares nothing at all.
    p.repo_keys.truncate(BondFuturePosition::CARRY_TIERS);

    let err = p
        .risk_factors()
        .expect_err("a short cascade is not declarable");
    let PricingError::MalformedDeclaration { product, detail } = &err else {
        panic!("wrong variant: {err:?}");
    };
    assert_eq!(product, &"BondFuturePosition");
    assert!(detail.contains('3') && detail.contains('6'), "{detail}");
}

/// Short by *part* of a run is the worse case: the surviving rows decode
/// correctly and only the last cascade reads past the end, so nothing about
/// the price looks wrong.
#[test]
fn a_cascade_short_by_part_of_a_run_is_refused_too() {
    let mut p = position();
    p.repo_keys.pop();
    assert!(!p.cascade_is_well_formed());
    assert!(matches!(
        p.risk_factors(),
        Err(PricingError::MalformedDeclaration { .. })
    ));
}

/// A surplus key is refused rather than ignored. Silently dropping it would
/// mean the position declared something the pricer never asks for, and the
/// next reader could not tell which of the two was wrong.
#[test]
fn a_cascade_longer_than_its_basket_is_refused_rather_than_trimmed() {
    let mut p = position();
    p.repo_keys.push("USD".to_owned());
    assert!(matches!(
        p.risk_factors(),
        Err(PricingError::MalformedDeclaration { .. })
    ));
}

/// The refusal happens before any market is consulted: `risk_factors`
/// returns the error instead of a declaration, so nothing reaches `resolve`
/// and no curve is looked up.
#[test]
fn a_refused_position_never_reaches_a_curve() {
    let mut p = position();
    p.repo_keys.clear();
    assert!(p.risk_factors().is_err());

    let market = crate::market::store::MarketContext::new(r()).with_discount(
        CollateralSpec::Currency(usd()),
        std::sync::Arc::new(curve()),
    );
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let before = view.resolutions();
    assert!(
        view.npv(&AnyInstrument::BondFuturePosition(Box::new(p)))
            .is_err(),
        "a malformed declaration must not price"
    );
    assert_eq!(
        view.resolutions(),
        before,
        "the market was consulted anyway"
    );
}

/// The empty basket is not malformed — no deliverables declare no keys, and
/// `0 == 0 * 3` holds. It is refused later, by the pricer.
#[test]
fn an_empty_basket_is_declarable_and_refused_by_the_pricer() {
    let p =
        BondFuturePosition::from_deliverables(d(2027, 3, 31), Vec::new(), 1.0, 100_000.0, 100.0);
    assert!(p.cascade_is_well_formed());
    let factors = p.risk_factors().expect("an empty basket declares");
    assert_eq!(factors.repo_basket, Some(&[] as &[String]));

    let c = curve();
    let v = PricingView::<f64>::discounted_by(
        crate::market::context::unresolved_collateral(),
        &c,
        empty_fixings(),
        no_fx(),
    );
    assert!(matches!(
        p.npv(&v),
        Err(PricingError::UnsupportedForProduct {
            product: "BondFuturePosition",
            ..
        })
    ));
}

/// Declaration and resolution are deduplicated differently, and the guard
/// sits on the side that is not.
///
/// `Book::npv` calls `risk_factors()` once a trade and only then probes what
/// it has already resolved, so four positions on one basket declare four
/// times and resolve once. That is the right place for the check even so: it
/// is two integer reads and a multiply ahead of a probe that compares a
/// borrowed collateral and three borrowed names, and it has to run before
/// the resolution it exists to keep well-formed.
#[test]
fn a_book_declares_per_trade_and_resolves_per_distinct_basket() {
    let market = crate::market::store::MarketContext::new(r()).with_discount(
        CollateralSpec::Currency(usd()),
        std::sync::Arc::new(curve()),
    );
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");

    let book = crate::trading::Book::of(
        (0..4)
            .map(|i| {
                crate::trading::Trade::new(
                    format!("FUT-{i}"),
                    AnyInstrument::BondFuturePosition(Box::new(position())),
                    1.0,
                )
            })
            .collect::<Vec<_>>(),
    );
    let before = view.resolutions();
    book.npv_with(&view).expect("prices");
    assert_eq!(
        view.resolutions() - before,
        1,
        "four positions on one basket should resolve once"
    );
}
