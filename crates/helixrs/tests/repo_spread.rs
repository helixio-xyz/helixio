//! Repo spread curves, verified: the additive simple spread over a base, the
//! chain, the risk split, and — first — the whole-curve baseline that must not
//! move.
//!
//! # The baseline
//!
//! A repo key holding a whole curve prices on the curve alone, with no
//! spread overlay. The pins below are compared bit for bit.
//!
//! # Oracle
//!
//! The baseline pins are Helixio's own values, pinned to detect regressions.

use crate::common::pricing::{every_mode, npv};
use crate::common::{d, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::market::risk::axis_of;
use helixrs::statics::securities::{BondStatic, CouponType};
use helixrs::statics::security_master::Securities;
use helixrs::{
    AnyInstrument, BondForward, BondFuture, BondTotalReturnSwap, Book, BusinessDayConvention,
    CollateralSpec, Curve, DayCountFraction, FixedRateBond, Frequency, MarketContext, Period,
    PeriodUnit, PiecewiseDiscount, PricingRiskFactors, RiskAxis, Schedule, StubPeriodType, Trade,
    WeekendsOnly, fair_margin_with,
};

/// A flat continuously-compounded curve referenced at `valuation`.
fn flat(valuation: Date, z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [
        valuation + jiff::Span::new().days(365 * 2),
        valuation + jiff::Span::new().days(365 * 12),
    ]
    .into_iter()
    .map(|date| {
        let t = DayCountFraction::Act365Fixed.year_fraction(valuation, date);
        (date, (-z * t).exp())
    })
    .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation, &pillars).expect("flat"))
}

// --- the whole-curve baseline -------------------------------------------------------

const REPO_KEY: &str = "UST-5Y";

fn whole_curve_market(valuation: Date, discount: f64, repo: f64) -> MarketContext {
    MarketContext::new(valuation)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(flat(valuation, discount)),
        )
        .with_repo_curve(REPO_KEY, Arc::new(flat(valuation, repo)))
}

