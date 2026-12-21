//! A credit event erodes a tranche from the bottom and writes it down from
//! the top.
//!
//! The event's loss `w(1 − R)` fills the capital
//! structure from the bottom and its recovered amount `wR` from the top (the
//! ISDA standard terms for tranched index trades: the incurred loss and the
//! incurred recovery). The tranche lands on the surviving pool at
//! `A' = (clamp(A, Lc, 1 − Rc) − Lc)/f`, `D' = (clamp(D, Lc, 1 − Rc) − Lc)/f`.
//! No outside figure pins the event path, so every figure here is hand
//! arithmetic on the 1/125, 40% worked example: 10,000,000 × 0.008 × 0.6 =
//! 48,000 of loss and 32,000 of recovery.
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.

use crate::common::d;
use std::sync::Arc;

use helixrs::statics::templates::credit::cdx_na_ig;
use helixrs::{
    BaseCorrelation, CdoTranche, CollateralSpec, CreditError, CreditEvent, Curve, DayCountFraction,
    FlatHazard, IndexCreditDefaultSwap, MarketContext, PiecewiseDiscount, Priceable,
    PricingRiskFactors, Survival,
};
use jiff::civil::Date;

fn trade() -> Date {
    d(2026, 5, 21)
}
const POOL: f64 = 10_000_000.0;
const INDEX_ID: &str = "CDX.NA.IG.46v1";
const W: f64 = 1.0 / 125.0;

fn tranche(attach: f64, detach: f64, buys: bool) -> CdoTranche {
    CdoTranche::standard(
        &cdx_na_ig(),
        trade(),
        46,
        5,
        POOL,
        attach,
        detach,
        0.01,
        buys,
    )
    .expect("well formed")
}
fn event(entity: &str, recovery: f64, date: Date) -> CreditEvent {
    CreditEvent {
        entity: entity.to_owned(),
        weight: W,
        auction_recovery: recovery,
        event_date: date,
    }
}
fn acme() -> CreditEvent {
    event("ACME", 0.40, d(2026, 7, 10))
}

fn market(hazard: f64, recovery: f64, shift: f64) -> MarketContext {
    let pillars: Vec<(Date, f64)> = [d(2032, 6, 20), d(2037, 6, 20)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(trade(), date);
            (date, (-0.03 * t).exp())
        })
        .collect();
    let correlation =
        BaseCorrelation::new(&[(0.03, 0.28 + shift), (0.07, 0.42), (0.15, 0.55)]).expect("a curve");
    MarketContext::new(trade())
        .with_discount(
            CollateralSpec::Currency("USD".parse().expect("a currency")),
            Arc::new(Curve::Piecewise(
                PiecewiseDiscount::from_discount_factors(trade(), &pillars).expect("a curve"),
            )),
        )
        .with_credit_curve(
            INDEX_ID.parse().unwrap(),
            Arc::new(Survival::FlatHazard(
                FlatHazard::new(trade(), hazard, DayCountFraction::Act365Fixed).expect("a curve"),
            )),
            Some(recovery),
        )
        .with_base_correlation(INDEX_ID.parse().unwrap(), Arc::new(correlation))
}

fn npv(t: &CdoTranche, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&t.risk_factors().expect("declares"))
        .expect("resolves");
    t.npv(&resolved).expect("a value")
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

// --- the arithmetic ---------------------------------------------------------------

#[test]
fn an_equity_tranche_absorbs_the_loss_and_keeps_its_attachment() {
    let (after, settled) = tranche(0.0, 0.03, true)
        .after_credit_event(&acme())
        .expect("an event");
    assert!(
        close(settled.protection, 48_000.0, 1e-9),
        "{}",
        settled.protection
    );
    assert!(close(settled.write_down, 0.0, 1e-9));
    assert!(close(after.attach, 0.0, 1e-15));
    assert!(close(after.detach, (0.03 - 0.0048) / 0.992, 1e-15));
    assert!(close(after.index_factor, 0.992, 1e-15));
    // Outstanding 300,000 − 48,000; its factor 252/300.
    assert!(close(after.tranche_notional(), 252_000.0, 1e-8));
    // The premium accrued on the 48,000 removed: from the 20 June coupon,
    // a Saturday rolled to the 22nd, to 10 July — 18 days ACT/360.
    let accrual = 0.01 * 18.0 / 360.0;
    assert!(
        close(settled.accrued, -48_000.0 * accrual, 1e-9),
        "{}",
        settled.accrued
    );
    // The seller pays the loss and receives the accrual.
    let (_, sold) = tranche(0.0, 0.03, false)
        .after_credit_event(&acme())
        .expect("an event");
    assert!(close(sold.protection, -48_000.0, 1e-9));
    assert!(close(sold.accrued, 48_000.0 * accrual, 1e-9));
}

