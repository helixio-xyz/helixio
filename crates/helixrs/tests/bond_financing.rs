//! Bond financing, verified: the forward-price identity and its fixture, the
//! seam's repo key, the bond forward, the total return swap with its
//! closed-form fair margin, and the risk and identity properties.
//!
//! # The reference fixtures
//!
//! **Bond forward**: valuation 2026-07-01, a 4% semiannual ACT/ACT.ICMA bond issued 2025-05-15 maturing
//! 2033-08-15, flat continuously-compounded 4.2% discount, forward date
//! 2026-09-30. Recorded: spot dirty **99.992220**, clean **98.489458**;
//! forward dirty at flat repo 2% / 3% / 4.2% / 5% / 6%: **98.487009 /
//! 98.735335 / 99.034149 / 99.233857 / 99.484057**.
//!
//! **Total return swap**: valuation 2026-01-01,
//! a 5% annual 30/360 bond issued at valuation maturing 2031-01-01, 1,000,000
//! funded at par, 3Y quarterly resets (weekends-only calendar, following),
//! Act/360 single-curve funding, flat 3% discount and 3.5% repo, 40 bp margin.
//! Recorded: PV **99,147.3995**, fair margin **381.8368 bp**, and the ladder
//! 0 bp → 110,749.1235, 100 bp → 81,744.8135, 400 bp → −5,268.1164.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.