fn forward_bond() -> FixedRateBond {
    FixedRateBond::bullet(
        usd(),
        d(2025, 5, 15),
        d(2033, 8, 15),
        0.04,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed")
}

fn forward() -> BondForward {
    BondForward::new(
        forward_bond(),
        1_000_000.0,
        99.0,
        d(2026, 9, 30),
        d(2026, 9, 30),
        REPO_KEY,
    )
    .expect("well formed")
}

fn trs_bond() -> FixedRateBond {
    FixedRateBond::bullet(
        usd(),
        d(2026, 1, 1),
        d(2031, 1, 1),
        0.05,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
}

fn trs() -> BondTotalReturnSwap {
    let resets = Schedule::builder(
        d(2026, 1, 1),
        d(2029, 1, 1),
        Period::new(3, PeriodUnit::Month),
        &WeekendsOnly,
    )
    .with_business_day_convention(BusinessDayConvention::Following)
    .with_stub(StubPeriodType::ShortFinal)
    .build()
    .expect("a schedule")
    .dates;
    BondTotalReturnSwap::new(trs_bond(), 1_000_000.0, 100.0, resets, REPO_KEY)
        .expect("well formed")
        .with_funding_margin(0.004)
}

#[test]
fn whole_curve_repo_keys_keep_their_pinned_values() {
    let fwd_market = whole_curve_market(d(2026, 7, 1), 0.042, 0.035);
    let fwd_value = npv(&forward(), &fwd_market);

    let trs_market = whole_curve_market(d(2026, 1, 1), 0.03, 0.035);
    let trs_value = npv(&trs(), &trs_market);
    let margin: f64 = {
        let lifted = trs_market.lift::<f64>();
        let view = trs_market.view(&lifted).expect("layout");
        let swap = trs();
        let factors = swap.risk_factors().expect("declares");
        let resolved = view.resolve(&factors).expect("resolves");
        fair_margin_with(&swap, &resolved).expect("quotes")
    };
    let book = Book::new()
        .with(Trade::new(
            "TRS-001",
            AnyInstrument::BondTotalReturnSwap(Box::new(trs())),
            1.0,
        ))
        .reporting_in(usd());
    let (_, risk) = book.risk_on(&trs_market).expect("risks");
    let repo_total = risk.total_on(RiskAxis::Repo);
    let repo_rows = risk
        .entries()
        .iter()
        .filter(|e| axis_of(&e.id) == Some(RiskAxis::Repo) && e.value != 0.0)
        .count();

    // Pinned to the bit on purpose: a whole-curve key takes the path with no
    // overlay, so not one bit may move.
    crate::common::assert_pinned(fwd_value, -6335.991821381539, "the forward's value");
    crate::common::assert_pinned(trs_value, 99147.39950289883, "the swap's value");
    crate::common::assert_pinned(margin, 0.038183678092763344, "the fair margin");
    crate::common::assert_pinned(repo_total, -1141962.8225724918, "the repo risk total");
    assert_eq!(repo_rows, 2);
    let (forward_clean, implied_repo, net_basis) = future_row();
    crate::common::assert_pinned(forward_clean, 97.98700899006953, "the forward clean price");
    crate::common::assert_pinned(implied_repo, 0.06509845689801899, "the implied repo");
    crate::common::assert_pinned(net_basis, -1.1339910099304689, "the net basis");
}

/// The fixture's third deliverable, carried on its own whole repo curve: its
/// forward clean, implied repo and net basis.
fn future_row() -> (f64, f64, f64) {
    let valuation = d(2026, 7, 1);
    let mut statics = Securities::default();
    let basket = [
        ("US0000000001", 0.8123, 0.030, d(2035, 5, 15)),
        ("US0000000002", 0.8567, 0.035, d(2034, 11, 15)),
        ("US0000000003", 0.9011, 0.040, d(2033, 8, 15)),
    ];
    for (isin, _, coupon, maturity) in basket {
        statics.insert(
            isin,
            BondStatic::new(helixrs::BondStaticTerms {
                instrument_id: isin.into(),
                currency: helixrs::Currency::USD,
                coupon_rate: coupon,
                coupon_type: CouponType::Fixed,
                day_count: DayCountFraction::ActActIcma,
                payment_frequency: Frequency::SemiAnnual,
                face_amount: 100.0,
                issue: d(2025, 5, 15),
                maturity,
            })
            .with_settlement_days(1),
        );
    }
    let future = BondFuture::new(
        d(2026, 9, 30),
        basket
            .iter()
            .map(|(i, cf, _, _)| ((*i).to_owned(), *cf))
            .collect(),
    )
    .expect("well formed");
    let market = MarketContext::new(valuation)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(flat(valuation, 0.042)),
        )
        .with_repo_curve("US0000000003", Arc::new(flat(valuation, 0.02)));
    let a = future.analyze(&market, &statics, 110.0).expect("analyses");
    let row = &a.rows[2];
    (row.forward_clean, row.implied_repo, row.net_basis)
}

// --- spread chains -------------------------------------------------------------------

use helixrs::curves::spread::RepoSpread;
use helixrs::{CurveId, PricingError, Scenario, Selector, Shift, YieldCurve};

const AS_OF: (i32, u32, u32) = (2026, 7, 1);
const SPECIAL: &str = "US0000000003";

fn as_of() -> Date {
    d(AS_OF.0, AS_OF.1, AS_OF.2)
}

fn spread(pillars: &[(Date, f64)], basis: DayCountFraction) -> Arc<Curve> {
    Arc::new(Curve::RepoSpread(
        RepoSpread::new(as_of(), pillars, basis).expect("spread"),
    ))
}

fn usd_discount() -> CurveId {
    CurveId::Discount(CollateralSpec::Currency(usd()))
}

/// SOFR at 4.2%, GC at SOFR+3bp to 1M and +5bp to 3M, the special at
/// GC−220bp to 1M and GC−150bp to 3M, both Act/360.
fn chain_market() -> MarketContext {
    let gc = spread(
        &[(d(2026, 8, 1), 0.0003), (d(2026, 10, 1), 0.0005)],
        DayCountFraction::Act360,
    );
    let special = spread(
        &[(d(2026, 8, 1), -0.0220), (d(2026, 10, 1), -0.0150)],
        DayCountFraction::Act360,
    );
    MarketContext::new(as_of())
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(flat(as_of(), 0.042)),
        )
        .with_repo_spread("USD", gc, usd_discount())
        .with_repo_spread(SPECIAL, special, CurveId::Repo("USD".to_owned()))
}

fn resolved_df(market: &MarketContext, id: &CurveId, date: Date) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    view.curve(id)
        .expect("resolves")
        .discount(date)
        .expect("reads")
}

fn repo(key: &str) -> CurveId {
    CurveId::Repo(key.to_owned())
}

