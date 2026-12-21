//! The crate root carries what its own entry points need.
//!
//! A leg is built, a survival curve read and a
//! credit contract booked from root names alone — no module path.

use crate::common::d;
use helixrs::{
    CreditDefaultSwap, DayCountFraction, Direction, FlatHazard, LegTerms, PaymentRule, Period,
    PeriodUnit, Schedule, SurvivalProbability, cds_standard, ibor_leg_on_index,
};

/// The CMS pair, the option kind and the index template name from the root:
/// this compiles only if they do.
fn _named(_: helixrs::CmsRate<f64>, _: helixrs::OptionKind, _: helixrs::CreditIndexTemplate) {}

#[test]
fn a_leg_is_built_from_root_names() {
    let Some(helixrs::AnyIndex::Ibor(index)) =
        helixrs::statics::indices::registry::lookup("EUR-EURIBOR-6M")
    else {
        panic!("a registered term index")
    };
    let schedule = Schedule::builder(
        d(2026, 1, 6),
        d(2031, 1, 6),
        Period::new(6, PeriodUnit::Month),
        index.fixing_calendar.as_ref(),
    )
    .build()
    .expect("a schedule");
    let terms = LegTerms {
        notional: 1e7,
        day_count: DayCountFraction::Act360,
        currency: "EUR".parse().expect("a currency"),
        direction: Direction::Receive,
        payment: PaymentRule::none(),
    };
    let leg = ibor_leg_on_index(&schedule, &terms, &index, 1.0, 0.0);
    assert_eq!(leg.coupons().len(), 10);
}

#[test]
fn a_survival_curve_is_read_through_the_root_trait() {
    let curve =
        FlatHazard::new(d(2026, 1, 2), 0.02, DayCountFraction::Act365Fixed).expect("a curve");
    let view = curve.view::<f64>();
    let q = view.survival_probability(d(2027, 1, 2)).expect("reads");
    assert!((q - (-0.02_f64).exp()).abs() < 1e-12, "{q}");
}

#[test]
fn a_credit_contract_books_on_a_root_template() {
    let cds = CreditDefaultSwap::standard(
        &cds_standard(),
        d(2026, 5, 21),
        "ACME",
        "USD".parse().expect("a currency"),
        5,
        1e7,
    )
    .with_coupon(0.01)
    .build()
    .expect("a standard contract");
    assert_eq!(cds.maturity(), d(2031, 6, 20));
    let _ = helixrs::cdx_na_ig();
    let _ = helixrs::itraxx_europe();
}

/// The curve families a page builds by hand, the conventions a flat curve
/// states, the fit's form and weights, the presets and the named lookups —
/// each from the root alone.
#[test]
fn a_curve_page_imports_from_the_root() {
    use helixrs::{
        Compounding, FitWeights, FittedForm, FlatForward, Frequency, PiecewiseSurvival,
        RateConvention, calendar, index, presets,
    };
    let reference = d(2026, 10, 1);
    let convention = RateConvention::new(
        DayCountFraction::Act365Fixed,
        Compounding::Continuous,
        Frequency::Annual,
    );
    let flat = FlatForward::new(reference, 0.04, convention).expect("a flat curve");
    let _ = helixrs::Curve::Flat(flat);
    let survival = PiecewiseSurvival::new(
        reference,
        &[(d(2029, 10, 1), 0.96), (d(2031, 10, 1), 0.90)],
        DayCountFraction::Act365Fixed,
    )
    .expect("a survival curve");
    let _ = helixrs::Survival::Piecewise(survival);
    let _ = (FittedForm::NelsonSiegel, FitWeights::InverseDuration);
    let _ = (presets::DV01, presets::PAR_LADDER);
    assert!(index("USD-SOFR").is_some());
    assert!(calendar("USNY").is_ok());
    let _: Option<helixrs::PinnedCurve> = None;
    let _: Option<helixrs::FutureOptionVolSurface> = None;
    let _ = helixrs::Side::Payer;
    let _: Option<helixrs::RepoSpread> = None;
}