use crate::common::pricing::{every_mode, npv};
use crate::common::{d, eur, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::statics::securities::PriceBasis;
use helixrs::{
    AnyInstrument, BondForward, BondTotalReturnSwap, Book, BusinessDayConvention, DayCountFraction,
    FinancingError, FixedRateBond, FlatHazard, Frequency, Period, PeriodUnit, RiskAxis, Schedule,
    StubPeriodType, Survival, Trade, forward_price_with,
};

use helixrs::market::risk::axis_of;

use helixrs::WeekendsOnly;

use helixrs::{
    CollateralSpec, Curve, MarketContext, PiecewiseDiscount, Priceable, PricingError,
    PricingRiskFactors, YieldCurve, fair_margin_with,
};

const REPO_KEY: &str = "UST-5Y";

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

/// USD discount at `discount`, the repo curve at `repo` under [`REPO_KEY`].
fn market(valuation: Date, discount: f64, repo: Option<f64>) -> MarketContext {
    let mut m = MarketContext::new(valuation).with_discount(
        CollateralSpec::Currency(usd()),
        Arc::new(flat(valuation, discount)),
    );
    if let Some(rate) = repo {
        m = m.with_repo_curve(REPO_KEY, Arc::new(flat(valuation, rate)));
    }
    m
}

// --- the forward price ----------------------------------------------------------

fn fixture_bond() -> FixedRateBond {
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

const FWD_VALUATION: (i32, u32, u32) = (2026, 7, 1);
const FWD_DATE: (i32, u32, u32) = (2026, 9, 30);

fn fwd_valuation() -> Date {
    d(FWD_VALUATION.0, FWD_VALUATION.1, FWD_VALUATION.2)
}
fn fwd_date() -> Date {
    d(FWD_DATE.0, FWD_DATE.1, FWD_DATE.2)
}

#[test]
fn coinciding_curves_make_the_forward_price_an_identity() {
    let disc = flat(fwd_valuation(), 0.042);
    let view = disc.view::<f64>();
    let t = fwd_date();
    // Carry = discount: the correction term is amount·(x − x) and the result is
    // the discount-only price rebased to t, bit for bit.
    let with_carry: f64 =
        forward_price_with(&fixture_bond(), t, &view, &view, PriceBasis::Dirty).expect("prices");
    let flows = fixture_bond().dated_flows_per_100(fwd_valuation());
    let mut rebased = 0.0;
    for (date, amount) in flows {
        let df = view.discount(date).expect("in range");
        if date > t {
            rebased += df * amount;
        } else {
            rebased += (df - df) * amount;
        }
    }
    rebased /= view.discount(t).expect("in range");
    assert_eq!(with_carry, rebased);
}

#[test]
fn the_forward_price_is_monotone_in_the_repo_rate_and_ties_out() {
    let valuation = fwd_valuation();
    let disc = flat(valuation, 0.042);
    let dv = disc.view::<f64>();
    let bond = fixture_bond();

    // Spot dirty and clean at valuation: the forward price at t = valuation.
    let spot_dirty: f64 =
        forward_price_with(&bond, valuation, &dv, &dv, PriceBasis::Dirty).expect("prices");
    let spot_clean: f64 =
        forward_price_with(&bond, valuation, &dv, &dv, PriceBasis::Clean).expect("prices");
    assert!(
        (spot_dirty - 99.992220).abs() < 5e-7,
        "spot dirty {spot_dirty} vs 99.992220"
    );
    assert!(
        (spot_clean - 98.489458).abs() < 5e-7,
        "spot clean {spot_clean} vs 98.489458"
    );

    let t = fwd_date();
    let ladder = [
        (0.020, 98.487009),
        (0.030, 98.735335),
        (0.042, 99.034149),
        (0.050, 99.233857),
        (0.060, 99.484057),
    ];
    let mut last = f64::MIN;
    for (rate, reference) in ladder {
        let repo = flat(valuation, rate);
        let fwd: f64 = forward_price_with(&bond, t, &dv, &repo.view::<f64>(), PriceBasis::Dirty)
            .expect("prices");
        assert!(fwd > last, "not monotone at {rate}: {fwd} after {last}");
        last = fwd;
        assert!(
            (fwd - reference).abs() < 5e-7,
            "repo {rate}: forward dirty {fwd} vs reference {reference}"
        );
    }
}

// --- the seam -----------------------------------------------------------------

fn fixture_forward() -> BondForward {
    BondForward::new(
        fixture_bond(),
        1_000_000.0,
        99.0,
        fwd_date(),
        fwd_date(),
        REPO_KEY,
    )
    .expect("well formed")
}

#[test]
fn a_missing_repo_curve_names_its_key() {
    let no_repo = market(fwd_valuation(), 0.042, None);
    let lifted = no_repo.lift::<f64>();
    let view = no_repo.view(&lifted).expect("layout");
    let Err(err) = view.resolve(&fixture_forward().risk_factors().expect("declares")) else {
        panic!("a market without the repo curve must not resolve")
    };
    match err {
        PricingError::MissingCurve { key, .. } => assert!(key.contains(REPO_KEY), "{key}"),
        other => panic!("wrong error: {other}"),
    }
    // The same market prices the bond forward once the curve is there.
    let with_repo_curve = market(fwd_valuation(), 0.042, Some(0.03));
    let _ = npv(&fixture_forward(), &with_repo_curve);
}

/// A settled forward is worth nothing, and asks no curve for its forward
/// date now behind the valuation date — which would fail it with
/// `BeforeReference`, and with it every book still holding the trade.
#[test]
fn a_settled_forward_is_worth_nothing() {
    for after in [0, 7] {
        let on = fwd_date() + jiff::Span::new().days(after);
        assert_eq!(npv(&fixture_forward(), &market(on, 0.042, Some(0.03))), 0.0);
    }
}

// --- the bond forward -----------------------------------------------------------

#[test]
fn a_forward_struck_at_the_forward_price_is_worthless_clean_or_dirty() {
    let m = market(fwd_valuation(), 0.042, Some(0.03));
    let disc = flat(fwd_valuation(), 0.042);
    let repo = flat(fwd_valuation(), 0.03);
    let dirty: f64 = forward_price_with(
        &fixture_bond(),
        fwd_date(),
        &disc.view::<f64>(),
        &repo.view::<f64>(),
        PriceBasis::Dirty,
    )
    .expect("prices");
    let clean: f64 = forward_price_with(
        &fixture_bond(),
        fwd_date(),
        &disc.view::<f64>(),
        &repo.view::<f64>(),
        PriceBasis::Clean,
    )
    .expect("prices");

    let at_clean = BondForward::new(
        fixture_bond(),
        1_000_000.0,
        clean,
        fwd_date(),
        fwd_date(),
        REPO_KEY,
    )
    .expect("well formed");
    let at_dirty = BondForward::new(
        fixture_bond(),
        1_000_000.0,
        dirty,
        fwd_date(),
        fwd_date(),
        REPO_KEY,
    )
    .expect("well formed")
    .with_strike_basis(helixrs::PriceBasis::Dirty);
    assert!(
        npv(&at_clean, &m).abs() < 1e-6,
        "clean strike: {}",
        npv(&at_clean, &m)
    );
    assert!(
        npv(&at_dirty, &m).abs() < 1e-6,
        "dirty strike: {}",
        npv(&at_dirty, &m)
    );

    // Off the forward price the value is the price gap, notional-scaled and
    // discounted to settlement; the short side is the negative.
    let long = fixture_forward();
    let df: f64 = disc.view::<f64>().discount(fwd_date()).expect("in range");
    let expected = (dirty - (99.0 + fixture_bond().accrued(fwd_date()))) * 10_000.0 * df;
    assert!((npv(&long, &m) - expected).abs() < 1e-6 * expected.abs());
    assert_eq!(
        npv(&long.clone().with_position(helixrs::Position::Short), &m),
        -npv(&long, &m)
    );
}

#[test]
fn knockout_scales_the_forward_by_survival() {
    const HAZARD: f64 = 0.02;
    let survival = Survival::FlatHazard(
        FlatHazard::new(fwd_valuation(), HAZARD, DayCountFraction::Act365Fixed)
            .expect("well formed"),
    );
    let m = market(fwd_valuation(), 0.042, Some(0.03)).with_credit_curve(
        "ISSUER/SeniorUnSec/XR14/USD".parse().unwrap(),
        Arc::new(survival),
        None,
    );
    let plain = npv(&fixture_forward(), &m);
    let knocked = npv(
        &fixture_forward().with_knockout("ISSUER/SeniorUnSec/XR14/USD".parse().unwrap()),
        &m,
    );
    let tau = DayCountFraction::Act365Fixed.year_fraction(fwd_valuation(), fwd_date());
    let s = (-HAZARD * tau).exp();
    assert!(
        (knocked - s * plain).abs() < 1e-9 * plain.abs(),
        "knocked {knocked} vs S·plain {}",
        s * plain
    );
    // Knocking out declares the issuer: without its curve the forward does
    // not resolve.
    let no_credit = market(fwd_valuation(), 0.042, Some(0.03));
    let lifted = no_credit.lift::<f64>();
    let view = no_credit.view(&lifted).expect("layout");
    let factors = fixture_forward().with_knockout("ISSUER/SeniorUnSec/XR14/USD".parse().unwrap());
    assert!(
        view.resolve(&factors.risk_factors().expect("declares"))
            .is_err()
    );
}

#[test]
fn inverted_forward_dates_are_rejected() {
    let err = BondForward::new(
        fixture_bond(),
        1.0,
        99.0,
        fwd_date(),
        fwd_valuation(),
        REPO_KEY,
    )
    .expect_err("settlement before the forward date");
    assert!(matches!(
        err,
        FinancingError::SettlementBeforeForward { .. }
    ));
}

#[test]
fn the_bond_forward_values_identically_in_every_mode() {
    let m = market(fwd_valuation(), 0.042, Some(0.03));
    let (passive, forward_mode, reverse) = every_mode(&fixture_forward(), &m);
    assert_eq!(passive, forward_mode);
    assert_eq!(passive, reverse);
}

// --- the total return swap ------------------------------------------------------

const TRS_VALUATION: (i32, u32, u32) = (2026, 1, 1);
const TRS_NOTIONAL: f64 = 1_000_000.0;
const TRS_MARGIN: f64 = 0.004;

fn trs_valuation() -> Date {
    d(TRS_VALUATION.0, TRS_VALUATION.1, TRS_VALUATION.2)
}

fn trs_bond() -> FixedRateBond {
    FixedRateBond::bullet(
        usd(),
        trs_valuation(),
        d(2031, 1, 1),
        0.05,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
}

/// Quarterly resets for three years from valuation, following on weekends.
fn quarterly_resets() -> Vec<Date> {
    Schedule::builder(
        trs_valuation(),
        d(2029, 1, 1),
        Period::new(3, PeriodUnit::Month),
        &WeekendsOnly,
    )
    .with_business_day_convention(BusinessDayConvention::Following)
    .with_stub(StubPeriodType::ShortFinal)
    .build()
    .expect("a schedule")
    .dates
}

fn fixture_trs(margin: f64) -> BondTotalReturnSwap {
    BondTotalReturnSwap::new(
        trs_bond(),
        TRS_NOTIONAL,
        100.0,
        quarterly_resets(),
        REPO_KEY,
    )
    .expect("well formed")
    .with_funding_margin(margin)
}

fn trs_market(repo: f64, discount: f64) -> MarketContext {
    market(trs_valuation(), discount, Some(repo))
}

/// The first funding period resets on the valuation date. Before its print
/// is out it projects; once published, the print is read, and the value
/// moves linearly in it.
#[test]
fn a_funding_reset_today_reads_the_print_once_it_is_out() {
    const INDEX: &str = "USD-SOFR";
    let trs = fixture_trs(TRS_MARGIN).with_funding_index(INDEX);
    assert_eq!(trs.reset_schedule[0], trs_valuation());
    let base =
        trs_market(0.03, 0.035).with_projection(INDEX, Arc::new(flat(trs_valuation(), 0.035)));
    let with_print = |rate: f64| {
        base.clone().with_fixings(
            helixrs::FixingStore::from_observations(&[(INDEX, trs_valuation(), rate)])
                .expect("well formed"),
        )
    };

    // Nothing published yet: prices off the curve rather than refusing.
    let projected = npv(&trs, &base);
    let low = npv(&trs, &with_print(0.02));
    let mid = npv(&trs, &with_print(0.04));
    let high = npv(&trs, &with_print(0.06));
    assert!(projected.is_finite());
    assert!(
        (mid - low).abs() > 1.0,
        "the print moves the value: {low} vs {mid}"
    );
    assert!(
        ((high - mid) - (mid - low)).abs() < 1e-6,
        "linear in the print: {low}, {mid}, {high}"
    );
}

#[test]
fn foreign_funding_without_an_opening_fx_rate_is_a_typed_error() {
    let err = fixture_trs(0.0)
        .with_funding_collateral(CollateralSpec::Currency(eur()))
        .expect_err("EUR funding on a USD bond");
    assert!(matches!(
        err,
        FinancingError::MixedCurrencies { bond, funding } if bond == usd() && funding == eur()
    ));
    let err = BondTotalReturnSwap::new(trs_bond(), 1.0, 100.0, vec![trs_valuation()], REPO_KEY)
        .expect_err("one boundary");
    assert!(matches!(err, FinancingError::MalformedResets));
}

#[test]
fn pv_is_affine_in_the_margin_and_zero_at_the_fair_margin() {
    let m = trs_market(0.035, 0.03);
    let at = |margin: f64| npv(&fixture_trs(margin), &m);
    let (lo, mid, hi) = (at(0.0), at(0.01), at(0.02));
    let second_difference = hi - 2.0 * mid + lo;
    assert!(
        second_difference.abs() < 1e-9 * mid.abs(),
        "second difference {second_difference} on {lo} / {mid} / {hi}"
    );

    let fair = {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let swap = fixture_trs(TRS_MARGIN);
        let resolved = view
            .resolve(&swap.risk_factors().expect("declares"))
            .expect("resolves");
        let closed: f64 = fair_margin_with(&swap, &resolved).expect("prices");
        // The par measure of the swap is its fair margin.
        assert_eq!(closed, swap.par_spread(&resolved).expect("prices"));
        closed
    };
    let at_fair = at(fair);
    assert!(
        at_fair.abs() < 1e-9 * TRS_NOTIONAL,
        "at the fair margin: {at_fair}"
    );

    // The payer is the receiver's mirror.
    let payer = fixture_trs(TRS_MARGIN).paying_total_return();
    assert_eq!(npv(&payer, &m), -npv(&fixture_trs(TRS_MARGIN), &m));
}

#[test]
fn the_first_period_anchors_on_the_initial_price() {
    // Bumping the contractual initial price by one point moves the value by
    // exactly N/100 discounted to the first reset end, on the receiving side.
    let m = trs_market(0.035, 0.03);
    let base = npv(&fixture_trs(TRS_MARGIN), &m);
    let mut bumped = fixture_trs(TRS_MARGIN);
    bumped.basket.constituents[0].initial_price = 101.0;
    // The funded notional moves with the initial price too, so the funding
    // leg scales by 1.01: isolate the return-leg effect by holding it.
    let first_end = quarterly_resets()[1];
    let df: f64 = flat(trs_valuation(), 0.03)
        .view::<f64>()
        .discount(first_end)
        .expect("in range");
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bumped.risk_factors().expect("declares"))
        .expect("resolves");
    let return_base = fixture_trs(TRS_MARGIN)
        .return_leg_npv(&resolved)
        .expect("prices");
    let return_bumped = bumped.return_leg_npv(&resolved).expect("prices");
    let expected = -TRS_NOTIONAL / 100.0 * df;
    assert!(
        (return_bumped - return_base - expected).abs() < 1e-6,
        "return leg moved {} vs {expected}",
        return_bumped - return_base
    );
    assert!(npv(&bumped, &m) < base);
}

#[test]
fn coupon_pass_through_timing_shifts_the_value() {
    // The 2028 coupon falls on a Saturday, so its reset boundary rolls two
    // days later: passed through at the reset it is worth a little less than
    // paid on its own date.
    let m = trs_market(0.035, 0.03);
    let later = npv(&fixture_trs(TRS_MARGIN), &m);
    let sooner = npv(&fixture_trs(TRS_MARGIN).paying_coupons_immediately(), &m);
    assert!(
        sooner > later,
        "earlier coupons are worth more: {sooner} vs {later}"
    );
    let coupon = TRS_NOTIONAL * 0.05;
    let curve = flat(trs_valuation(), 0.03);
    let gap = coupon
        * (curve
            .view::<f64>()
            .discount(d(2028, 1, 1))
            .expect("in range")
            - curve
                .view::<f64>()
                .discount(d(2028, 1, 3))
                .expect("in range"));
    assert!(
        (sooner - later - gap).abs() < 1e-6,
        "{} vs {gap}",
        sooner - later
    );
}

#[test]
fn the_trs_reference_figures_are_reproduced() {
    let m = trs_market(0.035, 0.03);
    let value = npv(&fixture_trs(TRS_MARGIN), &m);
    assert!(
        (value - 99_147.399_5).abs() < 5e-5,
        "PV {value} vs reference 99,147.3995"
    );
    let fair = {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let swap = fixture_trs(TRS_MARGIN);
        let resolved = view
            .resolve(&swap.risk_factors().expect("declares"))
            .expect("resolves");
        fair_margin_with(&swap, &resolved).expect("prices")
    };
    assert!(
        (fair * 1e4 - 381.8368).abs() < 5e-5,
        "fair margin {} bp vs reference 381.8368",
        fair * 1e4
    );
    for (margin, reference) in [
        (0.0, 110_749.123_5),
        (0.01, 81_744.813_5),
        (0.04, -5_268.116_4),
    ] {
        let value = npv(&fixture_trs(margin), &m);
        assert!(
            (value - reference).abs() < 5e-5,
            "margin {margin}: {value} vs reference {reference}"
        );
    }
}

// --- risk and identity ----------------------------------------------------------

#[test]
fn trs_risk_lands_on_the_repo_and_rate_axes() {
    let m = trs_market(0.035, 0.03);
    let book = Book::new()
        .with(Trade::new(
            "TRS-001",
            AnyInstrument::BondTotalReturnSwap(Box::new(fixture_trs(TRS_MARGIN))),
            1.0,
        ))
        .reporting_in(usd());
    let (value, risk) = book.risk_on(&m).expect("values and risks");
    assert_eq!(value, npv(&fixture_trs(TRS_MARGIN), &m));
    let rows_on = |axis: RiskAxis| {
        risk.entries()
            .iter()
            .filter(|e| axis_of(&e.id) == Some(axis) && e.value != 0.0)
            .count()
    };
    assert!(rows_on(RiskAxis::Repo) > 0, "no repo rows");
    assert!(rows_on(RiskAxis::Rate) > 0, "no rate rows");
    // Carry is worth more when repo is cheaper: the receiver is short repo.
    assert!(risk.total_on(RiskAxis::Repo) != 0.0);
}

#[test]
fn the_trs_values_identically_in_every_mode() {
    let m = trs_market(0.035, 0.03);
    let (passive, forward_mode, reverse) = every_mode(&fixture_trs(TRS_MARGIN), &m);
    assert_eq!(passive, forward_mode);
    assert_eq!(passive, reverse);
}

/// The bare verbs over an instrument and a bond read exactly what the typed
/// forms read on a resolved view.
#[test]
fn the_bare_financing_verbs_read_as_the_typed_forms() {
    let swap = fixture_trs(0.0010);
    let instrument = AnyInstrument::BondTotalReturnSwap(Box::new(swap.clone()));
    let m = trs_market(0.03, 0.035);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&PricingRiskFactors::risk_factors(&swap).expect("declares"))
        .expect("resolves");
    assert_eq!(
        helixrs::trs_fair_margin(&instrument, &m).expect("solves"),
        helixrs::fair_margin_with(&swap, &resolved).expect("solves")
    );

    let bond = fixture_bond();
    let with_repo_curve = market(fwd_valuation(), 0.042, Some(0.03));
    let bare = helixrs::forward_price(
        &bond,
        &with_repo_curve,
        fwd_date(),
        helixrs::PriceBasis::Clean,
        Some(REPO_KEY),
    )
    .expect("prices");
    let lifted = with_repo_curve.lift::<f64>();
    let view = with_repo_curve.view(&lifted).expect("layout");
    let collateral = helixrs::CollateralSpec::Currency(bond.currency);
    let factors = helixrs::RiskFactors::discounted_by(&collateral).financed_on(REPO_KEY);
    let resolved = view.resolve(&factors).expect("resolves");
    let carry = resolved.repo.as_ref().expect("a repo curve");
    let typed: f64 = helixrs::forward_price_with(
        &bond,
        fwd_date(),
        &resolved.disc,
        carry,
        helixrs::PriceBasis::Clean,
    )
    .expect("prices");
    assert_eq!(bare, typed);
}

/// Past its second reset the struck price is a fact of the trade, so the swap
/// refuses naming it; restated from that reset at the struck price it prices.
#[test]
fn a_swap_past_a_reset_refuses_by_name_and_prices_restated() {
    const INDEX: &str = "USD-SOFR";
    let resets = quarterly_resets();
    let at = resets[2] + jiff::Span::new().days(1);
    let m = market(at, 0.035, Some(0.03));
    let seasoned = fixture_trs(TRS_MARGIN).with_funding_gearing(0.0);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&seasoned.risk_factors().expect("declares"))
        .expect("resolves");
    match seasoned.npv(&resolved) {
        Err(PricingError::SeasonedReset { reset, .. }) => assert_eq!(reset, resets[2]),
        other => panic!("{other:?}"),
    }
    // Restated, its funding resets on a named index whose print is out.
    let m = m
        .with_projection(INDEX, Arc::new(flat(at, 0.035)))
        .with_fixings(
            helixrs::FixingStore::from_observations(&[(INDEX, resets[2], 0.034)]).unwrap(),
        );
    let restated = BondTotalReturnSwap::new(
        trs_bond(),
        TRS_NOTIONAL,
        99.5,
        resets[2..].to_vec(),
        REPO_KEY,
    )
    .expect("well formed")
    .with_funding_margin(TRS_MARGIN)
    .with_funding_index(INDEX);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&restated.risk_factors().expect("declares"))
        .expect("resolves");
    assert!(restated.npv(&resolved).expect("prices").is_finite());
    // Funded at a fixed margin, the begun period is known and prices; floating
    // on no index, its rate is not, and the swap refuses by name.
    let price = |swap: &BondTotalReturnSwap| {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&swap.risk_factors().expect("declares"))
            .expect("resolves");
        swap.npv(&resolved)
    };
    let unindexed = BondTotalReturnSwap::new(
        trs_bond(),
        TRS_NOTIONAL,
        99.5,
        resets[2..].to_vec(),
        REPO_KEY,
    )
    .expect("well formed")
    .with_funding_margin(TRS_MARGIN);
    assert!(
        price(&unindexed.clone().with_funding_gearing(0.0))
            .expect("prices")
            .is_finite()
    );
    match price(&unindexed) {
        Err(PricingError::UnfixedFunding { start, .. }) => assert_eq!(start, resets[2]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn csa_coupon_discounting_removes_the_interim_coupon_at_its_discount_pv() {
    use helixrs::{CouponDiscounting, forward_price_with_coupon_discounting};
    let valuation = fwd_valuation();
    let coupon_date = d(2026, 8, 15);
    let m = market(valuation, 0.042, Some(0.03));
    let bond = fixture_bond();
    let df = |rate: f64, date| {
        (-rate * DayCountFraction::Act365Fixed.year_fraction(valuation, date)).exp()
    };
    for end in [d(2026, 8, 14), coupon_date, fwd_date()] {
        let price = |mode| {
            forward_price_with_coupon_discounting(
                &bond,
                &m,
                end,
                PriceBasis::Dirty,
                Some(REPO_KEY),
                mode,
            )
            .expect("prices")
        };
        let repo = price(CouponDiscounting::Repo);
        let csa = price(CouponDiscounting::Csa);
        let expected = if end < coupon_date {
            0.0
        } else {
            2.0 * (df(0.03, coupon_date) - df(0.042, coupon_date)) / df(0.03, end)
        };
        assert!((csa - repo - expected).abs() < 1e-11);
        assert_eq!(
            repo,
            helixrs::forward_price(&bond, &m, end, PriceBasis::Dirty, Some(REPO_KEY))
                .expect("default")
        );
    }
    let trade = fixture_forward().with_coupon_discounting(CouponDiscounting::Csa);
    let (passive, forward, reverse) = every_mode(&trade, &m);
    assert_eq!(passive, forward);
    assert_eq!(passive, reverse);
}

#[test]
fn forward_coupon_modes_match_parallel_rate_and_repo_bumps() {
    use helixrs::CouponDiscounting;
    for mode in [CouponDiscounting::Repo, CouponDiscounting::Csa] {
        let trade = fixture_forward().with_coupon_discounting(mode);
        let book = Book::new()
            .with(Trade::new(
                "FWD",
                AnyInstrument::BondForward(Box::new(trade.clone())),
                1.0,
            ))
            .reporting_in(usd());
        let curves = |disc, repo| market(fwd_valuation(), disc, Some(repo));
        let (_, risk) = book.risk_on(&curves(0.042, 0.03)).expect("risk");
        for (axis, dr, dq) in [(RiskAxis::Rate, 1.0, 0.0), (RiskAxis::Repo, 0.0, 1.0)] {
            let value = |h| npv(&trade, &curves(0.042 + dr * h, 0.03 + dq * h));
            // Convert pillar log-discount adjoints to a parallel zero-rate move.
            let aad = risk
                .entries()
                .iter()
                .filter(|e| axis_of(&e.id) == Some(axis))
                .map(|e| {
                    let t = DayCountFraction::Act365Fixed
                        .year_fraction(fwd_valuation(), e.id.date().expect("pillar"));
                    -t * e.value
                })
                .sum::<f64>()
                * 1e-4;
            for h in [1e-6, 5e-7] {
                let bump = (value(h) - value(-h)) / (2.0 * h) * 1e-4;
                assert!(
                    (aad - bump).abs() < 1e-6,
                    "{mode:?} {axis:?} USD/bp: {aad} vs {bump}"
                );
            }
        }
    }
}

#[test]
fn reinvestment_horizons_and_funding_discounting_price_in_every_mode() {
    use helixrs::{FundingDiscounting, ReinvestmentHorizon};
    let m = trs_market(0.035, 0.03);
    let mut reset = fixture_trs(TRS_MARGIN).reinvesting_coupons(ReinvestmentHorizon::NextReset);
    reset.funding_discounting = FundingDiscounting::Repo;
    let maturity = reset
        .clone()
        .reinvesting_coupons(ReinvestmentHorizon::Maturity);
    for trade in [&reset, &maturity] {
        let (passive, forward, reverse) = every_mode(trade, &m);
        assert_eq!(passive, forward);
        assert_eq!(passive, reverse);
    }
    // Only the first two coupons change settlement. The last is already
    // delivered on the final reset, including any weekend adjustment.
    let final_date = *reset.reset_schedule.last().unwrap();
    let carried = |date, pay| {
        let tau = DayCountFraction::Act365Fixed.year_fraction(date, pay);
        let t = DayCountFraction::Act365Fixed.year_fraction(trs_valuation(), pay);
        TRS_NOTIONAL * 0.05 * (0.035 * tau - 0.03 * t).exp()
    };
    let expected: f64 = [d(2027, 1, 1), d(2028, 1, 1)]
        .into_iter()
        .map(|date| {
            let next = reset.reset_schedule.iter().find(|&&t| t >= date).unwrap();
            carried(date, final_date) - carried(date, *next)
        })
        .sum();
    assert!((npv(&maturity, &m) - npv(&reset, &m) - expected).abs() < 1e-6);
}

#[test]
fn funded_trs_is_a_bond_purchase_without_a_financing_curve() {
    use helixrs::TrsFunding;
    let day = d(2026, 7, 1);
    let end = d(2031, 1, 1);
    let m = market(day, 0.04, None);
    let swap = BondTotalReturnSwap::new(
        trs_bond(),
        TRS_NOTIONAL,
        99.0,
        vec![day, d(2027, 1, 1), end],
        REPO_KEY,
    )
    .unwrap()
    .with_trs_funding(TrsFunding::FullyFunded, None)
    .unwrap();
    let dirty = TRS_NOTIONAL * 1.015;
    assert!((swap.funding_amount() - dirty).abs() < 1e-8);
    assert_eq!(swap.funded_notional(), 0.0);
    let df = |t| (-0.04 * DayCountFraction::Act365Fixed.year_fraction(day, t)).exp();
    let coupons: f64 = (2027..=2031).map(|y| 50000.0 * df(d(y, 1, 1))).sum();
    let expected = coupons + TRS_NOTIONAL * df(end) - dirty;
    let (passive, forward, reverse) = every_mode(&swap, &m);
    for pv in [passive, forward, reverse] {
        assert!((pv - expected).abs() < 1e-6);
    }
}

#[test]
fn partial_trs_finances_dirty_cash_after_haircut() {
    use helixrs::TrsFunding;
    let day = d(2026, 7, 1);
    let end = d(2026, 10, 1);
    let m = market(day, 0.04, Some(0.03));
    let swap = BondTotalReturnSwap::new(trs_bond(), TRS_NOTIONAL, 99.0, vec![day, end], REPO_KEY)
        .unwrap()
        .with_funding_gearing(0.)
        .with_funding_margin(0.036);
    let partial = swap
        .clone()
        .with_trs_funding(TrsFunding::PartiallyFunded, Some(0.10))
        .unwrap();
    assert!((partial.upfront_amount() - 101500.).abs() < 1e-8);
    assert!((partial.funded_notional() - 913500.).abs() < 1e-8);
    let df = (-0.04_f64 * 92.0 / 365.0).exp();
    let secured = partial.clone().with_independent_amount(0.20).unwrap();
    assert!((secured.collateral_received() - 182700.).abs() < 1e-8);
    assert!((secured.cash_out() - 730800.).abs() < 1e-8);
    assert_eq!(secured.exposure(0.).unwrap(), secured.cash_out());
    assert!((secured.exposure(500.).unwrap() - 731300.).abs() < 1e-8);
    assert!((secured.exposure(-500.).unwrap() - 730300.).abs() < 1e-8);
    assert!(secured.exposure(f64::NAN).is_err());
    assert_eq!(npv(&secured, &m), npv(&partial, &m));
    let expected = 101500.0 * ((1.0 + 0.036 * 92.0 / 360.0) * df - 1.);
    assert!((npv(&partial, &m) - npv(&swap, &m) - expected).abs() < 1e-6);
}

#[test]
fn constant_fx_scales_both_trs_legs_including_partial_and_full_funding() {
    use helixrs::{CurrencyPair, FxRates, TrsFunding};
    let day = trs_valuation();
    let m = market(day, 0.04, Some(0.03))
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(flat(day, 0.04)))
        .with_fx_rates(FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.25)]).unwrap());
    for local in [
        fixture_trs(0.035)
            .with_funding_gearing(0.)
            .with_trs_funding(TrsFunding::PartiallyFunded, Some(0.10))
            .unwrap(),
        fixture_trs(0.)
            .with_trs_funding(TrsFunding::FullyFunded, None)
            .unwrap(),
    ] {
        let foreign = local
            .clone()
            .with_cross_currency(eur(), 0.8, None, None)
            .unwrap();
        assert_eq!(foreign.funding_currency(), eur());
        assert!((foreign.funding_amount() - 0.8 * local.funding_amount()).abs() < 1e-8);
        assert!((npv(&foreign, &m) - 0.8 * npv(&local, &m)).abs() < 1e-6);
    }
}