#[test]
fn a_special_over_gc_over_sofr_composes_additively() {
    let m = chain_market();
    assert_eq!(m.repo_base(SPECIAL), Some(&repo("USD")));
    assert_eq!(m.repo_base("USD"), Some(&usd_discount()));
    for date in [d(2026, 7, 2), d(2026, 8, 1), d(2026, 9, 1), d(2027, 3, 1)] {
        let tau = DayCountFraction::Act360.year_fraction(as_of(), date);
        let base = resolved_df(&m, &usd_discount(), date);
        let s_gc = if date <= d(2026, 8, 1) {
            0.0003
        } else if date >= d(2026, 10, 1) {
            0.0005
        } else {
            let w = DayCountFraction::Act360.year_fraction(d(2026, 8, 1), date)
                / DayCountFraction::Act360.year_fraction(d(2026, 8, 1), d(2026, 10, 1));
            0.0003 + (0.0005 - 0.0003) * w
        };
        let gc = resolved_df(&m, &repo("USD"), date);
        assert!(
            (1.0 / gc - (1.0 / base + s_gc * tau)).abs() < 1e-15,
            "{date}: gc {gc}"
        );
        // The simple rate is the base's plus the spread.
        let rate = |df: f64| (1.0 / df - 1.0) / tau;
        assert!((rate(gc) - rate(base) - s_gc).abs() < 1e-13, "{date}");
        let special = resolved_df(&m, &repo(SPECIAL), date);
        assert!(special > gc, "a negative special discounts less: {date}");
    }
}

#[test]
fn spreads_in_a_chain_add_to_one_spread() {
    let summed = spread(
        &[(d(2026, 8, 1), -0.0217), (d(2026, 10, 1), -0.0145)],
        DayCountFraction::Act360,
    );
    let one = MarketContext::new(as_of())
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(flat(as_of(), 0.042)),
        )
        .with_repo_spread(SPECIAL, summed, usd_discount());
    let chain = chain_market();
    for date in [d(2026, 7, 15), d(2026, 9, 1), d(2027, 7, 1)] {
        let (a, b) = (
            resolved_df(&chain, &repo(SPECIAL), date),
            resolved_df(&one, &repo(SPECIAL), date),
        );
        assert!((a - b).abs() < 1e-15, "{date}: {a} vs {b}");
    }
}

