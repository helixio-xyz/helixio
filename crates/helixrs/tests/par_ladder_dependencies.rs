//! The par basis through calibration dependencies, verified against
//! revaluation.
//!
//! A curve solved against another carries columns on that curve's quotes. The
//! check is the one `par_basis.rs` holds the own columns to, one solve deeper:
//! move an upstream quote, re-solve the upstream, re-solve every curve that
//! was solved against it, revalue, and compare.

use crate::common::{d, valuation};
use std::sync::Arc;

use helixrs::calibration::CurveProvenance;
use helixrs::market::store::{PinnedCurve, PinnedSurvival};
use helixrs::statics::templates::credit::cds_standard;
use helixrs::statics::templates::registry;
use helixrs::{
    Aggregation, AnyInstrument, AnyTemplate, Basis, Book, CalibrationInstrument,
    CalibrationOptions, CollateralSpec, CreditDefaultSwap, Curve, CurveId, FixingStore, FxRates,
    Label, MarketContext, Measure, Period, PeriodUnit, PiecewiseDiscount, RiskAxis, RiskError,
    RiskFrame, Scale, Trade, Upstream, YieldCurve, calibrate_curve_helpers, calibrate_on,
    calibrate_survival_density_on, calibrate_survival_on, calibrate_with_on, spot_effective_date,
    swap_builder_on_index,
};

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}

const NOTIONAL: f64 = 10_000_000.0;
const TENORS: [i32; 4] = [1, 2, 5, 10];
const ESTR: [f64; 4] = [0.0230, 0.0245, 0.0262, 0.0280];
const EURIBOR_3M: [f64; 4] = [0.0255, 0.0272, 0.0291, 0.0311];
const CDS: [f64; 4] = [0.0080, 0.0100, 0.0130, 0.0170];
const ENTITY: &str = "ACME";
const RECOVERY: f64 = 0.40;
const ESTR_INDEX: &str = "EUR-ESTR";
const E3M_INDEX: &str = "EUR-EURIBOR-3M";

/// A solved curve as a market pins it: the curve and its ladder, each behind
/// one handle so every role and every dependency sees the same identity.
#[derive(Clone)]
struct Solved {
    curve: Arc<Curve>,
    ladder: Arc<CurveProvenance>,
}

impl Solved {
    fn upstream(&self) -> Upstream<'_> {
        Upstream {
            curve: &self.curve,
            ladder: Some(&self.ladder),
        }
    }
    fn pinned(&self) -> PinnedCurve {
        PinnedCurve::from(Arc::clone(&self.curve))
            .with_provenance(Arc::clone(&self.ladder))
            .expect("a matching ladder")
    }
}

