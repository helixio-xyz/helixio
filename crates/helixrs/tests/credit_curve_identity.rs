//! A credit curve is keyed by reference entity and
//! currency, or by index and version, so one issuer's tiers and currencies
//! and one index's versions sit side by side in a market; the identity has
//! no defaults, the contract template supplies them; and every row, selector
//! and refusal spells the same identity back.
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.

use crate::common::credit::{discount, trade_date};
use crate::common::{d, eur, usd};
use std::sync::Arc;

use helixrs::statics::templates::credit::{cds_standard, cds_standard_europe, cdx_na_ig};
use helixrs::{
    AnyInstrument, Book, CollateralSpec, CreditCurveId, CreditDefaultSwap, CreditEvent,
    CreditIndexId, CurveId, DayCountFraction, DocClause, FlatHazard, IndexCreditDefaultSwap,
    MarketContext, Priceable, PricingError, PricingRiskFactors, Scenario, Selector, Seniority,
    Shift, Survival, Trade, recovery_sensitivities,
};

const SENIOR: &str = "ACME/SeniorUnSec/XR14/USD";
const SUB: &str = "ACME/SubTier2/XR14/USD";
const SENIOR_EUR: &str = "ACME/SeniorUnSec/XR14/EUR";
const NOTIONAL: f64 = 10_000_000.0;

fn id(spelling: &str) -> CreditCurveId {
    spelling.parse().expect("a credit identity")
}
fn flat(hazard: f64) -> Arc<Survival> {
    Arc::new(Survival::FlatHazard(
        FlatHazard::new(trade_date(), hazard, DayCountFraction::Act365Fixed).expect("curve"),
    ))
}
/// Discounting in both currencies and no credit: each test pins the curves
/// whose identities it is about.
fn base() -> MarketContext {
    MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(discount()))
}

fn senior_cds() -> CreditDefaultSwap {
    CreditDefaultSwap::standard(&cds_standard(), trade_date(), "ACME", usd(), 5, NOTIONAL)
        .with_coupon(0.01)
        .build()
        .expect("a standard contract")
}
/// The same contract on another tier: stated through the one constructor
/// that takes the full identity.
fn sub_cds() -> CreditDefaultSwap {
    CreditDefaultSwap::standard(
        &cds_standard(),
        trade_date(),
        id(SUB),
        usd(),
        senior_cds().maturity(),
        NOTIONAL,
    )
    .with_coupon(0.01)
    .build()
    .expect("a standard contract")
}
fn index(series: u32) -> IndexCreditDefaultSwap {
    IndexCreditDefaultSwap::standard(&cdx_na_ig(), trade_date(), series, 5, NOTIONAL, true)
}

fn npv_cds(product: &CreditDefaultSwap, market: &MarketContext) -> Result<f64, PricingError> {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let resolved = view.resolve(&product.risk_factors()?)?;
    product.npv(&resolved)
}
fn npv_index(
    product: &IndexCreditDefaultSwap,
    market: &MarketContext,
) -> Result<f64, PricingError> {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let resolved = view.resolve(&product.risk_factors()?)?;
    product.npv(&resolved)
}

// --- two curves per issuer, two currencies, two versions --------------------------

#[test]
fn two_curves_on_one_issuer_are_both_held_and_each_contract_reads_its_own() {
    let both = base()
        .with_credit_curve(id(SENIOR), flat(0.02), Some(0.40))
        .with_credit_curve(id(SUB), flat(0.06), Some(0.20));
    let rows = both.contents();
    assert!(rows.contains(&("credit", SENIOR.to_owned())), "{rows:?}");
    assert!(rows.contains(&("credit", SUB.to_owned())), "{rows:?}");

    let senior_only = base().with_credit_curve(id(SENIOR), flat(0.02), Some(0.40));
    let sub_only = base().with_credit_curve(id(SUB), flat(0.06), Some(0.20));
    let senior = npv_cds(&senior_cds(), &both).expect("resolves the senior curve");
    let sub = npv_cds(&sub_cds(), &both).expect("resolves the subordinated curve");
    assert_eq!(
        senior,
        npv_cds(&senior_cds(), &senior_only).expect("prices")
    );
    assert_eq!(sub, npv_cds(&sub_cds(), &sub_only).expect("prices"));
    assert!((senior - sub).abs() > 1.0, "{senior} vs {sub}");
}