#[test]
fn a_cyclic_chain_is_refused_naming_its_keys() {
    let s = spread(&[(d(2026, 8, 1), 0.0)], DayCountFraction::Act360);
    let m = MarketContext::new(as_of())
        .with_repo_spread("A", Arc::clone(&s), repo("B"))
        .with_repo_spread("B", s, repo("A"));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let err = view.curve(&repo("A")).expect_err("a cycle");
    match err {
        PricingError::RepoChainCycle { keys } => assert_eq!(keys, ["A", "B", "A"]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn spreads_on_different_bases_are_refused() {
    let m = MarketContext::new(as_of())
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(flat(as_of(), 0.042)),
        )
        .with_repo_spread(
            "USD",
            spread(&[(d(2026, 8, 1), 0.0)], DayCountFraction::Act360),
            usd_discount(),
        )
        .with_repo_spread(
            SPECIAL,
            spread(&[(d(2026, 8, 1), 0.0)], DayCountFraction::Act365Fixed),
            repo("USD"),
        );
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let err = view.curve(&repo(SPECIAL)).expect_err("mixed bases");
    assert!(
        matches!(&err, PricingError::RepoBasisMismatch { first, second }
            if first == SPECIAL && second == "USD"),
        "{err:?}"
    );
}

/// A forward on the special's bond, financed on the special.
fn financed_forward(key: &str) -> BondForward {
    BondForward::new(
        forward_bond(),
        1_000_000.0,
        99.0,
        d(2026, 9, 30),
        d(2026, 9, 30),
        key,
    )
    .expect("well formed")
}

#[test]
fn a_financed_forward_values_identically_in_every_mode() {
    let (p, f, r) = every_mode(&financed_forward(SPECIAL), &chain_market());
    assert_eq!(p, f);
    assert_eq!(p, r);
}

fn forward_risk(m: &MarketContext) -> helixrs::RiskVector {
    let book = Book::new()
        .with(Trade::new(
            "FWD-1",
            AnyInstrument::BondForward(Box::new(financed_forward(SPECIAL))),
            1.0,
        ))
        .reporting_in(usd());
    book.risk_on(m).expect("risks").1
}

#[test]
fn base_and_spread_risk_land_on_their_own_axes() {
    let risk = forward_risk(&chain_market());
    let on = |id: &CurveId| {
        risk.entries()
            .iter()
            .filter(|e| e.id.curve() == Some(id) && e.value != 0.0)
            .count()
    };
    assert!(on(&usd_discount()) > 0, "no base rows");
    assert!(on(&repo("USD")) > 0, "no GC rows");
    assert!(on(&repo(SPECIAL)) > 0, "no special rows");
    for e in risk.entries() {
        if e.id.curve() == Some(&repo("USD")) || e.id.curve() == Some(&repo(SPECIAL)) {
            assert_eq!(axis_of(&e.id), Some(RiskAxis::Repo));
        }
        if e.id.curve() == Some(&usd_discount()) {
            assert_eq!(axis_of(&e.id), Some(RiskAxis::Rate));
        }
    }
}

#[test]
fn special_and_gc_carry_the_same_per_bp_risk() {
    let m = chain_market();
    let value = |m: &MarketContext| npv(&financed_forward(SPECIAL), m);
    let base = value(&m);
    let bump = |key: &str| {
        m.under(&Scenario::new("1bp").with(Selector::Curve(repo(key)), Shift::Parallel(1e-4)))
            .expect("shifts")
    };
    let on_gc = value(&bump("USD")) - base;
    let on_special = value(&bump(SPECIAL)) - base;
    assert!(on_gc != 0.0);
    assert!(
        ((on_gc - on_special) / on_gc).abs() < 1e-12,
        "gc {on_gc} vs special {on_special}"
    );
}

#[test]
fn shifting_the_base_holds_the_spread() {
    let m = chain_market();
    let shifted = m
        .under(&Scenario::new("sofr").with(Selector::Curve(usd_discount()), Shift::Parallel(1e-4)))
        .expect("shifts");
    let date = d(2026, 8, 1);
    let tau = DayCountFraction::Act360.year_fraction(as_of(), date);
    let gap = |m: &MarketContext| {
        let rate = |df: f64| (1.0 / df - 1.0) / tau;
        rate(resolved_df(m, &repo("USD"), date)) - rate(resolved_df(m, &usd_discount(), date))
    };
    assert!((gap(&m) - gap(&shifted)).abs() < 1e-15);
    assert!((gap(&m) - 0.0003).abs() < 1e-14);
    // The spread is still declared over its base after the shift.
    assert_eq!(shifted.repo_base("USD"), Some(&usd_discount()));
}

#[test]
fn a_quote_scenario_on_a_spread_moves_the_marks_over_the_same_base() {
    let m = chain_market();
    let shifted = m
        .under(&Scenario::new("gc").with(Selector::rate_quotes(repo("USD")), Shift::Parallel(1e-4)))
        .expect("shifts");
    assert_eq!(shifted.repo_base("USD"), Some(&usd_discount()));
    let (curve, _) = shifted.curve(&repo("USD")).expect("held");
    let Curve::RepoSpread(s) = curve.as_ref() else {
        panic!("still a spread")
    };
    assert_eq!(s.parameters(), &[0.0003 + 1e-4, 0.0005 + 1e-4]);
}

#[test]
fn a_forward_on_a_spread_key_equals_the_same_forward_on_the_composed_curve() {
    // The bond-financing delta: the spread-declared key values as the whole
    // curve holding its composed discount factors would, and splits its risk.
    let m = chain_market();
    let spread_value = npv(&financed_forward("USD"), &m);
    // A knot on every day the forward reads, so the whole curve holds the
    // composed factors exactly rather than interpolating between them.
    let pillars: Vec<(Date, f64)> = (1..=120)
        .map(|k| as_of() + jiff::Span::new().days(k))
        .map(|date| (date, resolved_df(&m, &repo("USD"), date)))
        .collect();
    let whole = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(as_of(), &pillars).expect("curve"),
    );
    let w = MarketContext::new(as_of())
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(flat(as_of(), 0.042)),
        )
        .with_repo_curve("USD", Arc::new(whole));
    let whole_value = npv(&financed_forward("USD"), &w);
    assert!(
        ((spread_value - whole_value) / spread_value).abs() < 1e-12,
        "{spread_value} vs {whole_value}"
    );
}

/// The composed factor reads directly from the market: what resolution gives
/// a trade financed on the key, the chain included.
#[test]
fn the_composed_repo_factor_reads_from_the_market() {
    let m = chain_market();
    for date in [d(2026, 8, 1), d(2027, 3, 1)] {
        assert_eq!(
            m.repo_discount(SPECIAL, date).expect("reads").to_bits(),
            resolved_df(&m, &repo(SPECIAL), date).to_bits()
        );
    }
    assert!(m.repo_discount("ABSENT", d(2026, 8, 1)).is_err());
}
