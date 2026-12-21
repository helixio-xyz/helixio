//! Structured credit under correlation, verified against recorded
//! figures at full precision: the base
//! correlation store, the basket declaration, the CDO tranche capital
//! structure and its correlation ladder, the nth-to-default basket and its
//! ladder, typed validation, and cross-mode identity.
//!
//! # The reference fixtures
//!
//! Trade date 2026-05-21, flat 3% discount (zero rates at 2032-06-20 and
//! 2037-06-20), 40% recovery. **Tranches**: 5Y
//! CDX.NA.IG.46 on a 10,000,000 pool, flat 1.2% hazard, base correlation
//! 3% → 0.28, 7% → 0.42, 15% → 0.55; equity / mezzanine / senior at 100 bp:
//! fair **0.1805387842010216 / 0.02681668436588518 / 0.002324967528012543**,
//! protection **172,982.40039442826 / 50,266.122057414315 /
//! 106,228.6907340744**, values 163,400.95 / 31,521.78 / −350,675.29.
//! **Basket**: A / B / C at 0.8 / 1.2 / 2.0 % hazard,
//! ρ = 0.30, 10,000,000 at 100 bp: ranks **486,431.00687505427 /
//! −349,495.15131211234 / −479,478.59144000895**, protection
//! 937,055.9835279335 / 139,068.86982082122 / 13,666.12114783069.
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.
//! Where a figure was pinned under an earlier numerical scheme, its test says
//! so and states the difference.

use crate::common::credit::{discount, trade_date};
use crate::common::pricing::{every_mode, npv, with_view};
use crate::common::{d, usd};
use helixrs::MarketInputId;
use std::sync::Arc;

use helixrs::statics::templates::credit::{cds_standard, cdx_na_ig};
use helixrs::{DayCountFraction, FlatHazard, Survival};

use helixrs::{
    BaseCorrelation, CdoTranche, CollateralSpec, CreditError, MarketContext, NthToDefaultSwap,
    Priceable, PricingError, PricingRiskFactors,
};

/// A single name's identity on the standard North American tier and clause.
fn cid(name: &str) -> helixrs::CreditCurveId {
    if let Ok(id) = name.parse::<helixrs::CreditCurveId>() {
        return id;
    }
    format!("{name}/SeniorUnSec/XR14/USD")
        .parse()
        .expect("a credit identity")
}

const POOL: f64 = 10_000_000.0;
const INDEX_ID: &str = "CDX.NA.IG.46v1";

fn flat(hazard: f64) -> Survival {
    Survival::FlatHazard(
        FlatHazard::new(trade_date(), hazard, DayCountFraction::Act365Fixed).expect("curve"),
    )
}

fn fixture_correlation() -> BaseCorrelation {
    BaseCorrelation::new(&[(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)]).expect("curve")
}

fn tranche_market(correlation: BaseCorrelation) -> MarketContext {
    MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_credit_curve(INDEX_ID.parse().unwrap(), Arc::new(flat(0.012)), Some(0.40))
        .with_base_correlation(INDEX_ID.parse().unwrap(), Arc::new(correlation))
}

fn tranche(attach: f64, detach: f64, spread: f64) -> CdoTranche {
    CdoTranche::standard(
        &cdx_na_ig(),
        trade_date(),
        46,
        5,
        POOL,
        attach,
        detach,
        spread,
        true,
    )
    .expect("well formed")
}

fn basket_market(recoveries: &[(&str, f64)]) -> MarketContext {
    let mut m = MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()));
    for (name, hazard) in [("A", 0.008), ("B", 0.012), ("C", 0.020)] {
        let recovery = recoveries
            .iter()
            .find(|(n, _)| *n == name)
            .map_or(0.40, |(_, r)| *r);
        m = m.with_credit_curve(cid(name), Arc::new(flat(hazard)), Some(recovery));
    }
    m
}