#[test]
fn two_currencies_on_one_issuer_resolve_apart_and_risk_apart() {
    let market = base()
        .with_credit_curve(id(SENIOR), flat(0.02), Some(0.40))
        .with_credit_curve(id(SENIOR_EUR), flat(0.03), Some(0.40));
    let in_eur =
        CreditDefaultSwap::standard(&cds_standard(), trade_date(), "ACME", eur(), 5, NOTIONAL)
            .with_coupon(0.01)
            .build()
            .expect("a standard contract");
    assert_eq!(in_eur.credit.to_string(), SENIOR_EUR);
    let usd_only = base().with_credit_curve(id(SENIOR), flat(0.02), Some(0.40));
    let eur_only = base().with_credit_curve(id(SENIOR_EUR), flat(0.03), Some(0.40));
    assert_eq!(
        npv_cds(&senior_cds(), &market).expect("prices"),
        npv_cds(&senior_cds(), &usd_only).expect("prices")
    );
    assert_eq!(
        npv_cds(&in_eur, &market).expect("prices"),
        npv_cds(&in_eur, &eur_only).expect("prices")
    );

    // Neither is confused with the other in a risk row: the market's two
    // curves are two rows, and each contract's recovery risk lands on its
    // own identity's row while the other stays at zero.
    for (contract, own, other) in [
        (senior_cds(), SENIOR, SENIOR_EUR),
        (in_eur, SENIOR_EUR, SENIOR),
    ] {
        let book = Book::new().with(Trade::new("cds", AnyInstrument::Cds(contract), 1.0));
        let rows = recovery_sensitivities(&book, &market, 0.01).expect("bumps");
        let row = |key: &str| rows.iter().find(|(k, _)| k == key).map(|(_, v)| *v);
        assert!(
            row(own).expect("a row for the contract's curve") < 0.0,
            "{rows:?}"
        );
        assert_eq!(row(other), Some(0.0), "{rows:?}");
    }
}

#[test]
fn two_versions_of_one_index_are_two_curves() {
    let original = index(45);
    assert_eq!(
        original.index(),
        Some(&CreditIndexId::new("CDX.NA.IG".to_owned(), 45, 1))
    );
    let (after, _) = original
        .after_credit_event(&CreditEvent {
            entity: "ONE-OF-125".to_owned(),
            weight: 1.0 / 125.0,
            auction_recovery: 0.40,
            event_date: d(2026, 7, 10),
        })
        .expect("a credit event");
    assert_eq!(after.index().map(|i| i.version), Some(2));
    assert_eq!(after.cds.credit.to_string(), "CDX.NA.IG.45v2");

    let v1 = id("CDX.NA.IG.45v1");
    let v2 = id("CDX.NA.IG.45v2");
    let both = base()
        .with_credit_curve(v1.clone(), flat(0.012), Some(0.40))
        .with_credit_curve(v2.clone(), flat(0.030), Some(0.40));
    let v1_only = base().with_credit_curve(v1, flat(0.012), Some(0.40));
    let v2_only = base().with_credit_curve(v2, flat(0.030), Some(0.40));
    assert_eq!(
        npv_index(&original, &both).expect("prices"),
        npv_index(&original, &v1_only).expect("prices")
    );
    assert_eq!(
        npv_index(&after, &both).expect("prices"),
        npv_index(&after, &v2_only).expect("prices")
    );
    let refused = npv_index(&after, &v1_only).expect_err("v2 is not held");
    assert_eq!(
        refused.missing_input(),
        Some(("credit", "CDX.NA.IG.45v2".to_owned()))
    );
    let text = refused.to_string();
    assert!(text.contains("credit(CDX.NA.IG.45v1)"), "{text}");
}

// --- the template supplies the tier; the identity has none -----------------------

#[test]
fn the_standard_contract_spells_its_curve_from_the_template() {
    assert_eq!(senior_cds().credit.to_string(), SENIOR);
    let european = CreditDefaultSwap::standard(
        &cds_standard_europe(),
        trade_date(),
        "ACME",
        eur(),
        5,
        NOTIONAL,
    )
    .with_coupon(0.01)
    .build()
    .expect("a standard contract");
    assert_eq!(european.credit.to_string(), "ACME/SeniorUnSec/MM14/EUR");
    assert_eq!(cds_standard().seniority, Seniority::SeniorUnSec);
    assert_eq!(cds_standard().doc_clause, DocClause::XR14);
    assert_eq!(cds_standard_europe().doc_clause, DocClause::MM14);
    assert_eq!(cdx_na_ig().cds.doc_clause, DocClause::XR14);
    // The index template builds the first version; the family is its own.
    assert_eq!(index(46).cds.credit.to_string(), "CDX.NA.IG.46v1");
}