fn rate_ladder(index: &str, template: &str, quotes: &[f64; 4]) -> Vec<CalibrationInstrument> {
    let (spot_lag, calendar, bdc) = match registry::lookup(template).expect("a registered template")
    {
        AnyTemplate::Ois(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        AnyTemplate::Vanilla(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        _ => panic!("a swap template"),
    };
    let spot = spot_effective_date(&calendar, valuation(), spot_lag, bdc);
    TENORS
        .iter()
        .zip(quotes)
        .map(|(years, quote)| {
            let termination =
                calendar.advance(spot, Period::new(*years, PeriodUnit::Year), bdc, false);
            let swap = swap_builder_on_index(spot, termination, index)
                .expect("a registered index")
                .with_notional(NOTIONAL)
                .with_fixed_rate(*quote)
                .build()
                .expect("well specified");
            CalibrationInstrument::par(
                swap.final_payment_date().expect("a dated swap"),
                swap,
                *quote,
            )
        })
        .collect()
}

fn estr(quotes: &[f64; 4]) -> Solved {
    let out = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &rate_ladder(ESTR_INDEX, "EUR-ESTR-OIS", quotes),
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    Solved {
        curve: Arc::new(Curve::Piecewise(out.curve)),
        ladder: Arc::new(out.provenance.ladder().expect("a ladder").clone()),
    }
}

fn e3m_over(discount: Upstream<'_>, quotes: &[f64; 4]) -> Solved {
    let out = calibrate_with_on(
        &helixrs::MarketContext::new(valuation()),
        &rate_ladder(E3M_INDEX, "EUR-EURIBOR-3M-IRS", quotes),
        discount,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    Solved {
        curve: Arc::new(Curve::Piecewise(out.curve)),
        ladder: Arc::new(out.provenance.ladder().expect("a ladder").clone()),
    }
}

fn cds(tenor: u32, coupon: f64) -> CreditDefaultSwap {
    CreditDefaultSwap::standard(
        &cds_standard(),
        valuation(),
        ENTITY,
        ccy("USD"),
        tenor,
        NOTIONAL,
    )
    .with_coupon(coupon)
    .build()
    .expect("a standard contract")
}
fn credit_id() -> helixrs::CreditCurveId {
    format!("{ENTITY}/SeniorUnSec/XR14/USD")
        .parse()
        .expect("a credit identity")
}
fn cds_ladder(quotes: &[f64; 4]) -> Vec<CalibrationInstrument> {
    [1, 2, 5, 10]
        .iter()
        .zip(quotes)
        .map(|(t, q)| {
            let contract = cds(*t, *q);
            CalibrationInstrument::par(contract.maturity(), AnyInstrument::Cds(contract), *q)
        })
        .collect()
}
fn survival_over(discount: Upstream<'_>, quotes: &[f64; 4], density: bool) -> PinnedSurvival {
    let (fixings, fx) = (FixingStore::new(), FxRates::new());
    if density {
        calibrate_survival_density_on(
            &helixrs::MarketContext::new(valuation())
                .with_fixings(fixings.clone())
                .with_fx_rates(fx.clone()),
            &cds_ladder(quotes),
            discount,
            Some(RECOVERY),
            helixrs::DayCountFraction::Act365Fixed,
            &helixrs::CalibrationOptions::default(),
        )
        .expect("solves")
        .into()
    } else {
        calibrate_survival_on(
            &helixrs::MarketContext::new(valuation())
                .with_fixings(fixings.clone())
                .with_fx_rates(fx.clone()),
            &cds_ladder(quotes),
            discount,
            Some(RECOVERY),
            helixrs::DayCountFraction::Act365Fixed,
            &helixrs::CalibrationOptions::default(),
        )
        .expect("solves")
        .into()
    }
}

/// ESTR under both of its roles, EURIBOR 3M projecting.
fn dual_market(estr: &Solved, e3m: &Solved) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("EUR")), estr.pinned())
        .with_projection(ESTR_INDEX, estr.pinned())
        .with_projection(E3M_INDEX, e3m.pinned())
}

/// A seven-year EURIBOR 3M receiver, off every pillar.
fn swap_book() -> Book {
    let swap = swap_builder_on_index(d(2026, 1, 6), d(2033, 1, 6), E3M_INDEX)
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.0250)
        .build()
        .expect("well specified");
    Book::new().with(Trade::new("t1", swap, 1.0))
}

fn moved(quotes: &[f64; 4], j: usize, bump: f64) -> [f64; 4] {
    let mut out = *quotes;
    out[j] += bump;
    out
}

/// The par ladder on `axis`, keyed by `(curve, tenor)`.
fn ladder_rows(book: &Book, market: &MarketContext, axis: RiskAxis) -> Vec<(String, String, f64)> {
    book.report_on(market, &[Measure::par_ladder(axis)])
        .expect("a par basis")
        .into_iter()
        .map(|row| match row.label {
            Label::Point { curve, tenor, .. } => (
                curve.map_or_default(|c| c.to_string()),
                tenor.map_or_default(|t| t.to_string()),
                row.value,
            ),
            other => panic!("a ladder row carries a point label, not {other:?}"),
        })
        .collect()
}

