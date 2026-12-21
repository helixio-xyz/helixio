//! The index CDS and the credit-linked note under the ISDA CDS Standard
//! Model, held to recorded figures at full precision.
//!
//! # The reference fixtures
//!
//! Trade date 2026-05-21, 10,000,000, flat 3% discount (zero rates at
//! 2032-06-20 and 2037-06-20), 40% recovery. **Index**: 5Y CDX.NA.IG.46 at
//! the standard 100 bp on a flat 1.2% hazard is the standard single-name
//! contract on the index's curve — value **−132,776.71064965066**, fair
//! **0.007128763451083879** — and a factor scales it: at 0.992 / 0.95 / 0.60,
//! −131,714.49696445346 / −126,137.87511716812 / −79,666.0263897904.
//! **Note**: 5Y 5% on ACME at a flat 2% hazard, a funded standard CDS. Its
//! components are built from the engine's own pieces — the coupons
//! `Σ amount·P(pay)·Q(pay − 1)` over its ISDA coupons, the redemption
//! `N·P(T)·Q(T)`, the recovery leg its protection leg times `R/(1 − R)` —
//! **2,349,105.823673224 / 7,755,005.591535984 / 359,199.1053542427**,
//! investor value **10,463,310.52056345**; hazard ladder 0 / 100 / 500 /
//! 1000 bp; marks 10 / 90 %: 10,193,911.191547768 / 10,912,309.402256254.
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.

use crate::common::credit::{discount, trade_date};
use crate::common::pricing::{every_mode, npv, with_view};
use crate::common::{d, eur, usd};
use std::sync::Arc;

use helixrs::statics::templates::credit::{cds_standard, cdx_na_ig, itraxx_europe};
use helixrs::{DayCountFraction, FlatHazard, Survival};

use helixrs::{
    CollateralSpec, CreditError, CreditLinkedNote, IndexCreditDefaultSwap, MarketContext, Priceable,
};

const NOTIONAL: f64 = 10_000_000.0;

fn flat(hazard: f64) -> Survival {
    Survival::FlatHazard(
        FlatHazard::new(trade_date(), hazard, DayCountFraction::Act365Fixed).expect("curve"),
    )
}

fn market(
    currency: helixrs::Currency,
    entity: &str,
    hazard: f64,
    recovery: Option<f64>,
) -> MarketContext {
    // The market's key is the full identity: an index at its first version,
    // a single name on the standard tier and clause in the market's currency.
    let credit: helixrs::CreditCurveId = if entity.contains('.') {
        format!("{entity}v1")
    } else {
        format!("{entity}/SeniorUnSec/XR14/{}", currency.code())
    }
    .parse()
    .expect("a credit identity");
    MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(currency), Arc::new(discount()))
        .with_credit_curve(credit, Arc::new(flat(hazard)), recovery)
}

// --- the index --------------------------------------------------------------------

fn index() -> IndexCreditDefaultSwap {
    IndexCreditDefaultSwap::standard(&cdx_na_ig(), trade_date(), 46, 5, NOTIONAL, true)
}

#[test]
fn the_index_fixture_reproduces() {
    let contract = index();
    assert_eq!(
        contract.index().expect("an index").to_string(),
        "CDX.NA.IG.46v1"
    );
    assert_eq!(contract.cds.maturity(), d(2031, 6, 20));
    let m = market(usd(), "CDX.NA.IG.46", 0.012, Some(0.40));
    let value = npv(&contract, &m);
    assert!(
        (value + 132_776.710_649_650_66).abs() < 1e-6,
        "value {value}"
    );
    let fair = with_view(&contract, &m, |v| contract.par_rate(v).expect("prices"));
    assert!(
        (fair - 0.007_128_763_451_083_879).abs() < 1e-14,
        "fair {fair}"
    );
    for (factor, reference) in [
        (0.992, -131_714.496_964_453_46),
        (0.95, -126_137.875_117_168_12),
        (0.60, -79_666.026_389_790_4),
    ] {
        let scaled = index().with_index_factor(factor).expect("in range");
        let value = npv(&scaled, &m);
        assert!(
            (value - reference).abs() < 1e-6,
            "factor {factor}: {value} vs {reference}"
        );
        let scaled_fair = with_view(&scaled, &m, |v| scaled.par_rate(v).expect("prices"));
        assert_eq!(scaled_fair, fair, "the fair spread is factor-invariant");
    }
    // iTraxx Europe on the same curve: the same contract in EUR.
    let itraxx =
        IndexCreditDefaultSwap::standard(&itraxx_europe(), trade_date(), 45, 5, NOTIONAL, true);
    assert_eq!(
        itraxx.index().expect("an index").to_string(),
        "ITRAXX.EUROPE.45v1"
    );
    let eur_market = market(eur(), "ITRAXX.EUROPE.45", 0.012, Some(0.40));
    assert_eq!(npv(&itraxx, &eur_market), value);
}

#[test]
fn the_index_factor_is_validated() {
    for factor in [1.0, 0.5, 1e-9] {
        assert!(index().with_index_factor(factor).is_ok(), "{factor}");
    }
    for factor in [0.0, 1.5, -0.1] {
        let err = index()
            .with_index_factor(factor)
            .expect_err("outside (0, 1]");
        assert_eq!(err, CreditError::IndexFactor(factor));
        assert!(err.to_string().contains("outside (0, 1]"));
    }
}