#[test]
fn a_bare_entity_is_refused_wherever_a_curve_is_named() {
    for bad in ["credit(ACME)", "credit(CDX.NA.IG.45)"] {
        let err = bad.parse::<CurveId>().expect_err(bad).to_string();
        assert!(err.contains("ENTITY/SENIORITY/DOCCLAUSE/CCY"), "{err}");
        assert!(err.contains("FAMILY.SERIESvVERSION"), "{err}");
    }
    let err = "credit_quotes(ACME)"
        .parse::<Selector>()
        .expect_err("no tier")
        .to_string();
    assert!(err.contains("FAMILY.SERIESvVERSION"), "{err}");
    let clause = "ACME/SeniorUnSec/XR03/USD"
        .parse::<CreditCurveId>()
        .expect_err("no such clause")
        .to_string();
    assert!(
        clause.contains("XR03") && clause.contains("MM14"),
        "{clause}"
    );
}

// --- rows, selectors and refusals spell the identity ------------------------------

#[test]
fn a_recovery_row_respells_into_the_selector_that_moves_the_curve() {
    let market = base().with_credit_curve(id(SENIOR), flat(0.02), Some(0.40));
    let book = Book::new().with(Trade::new("cds", AnyInstrument::Cds(senior_cds()), 1.0));
    let rows = recovery_sensitivities(&book, &market, 0.01).expect("bumps");
    let (key, _) = rows.first().expect("one row");
    assert_eq!(
        format!("credit_quotes({key})")
            .parse::<Selector>()
            .expect("a selector"),
        Selector::credit_quotes(id(SENIOR))
    );
    assert_eq!(
        format!("credit({key})")
            .parse::<CurveId>()
            .expect("a curve id"),
        CurveId::Credit(id(SENIOR))
    );
}

#[test]
fn only_the_named_tier_moves_under_a_scenario() {
    let market = base()
        .with_credit_curve(id(SENIOR), flat(0.02), Some(0.40))
        .with_credit_curve(id(SUB), flat(0.06), Some(0.20));
    let senior_wider = market
        .under(
            &Scenario::new("senior").with(
                format!("credit({SENIOR})")
                    .parse::<Selector>()
                    .expect("a selector"),
                Shift::Parallel(0.0010),
            ),
        )
        .expect("applies");
    let sub_before = npv_cds(&sub_cds(), &market).expect("prices");
    let senior_before = npv_cds(&senior_cds(), &market).expect("prices");
    assert_eq!(
        npv_cds(&sub_cds(), &senior_wider).expect("prices"),
        sub_before
    );
    assert!(npv_cds(&senior_cds(), &senior_wider).expect("prices") > senior_before);
}

#[test]
fn the_refusal_names_the_missing_identity_and_lists_the_held_ones() {
    let senior_only = base().with_credit_curve(id(SENIOR), flat(0.02), Some(0.40));
    let refused =
        npv_cds(&sub_cds(), &senior_only).expect_err("the subordinated curve is not held");
    assert_eq!(refused.missing_input(), Some(("credit", SUB.to_owned())));
    let text = refused.to_string();
    assert!(text.contains(&format!("credit({SUB})")), "{text}");
    assert!(text.contains(&format!("credit({SENIOR})")), "{text}");
}

/// The template reads a reference spelling — a bare entity on its standard
/// tier and clause, a full spelling as given — and a note on a stated tier is
/// built on it, priced against that tier's curve and refused against another.
#[test]
fn a_note_states_its_tier_at_construction() {
    let template = cds_standard();
    assert_eq!(
        template.reference("ACME").expect("a bare entity"),
        helixrs::ReferenceEntity::new("ACME", Seniority::SeniorUnSec, DocClause::XR14)
    );
    assert!(template.reference("ACME/Nowhere/XR14").is_err());
    let sub = template
        .reference("ACME/SubTier2/XR14")
        .expect("a full spelling")
        .in_currency(usd());
    assert_eq!(sub.to_string(), SUB);
    let note = helixrs::CreditLinkedNote::standard_on(
        &template,
        trade_date(),
        sub,
        usd(),
        d(2031, 6, 20),
        1_000_000.0,
        0.02,
    );
    let price =
        |m: &MarketContext| m.priced(&note.risk_factors().expect("declares"), |v| note.npv(v));
    let on_sub = base().with_credit_curve(id(SUB), flat(0.03), Some(0.4));
    assert!(price(&on_sub).expect("prices on its tier").is_finite());
    let on_senior = base().with_credit_curve(id(SENIOR), flat(0.03), Some(0.4));
    assert!(price(&on_senior).is_err());
}