fn basket(n: usize, rho: f64, spread: f64) -> NthToDefaultSwap {
    NthToDefaultSwap::standard(
        &cds_standard(),
        trade_date(),
        vec![cid("A"), cid("B"), cid("C")],
        n,
        usd(),
        5,
        POOL,
        spread,
        rho,
        true,
    )
    .expect("well formed")
}

// --- the store and the seam ------------------------------------------------------

#[test]
fn base_correlation_reads_and_refuses() {
    let curve = fixture_correlation();
    for (attachment, expected) in [
        (0.03, 0.28),
        (0.05, 0.35),
        (0.07, 0.42),
        (0.10, 0.46875),
        (0.15, 0.55),
        (0.50, 0.55),
    ] {
        assert!(
            (curve.correlation(attachment) - expected).abs() < 1e-15,
            "{attachment}"
        );
    }
    assert!(BaseCorrelation::new(&[(0.03, 1.0)]).is_err());
    assert!(BaseCorrelation::new(&[(0.07, 0.4), (0.03, 0.3)]).is_err());
    // A tranche resolved against a market without a curve fails naming the index.
    let bare = MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_credit_curve(INDEX_ID.parse().unwrap(), Arc::new(flat(0.012)), Some(0.40));
    let lifted = bare.lift::<f64>();
    let view = bare.view(&lifted).expect("layout");
    match view.resolve(&tranche(0.0, 0.03, 0.01).risk_factors().expect("declares")) {
        Err(PricingError::MissingBaseCorrelation { index }) => {
            assert_eq!(index.to_string(), INDEX_ID);
        }
        other => panic!("wrong outcome: {other:?}"),
    }
}

#[test]
fn a_basket_resolves_every_constituent() {
    let full = basket_market(&[]);
    with_view(&basket(1, 0.30, 0.01), &full, |v| {
        assert_eq!(v.basket.len(), 3);
    });
    let missing_c = MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_credit_curve(
            "A/SeniorUnSec/XR14/USD".parse().unwrap(),
            Arc::new(flat(0.008)),
            Some(0.40),
        )
        .with_credit_curve(
            "B/SeniorUnSec/XR14/USD".parse().unwrap(),
            Arc::new(flat(0.012)),
            Some(0.40),
        );
    let lifted = missing_c.lift::<f64>();
    let view = missing_c.view(&lifted).expect("layout");
    match view.resolve(&basket(1, 0.30, 0.01).risk_factors().expect("declares")) {
        Err(PricingError::MissingCurve { key, .. }) => assert!(key.contains('C'), "{key}"),
        other => panic!("wrong outcome: {other:?}"),
    }
}

// --- the tranches -------------------------------------------------------------------

/// The reference figures integrate the capped loss on a fixed 128-node
/// grid, whose kink error is up to 5e-4 relative per expected loss — the
/// equity leg reads 172,982.40 there against 172,806.17 here, which a
/// 400,001-point Simpson integration of the same model confirms to 1e-10. The
/// pool total is correlation-free and agrees.
#[test]
fn the_capital_structure_reproduces() {
    let m = tranche_market(fixture_correlation());
    for (attach, detach, fair_ref, protection_ref, value_ref) in [
        (
            0.00,
            0.03,
            0.180_357_855_197_033_76,
            172_806.165_801_294_47,
            163_224.87,
        ),
        (
            0.03,
            0.07,
            0.027_024_654_424_254_935,
            50_658.337_718_858_87,
            31_913.11,
        ),
        (
            0.07,
            1.00,
            0.002_320_244_151_457_498_4,
            106_012.709_665_763_57,
            -350_890.54,
        ),
    ] {
        let t = tranche(attach, detach, 0.01);
        let fair = with_view(&t, &m, |v| t.par_rate(v).expect("prices"));
        assert!(
            (fair - fair_ref).abs() < 1e-14,
            "[{attach}, {detach}] fair {fair} vs {fair_ref}"
        );
        // At zero spread the buyer's value is the protection leg.
        let protection = npv(&tranche(attach, detach, 0.0), &m);
        assert!(
            (protection - protection_ref).abs() < 1e-6,
            "[{attach}, {detach}] protection {protection}"
        );
        let value = npv(&t, &m);
        assert!(
            (value - value_ref).abs() < 5e-3,
            "[{attach}, {detach}] value {value} vs {value_ref}"
        );
        // Fair means worthless.
        assert!(npv(&tranche(attach, detach, fair), &m).abs() < 1e-6);
    }
    // An upfront paid by the buyer lowers the buyer's value by its cash on
    // the tranche notional.
    let equity = tranche(0.0, 0.03, 0.05);
    let with_upfront = equity.clone().with_upfront(0.10);
    assert!((npv(&equity, &m) - npv(&with_upfront, &m) - 0.10 * 0.03 * POOL).abs() < 1e-9);
}