#[test]
fn a_wiped_equity_tranche_absorbs_only_what_it_had_and_is_worth_nothing() {
    // Seven names at zero recovery: 7 × 80,000 = 560,000 of loss against a
    // 300,000 tranche.
    let events: Vec<CreditEvent> = (0..7)
        .map(|i| event(&format!("N{i}"), 0.0, d(2026, 7, 10)))
        .collect();
    let (after, settled) = tranche(0.0, 0.03, true)
        .after_credit_events(&events)
        .expect("events");
    let paid: f64 = settled.iter().map(|s| s.protection).sum();
    assert!(close(paid, 300_000.0, 1e-8), "{paid}");
    assert!(close(settled[3].protection, 60_000.0, 1e-8));
    assert!(settled[4..].iter().all(|s| s.protection == 0.0));
    assert_eq!((after.attach, after.detach), (0.0, 0.0));
    assert_eq!(after.tranche_notional(), 0.0);
    assert_eq!(npv(&after, &market(0.012, 0.40, 0.0)), 0.0);
    // Another event on an exhausted tranche settles nothing.
    let (_, again) = after
        .after_credit_event(&event("N7", 0.4, d(2026, 7, 10)))
        .expect("an event");
    assert_eq!((again.protection, again.write_down), (0.0, 0.0));
}

#[test]
fn the_super_senior_is_written_down_from_the_top() {
    let (after, settled) = tranche(0.30, 1.0, true)
        .after_credit_event(&acme())
        .expect("an event");
    assert_eq!(settled.protection, 0.0);
    assert!(
        close(settled.write_down, 32_000.0, 1e-8),
        "{}",
        settled.write_down
    );
    assert!(close(after.attach, (0.30 - 0.0048) / 0.992, 1e-15));
    assert!(close(after.detach, 1.0, 1e-15));
    // 7,000,000 − 32,000 outstanding.
    assert!(close(after.tranche_notional(), 6_968_000.0, 1e-7));
    // A mezzanine tranche neither absorbs nor is written down; it moves down
    // the survivors' axis and widens by 1/f.
    let (mezz, mezz_settled) = tranche(0.03, 0.07, true)
        .after_credit_event(&acme())
        .expect("an event");
    assert_eq!(
        (mezz_settled.protection, mezz_settled.write_down),
        (0.0, 0.0)
    );
    assert!(close(mezz.attach, (0.03 - 0.0048) / 0.992, 1e-15));
    assert!(close(mezz.detach, (0.07 - 0.0048) / 0.992, 1e-15));
    assert!(close(mezz.tranche_notional(), 400_000.0, 1e-8));
}

#[test]
fn event_by_event_is_the_cumulative_closed_form() {
    // Two names, at 40% and 20%: Lc = 0.008·0.6 + 0.008·0.8, Rc = 0.008·0.6.
    let events = [acme(), event("BETA", 0.20, d(2026, 8, 3))];
    let (lc, rc, f) = (W * 0.6 + W * 0.8, W * 0.4 + W * 0.2, 1.0 - 2.0 * W);
    for (a, dt) in [
        (0.0, 0.03),
        (0.0, 0.01),
        (0.03, 0.07),
        (0.07, 0.15),
        (0.30, 1.0),
        (0.995, 1.0),
    ] {
        let (after, _) = tranche(a, dt, true)
            .after_credit_events(&events)
            .expect("events");
        let point = |x: f64| (x.clamp(lc, 1.0 - rc) - lc) / f;
        assert!(close(after.attach, point(a), 1e-15), "{a} {}", after.attach);
        assert!(
            close(after.detach, point(dt), 1e-15),
            "{dt} {}",
            after.detach
        );
        let outstanding = dt.min(1.0 - rc) - a.max(lc);
        assert!(
            close(after.tranche_notional(), POOL * outstanding.max(0.0), 1e-7),
            "{a} {dt}"
        );
    }
}

