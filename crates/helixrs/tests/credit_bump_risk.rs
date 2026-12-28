//! Correlation and recovery risk, verified.
//!
//! Base correlation and market recovery each carry rows in the AD risk
//! vector — one per quoted base-correlation point on the correlation axis,
//! one per entity's market recovery on the recovery axis. Beside them are the
//! bump analytics, keyed by the input's identity: a credit index's skew moved
//! in parallel, an entity's recovery moved with its survival curve held; their
//! first order is the AD rows. With the curve held, a CDS's protection leg is linear
//! in `1 − R`, so a protection buyer's recovery risk is exactly minus the
//! zero-recovery protection leg per unit of recovery,
//! `−N·P(t_v)∫P dQ`, and the central difference recovers it to rounding.
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.

use crate::common::credit::{cid, discount, trade_date};
use crate::common::usd;
use std::sync::Arc;

use helixrs::statics::templates::credit::{cds_standard, cdx_na_ig};
use helixrs::{
    AnyInstrument, BaseCorrelation, Book, CdoTranche, CollateralSpec, CreditBumpError,
    CreditDefaultSwap, DayCountFraction, FlatHazard, MarketContext, PricingRiskFactors, Survival,
    Trade, correlation_sensitivities, recovery_sensitivities,
};
use helixrs::{MarketInputId, RiskAxis};

const INDEX_ID: &str = "CDX.NA.IG.46v1";
const ENTITY: &str = "ACME";

fn flat(hazard: f64) -> Survival {
    Survival::FlatHazard(
        FlatHazard::new(trade_date(), hazard, DayCountFraction::Act365Fixed).expect("curve"),
    )
}

fn market() -> MarketContext {
    MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_credit_curve(INDEX_ID.parse().unwrap(), Arc::new(flat(0.012)), Some(0.40))
        .with_credit_curve(cid(ENTITY), Arc::new(flat(0.020)), Some(0.40))
        .with_base_correlation(
            INDEX_ID.parse().unwrap(),
            Arc::new(
                BaseCorrelation::new(&[(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)]).expect("curve"),
            ),
        )
}

fn tranche(attach: f64, detach: f64) -> AnyInstrument {
    AnyInstrument::CdoTranche(Box::new(
        CdoTranche::standard(
            &cdx_na_ig(),
            trade_date(),
            46,
            5,
            10_000_000.0,
            attach,
            detach,
            0.01,
            true,
        )
        .expect("well formed"),
    ))
}

fn equity_tranche() -> AnyInstrument {
    tranche(0.0, 0.03)
}

fn cds() -> CreditDefaultSwap {
    CreditDefaultSwap::standard(
        &cds_standard(),
        trade_date(),
        ENTITY,
        usd(),
        5,
        10_000_000.0,
    )
    .with_coupon(0.01)
    .build()
    .expect("a standard contract")
}

fn book(trades: Vec<(&str, AnyInstrument)>) -> Book {
    trades.into_iter().fold(Book::new(), |b, (id, product)| {
        b.with(Trade::new(id, product, 1.0))
    })
}

fn row(rows: &[(String, f64)], key: &str) -> f64 {
    rows.iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| *v)
        .expect("a row for the key")
}

// --- correlation ------------------------------------------------------------------

#[test]
fn a_tranche_reports_correlation_risk_and_a_cds_does_not() {
    let m = market();
    let tranche_book = book(vec![("EQ", equity_tranche())]);
    let rows = correlation_sensitivities(&tranche_book, &m, 0.01).expect("bumps");
    assert_eq!(rows.len(), 1);
    let central = row(&rows, INDEX_ID);
    assert!(
        central.abs() > 1.0,
        "an equity tranche is correlation-sensitive: {central}"
    );

    // Its sign is the one-sided move's.
    let value = |mk: &MarketContext| {
        let lifted = mk.lift::<f64>();
        tranche_book
            .npv_with(&mk.view(&lifted).expect("layout"))
            .expect("values")
    };
    let up = m.clone().with_base_correlation(
        INDEX_ID.parse().unwrap(),
        Arc::new(
            m.base_correlation(&INDEX_ID.parse().unwrap())
                .expect("pinned")
                .shifted(0.01)
                .expect("in range"),
        ),
    );
    assert_eq!(central.signum(), (value(&up) - value(&m)).signum());

    let cds_book = book(vec![("CDS", AnyInstrument::Cds(cds()))]);
    let rows = correlation_sensitivities(&cds_book, &m, 0.01).expect("bumps");
    assert_eq!(row(&rows, INDEX_ID), 0.0);
}