#[test]
fn correlation_moves_loss_between_tranches_not_in_total() {
    let ladder = [
        (
            0.05,
            [
                248_473.435_773_521_4,
                77_173.264_037_719_5,
                3_830.513_374_674_008_4,
            ],
        ),
        (
            0.20,
            [
                193_927.162_173_370_1,
                90_514.606_242_753_35,
                45_035.444_769_790_9,
            ],
        ),
        (
            0.40,
            [
                145_289.978_508_300_64,
                83_507.014_854_627_3,
                100_680.219_822_988_93,
            ],
        ),
        (
            0.60,
            [
                105_215.230_984_777_01,
                71_142.138_054_312_5,
                153_119.844_146_827_59,
            ],
        ),
        (
            0.80,
            [
                67_699.174_214_227_84,
                55_004.848_453_962_87,
                206_773.190_517_726_2,
            ],
        ),
    ];
    let structure = [(0.0, 0.03), (0.03, 0.07), (0.07, 1.0)];
    let mut totals = Vec::new();
    for (rho, references) in ladder {
        let m = tranche_market(BaseCorrelation::flat(rho).expect("curve"));
        let legs: Vec<f64> = structure
            .iter()
            .map(|(a, dd)| npv(&tranche(*a, *dd, 0.0), &m))
            .collect();
        for (leg, reference) in legs.iter().zip(references) {
            assert!(
                (leg - reference).abs() < 1e-6,
                "rho {rho}: {leg} vs {reference}"
            );
        }
        totals.push(legs.iter().sum::<f64>());
    }
    for total in &totals {
        assert!((total - totals[0]).abs() < 1e-6, "totals {totals:?}");
        assert!((total - 329_477.21).abs() < 5e-3);
    }
}

#[test]
fn tranche_bounds_are_validated() {
    let err = CdoTranche::standard(
        &cdx_na_ig(),
        trade_date(),
        46,
        5,
        POOL,
        0.07,
        0.03,
        0.01,
        true,
    )
    .expect_err("inverted");
    assert_eq!(
        err,
        CreditError::Tranche {
            attach: 0.07,
            detach: 0.03
        }
    );
    assert!(err.to_string().contains("invalid tranche bounds"));
}

// --- the basket ---------------------------------------------------------------------

#[test]
fn the_basket_fixture_reproduces() {
    let m = basket_market(&[]);
    for (n, value_ref, protection_ref) in [
        (1, 486_431.006_875_054_27, 937_055.983_527_933_5),
        (2, -349_495.151_312_112_34, 139_068.869_820_821_22),
        (3, -479_478.591_440_008_95, 13_666.121_147_830_69),
    ] {
        let b = basket(n, 0.30, 0.01);
        assert_eq!(b.cds.maturity(), d(2031, 6, 20));
        let value = npv(&b, &m);
        assert!(
            (value - value_ref).abs() < 1e-6,
            "rank {n}: {value} vs {value_ref}"
        );
        let protection = npv(&basket(n, 0.30, 0.0), &m);
        assert!(
            (protection - protection_ref).abs() < 1e-6,
            "rank {n}: protection {protection}"
        );
        let fair = with_view(&b, &m, |v| b.par_rate(v).expect("prices"));
        assert!(
            npv(&basket(n, 0.30, fair), &m).abs() < 1e-6,
            "rank {n} at par"
        );
    }
    // Marks averaging to 40% are the same trade as a flat 40%.
    let mixed = basket_market(&[("A", 0.30), ("B", 0.40), ("C", 0.50)]);
    assert!((npv(&basket(1, 0.30, 0.01), &mixed) - npv(&basket(1, 0.30, 0.01), &m)).abs() < 1e-9);
}