/// The `j`-th row of `curve`: columns come in calibration instrument order, so position is the
/// calibration instrument, with or without a tenor label.
fn row_of(rows: &[(String, String, f64)], curve: &str, j: usize) -> f64 {
    rows.iter()
        .filter(|(c, _, _)| c == curve)
        .nth(j)
        .unwrap_or_else(|| panic!("row {j} of {curve} in {rows:?}"))
        .2
}

fn assert_close(what: &str, reported: f64, revalued: f64) {
    let scale = reported.abs().max(revalued.abs()).max(1.0);
    assert!(
        (reported - revalued).abs() <= 1e-4 * scale,
        "{what}: the ladder reports {reported}, revaluation says {revalued}"
    );
}

/// A swap on a projection solved over a discount: its ESTR rows are what
/// moving each ESTR quote does once the projection is re-solved over the
/// moved discount, and the ladder carries one row per calibration instrument of either curve.
#[test]
fn a_dual_curve_ladder_lands_on_the_discount_quotes_through_the_re_solve() {
    let base = estr(&ESTR);
    let proj = e3m_over(base.upstream(), &EURIBOR_3M);
    let market = dual_market(&base, &proj);
    let book = swap_book();
    let rows = ladder_rows(&book, &market, RiskAxis::Rate);
    assert_eq!(
        rows.len(),
        2 * TENORS.len(),
        "one row per calibration instrument of either ladder: {rows:?}"
    );

    let h = 1e-4;
    let value = |estr_q: &[f64; 4], e3m_q: &[f64; 4]| {
        let base = estr(estr_q);
        let proj = e3m_over(base.upstream(), e3m_q);
        book.risk_on(&dual_market(&base, &proj)).expect("prices").0
    };
    for (j, years) in TENORS.iter().enumerate() {
        let tenor = format!("{years}Y");
        let estr_row = row_of(&rows, "discount(EUR)", j);
        let difference = (value(&moved(&ESTR, j, h), &EURIBOR_3M)
            - value(&moved(&ESTR, j, -h), &EURIBOR_3M))
            / (2.0 * h);
        assert_close(&format!("ESTR {tenor}"), estr_row, difference);

        let e3m_row = row_of(&rows, "projection(EUR-EURIBOR-3M)", j);
        let difference = (value(&ESTR, &moved(&EURIBOR_3M, j, h))
            - value(&ESTR, &moved(&EURIBOR_3M, j, -h)))
            / (2.0 * h);
        assert_close(&format!("EURIBOR 3M {tenor}"), e3m_row, difference);
    }
}

/// A credit curve solved over the projection, itself solved over the
/// discount: the CDS book's rate ladder reaches the ESTR quotes two solves
/// down, in both survival families, and its credit ladder carries no rate
/// quote.
#[test]
fn a_two_hop_dependency_reaches_the_discount_quotes_and_stays_off_the_credit_axis() {
    for density in [false, true] {
        let market_of = |estr_q: &[f64; 4], e3m_q: &[f64; 4], cds_q: &[f64; 4]| {
            let base = estr(estr_q);
            let proj = e3m_over(base.upstream(), e3m_q);
            let survival = survival_over(proj.upstream(), cds_q, density);
            dual_market(&base, &proj)
                // The contract discounts in its own currency: the same ESTR
                // curve and ladder, so the dollar role shares every column.
                .with_discount(CollateralSpec::Currency(ccy("USD")), base.pinned())
                .with_credit_curve(credit_id(), survival, Some(RECOVERY))
        };
        let book = Book::new().with(Trade::new("cds", AnyInstrument::Cds(cds(7, 0.0100)), 1.0));
        let market = market_of(&ESTR, &EURIBOR_3M, &CDS);
        let rows = ladder_rows(&book, &market, RiskAxis::Rate);
        let family = if density { "density" } else { "hazard" };
        // The contract reads no EURIBOR directly; every EURIBOR row is the
        // survival curve's dependency, and every ESTR row carries both the
        // direct discounting and the chain through the two solves.
        assert_eq!(rows.len(), 2 * TENORS.len(), "{family}: {rows:?}");
        let h = 1e-4;
        let value = |m: &MarketContext| book.risk_on(m).expect("prices").0;
        for (j, years) in TENORS.iter().enumerate() {
            let tenor = format!("{years}Y");
            let estr_row = row_of(&rows, "discount(EUR)", j);
            let difference = (value(&market_of(&moved(&ESTR, j, h), &EURIBOR_3M, &CDS))
                - value(&market_of(&moved(&ESTR, j, -h), &EURIBOR_3M, &CDS)))
                / (2.0 * h);
            assert_close(&format!("{family} ESTR {tenor}"), estr_row, difference);
            let e3m_row = row_of(&rows, "projection(EUR-EURIBOR-3M)", j);
            let difference = (value(&market_of(&ESTR, &moved(&EURIBOR_3M, j, h), &CDS))
                - value(&market_of(&ESTR, &moved(&EURIBOR_3M, j, -h), &CDS)))
                / (2.0 * h);
            assert_close(&format!("{family} EURIBOR 3M {tenor}"), e3m_row, difference);
        }
        let credit = ladder_rows(&book, &market, RiskAxis::Credit);
        assert_eq!(
            credit.len(),
            CDS.len(),
            "{family}: only the CDS calibration instruments: {credit:?}"
        );
        assert!(
            credit.iter().all(|(c, _, _)| c.starts_with("credit(")),
            "{family}: {credit:?}"
        );
    }
}