#[test]
fn the_capital_structure_settles_the_index() {
    let points = [0.0, 0.03, 0.07, 0.15, 0.30, 1.0];
    let events = [
        acme(),
        event("BETA", 0.20, d(2026, 8, 3)),
        event("GAMMA", 0.65, d(2026, 9, 1)),
    ];
    let index = IndexCreditDefaultSwap::standard(&cdx_na_ig(), trade(), 46, 5, POOL, true);
    let (index_after, index_settled) = index.after_credit_events(&events).expect("events");
    let mut factor_sum = 0.0;
    let mut tranches_after = Vec::new();
    let mut settled = Vec::new();
    for pair in points.windows(2) {
        let (after, s) = tranche(pair[0], pair[1], true)
            .after_credit_events(&events)
            .expect("events");
        factor_sum += after.detach - after.attach;
        tranches_after.push(after);
        settled.push(s);
    }
    for (k, (e, index_leg)) in events.iter().zip(&index_settled).enumerate() {
        let protection: f64 = settled.iter().map(|s| s[k].protection).sum();
        let write_down: f64 = settled.iter().map(|s| s[k].write_down).sum();
        let accrued: f64 = settled.iter().map(|s| s[k].accrued).sum();
        assert!(
            close(protection, index_leg.protection, 1e-8),
            "{protection}"
        );
        assert!(close(write_down, POOL * W * e.auction_recovery, 1e-8));
        assert!(close(accrued, index_leg.accrued, 1e-8), "{accrued}");
    }
    // The surviving tranches still tile the surviving pool.
    assert!(close(factor_sum, 1.0, 1e-14), "{factor_sum}");
    let notional: f64 = tranches_after
        .iter()
        .map(CdoTranche::tranche_notional)
        .sum();
    assert!(close(notional, POOL * index_after.index_factor, 1e-7));
}

// --- the survivors' price -----------------------------------------------------------

#[test]
fn the_eroded_tranche_is_the_fresh_tranche_on_the_survivors() {
    let m = market(0.012, 0.40, 0.0);
    for (a, dt) in [(0.0, 0.03), (0.03, 0.07), (0.07, 0.15), (0.30, 1.0)] {
        let (after, settled) = tranche(a, dt, true)
            .after_credit_event(&acme())
            .expect("an event");
        let fresh = tranche(settled.attach, settled.detach, true)
            .with_index_factor(0.992)
            .expect("a factor");
        assert_eq!(npv(&after, &m), npv(&fresh, &m), "{a} {dt}");
        // Not the tranche it was.
        assert_ne!(npv(&after, &m), npv(&tranche(a, dt, true), &m));
    }
    assert!(matches!(
        tranche(0.0, 0.03, true).with_index_factor(0.0),
        Err(CreditError::IndexFactor(_))
    ));
}

/// First and second order: the eroded mezzanine's `SecondOrderForward` in each lifted
/// input (hazard, recovery, the skew's points) is the central differences'.
#[test]
fn the_eroded_tranche_differentiates() {
    let (after, _) = tranche(0.03, 0.07, true)
        .after_credit_event(&acme())
        .expect("an event");
    let (hazard, recovery) = (0.012, 0.40);
    let base = market(hazard, recovery, 0.0);
    let ids: Vec<String> = {
        let lifted = base.lift::<f64>();
        base.view(&lifted)
            .expect("layout")
            .input_ids()
            .iter()
            .map(ToString::to_string)
            .collect()
    };
    let forward_value = |label: &str| -> helixrs::qad::SecondOrderForward<f64> {
        let index = ids
            .iter()
            .position(|id| id.contains(label))
            .unwrap_or_else(|| panic!("{label} in {ids:?}"));
        let lifted = base
            .lift_seeded::<helixrs::qad::SecondOrderForward<f64>>(index)
            .expect("its own length");
        let view = base.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&after.risk_factors().expect("declares"))
            .expect("resolves");
        after.npv(&resolved).expect("a value")
    };
    let value = npv(&after, &base);
    for (label, bumped, h) in [
        (
            "recovery",
            &(|x: f64| market(hazard, recovery + x, 0.0)) as &dyn Fn(f64) -> MarketContext,
            1e-4,
        ),
        ("correlation", &|x: f64| market(hazard, recovery, x), 1e-4),
    ] {
        let j = forward_value(label);
        assert_eq!(j.value(), value);
        let (up, down) = (npv(&after, &bumped(h)), npv(&after, &bumped(-h)));
        let first = (up - down) / (2.0 * h);
        let second = (up - 2.0 * value + down) / (h * h);
        assert!(
            (j.first_derivative() - first).abs() < 1e-5 * first.abs().max(1.0),
            "{label}: {} vs {first}",
            j.first_derivative()
        );
        assert!(
            (j.second_derivative() - second).abs() < 1e-3 * second.abs().max(1.0),
            "{label}: {} vs {second}",
            j.second_derivative()
        );
    }
}

#[test]
fn an_event_the_tranche_cannot_carry_is_refused() {
    let t = tranche(0.0, 0.03, true);
    let mut heavy = acme();
    heavy.weight = 1.5;
    assert!(matches!(
        t.after_credit_event(&heavy),
        Err(CreditError::EventWeight { .. })
    ));
    assert!(matches!(
        t.after_credit_event(&event("X", 1.2, d(2026, 7, 10))),
        Err(CreditError::AuctionRecovery(_))
    ));
    assert!(matches!(
        t.after_credit_event(&event("X", 0.4, d(2040, 1, 1))),
        Err(CreditError::EventOutsideProtection(_))
    ));
}