// --- the note ---------------------------------------------------------------------

fn note() -> CreditLinkedNote {
    CreditLinkedNote::standard(
        &cds_standard(),
        trade_date(),
        "ACME",
        usd(),
        5,
        NOTIONAL,
        0.05,
    )
}

#[test]
fn the_note_fixture_reproduces() {
    let m = market(usd(), "ACME", 0.02, Some(0.40));
    let n = note();
    assert_eq!(n.cds.maturity(), d(2031, 6, 20));
    assert_eq!(n.coupon(), 0.05);
    let helixrs::NoteComponents {
        coupons,
        redemption,
        recovery,
    } = with_view(&n, &m, |v| n.components(v).expect("prices"));
    assert!(
        (coupons - 2_349_105.823_673_224).abs() < 1e-6,
        "coupons {coupons}"
    );
    assert!(
        (redemption - 7_755_005.591_535_984).abs() < 1e-6,
        "redemption {redemption}"
    );
    assert!(
        (recovery - 359_199.105_354_242_7).abs() < 1e-6,
        "recovery {recovery}"
    );
    let value = npv(&n, &m);
    assert!(
        (value - 10_463_310.520_563_45).abs() < 1e-6,
        "value {value}"
    );
    assert_eq!(
        npv(&n.clone().with_position(helixrs::Position::Short), &m),
        -value
    );

    for (hazard, (c, r, rec)) in [
        (0.0, (2_469_023.926_579_415, 8_585_177.311_605_949, 0.0)),
        (
            0.01,
            (
                2_408_042.614_608_527_6,
                8_159_540.309_100_262,
                184_045.969_089_973_92,
            ),
        ),
        (
            0.05,
            (
                2_183_804.234_781_379,
                6_657_809.805_583_2,
                835_547.548_604_199_9,
            ),
        ),
        (
            0.10,
            (
                1_942_553.036_848_194,
                5_163_135.226_968_082,
                1_488_266.084_009_821,
            ),
        ),
    ] {
        let m = market(usd(), "ACME", hazard, Some(0.40));
        let helixrs::NoteComponents {
            coupons: cc,
            redemption: rr,
            recovery: rc,
        } = with_view(&n, &m, |v| n.components(v).expect("prices"));
        assert!(
            (cc - c).abs() < 1e-6 && (rr - r).abs() < 1e-6,
            "hazard {hazard}: {cc} {rr}"
        );
        if hazard == 0.0 {
            assert_eq!(rc, 0.0, "nothing defaults, nothing is recovered");
        } else {
            assert!(
                (rc - rec).abs() < 1e-6,
                "hazard {hazard}: recovery {rc} vs {rec}"
            );
        }
    }
    // The credit costs the risk-free value less the risky one.
    let risk_free = npv(&n, &market(usd(), "ACME", 0.0, Some(0.40)));
    assert!((risk_free - value - 590_890.72).abs() < 5e-3);

    // The market mark moves the floating note; a fixed-recovery note ignores it.
    for (mark, reference) in [
        (0.10, 10_193_911.191_547_768),
        (0.90, 10_912_309.402_256_254),
    ] {
        let m = market(usd(), "ACME", 0.02, Some(mark));
        let floating = npv(&n, &m);
        assert!(
            (floating - reference).abs() < 1e-6,
            "mark {mark}: {floating}"
        );
        assert!((npv(&n.clone().with_fixed_recovery(0.40), &m) - value).abs() < 1e-9);
    }
}

#[test]
fn both_value_identically_in_every_mode() {
    let (a, b, c) = every_mode(&index(), &market(usd(), "CDX.NA.IG.46", 0.012, Some(0.40)));
    assert_eq!(a, b);
    assert_eq!(a, c);
    let (a, b, c) = every_mode(&note(), &market(usd(), "ACME", 0.02, Some(0.40)));
    assert_eq!(a, b);
    assert_eq!(a, c);
}

/// Accrual on default is the premium accrued to the default time, so it
/// accrues on the coupon's own day count. The integral runs in ACT/365F time
/// and is the same for two contracts on one schedule; only the conversion
/// differs — 365/360 on the standard ACT/360 coupon, 1 on ACT/365F — so the
/// ACT/365F contract's accrual on default is the ACT/360 one's times 360/365.
#[test]
fn accrual_on_default_accrues_on_the_coupon_day_count() {
    use helixrs::{AccrualOnDefault, CreditDefaultSwap};
    let m = market(usd(), "ACME", 0.02, Some(0.4));
    let on = |day_count: DayCountFraction, aod: AccrualOnDefault| {
        let mut template = cds_standard();
        template.day_count = day_count;
        let mut cds =
            CreditDefaultSwap::standard(&template, trade_date(), "ACME", usd(), 5, NOTIONAL)
                .with_coupon(0.01)
                .build()
                .expect("a standard contract");
        cds.accrual_on_default = aod;
        npv(&cds, &m)
    };
    let aod = |dc| on(dc, AccrualOnDefault::Proportional) - on(dc, AccrualOnDefault::None);
    let act360 = aod(DayCountFraction::Act360);
    let act365 = aod(DayCountFraction::Act365Fixed);
    assert!(act360.abs() > 100.0, "{act360}");
    assert!(
        (act365 - act360 * 360.0 / 365.0).abs() < 1e-9 * act360.abs(),
        "{act365} vs {act360}"
    );
}