#[test]
fn correlation_moves_the_trigger_between_ranks_not_in_total() {
    let ladder = [
        (
            0.00,
            [
                1_026_202.769_500_740_3,
                62_365.520_543_706_33,
                1_222.684_452_152_937_9,
            ],
        ),
        (
            0.15,
            [
                986_446.654_292_599_6,
                98_280.927_195_469_06,
                5_063.393_008_515_377,
            ],
        ),
        (
            0.30,
            [
                937_055.983_527_933_5,
                139_068.869_820_821_22,
                13_666.121_147_830_69,
            ],
        ),
        (
            0.60,
            [
                807_867.225_967_641_8,
                227_536.811_289_027_6,
                54_386.937_239_920_8,
            ],
        ),
        (
            0.90,
            [
                616_328.432_810_942_8,
                315_797.945_384_251_1,
                157_664.596_301_399_72,
            ],
        ),
    ];
    let m = basket_market(&[]);
    let mut totals = Vec::new();
    for (rho, references) in ladder {
        let legs: Vec<f64> = (1..=3).map(|n| npv(&basket(n, rho, 0.0), &m)).collect();
        for (leg, reference) in legs.iter().zip(references) {
            assert!(
                (leg - reference).abs() < 1e-6,
                "rho {rho}: {leg} vs {reference}"
            );
        }
        totals.push(legs.iter().sum::<f64>());
    }
    for total in &totals {
        assert!((total - totals[0]).abs() < 1e-6, "totals {totals:?}");
        assert!((total - 1_089_790.97).abs() < 5e-3);
    }
}

#[test]
fn basket_terms_are_validated() {
    let build = |entities: Vec<&str>, n: usize, rho: f64| {
        NthToDefaultSwap::standard(
            &cds_standard(),
            trade_date(),
            entities.into_iter().map(cid).collect(),
            n,
            usd(),
            5,
            POOL,
            0.01,
            rho,
            true,
        )
    };
    assert_eq!(
        build(vec!["A", "B", "C"], 0, 0.3).expect_err("rank"),
        CreditError::Rank { n: 0, basket: 3 }
    );
    assert_eq!(
        build(vec!["A", "B", "C"], 4, 0.3).expect_err("rank"),
        CreditError::Rank { n: 4, basket: 3 }
    );
    assert_eq!(
        build(vec!["A", "B", "C"], 1, 1.0).expect_err("correlation"),
        CreditError::Correlation(1.0)
    );
    assert_eq!(
        build(vec!["A", "B", "C"], 1, -0.1).expect_err("correlation"),
        CreditError::Correlation(-0.1)
    );
    assert_eq!(
        build(vec!["A", "A"], 1, 0.3).expect_err("duplicate"),
        CreditError::DuplicateEntity(cid("A").to_string())
    );
    assert_eq!(
        build(vec![], 1, 0.3).expect_err("empty"),
        CreditError::EmptyBasket
    );
}

// --- identity -----------------------------------------------------------------------

#[test]
fn both_value_identically_in_every_mode() {
    let (a, b, c) = every_mode(
        &tranche(0.03, 0.07, 0.01),
        &tranche_market(fixture_correlation()),
    );
    assert_eq!(a, b);
    assert_eq!(a, c);
    let (a, b, c) = every_mode(&basket(2, 0.30, 0.01), &basket_market(&[]));
    assert_eq!(a, b);
    assert_eq!(a, c);
}

// --- the correlation joins the input walk -----------------------------------
//
// It is a store like any other, walked rather than held beside the walk, so
// `contents()` reports it and the compile error the store documents can fire
// for it. Its quoted correlations are lifted parameters, laid down after the
// curve and surface spans so no earlier offset moves.