#[test]
fn trade_quantity_scales_the_forward_and_both_derivatives() {
    use helixrs::qad::SecondOrderForward;
    let m = market(fwd_valuation(), 0.042, Some(0.03));
    let f = fixture_forward();
    let instrument = Arc::new(AnyInstrument::BondForward(Box::new(f.clone())));
    let mut inputs = m.lift::<SecondOrderForward<f64>>();
    for p in inputs.parameters_mut() {
        *p = SecondOrderForward::variable(p.value());
    }
    let view = m.view(&inputs).expect("layout");
    let v = view
        .resolve(&f.risk_factors().expect("factors"))
        .expect("resolve");
    let raw = f.npv(&v).expect("forward");
    assert_ne!(raw.first_derivative(), 0.);
    assert_ne!(raw.second_derivative(), 0.);
    for q in [
        1.,
        1.0_f64.next_up(),
        1.0_f64.next_down(),
        -1.,
        0.25,
        -0.5,
        0.,
        -0.,
    ] {
        let trade = Trade::new("forward", Arc::clone(&instrument), q);
        let actual = Priceable::npv(&trade, &v).expect("trade");
        let expected = raw * q;
        for (a, b) in [
            (actual.value(), expected.value()),
            (actual.first_derivative(), expected.first_derivative()),
            (actual.second_derivative(), expected.second_derivative()),
        ] {
            assert_eq!(a.to_bits(), b.to_bits(), "quantity {q}");
        }
    }
}