/// The detachments, in basis points, a book's AD correlation risk lands on.
fn correlation_nodes(b: &Book) -> Vec<(u32, f64)> {
    let (_, risk) = b.risk_on(&market()).expect("values and risks");
    risk.on_axis(RiskAxis::Correlation)
        .iter()
        .map(|e| match &e.id {
            MarketInputId::BaseCorrelationNode {
                index,
                detachment_bp,
            } => {
                assert_eq!(index.to_string(), INDEX_ID);
                (*detachment_bp, e.value)
            }
            other => panic!("{other} on the correlation axis"),
        })
        .collect()
}

#[test]
fn correlation_risk_is_a_row_per_detachment_the_tranche_reads() {
    // An equity tranche reads its detachment only; a mezzanine reads both
    // its points, with opposite signs — the two base tranches it is the
    // difference of. The 15% point is read by neither.
    let equity = correlation_nodes(&book(vec![("EQ", equity_tranche())]));
    assert_eq!(equity.iter().map(|e| e.0).collect::<Vec<_>>(), [300]);
    let mezzanine = correlation_nodes(&book(vec![("MZ", tranche(0.03, 0.07))]));
    assert_eq!(
        mezzanine.iter().map(|e| e.0).collect::<Vec<_>>(),
        [300, 700]
    );
    assert!(
        mezzanine[0].1.signum() != mezzanine[1].1.signum(),
        "{mezzanine:?}"
    );
    // A CDS reads no correlation.
    assert!(correlation_nodes(&book(vec![("CDS", AnyInstrument::Cds(cds()))])).is_empty());
}

#[test]
fn the_correlation_ladder_sums_to_the_parallel_bump() {
    // A parallel shift moves every point by the same amount, so the bump
    // analytic over a small shift is the AD ladder's sum times the shift.
    for (name, product) in [("EQ", equity_tranche()), ("MZ", tranche(0.03, 0.07))] {
        let b = book(vec![(name, product)]);
        let ladder: f64 = correlation_nodes(&b).iter().map(|e| e.1).sum();
        let h = 1e-5;
        let bumped = row(
            &correlation_sensitivities(&b, &market(), h).expect("bumps"),
            INDEX_ID,
        ) / h;
        assert!(
            (ladder - bumped).abs() <= 1e-6 * bumped.abs(),
            "{name}: AD {ladder} against the bump's {bumped}"
        );
    }
}

#[test]
fn a_zero_correlation_has_a_finite_ladder() {
    // √ρ has an infinite slope at zero: the kernel switches the loading off
    // there rather than handing back a NaN adjoint for every row.
    let m = market().with_base_correlation(
        INDEX_ID.parse().unwrap(),
        Arc::new(BaseCorrelation::flat(0.0).expect("curve")),
    );
    let (value, risk) = book(vec![("EQ", equity_tranche())])
        .risk_on(&m)
        .expect("values and risks");
    assert!(value.is_finite());
    assert!(
        risk.entries().iter().all(|e| e.value.is_finite()),
        "{risk:?}"
    );
}

#[test]
fn a_correlation_bump_out_of_range_names_the_index() {
    let err = correlation_sensitivities(&book(vec![("EQ", equity_tranche())]), &market(), 0.5)
        .expect_err("0.55 + 0.5 leaves [0, 1)");
    assert!(matches!(&err, CreditBumpError::Correlation { index, .. } if index == INDEX_ID));
    assert!(err.to_string().contains(INDEX_ID), "{err}");
}

// --- recovery --------------------------------------------------------------------

#[test]
fn a_protection_buyers_recovery_risk_is_the_zero_recovery_protection_leg() {
    let m = market();
    let bought = cds();
    let rows = recovery_sensitivities(
        &book(vec![("CDS", AnyInstrument::Cds(bought.clone()))]),
        &m,
        0.01,
    )
    .expect("bumps");
    // One row per entity with a market recovery, in store order.
    assert_eq!(
        rows.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
        vec![cid(ENTITY).to_string(), INDEX_ID.to_owned()]
    );
    assert_eq!(row(&rows, INDEX_ID), 0.0, "nothing references the index");

    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bought.risk_factors().expect("declares"))
        .expect("resolves");
    let protection = bought.diagnostics(&resolved).expect("prices").protection;
    let expected = -protection / (1.0 - 0.40) * 0.01;
    let got = row(&rows, &cid(ENTITY).to_string());
    assert!(got < 0.0);
    assert!(
        (got - expected).abs() < 1e-6 * expected.abs(),
        "{got} vs {expected}"
    );
}

#[test]
fn a_contractual_recovery_does_not_move() {
    let fixed = cds().with_fixed_recovery(0.40);
    let rows = recovery_sensitivities(
        &book(vec![("CDS", AnyInstrument::Cds(fixed))]),
        &market(),
        0.01,
    )
    .expect("bumps");
    assert_eq!(row(&rows, &cid(ENTITY).to_string()), 0.0);
}