/// `contents()` lists a pinned base correlation under `base_correlation`.
#[test]
fn a_pinned_base_correlation_is_listed() {
    let market = tranche_market(BaseCorrelation::flat(0.30).expect("a valid correlation"));
    let rows: Vec<(&str, String)> = market.contents();
    assert!(
        rows.iter()
            .any(|(kind, key)| *kind == "base_correlation" && key == INDEX_ID),
        "the correlation is held and unlisted: {rows:?}"
    );
}

/// Walking it lays down one parameter per quoted point, as a mark after
/// every curve, surface and recovery span: a correlation pin moves no
/// earlier parameter, and its own span holds its correlations in point
/// order — read back under its own identifiers, not at an assumed offset.
#[test]
fn the_correlation_lifts_one_parameter_per_point() {
    let without = MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_credit_curve(INDEX_ID.parse().unwrap(), Arc::new(flat(0.012)), Some(0.40));
    let points = [(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)];
    let with = without.clone().with_base_correlation(
        INDEX_ID.parse().unwrap(),
        Arc::new(BaseCorrelation::new(&points).expect("a valid curve")),
    );

    let a = without.lift::<f64>();
    let b = with.lift::<f64>();
    let (a, b) = (a.parameters(), b.parameters());
    assert_eq!(b.len(), a.len() + points.len());
    // A mark is walked last: every parameter `without` holds keeps its
    // place, and the correlation's own span follows them all.
    assert_eq!(&b[..a.len()], a, "pinning a correlation moved a parameter");
    assert_eq!(
        &b[a.len()..],
        points.map(|p| p.1).as_slice(),
        "the correlation span does not hold the quoted correlations"
    );
    // And the labels say the same, by identifier rather than by position.
    let lifted = with.lift::<f64>();
    let ids = with.view(&lifted).expect("its own layout").input_ids();
    let correlation_rows: Vec<usize> = ids
        .iter()
        .enumerate()
        .filter(|(_, id)| matches!(id, MarketInputId::BaseCorrelationNode { .. }))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        correlation_rows,
        (a.len()..b.len()).collect::<Vec<_>>(),
        "the correlation rows are not the trailing span"
    );
    assert_eq!(
        with.contents().len(),
        without.contents().len() + 1,
        "the correlation contributed no row, so the walk is not reaching it"
    );
}

/// Off the skew's points, as on them, a tranche's AD sensitivities are the
/// bumps': the capped loss integrates its kink exactly, so no bump straddles
/// a quadrature node crossing. A tranche struck between the points reads
/// interpolated correlations at both ends.
#[test]
fn a_tranche_between_the_skew_points_differentiates_as_it_bumps() {
    let (attach, detach) = (0.05, 0.11);
    let t = tranche(attach, detach, 0.01);
    let value = |hazard: f64, shift: f64| {
        let m = MarketContext::new(trade_date())
            .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
            .with_credit_curve(
                INDEX_ID.parse().unwrap(),
                Arc::new(flat(hazard)),
                Some(0.40),
            )
            .with_base_correlation(
                INDEX_ID.parse().unwrap(),
                Arc::new(fixture_correlation().shifted(shift).expect("inside [0, 1)")),
            );
        npv(&t, &m)
    };
    let m = tranche_market(fixture_correlation());
    // AD: the book's risk pass, one sensitivity per lifted input.
    let book = helixrs::Book::new().with(helixrs::Trade::new(
        "T",
        helixrs::AnyInstrument::CdoTranche(Box::new(t.clone())),
        1.0,
    ));
    let (_, risk) = book.risk_on(&m).expect("risks");
    let sum_on = |pred: &dyn Fn(&helixrs::MarketInputId) -> bool| -> f64 {
        risk.entries()
            .iter()
            .filter(|e| pred(&e.id))
            .map(|e| e.value)
            .sum()
    };
    let credit = helixrs::CurveId::Credit(INDEX_ID.parse().unwrap());
    let d_hazard_ad = sum_on(&|id| id.curve() == Some(&credit));
    let d_corr_ad = sum_on(&|id| matches!(id, helixrs::MarketInputId::BaseCorrelationNode { .. }));
    let h = 1e-5;
    let d_hazard_fd = (value(0.012 + h, 0.0) - value(0.012 - h, 0.0)) / (2.0 * h);
    let (delta, gamma) = t
        .parallel_correlation_risk(&m)
        .expect("parallel derivatives");
    assert!((delta - d_corr_ad).abs() < 1e-9 * d_corr_ad.abs().max(1.0));
    for step in [0.0002, 0.0001] {
        let bump =
            (value(0.012, step) - 2.0 * value(0.012, 0.0) + value(0.012, -step)) / (step * step);
        assert!(
            (gamma - bump).abs() < 1e-5 * gamma.abs().max(1.0),
            "{gamma} vs {bump}"
        );
    }
    let d_corr_fd = (value(0.012, h) - value(0.012, -h)) / (2.0 * h);
    assert!(
        (d_hazard_ad - d_hazard_fd).abs() <= 1e-7 * d_hazard_fd.abs(),
        "hazard: AD {d_hazard_ad} vs bump {d_hazard_fd}"
    );
    assert!(
        (d_corr_ad - d_corr_fd).abs() <= 1e-7 * d_corr_fd.abs(),
        "correlation: AD {d_corr_ad} vs bump {d_corr_fd}"
    );
}