/// A holiday join is named by its members, the spelling `calendar` builds it
/// from; a business-day join, which no comma expression spells, is `Joint`.
#[test]
fn a_joint_calendar_is_named_by_its_members() {
    let joint = helixrs::calendar("KRSE,USNY").expect("a join");
    assert_eq!(joint.name(), "KRSE,USNY");
    let members = vec![
        helixrs::calendar("KRSE").expect("a centre"),
        helixrs::calendar("USNY").expect("a centre"),
    ];
    let either = helixrs::JointCalendar::new(members, helixrs::JointCalendarRule::JoinBusinessDays);
    assert_eq!(helixrs::Calendar::name(&either), "KRSE+USNY");
    // The name is not a lookup expression: `+` is outside a code's shape.
    assert!(helixrs::calendar("KRSE+USNY").is_err());
}

/// A flat curve is stated by its rate, as Python's `DiscountCurve.flat` is:
/// one continuously compounded zero rate on a day count.
#[test]
fn a_flat_curve_is_stated_by_its_rate() {
    use helixrs::YieldCurve;
    let reference = d(2026, 10, 1);
    let curve =
        helixrs::Curve::flat(reference, 0.04, DayCountFraction::Act365Fixed).expect("a curve");
    let date = d(2031, 10, 1);
    let t = DayCountFraction::Act365Fixed.year_fraction(reference, date);
    let read = curve.view::<f64>().discount(date).expect("reads");
    assert_eq!(read.to_bits(), (-0.04 * t).exp().to_bits());
    assert!(helixrs::Curve::flat(reference, f64::NAN, DayCountFraction::Act365Fixed).is_err());
}

/// The names the 0.0.1 docs reached through module paths, and the template
/// registry as `template_registry`, from the root alone.
#[test]
fn the_0_0_1_names_are_reachable_from_the_root() {
    use helixrs::{
        CsaSpec, DateGenerationRule, FutureTemplate, LagAdjustment, LinkerConvention, Period,
        PeriodContext, PeriodUnit, nds_calibration_instrument, template_registry,
    };
    let _: Option<(LagAdjustment, FutureTemplate, CsaSpec)> = None;
    let _ = (
        DateGenerationRule::Backward,
        LinkerConvention::UsTipsReal,
        PeriodContext::Simple,
    );

    let codes = template_registry::codes();
    assert!(
        codes.iter().any(|&(_, _, code)| code == "KRW-CD-NDS"),
        "{} codes",
        codes.len()
    );
    let nds = template_registry::lookup("KRW-CD-NDS").expect("a registered NDS template");
    let tenor = Period::new(2, PeriodUnit::Year);
    assert!(
        nds_calibration_instrument("KRW-CD-NDS", &nds, d(2026, 10, 1), tenor, 0.03, 1.0).is_ok()
    );
}

/// The contract terms the docs reached by module path after 0.0.1: a reader's
/// options, a cross-currency template's leg, a callable swap's holder, an index
/// ratio's interpolation and the period-by-period accumulated leg, each from
/// the root alone.
#[test]
fn a_root_products_contract_terms_are_at_the_root() {
    use helixrs::{
        AccrualCompounding, AnyTemplate, CallableBy, Direction, IndexInterpolation, PartySelector,
        ReadOptions, XccyLegSide, XccySwapTemplate, accumulated_fixed_leg_by_period,
        template_registry,
    };
    let _: Option<helixrs::CallableSwap> = None;
    let options = ReadOptions {
        party: PartySelector::First,
        ..ReadOptions::default()
    };
    assert!(matches!(options.party, PartySelector::First));
    let _ = (CallableBy::Holder, IndexInterpolation::Month);

    let Some(AnyTemplate::Xccy(xccy)) = template_registry::lookup("ARS-USD-NDCCS") else {
        panic!("a registered cross-currency template")
    };
    let _: &XccySwapTemplate = &xccy;
    assert_ne!(
        xccy.leg(XccyLegSide::Leg1).currency,
        xccy.leg(XccyLegSide::Leg2).currency
    );

    let yearly = accumulated_fixed_leg_by_period(
        "EUR".parse().expect("a currency"),
        d(2026, 10, 1),
        d(2029, 10, 1),
        Period::new(1, PeriodUnit::Year),
        1e7,
        0.03,
        DayCountFraction::Act360,
        AccrualCompounding::Compounded,
        Direction::Receive,
    )
    .expect("a leg");
    assert!(!yearly.coupons().is_empty());
}