#[test]
fn a_recovery_bump_out_of_range_names_the_entity() {
    let err = recovery_sensitivities(
        &book(vec![("CDS", AnyInstrument::Cds(cds()))]),
        &market(),
        0.7,
    )
    .expect_err("0.40 + 0.7 leaves [0, 1)");
    assert!(
        matches!(&err, CreditBumpError::Recovery { entity, .. } if *entity == cid(ENTITY).to_string())
    );
}

// --- recovery in the AD risk vector ------------------------------------------------

/// The book's AD recovery rows, by entity.
fn recovery_rows(b: &Book, m: &MarketContext) -> Vec<(String, f64)> {
    let (_, risk) = b.risk_on(m).expect("values and risks");
    risk.on_axis(RiskAxis::Recovery)
        .iter()
        .map(|e| match &e.id {
            MarketInputId::Recovery { credit } => (credit.to_string(), e.value),
            other => panic!("{other} on the recovery axis"),
        })
        .collect()
}

#[test]
fn the_recovery_row_is_the_bump_analytics_first_order() {
    // A CDS on the entity and a tranche on the index: each reports one row,
    // on the entity it settles default against, and it agrees with the bump
    // analytic over a small move — both hold the survival curve.
    let m = market();
    let (acme, index) = (cid(ENTITY).to_string(), INDEX_ID.to_owned());
    for (name, product, entity) in [
        ("CDS", AnyInstrument::Cds(cds()), acme.as_str()),
        ("MZ", tranche(0.03, 0.07), index.as_str()),
    ] {
        let b = book(vec![(name, product)]);
        let rows = recovery_rows(&b, &m);
        assert_eq!(rows.len(), 1, "{name}: {rows:?}");
        assert_eq!(rows[0].0, entity);
        let h = 1e-5;
        let bumped = row(&recovery_sensitivities(&b, &m, h).expect("bumps"), entity) / h;
        assert!(
            (rows[0].1 - bumped).abs() <= 1e-6 * bumped.abs(),
            "{name}: AD {} against the bump's {bumped}",
            rows[0].1
        );
    }
}

#[test]
fn a_contractual_recovery_has_no_row() {
    let fixed = cds().with_fixed_recovery(0.40);
    assert!(recovery_rows(&book(vec![("CDS", AnyInstrument::Cds(fixed))]), &market()).is_empty());
}

/// Only the trades that name a credit are valued again under its bump, and
/// the row is still the whole book's difference to the bit.
#[test]
fn a_bump_row_is_the_whole_books_difference() {
    let m = market();
    let b = book(vec![
        ("CDS-1", AnyInstrument::Cds(cds())),
        ("EQUITY", equity_tranche()),
        ("CDS-2", AnyInstrument::Cds(cds())),
        ("MEZZ", tranche(0.03, 0.07)),
    ]);
    let value = |m: &MarketContext| b.npv_on(m).expect("prices");
    let half = |up: &MarketContext, down: &MarketContext| (value(up) - value(down)) / 2.0;

    let rows = correlation_sensitivities(&b, &m, 0.01).expect("bumps");
    for (index, curve) in m.base_correlations() {
        let at = |h: f64| {
            m.clone().with_base_correlation(
                index.clone(),
                std::sync::Arc::new(curve.shifted(h).expect("in range")),
            )
        };
        let whole = half(&at(0.01), &at(-0.01));
        assert_eq!(row(&rows, &index.to_string()).to_bits(), whole.to_bits());
    }
    let rows = recovery_sensitivities(&b, &m, 0.01).expect("bumps");
    assert!(!rows.is_empty());
    for (credit, curve, recovery) in m.credit_curves() {
        let Some(recovery) = recovery else { continue };
        let at = |h: f64| {
            m.clone()
                .with_credit_curve(credit.clone(), curve.clone(), Some(recovery + h))
        };
        let whole = half(&at(0.01), &at(-0.01));
        assert_eq!(row(&rows, &credit.to_string()).to_bits(), whole.to_bits());
    }
}

#[test]
fn a_zero_market_recovery_keeps_its_row() {
    // At a zero recovery the protection leg still moves with it: the row is
    // the zero-recovery protection leg, not dropped with the leg's weight.
    let m = MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_credit_curve(cid(ENTITY), Arc::new(flat(0.020)), Some(0.0));
    let bought = cds();
    let rows = recovery_rows(&book(vec![("CDS", AnyInstrument::Cds(bought.clone()))]), &m);
    // A central bump cannot straddle zero, so the check is the closed form:
    // `∂V/∂R = −protection / (1 − R)`, the whole protection leg at R = 0.
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bought.risk_factors().expect("declares"))
        .expect("resolves");
    let protection = bought.diagnostics(&resolved).expect("prices").protection;
    assert_eq!(rows.len(), 1);
    assert!(protection > 0.0);
    assert!(
        (rows[0].1 + protection).abs() <= 1e-9 * protection,
        "{rows:?} vs {protection}"
    );
}