#[test]
fn trade_quantity_follows_the_effective_unwind_date() {
    use crate::common::pricing::try_npv;
    let f = fixture_forward();
    let instrument = Arc::new(AnyInstrument::BondForward(Box::new(f.clone())));
    let partial = d(2026, 7, 2);
    let closed = d(2026, 7, 4);
    let trade = Trade::new("forward", Arc::clone(&instrument), 2.)
        .unwind(partial, partial, Some(f.notional), 0., 0.)
        .expect("half")
        .unwind(closed, closed, None, 0., 0.)
        .expect("rest");
    for (day, q) in [(1, 2.), (2, 1.), (3, 1.), (4, 0.), (5, 0.)] {
        let date = d(2026, 7, day);
        let m = market(date, 0.042, Some(0.03));
        assert_eq!(trade.quantity_at(date), q);
        let expected = if q == 0. { 0. } else { npv(&f, &m) * q };
        assert_eq!(npv(&trade, &m).to_bits(), expected.to_bits());
    }
    let missing = market(closed, 0.042, None);
    let zero = Trade::new("zero", instrument, 0.);
    assert!(
        matches!(try_npv(&zero,&missing),Err(PricingError::MissingCurve{key,..}) if key.contains(REPO_KEY))
    );
    // Supply only discounting to isolate the trade's own early return
    // from the earlier check of declared factors during view resolution.
    let lifted = missing.lift::<f64>();
    let view = missing.view(&lifted).expect("layout");
    let mut factors = f.risk_factors().expect("factors");
    factors.repo = None;
    let v = view.resolve(&factors).expect("discounting only");
    assert!(matches!(
        Priceable::npv(&zero, &v),
        Err(PricingError::UnsupportedForProduct { .. })
    ));
    assert_eq!(
        Priceable::npv(&trade, &v).expect("closed").to_bits(),
        0_f64.to_bits()
    );
}