/// A column reached only through a dependency is labelled by the role its
/// ladder is pinned under.
#[test]
fn a_column_reached_only_through_a_dependency_carries_its_pinned_role() {
    let base = estr(&ESTR);
    let proj = e3m_over(base.upstream(), &EURIBOR_3M);
    // EURIBOR discounts the book; ESTR is pinned only as a projection the book
    // never reads, so its rows arrive through the dependency alone.
    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("EUR")), proj.pinned())
        .with_projection(E3M_INDEX, proj.pinned())
        .with_projection(ESTR_INDEX, base.pinned());
    let rows = ladder_rows(&swap_book(), &market, RiskAxis::Rate);
    let estr_rows: Vec<_> = rows
        .iter()
        .filter(|(c, _, _)| c == "projection(EUR-ESTR)")
        .collect();
    assert_eq!(estr_rows.len(), TENORS.len(), "{rows:?}");
    assert_eq!(rows.len(), 2 * TENORS.len());
}

/// A dependency on a curve that carried no ladder refuses the rate reading
/// by name; the zero basis still reads.
#[test]
fn a_dependency_on_a_bare_curve_refuses_the_par_reading_by_name() {
    let base = estr(&ESTR);
    let bare = Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            valuation(),
            &[1, 2, 5, 10]
                .iter()
                .map(|y| {
                    (
                        d(2026 + y, 1, 6),
                        base.curve
                            .view::<f64>()
                            .discount(d(2026 + y, 1, 6))
                            .expect("reads"),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .expect("a curve"),
    ));
    let proj = e3m_over(Upstream::from(&*bare), &EURIBOR_3M);
    assert!(proj.ladder.dependencies()[0].ladder().is_none());
    // The book reads EURIBOR only, so the refusal is the dependency's.
    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("EUR")), proj.pinned())
        .with_projection(E3M_INDEX, proj.pinned())
        .with_projection(ESTR_INDEX, Arc::clone(&bare));
    let book = swap_book();
    let err = book
        .report_on(&market, &[Measure::par_ladder(RiskAxis::Rate)])
        .expect_err("a bare upstream has no quotes to land on");
    match &err {
        RiskError::UpstreamWithoutLadder { curve, upstream } => {
            assert!(
                matches!(curve, CurveId::Discount(_) | CurveId::Projection(_)),
                "{curve}"
            );
            assert!(upstream.contains("4 parameters"), "{upstream}");
        }
        other => panic!("wrong error: {other}"),
    }
    assert!(err.lacks_ladder());
    let (npv, risk) = book.risk_on(&market).expect("prices");
    let zero = RiskFrame::new(&risk, npv, &market)
        .read(RiskAxis::Rate, Basis::Zero, Aggregation::Total, Scale::Unit)
        .expect("the zero basis needs no ladder");
    assert_eq!(zero.len(), 1);
}