// --- a basket on a market correlation ---------------------------------------------

/// A basket read on a market correlation prices as the contract basket at the
/// same number, and carries a row on the correlation axis that is the central
/// bump's first order; a contract correlation carries none.
#[test]
fn a_market_basket_correlation_carries_a_risk_row() {
    use helixrs::{AnyInstrument, Book, MarketInputId, RiskAxis, Trade};

    let rho = 0.30;
    let market = |r: f64| {
        basket_market(&[])
            .with_basket_correlation("ABC", r)
            .expect("in range")
    };
    let on_market = basket(1, 0.0, 0.01).on_market_correlation("ABC");
    let contract = basket(1, rho, 0.01);
    assert_eq!(npv(&on_market, &market(rho)), npv(&contract, &market(rho)));

    let book = |b: NthToDefaultSwap| {
        Book::new().with(Trade::new(
            "NTD",
            AnyInstrument::NthToDefault(Box::new(b)),
            1.0,
        ))
    };
    let (_, risk) = book(on_market.clone())
        .risk_on(&market(rho))
        .expect("risks");
    let rows = risk.on_axis(RiskAxis::Correlation);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        rows[0].id,
        MarketInputId::BasketCorrelation {
            basket: "ABC".to_owned()
        }
    );
    let h = 1e-5;
    let bumped =
        (npv(&on_market, &market(rho + h)) - npv(&on_market, &market(rho - h))) / (2.0 * h);
    assert!(
        (rows[0].value - bumped).abs() < 1e-6 * bumped.abs(),
        "AD {} vs bump {bumped}",
        rows[0].value
    );
    assert!(
        bumped < 0.0,
        "a first-to-default buyer loses as correlation rises"
    );

    let (_, contract_risk) = book(contract).risk_on(&market(rho)).expect("risks");
    assert!(contract_risk.on_axis(RiskAxis::Correlation).is_empty());

    // A market without the key is refused by name; a correlation outside
    // [0, 1) is refused where it is pinned.
    let lifted = basket_market(&[]).lift::<f64>();
    let bare = basket_market(&[]);
    let view = bare.view(&lifted).expect("layout");
    let err = view
        .resolve(&on_market.risk_factors().expect("declares"))
        .expect_err("refused");
    assert!(
        matches!(&err, PricingError::MissingBasketCorrelation { basket } if basket == "ABC"),
        "{err}"
    );
    assert!(
        basket_market(&[])
            .with_basket_correlation("ABC", 1.0)
            .is_err()
    );
}