#[test]
fn trade_quantity_keeps_settled_values_passive_and_active_seeds_independent() {
    use helixrs::qad::{Adjoint, Tape};
    let f = fixture_forward();
    let trade = Trade::new("unit", AnyInstrument::BondForward(Box::new(f.clone())), 1.);
    let mut tape = Tape::empty();
    for date in [fwd_valuation(), fwd_date()] {
        let m = market(date, 0.042, Some(0.03));
        let _guard = tape.record();
        let mut inputs = m.lift::<Adjoint<f64>>();
        inputs.register(&mut tape);
        let view = m.view(&inputs).expect("layout");
        let v = view
            .resolve(&f.risk_factors().expect("factors"))
            .expect("resolve");
        let before = tape.statement_count();
        let actual = Priceable::npv(&trade, &v).expect("trade");
        if date == fwd_date() {
            assert!(!actual.is_recorded());
            assert_eq!(tape.statement_count(), before);
        } else {
            assert!(actual.is_recorded());
        }
        let reference = f.npv(&v).expect("forward") * 1.;
        let mut sweep = |out: Adjoint<f64>, seed| {
            tape.clear_adjoints();
            out.set_adjoint(&mut tape, seed);
            tape.sweep();
            inputs
                .parameters()
                .iter()
                .map(|p| p.adjoint(&tape).to_bits())
                .collect::<Vec<_>>()
        };
        for seed in [1., -2., 1.] {
            assert_eq!(sweep(actual, seed), sweep(reference, seed));
        }
    }
}