/// A dependency whose ladder this market does not hold — the upstream was
/// re-solved — refuses by name.
#[test]
fn a_dependency_on_a_ladder_the_market_does_not_hold_refuses() {
    let first = estr(&ESTR);
    let proj = e3m_over(first.upstream(), &EURIBOR_3M);
    let second = estr(&moved(&ESTR, 2, 1e-4));
    let err = swap_book()
        .report_on(
            &dual_market(&second, &proj),
            &[Measure::par_ladder(RiskAxis::Rate)],
        )
        .expect_err("the ladder the projection was solved against is not pinned");
    match &err {
        RiskError::UpstreamNotPinned { curve } => {
            assert_eq!(curve.to_string(), "projection(EUR-EURIBOR-3M)");
        }
        other => panic!("wrong error: {other}"),
    }
    assert!(err.lacks_ladder());
    // Pinned with the ladder it was solved against, the same projection reads.
    assert!(
        swap_book()
            .report_on(
                &dual_market(&first, &proj),
                &[Measure::par_ladder(RiskAxis::Rate)]
            )
            .is_ok()
    );
}

/// A helper group solved over a discount the market already holds is handed
/// the ladder the market pinned that discount with, so a recipe's projection
/// answers to its discount's quotes as a hand-built solve does.
#[test]
fn a_helper_group_records_the_ladder_the_market_pinned_its_discount_with() {
    let base = estr(&ESTR);
    let held = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("EUR")), base.pinned())
        .with_projection(ESTR_INDEX, base.pinned());
    let (market, solves) = calibrate_curve_helpers(
        &held,
        &rate_ladder(E3M_INDEX, "EUR-EURIBOR-3M-IRS", &EURIBOR_3M),
        &CalibrationOptions::default(),
    )
    .expect("solves");
    assert_eq!(solves.len(), 1);
    let projection = market
        .provenance(&CurveId::Projection(E3M_INDEX.to_owned()))
        .expect("the projection pinned with its ladder");
    assert_eq!(projection.dependencies().len(), 1);
    assert!(
        Arc::ptr_eq(
            projection.dependencies()[0].ladder().expect("flippable"),
            &base.ladder
        ),
        "the dependency is on the ladder the market pinned the discount with"
    );
    let rows = ladder_rows(&swap_book(), &market, RiskAxis::Rate);
    assert_eq!(rows.len(), 2 * TENORS.len(), "{rows:?}");
}

/// A refit holds its upstream curves without their ladders: the curve it
/// solves again records them as dependencies it cannot flip, and a par
/// reading through it refuses by name.
#[test]
fn a_curve_solved_again_from_its_refit_cannot_flip_its_dependencies() {
    let base = estr(&ESTR);
    let first = calibrate_with_on(
        &helixrs::MarketContext::new(valuation()),
        &rate_ladder(E3M_INDEX, "EUR-EURIBOR-3M-IRS", &EURIBOR_3M),
        base.upstream(),
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    assert!(
        first.provenance.ladder().expect("a ladder").dependencies()[0]
            .ladder()
            .is_some()
    );
    let again = first
        .refit
        .solve(&FixingStore::new(), &FxRates::new())
        .expect("solves again");
    let dependency = &again.provenance.ladder().expect("a ladder").dependencies()[0];
    assert!(
        dependency.ladder().is_none(),
        "the refit carries no upstream ladder"
    );
    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("EUR")), base.pinned())
        .with_projection(ESTR_INDEX, base.pinned())
        .with_projection(E3M_INDEX, PinnedCurve::from(again));
    let err = swap_book()
        .report_on(&market, &[Measure::par_ladder(RiskAxis::Rate)])
        .expect_err("refused");
    assert!(
        matches!(err, RiskError::UpstreamWithoutLadder { .. }),
        "wrong error: {err}"
    );
}
