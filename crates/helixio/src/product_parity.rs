//! Bit identity with the core across the product surface.
//!
//! Every constructor, pin, accessor and valuation this crate adds is built
//! here twice — once through the binding's functions, once straight through
//! the core with the same arguments — and the two `f64`s are compared with
//! `assert_eq!`. Not "close to": a binding that recomputed, rounded, or took
//! a different path through the core would drift in the last digits.

// One test per family, each walking every product in it against the core:
// the length is the enumeration, not the logic.
#![allow(clippy::too_many_lines)]

use helixrs::curves::interp::Interpolation;
use std::sync::Arc;

use helixrs::cashflows::coupons::AnyCoupon;
use helixrs::curves::discount::YieldCurve;
use helixrs::curves::inflation::{
    Inflation, InflationCurve, LevelInterpolation, PiecewiseInflation,
};
use helixrs::curves::spread::FlatSpread;
use helixrs::curves::survival::{FlatHazard, PiecewiseSurvival, Survival, SurvivalProbability};
use helixrs::instruments::AnyInstrument;
use helixrs::marketdata::base_correlation::BaseCorrelation;
use helixrs::marketdata::fixings::FixingStore;
use helixrs::marketdata::fx::{CurrencyPair, FxRates};
use helixrs::marketdata::fx_vol::{DeltaConvention, FxVolSmile, FxVolSurface};
use helixrs::models::analytic::OptionKind;
use helixrs::products::swap_builder_on_index;
use helixrs::statics::conventions::Frequency;
use helixrs::statics::daycounts::DayCountFraction;
use helixrs::statics::indices::{AnyIndex, registry as indices};
use helixrs::statics::templates::credit::{cds_standard, cdx_na_ig};
use helixrs::statics::templates::xccy::eur_usd_estr_sofr_basis_q;
use helixrs::statics::templates::{AnyTemplate, registry, spot_effective_date};
use helixrs::statics::time::period::{Period, PeriodUnit};
use helixrs::{
    BondForward, BondTotalReturnSwap, CalibrationInstrument, Callability, CallableBond, CdoTranche,
    CollateralSpec, CreditDefaultSwap, CreditLinkedNote, CrossCurrencySwap, Curve, FixedRateBond,
    FloatingRateNote, ForwardRateAgreement, FxForward, FxOption, FxSwap, IndexCreditDefaultSwap,
    InflationLinkedBond, MarketContext as CoreMarket, MoneyMarket, MoneyMarketDirection,
    MoneyMarketKind, NthToDefaultSwap, PiecewiseDiscount, Priceable, PricingRiskFactors,
    RateFuture, Strike, TenorBasisSwap, YoyInflationSwap, ZeroCouponBond, ZeroCouponInflationSwap,
    ZeroCouponSwap, hull_white_mean_reversion_label, hull_white_sigma_label,
};
use jiff::civil::Date;

use crate::products::{
    bond_forward, bond_total_return_swap, callable_bond, cdo_tranche, credit_default_swap,
    credit_linked_note, credit_linked_swap, floating_rate_note, fx_forward, fx_option, fx_swap,
    index_credit_default_swap, inflation_linked_bond, nth_to_default_swap, template_by_code,
    yoy_inflation_swap, zero_coupon_bond, zero_coupon_inflation_swap, zero_coupon_quotes,
};
use crate::stores::{
    PyBaseCorrelation, PyFixedRateBond, PyFxVolSurface, PyInflationCurve, PyRateVolSurface,
    PySurvivalCurve,
};
use crate::{PyBook, PyDiscountCurve, PyInstrument, PyMarket, calibrate, gil};
use helixrs::market::risk::RiskAxis;
use pyo3::PyResult;
use pyo3::prelude::{Bound, PyAny, Python};

mod credit_options_and_money_markets;
mod equity;
mod inflation_options_and_cash;
mod notes_and_packages;
mod rates_options;
mod repos_and_futures;

const ACT365: &str = "ACT/365.FIXED";

/// A day count a Rust caller states directly. The Python entry points take a
/// spelling or a `DayCountFraction`; these tests use the typed forms, so they
/// parse once here rather than at every call.
fn dc(spelling: &str) -> crate::calendars::DayCount {
    crate::calendars::DayCount::parsed(spelling)
}

/// A price basis a test states as the caller would.
fn pb(spelling: &str) -> crate::vocab::Named<helixrs::statics::securities::PriceBasis> {
    crate::vocab::Named::parsed(spelling)
}

/// A callability kind a test states as the caller would.
fn ck(spelling: &str) -> crate::vocab::Named<helixrs::CallKind> {
    crate::vocab::Named::parsed(spelling)
}

/// A bond strike kind a test states as the caller would.
fn bsk(
    spelling: &str,
) -> crate::vocab::Named<helixrs::instruments::bond_derivatives::BondStrikeKind> {
    crate::vocab::Named::parsed(spelling)
}

/// A level interpolation a test states as the caller would.
fn li(spelling: &str) -> crate::vocab::Named<helixrs::LevelInterpolation> {
    crate::vocab::Named::parsed(spelling)
}

/// An accrual compounding a test states as the caller would.
fn ac(spelling: &str) -> crate::vocab::Named<helixrs::AccrualCompounding> {
    crate::vocab::Named::parsed(spelling)
}

/// A delta convention a test states as the caller would.
fn dcv(spelling: &str) -> crate::vocab::Named<helixrs::DeltaConvention> {
    crate::vocab::Named::parsed(spelling)
}

/// A vol convention a test states as the caller would.
fn vc(spelling: &str) -> crate::vocab::Named<helixrs::VolConvention> {
    crate::vocab::Named::parsed(spelling)
}

/// A product vocabulary value a test states as the caller would.
fn okd(spelling: &str) -> crate::vocab::Named<helixrs::models::analytic::OptionKind> {
    crate::vocab::Named::parsed(spelling)
}

/// A product vocabulary value a test states as the caller would.
fn skd(spelling: &str) -> crate::vocab::Named<helixrs::Side> {
    crate::vocab::Named::parsed(spelling)
}

/// A product vocabulary value a test states as the caller would.
fn sst(spelling: &str) -> crate::vocab::Named<helixrs::SwaptionSettlement> {
    crate::vocab::Named::parsed(spelling)
}

/// A product vocabulary value a test states as the caller would.
fn seng(spelling: &str) -> crate::vocab::Named<helixrs::SwaptionEngine> {
    crate::vocab::Named::parsed(spelling)
}

/// A product vocabulary value a test states as the caller would.
fn boe(spelling: &str) -> crate::vocab::Named<helixrs::BondOptionEngine> {
    crate::vocab::Named::parsed(spelling)
}

/// A product vocabulary value a test states as the caller would.
fn ask(spelling: &str) -> crate::vocab::Named<helixrs::AssetSwapKind> {
    crate::vocab::Named::parsed(spelling)
}

/// A frequency a test states as the caller would.
fn fq(spelling: &str) -> crate::vocab::Named<helixrs::Frequency> {
    crate::vocab::Named::parsed(spelling)
}

/// A recurring period a test states as the caller would.
fn pd(spelling: &str) -> crate::vocab::Named<helixrs::Period> {
    crate::vocab::Named::parsed(spelling)
}

/// A business-day convention a test states as the caller would.
fn bdc(spelling: &str) -> crate::vocab::Named<helixrs::BusinessDayConvention> {
    crate::vocab::Named::parsed(spelling)
}
const NOTIONAL: f64 = 10_000_000.0;

fn d(y: i32, m: u32, day: u32) -> Date {
    helixrs::dates::from_ymd(y, m, day).expect("valid date")
}
fn usd() -> helixrs::Currency {
    "USD".parse().expect("a currency")
}
fn eur() -> helixrs::Currency {
    "EUR".parse().expect("a currency")
}

// --- shared fixtures, built once and handed to both surfaces ----------------------

/// A flat continuously-compounded curve's pillars — the same numbers go to
/// both constructors, so the curves are bit-identical by construction.
fn flat_pillars(reference: Date, zero: f64, dates: &[Date]) -> Vec<(Date, f64)> {
    dates
        .iter()
        .map(|&date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(reference, date);
            (date, (-zero * t).exp())
        })
        .collect()
}

fn core_flat(reference: Date, zero: f64, dates: &[Date]) -> Curve {
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(reference, &flat_pillars(reference, zero, dates))
            .expect("well formed"),
    )
}

fn py_flat(reference: Date, zero: f64, dates: &[Date]) -> PyDiscountCurve {
    PyDiscountCurve::new(
        reference,
        flat_pillars(reference, zero, dates),
        crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
        None,
        None,
        dc("ACT/365.FIXED"),
    )
    .expect("well formed")
}

fn resolved<P: PricingRiskFactors, T>(
    product: &P,
    market: &CoreMarket,
    f: impl FnOnce(&helixrs::PricingView<'_, f64>) -> T,
) -> T {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let view = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    f(&view)
}

fn core_npv<P: Priceable<f64> + PricingRiskFactors>(product: &P, market: &CoreMarket) -> f64 {
    resolved(product, market, |v| product.npv(v).expect("prices"))
}

fn core_par<P: Priceable<f64> + PricingRiskFactors>(product: &P, market: &CoreMarket) -> f64 {
    resolved(product, market, |v| product.par_rate(v).expect("prices"))
}

fn core_par_spread<P: Priceable<f64> + PricingRiskFactors>(
    product: &P,
    market: &CoreMarket,
) -> f64 {
    resolved(product, market, |v| product.par_spread(v).expect("prices"))
}

fn py_npv(instrument: &PyInstrument, market: &PyMarket) -> f64 {
    gil(|py| instrument.npv(py, market, None)).expect("prices")
}

/// `MarketContext.with_fixings` from Rust: the pymethod takes each observation's key
/// as a Python object (a string or an `Index`), so a test publishes through a
/// string object per key.
fn py_with_fixings(market: &PyMarket, observations: &[(&str, Date, f64)]) -> PyMarket {
    gil(|py| {
        let observations = observations
            .iter()
            .map(|(key, date, rate)| (pyo3::types::PyString::new(py, key).into_any(), *date, *rate))
            .collect();
        market.with_fixings(observations)
    })
    .expect("well formed")
}

fn py_par(instrument: &PyInstrument, market: &PyMarket) -> f64 {
    gil(|py| instrument.par_rate(py, market)).expect("prices")
}

fn py_par_spread(instrument: &PyInstrument, market: &PyMarket) -> f64 {
    gil(|py| instrument.par_spread(py, market)).expect("prices")
}

// --- credit -------------------------------------------------------------------------

fn trade() -> Date {
    d(2026, 5, 21)
}

/// The five-year tenor the credit constructors are given, as Python's `"5Y"`.
#[allow(clippy::unnecessary_wraps)] // the constructors take the optional slot
fn five_years() -> Option<crate::calendars::Tenor> {
    Some(crate::calendars::Tenor(helixrs::Period::new(
        5,
        helixrs::PeriodUnit::Year,
    )))
}

fn credit_dates() -> [Date; 2] {
    [d(2032, 6, 20), d(2037, 6, 20)]
}

fn py_flat_hazard(hazard: f64) -> PySurvivalCurve {
    PySurvivalCurve::flat_hazard(trade(), hazard, dc(ACT365)).expect("well formed")
}

fn core_flat_hazard(hazard: f64) -> Arc<Survival> {
    Arc::new(Survival::FlatHazard(
        FlatHazard::new(trade(), hazard, DayCountFraction::Act365Fixed).expect("well formed"),
    ))
}

/// A bare name as the credit identity the market is keyed by: an index
/// family and series is its first version, an entity its senior unsecured
/// XR14 curve in USD; a full spelling passes through.
fn cid(name: &str) -> helixrs::CreditCurveId {
    if let Ok(id) = name.parse::<helixrs::CreditCurveId>() {
        return id;
    }
    let spelled = if name.contains('.') {
        format!("{name}v1")
    } else {
        format!("{name}/SeniorUnSec/XR14/USD")
    };
    spelled.parse().expect("a credit identity")
}

fn py_credit_market(entity: &str, hazard: f64) -> PyMarket {
    PyMarket::new(Some(trade()))
        .with_discount("USD", &py_flat(trade(), 0.03, &credit_dates()), None)
        .expect("a currency")
        .with_credit_curve(
            &cid(entity).to_string(),
            &py_flat_hazard(hazard),
            Some(0.40),
        )
        .expect("the curve is as of the market")
}

fn core_credit_market(entity: &str, hazard: f64) -> CoreMarket {
    CoreMarket::new(trade())
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(trade(), 0.03, &credit_dates())),
        )
        .with_credit_curve(cid(entity), core_flat_hazard(hazard), Some(0.40))
}

#[test]
fn credit_products_match_the_core() {
    let m = py_credit_market("ACME", 0.012);
    let c = core_credit_market("ACME", 0.012);

    let cds = credit_default_swap(
        trade(),
        "ACME",
        "USD",
        five_years(),
        None,
        NOTIONAL,
        0.01,
        crate::vocab::Named::parsed("buyer"),
        Some(0.02),
        None,
        crate::vocab::Named::parsed("proportional"),
        None,
    )
    .expect("well specified");
    let core_cds =
        CreditDefaultSwap::standard(&cds_standard(), trade(), "ACME", usd(), 5, NOTIONAL)
            .with_coupon(0.01)
            .build()
            .expect("a standard contract")
            .with_upfront(0.02);
    assert_eq!(py_npv(&cds, &m), core_npv(&core_cds, &c));
    assert_eq!(py_par(&cds, &m), core_par(&core_cds, &c));

    for config in [
        helixrs::IsdaCdsConfig::helixio_default(),
        helixrs::IsdaCdsConfig::half_day_flat(),
        helixrs::IsdaCdsConfig::no_bias_flat(),
        helixrs::IsdaCdsConfig::no_bias_piecewise(),
    ] {
        let bound = cds
            .configured(Some(crate::products::PyIsdaCdsConfig(config)))
            .expect("single-name CDS");
        let configured = core_cds.clone().with_cds_config(config);
        assert_eq!(bound.inner.cds_config(), Some(config));
        assert_eq!(
            py_npv(&bound, &m),
            configured.npv(&c).expect("configured price")
        );
        assert_eq!(
            py_par_spread(&bound, &m),
            configured.par_spread(&c).expect("configured spread")
        );
    }

    let note = credit_linked_note(
        trade(),
        "ACME",
        "USD",
        five_years(),
        None,
        NOTIONAL,
        0.05,
        crate::vocab::Named::parsed("short"),
        None,
    )
    .expect("well specified");
    let core_note =
        CreditLinkedNote::standard(&cds_standard(), trade(), "ACME", usd(), 5, NOTIONAL, 0.05)
            .with_position(helixrs::Position::Short);
    assert_eq!(py_npv(&note, &m), core_npv(&core_note, &c));

    // The credit-linked swap: the same legs, built once in the core and handed
    // to both surfaces, in one currency and in two.
    {
        use helixrs::cashflows::coupons::Redemption;
        use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg};
        use helixrs::marketdata::fx::{CurrencyPair, FxRates};
        use helixrs::{
            AccrualOnDefault, CreditLinkedSwap, DefaultPaymentTime, Direction, Leg, LegRole,
            RoleLeg, Schedule,
        };
        let dates = vec![trade(), d(2027, 5, 21), d(2028, 5, 22), d(2029, 5, 21)];
        let sched = Schedule::from_dates(dates.clone()).expect("a schedule");
        let fixed = |currency: helixrs::Currency, rate: f64, direction: Direction| {
            fixed_rate_leg(
                &sched,
                &LegTerms {
                    notional: NOTIONAL,
                    day_count: DayCountFraction::Act360,
                    currency,
                    direction,
                    payment: PaymentRule::none(),
                },
                rate,
            )
        };
        let face = |currency: helixrs::Currency, direction: Direction| {
            Leg::new(
                dates[1..]
                    .iter()
                    .map(|&date| {
                        AnyCoupon::Redemption(Redemption {
                            payment_date: date,
                            payment_ordinal: helixrs::dates::ordinal(date),
                            amount: NOTIONAL,
                            currency,
                        })
                    })
                    .collect(),
                direction,
            )
        };
        let py_leg = |leg: &Leg| {
            crate::legs::wrap(
                leg,
                CollateralSpec::Currency(leg.currency().expect("coupons")),
            )
        };
        let role = |leg: Leg, role: LegRole| {
            let collateral = CollateralSpec::Currency(leg.currency().expect("coupons"));
            RoleLeg::new(leg, role, collateral)
        };
        let m = py_credit_market("ACME", 0.02);
        let c = core_credit_market("ACME", 0.02);
        let contingent = fixed(usd(), 0.05, Direction::Receive);
        let recovery = face(usd(), Direction::Receive);
        let swap = credit_linked_swap(
            "ACME",
            "USD",
            vec![
                (
                    py_leg(&contingent),
                    crate::vocab::Named::parsed("contingent"),
                ),
                (py_leg(&recovery), crate::vocab::Named::parsed("recovery")),
            ],
            Some(crate::vocab::Named::parsed("proportional")),
            None,
            crate::vocab::Named::parsed("at_period_end"),
        )
        .expect("well specified");
        let core_swap = CreditLinkedSwap::new(
            cid("ACME"),
            usd(),
            CollateralSpec::Currency(usd()),
            vec![
                role(contingent.clone(), LegRole::Contingent),
                role(recovery.clone(), LegRole::Recovery),
            ],
            AccrualOnDefault::Proportional,
            None,
            DefaultPaymentTime::AtPeriodEnd,
        )
        .expect("well formed");
        assert_eq!(py_npv(&swap, &m), core_npv(&core_swap, &c));
        let py_parts = py_on(|py| {
            py_diagnostics::<crate::products::PyCreditLinkedSwapDiagnostics>(py, &swap, &m)
        });
        let core_parts = resolved(&core_swap, &c, |v| {
            core_swap.diagnostics(v).expect("prices")
        });
        assert_eq!(py_parts.contingent(), core_parts.contingent);
        assert_eq!(py_parts.contingent_accrual(), core_parts.contingent_accrual);
        assert_eq!(py_parts.recovery_payments(), core_parts.recovery_payments);
        assert_eq!(py_parts.npv(), core_parts.npv);

        // Two currencies: the EUR legs on the entity's EUR curve, at spot.
        let acme_eur = cid("ACME")
            .reference()
            .cloned()
            .expect("a name")
            .in_currency(eur());
        let m = m
            .with_discount("EUR", &py_flat(trade(), 0.02, &credit_dates()), None)
            .expect("a currency")
            .with_credit_curve(&acme_eur.to_string(), &py_flat_hazard(0.018), Some(0.35))
            .expect("as of the market")
            .with_fx_rates(vec![("EUR".to_owned(), "USD".to_owned(), 1.10)].into())
            .expect("a pair");
        let c = c
            .with_discount(
                CollateralSpec::Currency(eur()),
                Arc::new(core_flat(trade(), 0.02, &credit_dates())),
            )
            .with_credit_curve(acme_eur, core_flat_hazard(0.018), Some(0.35))
            .with_fx_rates(
                FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.10)])
                    .expect("well formed"),
            );
        let default_leg = face(eur(), Direction::Pay);
        let independent = fixed(eur(), 0.02, Direction::Receive);
        let swap = credit_linked_swap(
            "ACME",
            "USD",
            vec![
                (
                    py_leg(&contingent),
                    crate::vocab::Named::parsed("contingent"),
                ),
                (py_leg(&default_leg), crate::vocab::Named::parsed("default")),
                (
                    py_leg(&independent),
                    crate::vocab::Named::parsed("independent"),
                ),
            ],
            Some(crate::vocab::Named::parsed("none")),
            Some(0.40),
            crate::vocab::Named::parsed("at_default"),
        )
        .expect("well specified");
        let core_swap = CreditLinkedSwap::new(
            cid("ACME"),
            usd(),
            CollateralSpec::Currency(usd()),
            vec![
                role(contingent, LegRole::Contingent),
                role(default_leg, LegRole::Default),
                role(independent, LegRole::Independent),
            ],
            AccrualOnDefault::None,
            Some(0.40),
            DefaultPaymentTime::AtDefault,
        )
        .expect("well formed");
        assert_eq!(py_npv(&swap, &m), core_npv(&core_swap, &c));
        let py_parts = py_on(|py| {
            py_diagnostics::<crate::products::PyCreditLinkedSwapDiagnostics>(py, &swap, &m)
        });
        let core_parts = resolved(&core_swap, &c, |v| {
            core_swap.diagnostics(v).expect("prices")
        });
        assert_eq!(py_parts.independent(), core_parts.independent);
        assert_eq!(py_parts.default_payments(), core_parts.default_payments);
        assert_eq!(py_parts.npv(), core_parts.npv);
    }

    let m = py_credit_market("CDX.NA.IG.46", 0.012);
    let c = core_credit_market("CDX.NA.IG.46", 0.012);
    let index = index_credit_default_swap(
        crate::vocab::Named::parsed("CDX.NA.IG"),
        trade(),
        46,
        five_years(),
        None,
        NOTIONAL,
        crate::vocab::Named::parsed("buyer"),
        1,
        Some(0.95),
        None,
        None,
        None,
    )
    .expect("well specified");
    let core_index = IndexCreditDefaultSwap::standard(&cdx_na_ig(), trade(), 46, 5, NOTIONAL, true)
        .with_index_factor(0.95)
        .expect("in range");
    assert_eq!(py_npv(&index, &m), core_npv(&core_index, &c));
    assert_eq!(py_par(&index, &m), core_par(&core_index, &c));

    let skew = [(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)];
    let m = m
        .with_base_correlation(
            "CDX.NA.IG.46v1",
            &PyBaseCorrelation::new(skew.to_vec()).expect("well formed"),
        )
        .expect("an index identity");
    let c = c.with_base_correlation(
        "CDX.NA.IG.46v1".parse().expect("an index identity"),
        Arc::new(BaseCorrelation::new(&skew).expect("well formed")),
    );
    let tranche = cdo_tranche(
        crate::vocab::Named::parsed("CDX.NA.IG"),
        trade(),
        46,
        five_years(),
        None,
        NOTIONAL,
        0.03,
        0.07,
        0.01,
        crate::vocab::Named::parsed("buyer"),
        1,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .expect("well specified");
    let core_tranche = CdoTranche::standard(
        &cdx_na_ig(),
        trade(),
        46,
        5,
        NOTIONAL,
        0.03,
        0.07,
        0.01,
        true,
    )
    .expect("well specified");
    assert_eq!(py_npv(&tranche, &m), core_npv(&core_tranche, &c));
    assert_eq!(py_par(&tranche, &m), core_par(&core_tranche, &c));

    let mut m = PyMarket::new(Some(trade()))
        .with_discount("USD", &py_flat(trade(), 0.03, &credit_dates()), None)
        .expect("a currency");
    let mut c = CoreMarket::new(trade()).with_discount(
        CollateralSpec::Currency(usd()),
        Arc::new(core_flat(trade(), 0.03, &credit_dates())),
    );
    for (name, hazard) in [("A", 0.008), ("B", 0.012), ("C", 0.020)] {
        m = m
            .with_credit_curve(&cid(name).to_string(), &py_flat_hazard(hazard), Some(0.40))
            .expect("the curve is as of the market");
        c = c.with_credit_curve(cid(name), core_flat_hazard(hazard), Some(0.40));
    }
    let names = || vec!["A".to_owned(), "B".to_owned(), "C".to_owned()];
    let basket = nth_to_default_swap(
        trade(),
        names(),
        2,
        "USD",
        five_years(),
        None,
        NOTIONAL,
        0.01,
        Some(0.30),
        None,
        crate::vocab::Named::parsed("buyer"),
        None,
        None,
        None,
        None,
    )
    .expect("well specified");
    let core_basket = NthToDefaultSwap::standard(
        &cds_standard(),
        trade(),
        names().iter().map(|n| cid(n)).collect(),
        2,
        usd(),
        5,
        NOTIONAL,
        0.01,
        0.30,
        true,
    )
    .expect("well specified");
    assert_eq!(py_npv(&basket, &m), core_npv(&core_basket, &c));
}

// --- rates, through calibration ---------------------------------------------------------

const TENORS: [i32; 4] = [1, 2, 5, 10];
const ESTR: [f64; 4] = [0.0230, 0.0245, 0.0262, 0.0280];
const EURIBOR_3M: [f64; 4] = [0.0255, 0.0272, 0.0291, 0.0311];
const EURIBOR_6M: [f64; 4] = [0.0268, 0.0285, 0.0304, 0.0324];
const SOFR: [f64; 4] = [0.0412, 0.0425, 0.0448, 0.0471];

fn valuation() -> Date {
    d(2026, 1, 2)
}

fn last_payment_date(swap: &AnyInstrument) -> Date {
    let legs = match swap {
        AnyInstrument::Vanilla(s) => [&s.fixed, &s.floating],
        AnyInstrument::Ois(s) => [&s.fixed, &s.floating],
        _ => panic!("a swap"),
    };
    legs.iter()
        .flat_map(|leg| leg.coupons().iter().map(AnyCoupon::payment_date))
        .max()
        .expect("a coupon")
}

/// One par-swap ladder on both surfaces: the binding's swap next to the
/// core's, each at the same pillar (the swap's final payment date).
fn ladders(
    currency: &str,
    index: &str,
    template: &str,
    quotes: &[f64],
) -> (Vec<(Date, PyInstrument, f64)>, Vec<CalibrationInstrument>) {
    let (spot_lag, calendar, bdc) = match registry::lookup(template).expect("registered") {
        AnyTemplate::Ois(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        AnyTemplate::Vanilla(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        _ => panic!("a swap template"),
    };
    let spot = spot_effective_date(&calendar, valuation(), spot_lag, bdc);
    let mut py = Vec::new();
    let mut core = Vec::new();
    for (years, quote) in TENORS.iter().zip(quotes) {
        let termination = calendar.advance(spot, Period::new(*years, PeriodUnit::Year), bdc, false);
        let swap = swap_builder_on_index(spot, termination, index)
            .expect("registered")
            .with_notional(NOTIONAL)
            .with_fixed_rate(*quote)
            .build()
            .expect("well specified");
        let pillar = last_payment_date(&swap);
        let from_python = crate::vanilla_swap(
            currency,
            spot,
            termination,
            *quote,
            index,
            NOTIONAL,
            Some(crate::vocab::Named::parsed("receiver")),
            None,
        )
        .expect("well specified");
        // The binding's accessor is the pillar the core test derives by hand.
        assert_eq!(from_python.final_payment_date(), Some(pillar));
        py.push((pillar, from_python, *quote));
        core.push(CalibrationInstrument::par(pillar, swap, *quote));
    }
    (py, core)
}

fn core_calibrated(
    calibration_instruments: &[CalibrationInstrument],
    discount: Option<&Curve>,
) -> Curve {
    let (fixings, fx) = (FixingStore::new(), FxRates::new());
    let out = match discount {
        None => helixrs::calibrate_on(
            &helixrs::MarketContext::new(valuation())
                .with_fixings(fixings.clone())
                .with_fx_rates(fx.clone()),
            calibration_instruments,
            &helixrs::CalibrationOptions::default(),
        ),
        Some(disc) => helixrs::calibrate_with_on(
            &helixrs::MarketContext::new(valuation())
                .with_fixings(fixings.clone())
                .with_fx_rates(fx.clone()),
            calibration_instruments,
            disc,
            &helixrs::CalibrationOptions::default(),
        ),
    }
    .expect("solves");
    Curve::Piecewise(out.curve)
}

type Curves<T> = (T, T, T);

fn eur_curves() -> (Curves<PyDiscountCurve>, Curves<Curve>) {
    let (py_estr, core_estr) = ladders("EUR", "EUR-ESTR", "EUR-ESTR-OIS", &ESTR);
    let py_disc = gil(|py| {
        calibrate(
            py,
            valuation(),
            crate::calibration_instrument_inputs(py_estr),
            None,
            None,
            crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
            None,
        )
    })
    .expect("solves")
    .curve();
    let core_disc = core_calibrated(&core_estr, None);
    let (py3, core3) = ladders("EUR", "EUR-EURIBOR-3M", "EUR-EURIBOR-3M-IRS", &EURIBOR_3M);
    let py_e3m = gil(|py| {
        calibrate(
            py,
            valuation(),
            crate::calibration_instrument_inputs(py3),
            Some(&py_disc),
            None,
            crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
            None,
        )
    })
    .expect("solves")
    .curve();
    let core_e3m = core_calibrated(&core3, Some(&core_disc));
    let (py6, core6) = ladders("EUR", "EUR-EURIBOR-6M", "EUR-EURIBOR-6M-IRS", &EURIBOR_6M);
    let py_e6m = gil(|py| {
        calibrate(
            py,
            valuation(),
            crate::calibration_instrument_inputs(py6),
            Some(&py_disc),
            None,
            crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
            None,
        )
    })
    .expect("solves")
    .curve();
    let core_e6m = core_calibrated(&core6, Some(&core_disc));
    ((py_disc, py_e3m, py_e6m), (core_disc, core_e3m, core_e6m))
}

#[test]
fn calibration_matches_the_core_pillar_for_pillar() {
    let ((pd, p3, p6), (cd, c3, c6)) = eur_curves();
    for (py, core) in [(&pd, &cd), (&p3, &c3), (&p6, &c6)] {
        assert_eq!(py.parameter_count(), core.parameter_count());
        for date in [d(2027, 1, 7), d(2029, 6, 1), d(2031, 1, 7), d(2036, 1, 8)] {
            assert_eq!(
                py.discount(date).expect("in range"),
                core.view::<f64>().discount(date).expect("in range")
            );
        }
    }
}

#[test]
fn rates_products_match_the_core() {
    let ((pd, p3, p6), (cd, c3, c6)) = eur_curves();
    let m = PyMarket::new(Some(valuation()))
        .with_discount("EUR", &pd, None)
        .expect("a currency")
        .projecting("EUR-EURIBOR-3M", &p3)
        .expect("a registered index")
        .projecting("EUR-EURIBOR-6M", &p6)
        .expect("a registered index");
    let c = CoreMarket::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(cd))
        .with_projection("EUR-EURIBOR-3M", Arc::new(c3))
        .with_projection("EUR-EURIBOR-6M", Arc::new(c6));

    let fra = template_by_code("EUR-EURIBOR-3M-FRA")
        .expect("registered")
        .forward_rate_agreement(
            Some(valuation()),
            Some(crate::Tenor::parsed("6M")),
            None,
            None,
            None,
            NOTIONAL,
            0.027,
            crate::vocab::Named(helixrs::Side::Receiver),
        )
        .expect("well specified");
    let AnyTemplate::Fra(t) = registry::lookup("EUR-EURIBOR-3M-FRA").expect("registered") else {
        panic!("a FRA template")
    };
    let core_fra = ForwardRateAgreement::from_template(
        &t,
        valuation(),
        Some(Period::new(6, PeriodUnit::Month)),
        NOTIONAL,
        0.027,
    )
    .with_side(helixrs::Side::Receiver);
    assert_eq!(py_npv(&fra, &m), core_npv(&core_fra, &c));
    assert_eq!(py_par(&fra, &m), core_par(&core_fra, &c));

    let zcs = template_by_code("EUR-EURIBOR-3M-ZCS")
        .expect("registered")
        .zero_coupon_swap(
            Some(valuation()),
            Some(crate::Tenor::parsed("5Y")),
            None,
            None,
            NOTIONAL,
            0.029,
            crate::vocab::Named(helixrs::Side::Payer),
        )
        .expect("well specified");
    let AnyTemplate::Zcs(t) = registry::lookup("EUR-EURIBOR-3M-ZCS").expect("registered") else {
        panic!("a ZCS template")
    };
    let core_zcs = ZeroCouponSwap::from_template(
        &t,
        valuation(),
        Period::new(5, PeriodUnit::Year),
        NOTIONAL,
        0.029,
    );
    assert_eq!(py_npv(&zcs, &m), core_npv(&core_zcs, &c));
    assert_eq!(py_par(&zcs, &m), core_par(&core_zcs, &c));

    let basis = template_by_code("EUR-EURIBOR-6M-3M-BASIS")
        .expect("registered")
        .tenor_basis_swap(d(2026, 1, 6), d(2031, 1, 6), NOTIONAL, 0.001, None)
        .expect("well specified");
    let AnyTemplate::TenorBasis(t) =
        registry::lookup("EUR-EURIBOR-6M-3M-BASIS").expect("registered")
    else {
        panic!("a basis template")
    };
    let core_basis =
        TenorBasisSwap::from_template(&t, d(2026, 1, 6), d(2031, 1, 6), NOTIONAL, 0.001)
            .expect("a basis swap");
    let option = crate::products::float_float_swaption_on(
        &basis,
        d(2026, 1, 5),
        0.02,
        crate::vocab::Named::parsed("receive"),
    )
    .unwrap();
    let core_option =
        helixrs::FloatFloatSwaption::new(core_basis.clone(), d(2026, 1, 5), 0.02, true).unwrap();
    assert_eq!(py_npv(&option, &m), core_npv(&core_option, &c));
    assert_eq!(py_npv(&basis, &m), core_npv(&core_basis, &c));
    assert_eq!(py_par_spread(&basis, &m), core_par_spread(&core_basis, &c));

    let (py_sofr, core_sofr) = ladders("USD", "USD-SOFR", "USD-SOFR-OIS", &SOFR);
    let pu = gil(|py| {
        calibrate(
            py,
            valuation(),
            crate::calibration_instrument_inputs(py_sofr),
            None,
            None,
            crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
            None,
        )
    })
    .expect("solves")
    .curve();
    let cu = core_calibrated(&core_sofr, None);
    let m = PyMarket::new(Some(valuation()))
        .with_discount("USD", &pu, None)
        .expect("a currency")
        .projecting("USD-SOFR", &pu)
        .expect("a registered index");
    let c = CoreMarket::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(cu.clone()))
        .with_projection("USD-SOFR", Arc::new(cu));
    let future = template_by_code("USD-SOFR-3M-FUT")
        .expect("registered")
        .rate_future(
            Some(valuation()),
            None,
            None,
            10.0,
            95.94,
            crate::vocab::Named::parsed("short"),
            None,
        )
        .expect("well specified");
    let AnyTemplate::Future(t) = registry::lookup("USD-SOFR-3M-FUT").expect("registered") else {
        panic!("a future template")
    };
    let core_future = RateFuture::from_template(&t, valuation(), 10.0, 95.94)
        .with_position(helixrs::Position::Short);
    assert_eq!(py_npv(&future, &m), core_npv(&core_future, &c));
    assert_eq!(py_par(&future, &m), core_par(&core_future, &c));

    // The deposit takes explicit dates on both surfaces, so the binding cannot
    // differ by a convention advance — only by arithmetic, which is what the
    // comparison is for.
    let start = d(2026, 1, 5);
    let maturity = d(2026, 4, 6);
    let depo = template_by_code("USD-SOFR-DEPO")
        .expect("registered")
        .money_market(
            start,
            maturity,
            crate::vocab::Named::parsed("deposit"),
            crate::vocab::Named::parsed("lend"),
            0.043,
            NOTIONAL,
            None,
        )
        .expect("well specified");
    let AnyTemplate::Deposit(t) = registry::lookup("USD-SOFR-DEPO").expect("registered") else {
        panic!("a deposit template")
    };
    let core_depo = MoneyMarket::over(
        MoneyMarketKind::Deposit,
        MoneyMarketDirection::Lend,
        usd(),
        start,
        maturity,
        t.day_count,
        NOTIONAL,
        0.043,
    );
    assert_eq!(py_npv(&depo, &m), core_npv(&core_depo, &c));
    assert_eq!(py_par(&depo, &m), core_par(&core_depo, &c));

    let borrowed = template_by_code("USD-SOFR-DEPO")
        .expect("registered")
        .money_market(
            start,
            maturity,
            crate::vocab::Named::parsed("deposit"),
            crate::vocab::Named::parsed("borrow"),
            0.043,
            NOTIONAL,
            None,
        )
        .expect("well specified");
    assert_eq!(
        py_npv(&borrowed, &m),
        core_npv(&core_depo.clone().reversed(), &c)
    );
}

/// The vanilla swap's two constructors — by currency and index, and by
/// template — agree bit for bit for a template carrying no override.
#[test]
fn the_template_swap_matches_the_index_swap() {
    let tpl = |code: &str| template_by_code(code).expect("registered");

    // The USD families, on the SOFR curve.
    let (py_sofr, core_sofr) = ladders("USD", "USD-SOFR", "USD-SOFR-OIS", &SOFR);
    let pu = gil(|py| {
        calibrate(
            py,
            valuation(),
            crate::calibration_instrument_inputs(py_sofr),
            None,
            None,
            crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
            None,
        )
    })
    .expect("solves")
    .curve();
    let _ = core_calibrated(&core_sofr, None);
    let m = PyMarket::new(Some(valuation()))
        .with_discount("USD", &pu, None)
        .expect("a currency")
        .projecting("USD-SOFR", &pu)
        .expect("a registered index");

    // Vanilla swap, by code and by template.
    let (eff, term) = (d(2026, 1, 6), d(2031, 1, 6));
    let by_code = crate::vanilla_swap(
        "USD",
        eff,
        term,
        0.0425,
        "USD-SOFR",
        NOTIONAL,
        Some(crate::vocab::Named::parsed("receiver")),
        None,
    )
    .expect("well specified");
    let by_template = tpl("USD-SOFR-OIS")
        .vanilla_swap(
            None,
            None,
            Some(eff),
            Some(term),
            0.0425,
            NOTIONAL,
            Some(crate::vocab::Named::parsed("receiver")),
            None,
        )
        .expect("well specified");
    assert_eq!(
        py_npv(&by_code, &m),
        py_npv(&by_template, &m),
        "vanilla swap"
    );
    assert_eq!(
        by_code.final_payment_date(),
        by_template.final_payment_date(),
        "vanilla swap dates"
    );
}

// --- fx ----------------------------------------------------------------------------------

#[test]
fn fx_products_match_the_core() {
    let val = d(2026, 1, 1);
    let dates = [d(2028, 1, 1), d(2033, 1, 1)];
    let quotes = [
        (d(2026, 7, 1), 0.10, 0.02, 0.004),
        (d(2027, 1, 1), 0.10, 0.02, 0.004),
    ];
    let py_surface = PyFxVolSurface::new(
        "EUR",
        "USD",
        val,
        quotes
            .iter()
            .copied()
            .map(crate::stores::PySmileInput::Quotes)
            .collect(),
        dcv("forward"),
        dc("ACT/365.FIXED"),
    )
    .expect("well formed");
    let core_surface = FxVolSurface::new(
        CurrencyPair::new(eur(), usd()),
        DeltaConvention::Fwd,
        val,
        quotes
            .iter()
            .map(|(e, a, r, b)| {
                (
                    *e,
                    FxVolSmile::from_quotes(*a, *r, *b).expect("well formed"),
                )
            })
            .collect(),
    )
    .expect("well formed");
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.045, &dates), None)
        .expect("a currency")
        .with_discount("EUR", &py_flat(val, 0.025, &dates), None)
        .expect("a currency")
        // The same curve under dollar collateral: a cash-settled euro leg's.
        .with_discount("EUR", &py_flat(val, 0.025, &dates), Some("USD"))
        .expect("currencies")
        .with_fx_rates(vec![("EUR".to_owned(), "USD".to_owned(), 1.10)].into())
        .expect("well formed")
        .with_fx_vols(&py_surface);
    // The FX key passes the shape half of the publish-time check: it is not a
    // registered rate index, and is accepted as a well-formed FX key.
    let m = py_with_fixings(
        &m,
        &[
            ("FX-EURUSD", d(2026, 6, 29), 1.20),
            ("FX-EURUSD", d(2025, 12, 31), 1.20),
        ],
    );
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.045, &dates)),
        )
        .with_discount(
            CollateralSpec::under_csa(eur(), usd()),
            Arc::new(core_flat(val, 0.025, &dates)),
        )
        .with_discount(
            CollateralSpec::Currency(eur()),
            Arc::new(core_flat(val, 0.025, &dates)),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.10)]).expect("well formed"),
        )
        .with_fx_vols(core_surface)
        .with_fixings(
            FixingStore::from_observations(&[
                ("FX-EURUSD", d(2026, 6, 29), 1.20),
                ("FX-EURUSD", d(2025, 12, 31), 1.20),
            ])
            .expect("well formed"),
        );

    let forward = fx_forward(
        "EUR",
        "USD",
        1_000_000.0,
        Some(1.10),
        d(2026, 7, 1),
        None,
        None,
        None,
        None,
    )
    .expect("well specified");
    let core_forward = FxForward::new(eur(), usd(), 1_000_000.0, 1.10, d(2026, 7, 1));
    assert_eq!(py_npv(&forward, &m), core_npv(&core_forward, &c));

    let ndf = fx_forward(
        "EUR",
        "USD",
        1_000_000.0,
        Some(1.10),
        d(2026, 7, 1),
        Some("FX-EURUSD".into()),
        Some(d(2026, 6, 29)),
        Some("USD"),
        None,
    )
    .expect("well specified");
    let core_ndf = core_forward
        .clone()
        .cash_settled("FX-EURUSD", d(2026, 6, 29), usd())
        .expect("in the pair");
    assert_eq!(py_npv(&ndf, &m), core_npv(&core_ndf, &c));

    // The settlement branch, observed. `ndf` above fixes after valuation, so
    // it takes the parity forward and coincides with the physical forward —
    // an assertion on it alone holds with `Settlement::Cash` deleted. This
    // NDF's fixing has passed and is pinned away from the parity forward, so
    // the two must differ, and this fails if the settlement branch is removed.
    let fixed_ndf = fx_forward(
        "EUR",
        "USD",
        1_000_000.0,
        Some(1.10),
        d(2026, 7, 1),
        Some("FX-EURUSD".into()),
        Some(d(2025, 12, 31)),
        Some("USD"),
        None,
    )
    .expect("well specified");
    let core_fixed_ndf = core_forward
        .clone()
        .cash_settled("FX-EURUSD", d(2025, 12, 31), usd())
        .expect("in the pair");
    assert_eq!(py_npv(&fixed_ndf, &m), core_npv(&core_fixed_ndf, &c));
    assert_ne!(py_npv(&fixed_ndf, &m), py_npv(&ndf, &m));

    let far = fx_forward(
        "EUR",
        "USD",
        -1_000_000.0,
        Some(1.12),
        d(2027, 1, 1),
        None,
        None,
        None,
        None,
    )
    .expect("well specified");
    let swap = fx_swap(&forward, &far).expect("well formed");
    let core_swap = FxSwap::new(
        core_forward,
        FxForward::new(eur(), usd(), -1_000_000.0, 1.12, d(2027, 1, 1)),
    )
    .expect("well formed");
    assert_eq!(py_npv(&swap, &m), core_npv(&core_swap, &c));

    let call = fx_option(
        "EUR",
        "USD",
        1_000_000.0,
        okd("call"),
        d(2026, 7, 1),
        d(2026, 7, 6),
        Some(1.11),
        None,
        None,
        None,
        None,
        None,
        crate::vocab::Named::parsed("european"),
        None,
    )
    .expect("well specified");
    let core_call = FxOption::new(
        eur(),
        usd(),
        1_000_000.0,
        OptionKind::Call,
        d(2026, 7, 1),
        d(2026, 7, 6),
        Strike::Absolute(1.11),
    );
    assert_eq!(py_npv(&call, &m), core_npv(&core_call, &c));
    let put = fx_option(
        "EUR",
        "USD",
        1_000_000.0,
        okd("put"),
        d(2026, 7, 1),
        d(2026, 7, 6),
        None,
        Some(0.25),
        None,
        None,
        None,
        None,
        crate::vocab::Named::parsed("european"),
        None,
    )
    .expect("well specified");
    let core_put = FxOption::new(
        eur(),
        usd(),
        1_000_000.0,
        OptionKind::Put,
        d(2026, 7, 1),
        d(2026, 7, 6),
        Strike::AtDelta(0.25),
    );
    assert_eq!(py_npv(&put, &m), core_npv(&core_put, &c));
}

// --- bonds ---------------------------------------------------------------------------------

#[test]
fn bond_products_match_the_core() {
    let val = d(2026, 1, 1);
    let dates = [d(2028, 1, 1), d(2033, 1, 1)];
    let bond = PyFixedRateBond::new(
        "USD",
        val,
        d(2031, 1, 1),
        0.06,
        fq("Annual"),
        dc("30/360"),
        100.0,
    )
    .expect("well formed");
    let core_bond = FixedRateBond::bullet(
        usd(),
        val,
        d(2031, 1, 1),
        0.06,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");

    // Callable under Hull–White.
    let callable = callable_bond(
        &bond,
        vec![crate::products::PyCallEntry::Clean(
            d(2028, 6, 15),
            100.0,
            ck("call"),
        )],
        None,
        None,
        Vec::new(),
        crate::vocab::Named::parsed("bermudan"),
    )
    .expect("well specified");
    let core_callable = CallableBond::new(
        core_bond.clone(),
        vec![Callability::call(d(2028, 6, 15), 100.0)],
    );
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.045, &dates), None)
        .expect("a currency")
        .with_hull_white("USD", 0.03, crate::PyHullWhitePin::Flat(0.012))
        .expect("a currency");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.045, &dates)),
        )
        .with_pinned_input(hull_white_mean_reversion_label(usd()), 0.03)
        .with_pinned_input(hull_white_sigma_label(usd()), 0.012);
    assert_eq!(py_npv(&callable, &m), core_npv(&core_callable, &c));

    // The credit-tagged bullet with its own spread.
    let risky = callable_bond(
        &bond,
        vec![],
        Some("ACME/SeniorUnSec/XR14/USD"),
        Some("CORP1"),
        Vec::new(),
        crate::vocab::Named::parsed("bermudan"),
    )
    .expect("well specified");
    let core_risky = CallableBond::new(core_bond, vec![])
        .issued_by(cid("ACME"))
        .spread_by("CORP1");
    let pillars: Vec<(Date, f64)> = (1..=12)
        .map(|i| (d(2026 + i, 1, 1), (-0.02 * f64::from(i)).exp()))
        .collect();
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.03, &dates), None)
        .expect("a currency")
        .with_credit_curve(
            "ACME/SeniorUnSec/XR14/USD",
            &PySurvivalCurve::new(val, pillars.clone(), dc(ACT365)).expect("well formed"),
            Some(0.40),
        )
        .expect("the curve is as of the market")
        .with_security_spread(
            "CORP1",
            &crate::stores::PySpreadCurve::flat(val, 0.005).expect("well formed"),
        )
        .expect("the curve is as of the market");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.03, &dates)),
        )
        .with_credit_curve(
            cid("ACME"),
            Arc::new(Survival::Piecewise(
                PiecewiseSurvival::new(val, &pillars, DayCountFraction::Act365Fixed)
                    .expect("well formed"),
            )),
            Some(0.40),
        )
        .with_security_spread(
            "CORP1",
            Arc::new(Curve::FlatSpread(
                FlatSpread::new(val, 0.005).expect("well formed"),
            )),
        );
    assert_eq!(py_npv(&risky, &m), core_npv(&core_risky, &c));

    // The floating-rate note, one reset already fixed.
    let val = d(2026, 1, 16);
    let curve_dates = [d(2032, 1, 1)];
    let note = floating_rate_note(
        "EUR-EURIBOR-3M",
        d(2026, 1, 15),
        d(2031, 1, 15),
        0.0025,
        1_000_000.0,
        Some(1.0),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        crate::vocab::Named::parsed("index_tenor"),
    )
    .expect("well specified");
    let Some(AnyIndex::Ibor(euribor)) = indices::lookup("EUR-EURIBOR-3M") else {
        panic!("a registered term index")
    };
    let core_note = FloatingRateNote::new(
        &euribor,
        d(2026, 1, 15),
        d(2031, 1, 15),
        0.0025,
        1_000_000.0,
    )
    .expect("a well-formed note")
    .with_gearing(1.0);
    let m = PyMarket::new(Some(val))
        .with_discount("EUR", &py_flat(val, 0.03, &curve_dates), None)
        .expect("a currency")
        .projecting("EUR-EURIBOR-3M", &py_flat(val, 0.03, &curve_dates))
        .expect("a registered index");
    let m = py_with_fixings(&m, &[("EUR-EURIBOR-3M", d(2026, 1, 13), 0.03)]);
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(eur()),
            Arc::new(core_flat(val, 0.03, &curve_dates)),
        )
        .with_projection(
            "EUR-EURIBOR-3M",
            Arc::new(core_flat(val, 0.03, &curve_dates)),
        )
        .with_fixings(
            FixingStore::from_observations(&[("EUR-EURIBOR-3M", d(2026, 1, 13), 0.03)])
                .expect("well formed"),
        );
    assert_eq!(py_npv(&note, &m), core_npv(&core_note, &c));

    // The linker.
    let val = d(2026, 7, 1);
    let maturity = d(2036, 1, 15);
    let nodes: Vec<(Date, f64)> = (0..12)
        .map(|i| (d(2026 + i, 1, 1), 250.0 * 1.02_f64.powf(f64::from(i) - 0.5)))
        .collect();
    let linker = inflation_linked_bond(
        "USD",
        "USCPI",
        250.0,
        0.01875,
        3,
        fq("SemiAnnual"),
        dc("ACT/ACT.ICMA"),
        100.0,
        d(2026, 1, 15),
        maturity,
        Some(false),
        None,
        None,
        None,
        bdc("following"),
        None,
        None,
        bdc("following"),
        None,
    )
    .expect("well specified");
    let core_linker = InflationLinkedBond::new(
        usd(),
        "USCPI",
        250.0,
        0.01875,
        3,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
        d(2026, 1, 15),
        maturity,
    )
    .expect("well formed")
    .with_redemption_floor(false);
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.04, &[maturity]), None)
        .expect("a currency")
        .inflating(
            "USCPI",
            &PyInflationCurve::new(val, nodes.clone(), li("linear"), dc(ACT365), None, 1)
                .expect("well formed"),
        )
        .expect("the curve is as of the market");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.04, &[maturity])),
        )
        .with_inflation_curve(
            "USCPI",
            Arc::new(Inflation::Piecewise(
                PiecewiseInflation::new(
                    val,
                    &nodes,
                    LevelInterpolation::Linear,
                    DayCountFraction::Act365Fixed,
                )
                .expect("well formed"),
            )),
        );
    assert_eq!(py_npv(&linker, &m), core_npv(&core_linker, &c));
}

// --- the zero-coupon bond -----------------------------------------------------------------------

/// The zero, valued through the binding and through the core on one market —
/// bit-identical, and its three quotes read off the same core methods.
#[test]
fn the_zero_coupon_bond_matches_the_core() {
    let val = d(2026, 1, 2);
    let maturity = d(2026, 7, 2);
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.03, &[maturity]), None)
        .expect("a currency");
    let c = CoreMarket::new(val).with_discount(
        CollateralSpec::Currency(usd()),
        Arc::new(core_flat(val, 0.03, &[maturity])),
    );

    let py = zero_coupon_bond(
        "USD",
        108,
        val,
        maturity,
        10_000_000.0,
        0.0300,
        dc("ACT/360"),
        crate::vocab::Named::parsed("long"),
    )
    .expect("a registered discount-quoted method");
    let core = ZeroCouponBond::new(
        usd(),
        108,
        val,
        maturity,
        10_000_000.0,
        0.0300,
        DayCountFraction::Act360,
    )
    .expect("well formed");
    assert_eq!(py_npv(&py, &m), core_npv(&core, &c));
    assert_eq!(py_par(&py, &m), core_par(&core, &c));

    let crate::named_results::PyZeroCouponQuotes {
        unit_price: price,
        discount_yield: discount,
        money_market_yield: simple,
        bond_equivalent_yield: bey,
        quoted_yield: quoted,
    } = zero_coupon_quotes(&py).expect("a zero");
    assert_eq!(price, core.price());
    assert_eq!(discount, core.discount_yield);
    assert_eq!(simple, core.money_market_yield());
    assert_eq!(bey, core.bond_equivalent_yield());
    assert_eq!(quoted, core.quoted_yield());

    // The short side is the negation, and the quotes are unaffected by it —
    // a quote is the security's, not the position's.
    let short = zero_coupon_bond(
        "USD",
        108,
        val,
        maturity,
        10_000_000.0,
        0.0300,
        dc("ACT/360"),
        crate::vocab::Named::parsed("short"),
    )
    .expect("well specified");
    assert_eq!(py_npv(&short, &m), -py_npv(&py, &m));
    assert_eq!(
        zero_coupon_quotes(&short).expect("a zero").unit_price,
        price
    );

    // A method that books a coupon basis is refused, from the core.
    assert!(
        zero_coupon_bond(
            "USD",
            1,
            val,
            maturity,
            10_000_000.0,
            0.0300,
            dc("ACT/360"),
            crate::vocab::Named::parsed("long")
        )
        .is_err()
    );
}

// --- inflation swaps -------------------------------------------------------------------------

/// The two inflation swaps, valued through the binding and through the core on
/// the same market — bit-identical, because nothing here recomputes.
///
/// The market is the linker parity fixture's, so all three products in this
/// crate that read a price index are checked against one set of index nodes.
#[test]
fn inflation_swaps_match_the_core() {
    let val = d(2026, 7, 1);
    let base = d(2026, 7, 1);
    let maturity = d(2031, 7, 1);
    let nodes: Vec<(Date, f64)> = (0..12)
        .map(|i| (d(2026 + i, 1, 1), 250.0 * 1.02_f64.powf(f64::from(i) - 0.5)))
        .collect();
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.04, &[maturity]), None)
        .expect("a currency")
        .inflating(
            "USCPI",
            &PyInflationCurve::new(val, nodes.clone(), li("linear"), dc(ACT365), None, 1)
                .expect("well formed"),
        )
        .expect("the curve is as of the market");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.04, &[maturity])),
        )
        .with_inflation_curve(
            "USCPI",
            Arc::new(Inflation::Piecewise(
                PiecewiseInflation::new(
                    val,
                    &nodes,
                    LevelInterpolation::Linear,
                    DayCountFraction::Act365Fixed,
                )
                .expect("well formed"),
            )),
        );

    let zc = zero_coupon_inflation_swap(
        "USD",
        "USCPI",
        base,
        maturity,
        10_000_000.0,
        0.0240,
        3,
        dc("ACT/365.FIXED"),
        ac("Compounded"),
        None,
        None,
        None,
        None,
        crate::vocab::Named::parsed("following"),
    )
    .expect("well specified");
    let core_zc =
        ZeroCouponInflationSwap::new(usd(), "USCPI", base, maturity, 10_000_000.0, 0.0240, 3);
    assert_eq!(py_npv(&zc, &m), core_npv(&core_zc, &c));
    assert_eq!(py_par(&zc, &m), core_par(&core_zc, &c));

    let yoy = yoy_inflation_swap(
        "USD",
        "USCPI",
        base,
        maturity,
        10_000_000.0,
        0.0240,
        3,
        dc("ACT/365.FIXED"),
        Some(crate::vocab::Named::parsed("fixed")),
        None,
        None,
        crate::vocab::Named::parsed("following"),
    )
    .expect("well specified");
    let core_yoy = YoyInflationSwap::new(usd(), "USCPI", base, maturity, 10_000_000.0, 0.0240, 3)
        .with_receives(helixrs::InflationReceives::Fixed);
    assert_eq!(py_npv(&yoy, &m), core_npv(&core_yoy, &c));
    assert_eq!(py_par(&yoy, &m), core_par(&core_yoy, &c));

    // The side is the caller's, and it reverses the value rather than being
    // quietly dropped in the marshalling.
    let payer = yoy_inflation_swap(
        "USD",
        "USCPI",
        base,
        maturity,
        10_000_000.0,
        0.0240,
        3,
        dc("ACT/365.FIXED"),
        None,
        None,
        None,
        crate::vocab::Named::parsed("following"),
    )
    .expect("well specified");
    assert_eq!(py_npv(&payer, &m), -py_npv(&yoy, &m));
}

// --- financing -------------------------------------------------------------------------------

fn quarterly_resets() -> Vec<Date> {
    vec![
        d(2026, 1, 1),
        d(2026, 4, 1),
        d(2026, 7, 1),
        d(2026, 10, 1),
        d(2027, 1, 1),
        d(2027, 4, 1),
        d(2027, 7, 1),
        d(2027, 10, 1),
        d(2028, 1, 3),
        d(2028, 4, 3),
        d(2028, 7, 3),
        d(2028, 10, 2),
        d(2029, 1, 1),
    ]
}

#[test]
fn financing_products_match_the_core() {
    let val = d(2026, 7, 1);
    let dates = [
        val + jiff::Span::new().days(730),
        val + jiff::Span::new().days(4380),
    ];
    let bond = PyFixedRateBond::new(
        "USD",
        d(2025, 5, 15),
        d(2033, 8, 15),
        0.04,
        fq("SemiAnnual"),
        dc("ACT/ACT.ICMA"),
        100.0,
    )
    .expect("well formed");
    let core_bond = FixedRateBond::bullet(
        usd(),
        d(2025, 5, 15),
        d(2033, 8, 15),
        0.04,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed");
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.042, &dates), None)
        .expect("a currency")
        .with_repo_curve("UST-5Y", &py_flat(val, 0.03, &dates))
        .expect("the curve is as of the market");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.042, &dates)),
        )
        .with_repo_curve("UST-5Y", Arc::new(core_flat(val, 0.03, &dates)));
    let forward = bond_forward(
        &bond,
        1_000_000.0,
        99.0,
        d(2026, 9, 30),
        d(2026, 9, 30),
        "UST-5Y",
        crate::vocab::Named::parsed("short"),
        crate::vocab::Named::parsed("clean"),
        crate::vocab::Named::parsed("repo"),
    )
    .expect("well specified");
    let core_forward = BondForward::new(
        core_bond,
        1_000_000.0,
        99.0,
        d(2026, 9, 30),
        d(2026, 9, 30),
        "UST-5Y",
    )
    .expect("well formed")
    .with_position(helixrs::Position::Short);
    assert_eq!(py_npv(&forward, &m), core_npv(&core_forward, &c));

    let val = d(2026, 1, 1);
    let dates = [
        val + jiff::Span::new().days(730),
        val + jiff::Span::new().days(4380),
    ];
    let bond = PyFixedRateBond::new(
        "USD",
        val,
        d(2031, 1, 1),
        0.05,
        fq("Annual"),
        dc("30/360"),
        100.0,
    )
    .expect("well formed");
    let core_bond = FixedRateBond::bullet(
        usd(),
        val,
        d(2031, 1, 1),
        0.05,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    let swap = bond_total_return_swap(
        &bond,
        1_000_000.0,
        100.0,
        quarterly_resets(),
        Some("UST-5Y"),
        crate::vocab::Named::parsed("receiver"),
        Some(0.004),
        None,
        None,
        None,
        None,
        None,
        0,
        None,
        None,
        None,
        crate::vocab::Named::parsed("repo"),
        None,
        crate::vocab::Named::parsed("csa"),
        crate::vocab::Named::parsed("partially_funded"),
        None,
        0.0,
        None,
        None,
        None,
        0,
        None,
        None,
        false,
    )
    .expect("well specified");
    let core_swap =
        BondTotalReturnSwap::new(core_bond, 1_000_000.0, 100.0, quarterly_resets(), "UST-5Y")
            .expect("well formed")
            .with_funding_margin(0.004);
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.03, &dates), None)
        .expect("a currency")
        .with_repo_curve("UST-5Y", &py_flat(val, 0.035, &dates))
        .expect("the curve is as of the market");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.03, &dates)),
        )
        .with_repo_curve("UST-5Y", Arc::new(core_flat(val, 0.035, &dates)));
    assert_eq!(py_npv(&swap, &m), core_npv(&core_swap, &c));
    assert_eq!(py_par_spread(&swap, &m), core_par_spread(&core_swap, &c));
}

// --- stores, the instrument/book agreement, the declaration ------------------------------------

#[test]
fn store_accessors_are_the_passive_instantiation() {
    let r = d(2026, 1, 1);
    let at = d(2029, 6, 1);

    let survival = PySurvivalCurve::flat_hazard(r, 0.012, dc(ACT365)).expect("well formed");
    let core = Survival::FlatHazard(
        FlatHazard::new(r, 0.012, DayCountFraction::Act365Fixed).expect("well formed"),
    );
    assert_eq!(
        survival.survival(at).expect("in range"),
        core.view::<f64>()
            .survival_probability(at)
            .expect("in range")
    );

    let nodes: Vec<(Date, f64)> = (0..5)
        .map(|i| (d(2026 + i, 1, 1), 250.0 + 6.0 * f64::from(i)))
        .collect();
    let inflation = PyInflationCurve::new(r, nodes.clone(), li("log_linear"), dc(ACT365), None, 1)
        .expect("well formed");
    let core = Inflation::Piecewise(
        PiecewiseInflation::new(
            r,
            &nodes,
            LevelInterpolation::LogLinear,
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    );
    assert_eq!(
        inflation.index_level(at).expect("in range"),
        core.view::<f64>().index_level(at).expect("in range")
    );

    let skew = [(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)];
    let correlation = PyBaseCorrelation::new(skew.to_vec()).expect("well formed");
    let core = BaseCorrelation::new(&skew).expect("well formed");
    assert_eq!(correlation.correlation(0.05), core.correlation(0.05));
    assert_eq!(
        PyBaseCorrelation::flat(0.3)
            .expect("well formed")
            .correlation(0.5),
        BaseCorrelation::flat(0.3)
            .expect("well formed")
            .correlation(0.5)
    );

    let bond = PyFixedRateBond::new(
        "USD",
        r,
        d(2031, 1, 1),
        0.05,
        fq("Annual"),
        dc("30/360"),
        100.0,
    )
    .expect("well formed");
    assert_eq!(bond.maturity(), Some(d(2031, 1, 1)));
    assert_eq!(bond.coupon(), 0.05);
    assert_eq!(bond.face(), 100.0);
    assert_eq!(bond.currency(), "USD");
}

#[test]
fn an_instrument_and_a_one_trade_book_agree() {
    let m = py_credit_market("ACME", 0.012);
    let cds = credit_default_swap(
        trade(),
        "ACME",
        "USD",
        five_years(),
        None,
        NOTIONAL,
        0.01,
        crate::vocab::Named::parsed("buyer"),
        None,
        None,
        crate::vocab::Named::parsed("proportional"),
        None,
    )
    .expect("well specified");
    let book = PyBook::new().booked("CDS-1", &cds, 1.0).unwrap();
    assert_eq!(
        py_npv(&cds, &m),
        gil(|py| book.on(&m).npv(py, None)).expect("prices")
    );
}

#[test]
fn market_data_needs_reports_the_whole_declaration() {
    let pair = |k: &str, v: &str| (k.to_owned(), v.to_owned());
    let tranche = cdo_tranche(
        crate::vocab::Named::parsed("CDX.NA.IG"),
        trade(),
        46,
        five_years(),
        None,
        NOTIONAL,
        0.03,
        0.07,
        0.01,
        crate::vocab::Named::parsed("buyer"),
        1,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .expect("well specified");
    let needs = tranche.market_data_needs().expect("declares");
    assert_eq!(
        needs[0],
        (
            "discount".to_owned(),
            CollateralSpec::Currency(usd()).to_string()
        )
    );
    assert!(
        needs.contains(&pair("credit_entity", "CDX.NA.IG.46v1")),
        "{needs:?}"
    );
    assert!(
        needs.contains(&pair("base_correlation", "true")),
        "{needs:?}"
    );
    assert!(
        needs.contains(&pair("market_recovery", "true")),
        "{needs:?}"
    );

    let bond = PyFixedRateBond::new(
        "USD",
        d(2025, 5, 15),
        d(2033, 8, 15),
        0.04,
        fq("SemiAnnual"),
        dc("ACT/ACT.ICMA"),
        100.0,
    )
    .expect("well formed");
    let forward = bond_forward(
        &bond,
        1.0,
        99.0,
        d(2026, 9, 30),
        d(2026, 9, 30),
        "UST-5Y",
        crate::vocab::Named::parsed("long"),
        crate::vocab::Named::parsed("clean"),
        crate::vocab::Named::parsed("repo"),
    )
    .expect("well specified");
    let needs = forward.market_data_needs().expect("declares");
    assert!(needs.contains(&pair("repo", "UST-5Y")), "{needs:?}");

    let names = vec!["A".to_owned(), "B".to_owned(), "C".to_owned()];
    let basket = nth_to_default_swap(
        trade(),
        names,
        1,
        "USD",
        five_years(),
        None,
        NOTIONAL,
        0.01,
        Some(0.3),
        None,
        crate::vocab::Named::parsed("buyer"),
        None,
        None,
        None,
        None,
    )
    .expect("well specified");
    let needs = basket.market_data_needs().expect("declares");
    for name in ["A", "B", "C"] {
        let spelled = cid(name).to_string();
        assert!(
            needs.contains(&pair("credit_basket", &spelled)),
            "{needs:?}"
        );
    }
}

// --- cross-currency -----------------------------------------------------------------

#[test]
fn the_cross_currency_swap_matches_the_core() {
    let val = d(2026, 1, 1);
    let dates = [d(2028, 1, 1), d(2033, 1, 1)];
    let (effective, termination) = (d(2026, 1, 6), d(2030, 6, 6));
    let fx_rate = 1.0 / 0.9;
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.04, &dates), None)
        .expect("a currency")
        .with_discount("EUR", &py_flat(val, 0.025, &dates), Some("USD"))
        .expect("currencies")
        .projecting("USD-SOFR", &py_flat(val, 0.04, &dates))
        .expect("a registered index")
        .projecting("EUR-ESTR", &py_flat(val, 0.028, &dates))
        .expect("a registered index")
        .with_fx_rates(vec![("EUR".to_owned(), "USD".to_owned(), fx_rate)].into())
        .expect("well formed");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.04, &dates)),
        )
        .with_discount(
            CollateralSpec::under_csa(eur(), usd()),
            Arc::new(core_flat(val, 0.025, &dates)),
        )
        .with_projection("USD-SOFR", Arc::new(core_flat(val, 0.04, &dates)))
        .with_projection("EUR-ESTR", Arc::new(core_flat(val, 0.028, &dates)))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), fx_rate)])
                .expect("well formed"),
        );
    let swap = template_by_code("EUR-USD-ESTR-SOFR-BASIS")
        .expect("registered")
        .cross_currency_swap(
            effective,
            termination,
            90_000_000.0,
            fx_rate,
            Some(-0.0015),
            None,
            crate::vocab::Named::parsed("receive"),
            false,
        )
        .expect("well specified");
    let core_swap = CrossCurrencySwap::from_template(
        &eur_usd_estr_sofr_basis_q(),
        effective,
        termination,
        90_000_000.0,
        fx_rate,
        -0.0015,
    )
    .expect("well specified");
    assert_eq!(py_npv(&swap, &m), core_npv(&core_swap, &c));
    assert_eq!(py_par_spread(&swap, &m), core_par_spread(&core_swap, &c));
    let needs = swap.market_data_needs().expect("declares");
    assert!(
        needs.contains(&("foreign_discount".to_owned(), "EUR-CSA-USD".to_owned())),
        "{needs:?}"
    );
    let paying = template_by_code("EUR-USD-ESTR-SOFR-BASIS")
        .expect("registered")
        .cross_currency_swap(
            effective,
            termination,
            90_000_000.0,
            fx_rate,
            Some(-0.0015),
            None,
            crate::vocab::Named::parsed("pay"),
            false,
        )
        .expect("well specified");
    assert_eq!(py_npv(&paying, &m), core_npv(&core_swap.reversed(), &c));
}

// --- analytics ---------------------------------------------------------------------------

use crate::products::{
    callable_oas, clean_price_at_oas, fair_forward_rate, forward_price, fra_settlement,
    futures_price, index_ratio, note_components, trs_fair_margin,
};
use crate::{PyCalibration, default_order, explain_pnl, predicted_pnl, reconcile};

/// `Instrument.diagnostics` as the typed class the product's variant binds to.
fn py_diagnostics<T: Clone + Sync + pyo3::PyClass<Frozen = pyo3::pyclass::boolean_struct::True>>(
    py: pyo3::Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<T> {
    Ok(crate::products::diagnostics(py, instrument, market)?
        .bind(py)
        .cast::<T>()?
        .get()
        .clone())
}

fn py_on<T>(f: impl FnOnce(pyo3::Python<'_>) -> PyResult<T>) -> T {
    gil(f).expect("computes")
}

#[test]
#[allow(
    clippy::cast_precision_loss,
    reason = "the pillar and iteration counts the binding widens to f64, \
              compared here as it reports them"
)]
fn rates_analytics_and_calibration_diagnostics_match_the_core() {
    let (py_estr, core_estr) = ladders("EUR", "EUR-ESTR", "EUR-ESTR-OIS", &ESTR);
    let py_cal: PyCalibration = gil(|py| {
        calibrate(
            py,
            valuation(),
            crate::calibration_instrument_inputs(py_estr),
            None,
            None,
            crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
            None,
        )
    })
    .expect("solves");
    let core_cal = helixrs::calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &core_estr,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    assert_eq!(py_cal.sweeps(), core_cal.sweeps);
    let rows: Vec<(usize, usize, f64)> = core_cal
        .solves
        .iter()
        .map(|s| (s.pillar, s.iterations, s.residual))
        .collect();
    let solves = py_cal.solves();
    assert_eq!(solves.rows(), rows.len());
    for (i, (pillar, iterations, residual)) in rows.iter().enumerate() {
        assert_eq!(solves.numbers("pillar")[i], *pillar as f64);
        assert_eq!(solves.numbers("iterations")[i], *iterations as f64);
        assert_eq!(solves.numbers("residual")[i], *residual);
    }

    let ((pd, p3, p6), (cd, c3, c6)) = eur_curves();
    let m = PyMarket::new(Some(valuation()))
        .with_discount("EUR", &pd, None)
        .expect("a currency")
        .projecting("EUR-EURIBOR-3M", &p3)
        .expect("a registered index")
        .projecting("EUR-EURIBOR-6M", &p6)
        .expect("a registered index");
    let c = CoreMarket::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(cd))
        .with_projection("EUR-EURIBOR-3M", Arc::new(c3))
        .with_projection("EUR-EURIBOR-6M", Arc::new(c6));
    let fra = template_by_code("EUR-EURIBOR-3M-FRA")
        .expect("registered")
        .forward_rate_agreement(
            Some(valuation()),
            Some(crate::Tenor::parsed("6M")),
            None,
            None,
            None,
            NOTIONAL,
            0.027,
            crate::vocab::Named(helixrs::Side::Payer),
        )
        .expect("well specified");
    let AnyTemplate::Fra(t) = registry::lookup("EUR-EURIBOR-3M-FRA").expect("registered") else {
        panic!("a FRA template")
    };
    let core_fra = ForwardRateAgreement::from_template(
        &t,
        valuation(),
        Some(Period::new(6, PeriodUnit::Month)),
        NOTIONAL,
        0.027,
    );
    assert_eq!(
        py_on(|py| fra_settlement(py, &fra, &m)),
        resolved(&core_fra, &c, |v| helixrs::fra_settlement(&core_fra, v)
            .expect("prices"))
    );

    let (py_sofr, core_sofr) = ladders("USD", "USD-SOFR", "USD-SOFR-OIS", &SOFR);
    let pu = gil(|py| {
        calibrate(
            py,
            valuation(),
            crate::calibration_instrument_inputs(py_sofr),
            None,
            None,
            crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
            None,
        )
    })
    .expect("solves")
    .curve();
    let cu = core_calibrated(&core_sofr, None);
    let m = PyMarket::new(Some(valuation()))
        .with_discount("USD", &pu, None)
        .expect("a currency")
        .projecting("USD-SOFR", &pu)
        .expect("a registered index");
    let c = CoreMarket::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(cu.clone()))
        .with_projection("USD-SOFR", Arc::new(cu));
    let future = template_by_code("USD-SOFR-3M-FUT")
        .expect("registered")
        .rate_future(
            Some(valuation()),
            None,
            None,
            10.0,
            95.94,
            crate::vocab::Named::parsed("short"),
            None,
        )
        .expect("well specified");
    let AnyTemplate::Future(t) = registry::lookup("USD-SOFR-3M-FUT").expect("registered") else {
        panic!("a future template")
    };
    let core_future = RateFuture::from_template(&t, valuation(), 10.0, 95.94)
        .with_position(helixrs::Position::Short);
    assert_eq!(
        py_on(|py| futures_price(py, &future, &m)),
        resolved(&core_future, &c, |v| helixrs::futures_price(
            &core_future,
            v
        )
        .expect("prices"))
    );
    // The wrong family is refused by name.
    let refused = gil(|py| fra_settlement(py, &future, &m)).expect_err("a future");
    assert!(refused.to_string().contains("RateFuture"), "{refused}");
}

#[test]
fn fx_bond_and_credit_analytics_match_the_core() {
    // FX: the fair forward rate.
    let val = d(2026, 1, 1);
    let dates = [d(2028, 1, 1), d(2033, 1, 1)];
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.045, &dates), None)
        .expect("a currency")
        .with_discount("EUR", &py_flat(val, 0.025, &dates), None)
        .expect("a currency")
        .with_fx_rates(vec![("EUR".to_owned(), "USD".to_owned(), 1.10)].into())
        .expect("well formed");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.045, &dates)),
        )
        .with_discount(
            CollateralSpec::Currency(eur()),
            Arc::new(core_flat(val, 0.025, &dates)),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.10)]).expect("well formed"),
        );
    let forward = fx_forward(
        "EUR",
        "USD",
        1_000_000.0,
        Some(1.10),
        d(2026, 7, 1),
        None,
        None,
        None,
        None,
    )
    .expect("well specified");
    let core_forward = FxForward::new(eur(), usd(), 1_000_000.0, 1.10, d(2026, 7, 1));
    assert_eq!(
        py_on(|py| fair_forward_rate(py, &forward, &m)),
        resolved(&core_forward, &c, |v| helixrs::fair_forward_rate(
            &core_forward,
            v
        )
        .expect("prices"))
    );

    // Bonds: the callable's OAS round trip, the forward prices, the accrued.
    let bond = PyFixedRateBond::new(
        "USD",
        val,
        d(2031, 1, 1),
        0.06,
        fq("Annual"),
        dc("30/360"),
        100.0,
    )
    .expect("well formed");
    let core_bond = FixedRateBond::bullet(
        usd(),
        val,
        d(2031, 1, 1),
        0.06,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    assert_eq!(
        bond.accrued(d(2026, 7, 1)),
        core_bond.accrued(d(2026, 7, 1))
    );
    let callable = callable_bond(
        &bond,
        vec![crate::products::PyCallEntry::Clean(
            d(2028, 6, 15),
            100.0,
            ck("call"),
        )],
        None,
        None,
        Vec::new(),
        crate::vocab::Named::parsed("bermudan"),
    )
    .expect("well specified");
    let core_callable = CallableBond::new(
        core_bond.clone(),
        vec![Callability::call(d(2028, 6, 15), 100.0)],
    );
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.045, &dates), None)
        .expect("a currency")
        .with_hull_white("USD", 0.03, crate::PyHullWhitePin::Flat(0.012))
        .expect("a currency")
        .with_repo_curve("UST-5Y", &py_flat(val, 0.03, &dates))
        .expect("the curve is as of the market");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.045, &dates)),
        )
        .with_pinned_input(hull_white_mean_reversion_label(usd()), 0.03)
        .with_pinned_input(hull_white_sigma_label(usd()), 0.012)
        .with_repo_curve("UST-5Y", Arc::new(core_flat(val, 0.03, &dates)));
    let oas = py_on(|py| callable_oas(py, &callable, &m, 98.0));
    assert_eq!(
        oas,
        resolved(&core_callable, &c, |v| helixrs::callable_oas_with(
            &core_callable,
            v,
            98.0
        )
        .expect("brackets"))
    );
    assert_eq!(
        py_on(|py| clean_price_at_oas(py, &callable, &m, oas)),
        resolved(&core_callable, &c, |v| helixrs::clean_price_at_oas_with(
            &core_callable,
            v,
            oas
        )
        .expect("prices"))
    );
    let t = d(2026, 9, 30);
    let core_prices = {
        let lifted = c.lift::<f64>();
        let view = c.view(&lifted).expect("layout");
        let collateral = CollateralSpec::Currency(usd());
        let factors = helixrs::RiskFactors::discounted_by(&collateral).financed_on("UST-5Y");
        let resolved = view.resolve(&factors).expect("resolves");
        let repo = resolved.repo.as_ref().expect("pinned");
        (
            helixrs::forward_price_with::<f64, _, _>(
                &core_bond,
                t,
                &resolved.disc,
                repo,
                helixrs::statics::securities::PriceBasis::Dirty,
            )
            .expect("prices"),
            helixrs::forward_price_with::<f64, _, _>(
                &core_bond,
                t,
                &resolved.disc,
                &resolved.disc,
                helixrs::statics::securities::PriceBasis::Clean,
            )
            .expect("prices"),
        )
    };
    assert_eq!(
        py_on(|py| forward_price(
            py,
            &bond,
            &m,
            t,
            pb("dirty"),
            Some("UST-5Y"),
            crate::vocab::Named::parsed("repo")
        )),
        core_prices.0
    );
    assert_eq!(
        py_on(|py| forward_price(
            py,
            &bond,
            &m,
            t,
            pb("clean"),
            None,
            crate::vocab::Named::parsed("repo")
        )),
        core_prices.1
    );

    // The TRS's fair margin.
    let swap = bond_total_return_swap(
        &bond,
        1_000_000.0,
        100.0,
        quarterly_resets(),
        Some("UST-5Y"),
        crate::vocab::Named::parsed("receiver"),
        Some(0.004),
        None,
        None,
        None,
        None,
        None,
        0,
        None,
        None,
        None,
        crate::vocab::Named::parsed("repo"),
        None,
        crate::vocab::Named::parsed("csa"),
        crate::vocab::Named::parsed("partially_funded"),
        None,
        0.0,
        None,
        None,
        None,
        0,
        None,
        None,
        false,
    )
    .expect("well specified");
    let core_swap =
        BondTotalReturnSwap::new(core_bond, 1_000_000.0, 100.0, quarterly_resets(), "UST-5Y")
            .expect("well formed")
            .with_funding_margin(0.004);
    assert_eq!(
        py_on(|py| trs_fair_margin(py, &swap, &m)),
        resolved(&core_swap, &c, |v| helixrs::fair_margin_with(&core_swap, v)
            .expect("prices"))
    );

    // Credit: the note's components.
    let m = py_credit_market("ACME", 0.02);
    let c = core_credit_market("ACME", 0.02);
    let note = credit_linked_note(
        trade(),
        "ACME",
        "USD",
        five_years(),
        None,
        NOTIONAL,
        0.05,
        crate::vocab::Named::parsed("long"),
        None,
    )
    .expect("well specified");
    let core_note =
        CreditLinkedNote::standard(&cds_standard(), trade(), "ACME", usd(), 5, NOTIONAL, 0.05);
    assert_eq!(
        py_on(|py| note_components(py, &note, &m)),
        crate::named_results::PyNoteComponents::from(resolved(&core_note, &c, |v| core_note
            .components(v)
            .expect("prices")))
    );

    // Inflation: the index ratio.
    let val = d(2026, 7, 1);
    let maturity = d(2036, 1, 15);
    let nodes: Vec<(Date, f64)> = (0..12)
        .map(|i| (d(2026 + i, 1, 1), 250.0 * 1.02_f64.powf(f64::from(i) - 0.5)))
        .collect();
    let linker = inflation_linked_bond(
        "USD",
        "USCPI",
        250.0,
        0.01875,
        3,
        fq("SemiAnnual"),
        dc("ACT/ACT.ICMA"),
        100.0,
        d(2026, 1, 15),
        maturity,
        None,
        None,
        None,
        None,
        bdc("following"),
        None,
        None,
        bdc("following"),
        None,
    )
    .expect("well specified");
    let core_linker = InflationLinkedBond::new(
        usd(),
        "USCPI",
        250.0,
        0.01875,
        3,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
        d(2026, 1, 15),
        maturity,
    )
    .expect("well formed");
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.04, &[maturity]), None)
        .expect("a currency")
        .inflating(
            "USCPI",
            &PyInflationCurve::new(val, nodes.clone(), li("linear"), dc(ACT365), None, 1)
                .expect("well formed"),
        )
        .expect("the curve is as of the market");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.04, &[maturity])),
        )
        .with_inflation_curve(
            "USCPI",
            Arc::new(Inflation::Piecewise(
                PiecewiseInflation::new(
                    val,
                    &nodes,
                    LevelInterpolation::Linear,
                    DayCountFraction::Act365Fixed,
                )
                .expect("well formed"),
            )),
        );
    let at = d(2028, 7, 15);
    assert_eq!(
        py_on(|py| index_ratio(py, &linker, &m, at)),
        resolved(&core_linker, &c, |v| core_linker
            .index_ratio(v, at)
            .expect("prices"))
    );
}

#[test]
fn pnl_attribution_and_scenarios_match_the_core() {
    use helixrs::trading::{Book as CoreBook, Trade as CoreTrade};
    let r = d(2026, 1, 1);
    let pillars = |shift: f64| -> Vec<(Date, f64)> {
        [
            (d(2027, 1, 1), 0.98),
            (d(2029, 1, 1), 0.93),
            (d(2031, 1, 1), 0.88),
            (d(2036, 1, 1), 0.76),
        ]
        .into_iter()
        .map(|(date, df)| (date, df - shift))
        .collect()
    };
    let py_market = |shift: f64, spot: f64| {
        let curve = PyDiscountCurve::new(
            r,
            pillars(shift),
            crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
            None,
            None,
            dc("ACT/365.FIXED"),
        )
        .expect("well formed");
        // One curve under both currencies: the quote settles at spot and a
        // dollar report carries it through both, so today's rate is the quote.
        PyMarket::new(Some(r))
            .with_discount("EUR", &curve, None)
            .expect("a currency")
            .with_discount("USD", &curve, None)
            .expect("a currency")
            .projecting("EUR-ESTR", &curve)
            .expect("a registered index")
            .with_fx_rates(vec![("EUR".to_owned(), "USD".to_owned(), spot)].into())
            .expect("well formed")
    };
    let core_market = |shift: f64, spot: f64| {
        let curve = Arc::new(Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(r, &pillars(shift)).expect("well formed"),
        ));
        CoreMarket::new(r)
            .with_discount(CollateralSpec::Currency(eur()), Arc::clone(&curve))
            .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&curve))
            .with_projection("EUR-ESTR", curve)
            .with_fx_rates(
                FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), spot)])
                    .expect("well formed"),
            )
    };
    let swap = crate::vanilla_swap(
        "EUR",
        r,
        d(2031, 1, 1),
        0.025,
        "EUR-ESTR",
        NOTIONAL,
        Some(crate::vocab::Named::parsed("receiver")),
        None,
    )
    .expect("well specified");
    let book = PyBook::new()
        .booked("EUR-001", &swap, 1.0)
        .unwrap()
        .reporting_in("USD")
        .expect("a currency");
    let core_book = CoreBook::new()
        .with(CoreTrade::new("EUR-001", swap.inner.clone(), 1.0))
        .reporting_in(usd());
    let (b0, b1) = (py_market(0.0, 1.08), py_market(0.002, 1.10));
    let (c0, c1) = (core_market(0.0, 1.08), core_market(0.002, 1.10));

    let predicted = py_on(|py| predicted_pnl(py, &book, &b0, &b1));
    let core_predicted = helixrs::predicted_pnl(&core_book, &c0, &c1).expect("explains");
    assert_eq!(predicted.first_order(), core_predicted.first_order());
    assert_eq!(predicted.quadratic(), core_predicted.quadratic);
    assert_eq!(predicted.residual(), core_predicted.residual);
    assert_eq!(predicted.actual(), core_predicted.actual());
    let rows: Vec<(String, f64)> = core_predicted
        .rows
        .iter()
        .map(|(id, v)| (id.to_string(), *v))
        .collect();
    let predicted_rows = predicted.records();
    assert_eq!(
        predicted_rows.text("input"),
        rows.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>()
    );
    assert_eq!(
        predicted_rows.numbers("value"),
        rows.iter().map(|(_, v)| *v).collect::<Vec<_>>()
    );

    let explained = py_on(|py| explain_pnl(py, &book, &b0, &b1, None));
    let core_explained =
        helixrs::explain_pnl(&core_book, &c0, &c1, &helixrs::default_order()).expect("explains");
    let legs: Vec<(String, f64)> = core_explained
        .legs
        .iter()
        .map(|(a, v)| (a.to_string(), *v))
        .collect();
    let py_legs = explained.records();
    assert_eq!(
        py_legs.text("axis"),
        legs.iter().map(|(a, _)| a.clone()).collect::<Vec<_>>()
    );
    assert_eq!(
        py_legs.numbers("value"),
        legs.iter().map(|(_, v)| *v).collect::<Vec<_>>()
    );
    assert_eq!(explained.explained(), core_explained.explained());
    assert_eq!(explained.order(), default_order());

    let reconciled = reconcile(&predicted, &explained);
    let core_reconciled = helixrs::reconcile(&core_predicted, &core_explained);
    assert_eq!(
        reconciled.total_difference(),
        core_reconciled.total_difference()
    );
    assert_eq!(reconciled.records().rows(), core_reconciled.rows.len());

    // A reordered explain is the core's under that order.
    let reordered = py_on(|py| {
        explain_pnl(
            py,
            &book,
            &b0,
            &b1,
            Some(vec![
                crate::vocab::Named::parsed("fx"),
                crate::vocab::Named::parsed("rate"),
            ]),
        )
    });
    let core_reordered =
        helixrs::explain_pnl(&core_book, &c0, &c1, &[RiskAxis::Fx, RiskAxis::Rate])
            .expect("explains");
    assert_eq!(reordered.explained(), core_reordered.explained());

    // The scenario value.
    let scenario = crate::PyScenario::new("parallel")
        .shift("rate".into(), 0.0001, None)
        .expect("an axis");
    let under = py_on(|py| {
        book.on(&b0)
            .under(py, &scenario, None)
            .and_then(|shocked| shocked.npv(py, None))
    });
    let core_under = helixrs::npv_under(
        &core_book,
        &c0,
        &helixrs::Scenario::parallel("parallel", 0.0001),
    )
    .expect("prices");
    assert_eq!(under, core_under);
}

// --- the trading surface -------------------------------------------------------------

#[test]
fn lenses_and_reports_match_the_core() {
    use crate::PyLens;
    use helixrs::trading::{Book as CoreBook, Lens, Measure, Trade as CoreTrade};
    let r = d(2026, 1, 1);
    let pillars = vec![
        (d(2027, 1, 1), 0.97),
        (d(2029, 1, 1), 0.90),
        (d(2031, 1, 1), 0.84),
        (d(2036, 1, 1), 0.70),
    ];
    let py_curve = PyDiscountCurve::new(
        r,
        pillars.clone(),
        crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
        None,
        None,
        dc("ACT/365.FIXED"),
    )
    .expect("well formed");
    let m = PyMarket::new(Some(r))
        .with_discount("USD", &py_curve, None)
        .expect("a currency")
        .projecting("USD-SOFR", &py_curve)
        .expect("a registered index")
        .with_credit_curve(
            "ACME/SeniorUnSec/XR14/USD",
            &PySurvivalCurve::flat_hazard(r, 0.02, dc(ACT365)).expect("well formed"),
            Some(0.4),
        )
        .expect("the curve is as of the market");
    let core_curve = Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(r, &pillars).expect("well formed"),
    ));
    let c = CoreMarket::new(r)
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&core_curve))
        .with_projection("USD-SOFR", core_curve)
        .with_credit_curve(
            cid("ACME"),
            Arc::new(Survival::FlatHazard(
                FlatHazard::new(r, 0.02, DayCountFraction::Act365Fixed).expect("well formed"),
            )),
            Some(0.4),
        );
    let swap = |termination: Date, rate: f64| {
        crate::vanilla_swap(
            "USD",
            r,
            termination,
            rate,
            "USD-SOFR",
            NOTIONAL,
            Some(crate::vocab::Named::parsed("receiver")),
            None,
        )
        .expect("well specified")
    };
    let (s1, s2) = (swap(d(2031, 1, 1), 0.032), swap(d(2029, 1, 1), 0.030));
    let cds = credit_default_swap(
        r,
        "ACME",
        "USD",
        five_years(),
        None,
        NOTIONAL,
        0.01,
        crate::vocab::Named::parsed("buyer"),
        None,
        None,
        crate::vocab::Named::parsed("proportional"),
        None,
    )
    .expect("well specified");
    let book = PyBook::new()
        .booked("RATES-001", &s1, 1.0)
        .unwrap()
        .booked("RATES-002", &s2, -1.0)
        .unwrap()
        .booked("CREDIT-001", &cds, 1.0)
        .unwrap();
    let core_book = CoreBook::new()
        .with(CoreTrade::new("RATES-001", s1.inner.clone(), 1.0))
        .with(CoreTrade::new("RATES-002", s2.inner.clone(), -1.0))
        .with(CoreTrade::new("CREDIT-001", cds.inner.clone(), 1.0));

    // Lenses select the same trades.
    let rates = PyLens::id_prefix("RATES-");
    let core_rates = Lens::IdPrefix("RATES-".to_owned());
    assert_eq!(
        book.through(&rates).__len__(),
        core_book.through(&core_rates).len()
    );
    assert_eq!(book.through(&rates.excluding()).__len__(), 1);
    let credit = PyLens::product(crate::vocab::Named::parsed("CreditDefaultSwap"));
    let ids: Vec<String> = book
        .through(&credit)
        .inner
        .trades()
        .iter()
        .map(|trade| trade.id.clone())
        .collect();
    assert_eq!(ids, vec!["CREDIT-001".to_owned()]);
    let both = rates
        .or_(&credit)
        .and_(&PyLens::currency("USD").expect("a currency"));
    assert_eq!(book.through(&both).__len__(), 3);
    assert_eq!(book.through(&PyLens::all()).__len__(), 3);
    // The name is read by the core's vocabulary before a lens exists.
    let Err(refused) = "Swaption".parse::<helixrs::ProductKind>() else {
        panic!("not a product")
    };
    assert!(
        refused.to_string().contains("CreditDefaultSwap"),
        "{refused}"
    );

    // The report is the core's, row for row.
    let names = ["npv", "delta:rate", "delta:credit", "delta:fx"];
    let rows = gil(|py| book.on(&m).report(py, &spelled(py, &names), None)).expect("reports");
    let measures: Vec<Measure> = names
        .iter()
        .map(|n| n.parse().expect("a measure"))
        .collect();
    let core_rows = core_book.report_on(&c, &measures).expect("reports");
    let core_labels = helixrs::trading::report_records(&core_rows)
        .column("label")
        .and_then(helixrs::market::frame::Column::text)
        .expect("a label column")
        .to_vec();
    let core_rows: Vec<(String, String, f64)> = core_rows
        .into_iter()
        .zip(core_labels)
        .map(|(row, label)| (row.measure.name(), label, row.value))
        .collect();
    assert_eq!(
        rows.text("measure"),
        core_rows
            .iter()
            .map(|(m, _, _)| m.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        rows.text("label"),
        core_rows
            .iter()
            .map(|(_, l, _)| l.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        rows.numbers("value"),
        core_rows.iter().map(|(_, _, v)| *v).collect::<Vec<_>>()
    );
    assert_eq!(
        rows.numbers("value")[0],
        gil(|py| book.on(&m).npv(py, None)).expect("prices")
    );
    let Err(bad) = gil(|py| book.on(&m).report(py, &spelled(py, &["gamma:rate"]), None)) else {
        panic!("not a measure")
    };
    assert!(bad.to_string().contains("delta:<axis>"), "{bad}");
    let rows = gil(|py| book.on(&m).report(py, &spelled(py, &["npv"]), None)).expect("prices");
    assert_eq!(rows.numbers("value").len(), 1);
}

/// Measure spellings as the Python objects `Book.report` takes.
fn spelled<'py>(py: Python<'py>, names: &[&str]) -> Bound<'py, PyAny> {
    pyo3::types::PyList::new(py, names).unwrap().into_any()
}

// --- fx-option analytics ---------------------------------------------------------------

#[test]
fn fx_option_analytics_match_the_core() {
    use crate::products::{atm_delta_neutral_strike, fx_delta, strike_from_delta};
    let val = d(2026, 1, 1);
    let dates = [d(2028, 1, 1), d(2033, 1, 1)];
    let quotes = [
        (d(2026, 7, 1), 0.10, 0.0, 0.0),
        (d(2027, 1, 1), 0.10, 0.0, 0.0),
    ];
    let py_surface = PyFxVolSurface::new(
        "EUR",
        "USD",
        val,
        quotes
            .iter()
            .copied()
            .map(crate::stores::PySmileInput::Quotes)
            .collect(),
        dcv("forward"),
        dc("ACT/365.FIXED"),
    )
    .expect("well formed");
    let core_surface = FxVolSurface::new(
        CurrencyPair::new(eur(), usd()),
        DeltaConvention::Fwd,
        val,
        quotes
            .iter()
            .map(|(e, a, r, b)| {
                (
                    *e,
                    FxVolSmile::from_quotes(*a, *r, *b).expect("well formed"),
                )
            })
            .collect(),
    )
    .expect("well formed");
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.045, &dates), None)
        .expect("a currency")
        .with_discount("EUR", &py_flat(val, 0.025, &dates), None)
        .expect("a currency")
        .with_fx_rates(vec![("EUR".to_owned(), "USD".to_owned(), 1.10)].into())
        .expect("well formed")
        .with_fx_vols(&py_surface);
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.045, &dates)),
        )
        .with_discount(
            CollateralSpec::Currency(eur()),
            Arc::new(core_flat(val, 0.025, &dates)),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.10)]).expect("well formed"),
        )
        .with_fx_vols(core_surface);
    for (kind, strike, core_strike) in [
        ("call", (Some(1.11), None), Strike::Absolute(1.11)),
        ("put", (None, Some(0.25)), Strike::AtDelta(0.25)),
    ] {
        let option = fx_option(
            "EUR",
            "USD",
            1_000_000.0,
            okd(kind),
            d(2026, 7, 1),
            d(2026, 7, 6),
            strike.0,
            strike.1,
            None,
            None,
            None,
            None,
            crate::vocab::Named::parsed("european"),
            None,
        )
        .expect("well specified");
        let core_option = FxOption::new(
            eur(),
            usd(),
            1_000_000.0,
            if kind == "call" {
                OptionKind::Call
            } else {
                OptionKind::Put
            },
            d(2026, 7, 1),
            d(2026, 7, 6),
            core_strike,
        );
        let diag =
            py_on(|py| py_diagnostics::<crate::products::PyFxOptionDiagnostics>(py, &option, &m));
        let core_diag = resolved(&core_option, &c, |v| {
            core_option.diagnostics(v).expect("diagnoses")
        });
        assert_eq!(
            (
                diag.forward(),
                diag.strike(),
                diag.vol(),
                diag.delta(),
                diag.expiry_years()
            ),
            (
                core_diag.forward,
                core_diag.strike,
                core_diag.vol,
                core_diag.delta,
                core_diag.expiry_years
            )
        );
        // The helpers on the diagnosed numbers are the core's helpers.
        let df_base = (-0.025 * core_diag.expiry_years).exp();
        assert_eq!(
            fx_delta(
                core_diag.forward,
                core_diag.strike,
                core_diag.vol,
                core_diag.expiry_years,
                df_base,
                dcv("forward"),
                okd(kind)
            ),
            helixrs::delta(
                core_diag.forward,
                core_diag.strike,
                core_diag.vol,
                core_diag.expiry_years,
                df_base,
                DeltaConvention::Fwd,
                if kind == "call" {
                    OptionKind::Call
                } else {
                    OptionKind::Put
                }
            )
        );
    }
    assert_eq!(
        strike_from_delta(0.25, 1.11, 0.10, 0.5, 0.99, dcv("spot")).expect("brackets"),
        helixrs::strike_from_delta(0.25, 1.11, 0.10, 0.5, 0.99, DeltaConvention::Spot)
            .expect("brackets")
    );
    assert_eq!(
        atm_delta_neutral_strike(1.11, 0.10, 0.5, dcv("forward_premium")),
        helixrs::atm_delta_neutral_strike(1.11, 0.10, 0.5, DeltaConvention::PaFwd)
    );
    let Err(refused) = strike_from_delta(1.5, 1.11, 0.10, 0.5, 0.99, dcv("forward")) else {
        panic!("no strike has delta 1.5")
    };
    assert!(refused.to_string().contains("delta"), "{refused}");
}

// --- the Hull–White fit ----------------------------------------------------------------

/// The calibration fixture: a 6% annual bullet with two exercisable calls,
/// on a flat 4.5% curve, quoted at the model's own prices for σ = 0.012 so a
/// fit must recover it. The quote arithmetic is the core's tie-out's, kept
/// here so both surfaces are handed identical markets.
// The synthetic-quote helper replicates the calibration's own schedule
// arithmetic, casts included — as the core's tie-out does.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn hull_white_fixture() -> (PyMarket, CoreMarket, PyInstrument, CallableBond) {
    use helixrs::YieldCurve;
    use helixrs::models::hw_calibration::strip_from_callable;
    use helixrs::models::short_rate::{HullWhite, payer_swaption};
    let val = d(2026, 1, 1);
    let dates = [d(2028, 1, 1), d(2033, 1, 1)];
    let schedule = vec![
        (d(2028, 6, 15), 100.0, ck("call")),
        (d(2029, 6, 15), 100.0, ck("call")),
    ];
    let bond = PyFixedRateBond::new(
        "USD",
        val,
        d(2031, 1, 1),
        0.06,
        fq("Annual"),
        dc("30/360"),
        100.0,
    )
    .expect("well formed");
    let py_callable = callable_bond(
        &bond,
        schedule
            .into_iter()
            .map(|(date, price, kind)| crate::products::PyCallEntry::Clean(date, price, kind))
            .collect(),
        None,
        None,
        Vec::new(),
        crate::vocab::Named::parsed("bermudan"),
    )
    .expect("well specified");
    let core_bond = FixedRateBond::bullet(
        usd(),
        val,
        d(2031, 1, 1),
        0.06,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    let core_callable = CallableBond::new(
        core_bond,
        vec![
            Callability::call(d(2028, 6, 15), 100.0),
            Callability::call(d(2029, 6, 15), 100.0),
        ],
    );

    let curve = core_flat(val, 0.045, &dates);
    let view = curve.view::<f64>();
    let model = HullWhite::new(0.03, 0.012).expect("well formed");
    let yf = |a: Date, b: Date| DayCountFraction::Act365Fixed.year_fraction(a, b);
    let mut py = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.045, &dates), None)
        .expect("a currency");
    let mut core = CoreMarket::new(val).with_discount(
        CollateralSpec::Currency(usd()),
        Arc::new(core_flat(val, 0.045, &dates)),
    );
    for point in strip_from_callable(&core_callable, val) {
        // The annual Act/365F underlying the calibration prices against.
        let (expiry_years, tenor_years) = (yf(val, point.expiry), yf(point.expiry, point.end));
        let n = (tenor_years.round() as usize).max(1);
        let (mut dates_v, mut taus, mut prev) = (Vec::new(), Vec::new(), point.expiry);
        for i in 1..=n {
            let date = if i == n {
                point.end
            } else {
                val + jiff::Span::new().days(
                    ((expiry_years + tenor_years * i as f64 / n as f64) * 365.0).round() as i64,
                )
            };
            taus.push(yf(prev, date));
            dates_v.push(date);
            prev = date;
        }
        let annuity: f64 = dates_v
            .iter()
            .zip(&taus)
            .map(|(dt, tau)| tau * view.discount(*dt).expect("in range"))
            .sum();
        let fwd = (view.discount(point.expiry).expect("in range")
            - view
                .discount(*dates_v.last().expect("non-empty"))
                .expect("in range"))
            / annuity;
        let price: f64 = payer_swaption(&model.lift(), &view, point.expiry, &dates_v, &taus, fwd)
            .expect("prices");
        // Bachelier at the money: price = A·σ_n·√(T/2π), so σ_n follows.
        let normal_vol = price / (annuity * (expiry_years / std::f64::consts::TAU).sqrt());
        py = py
            .with_flat_swaption_vol("USD", point.expiry, point.end, normal_vol)
            .expect("a currency");
        core = core.with_pinned_input(
            helixrs::swaption_normal_vol_label(usd(), point.expiry, point.end),
            normal_vol,
        );
    }
    (py, core, py_callable, core_callable)
}

#[test]
fn the_hull_white_fit_matches_the_core() {
    use helixrs::models::hw_calibration::{
        calibrate_hull_white, calibrate_hull_white_and_pin, market_vega, strip_from_callable,
    };
    use helixrs::trading::{Book as CoreBook, Trade as CoreTrade};
    let val = d(2026, 1, 1);
    let (py_market, core_market, py_callable, core_callable) = hull_white_fixture();

    // The strip.
    let py_strip = crate::products::strip_from_callable(&py_callable, val).expect("a callable");
    let core_strip: Vec<(Date, Date)> = strip_from_callable(&core_callable, val)
        .into_iter()
        .map(|p| (p.expiry, p.end))
        .collect();
    assert_eq!(py_strip, core_strip);
    assert_eq!(py_strip.len(), 2);

    // The fit, field for field.
    let fit = gil(|py| {
        crate::products::calibrate_hull_white(
            py,
            &py_market,
            &py_callable,
            0.03,
            crate::vocab::Named(helixrs::SigmaShape::Flat),
        )
    })
    .expect("fits");
    let core_fit = calibrate_hull_white(
        &core_market,
        &core_callable,
        0.03,
        helixrs::SigmaShape::Flat,
    )
    .expect("fits");
    let py_sigma = gil(|py| fit.sigma(py)?.extract::<f64>(py)).expect("a flat sigma");
    assert_eq!(Some(py_sigma), core_fit.flat());
    assert_eq!(fit.mean_reversion(), core_fit.mean_reversion);
    assert_eq!(fit.currency(), core_fit.currency.code());
    assert_eq!(fit.evaluations(), core_fit.evaluations);
    let rows: Vec<(Date, Date, f64, f64, f64)> = core_fit
        .fits
        .iter()
        .map(|f| (f.point.expiry, f.point.end, f.market, f.model, f.vol_misfit))
        .collect();
    let fits = fit.fits();
    assert_eq!(fits.rows(), rows.len());
    assert_eq!(
        fits.dates("expiry"),
        rows.iter().map(|r| Some(r.0)).collect::<Vec<_>>()
    );
    assert_eq!(
        fits.dates("end"),
        rows.iter().map(|r| Some(r.1)).collect::<Vec<_>>()
    );
    assert_eq!(
        fits.numbers("market"),
        rows.iter().map(|r| r.2).collect::<Vec<_>>()
    );
    assert_eq!(
        fits.numbers("model"),
        rows.iter().map(|r| r.3).collect::<Vec<_>>()
    );
    assert_eq!(
        fits.numbers("vol_misfit"),
        rows.iter().map(|r| r.4).collect::<Vec<_>>()
    );
    let sens: Vec<((Date, Date), f64)> = core_fit
        .fits
        .iter()
        .zip(&core_fit.d_sigma_d_vol[0])
        .map(|(f, s)| ((f.point.expiry, f.point.end), *s))
        .collect();
    let py_sens = fit.quote_sensitivities();
    assert_eq!(
        py_sens.dates("expiry"),
        sens.iter().map(|((e, _), _)| Some(*e)).collect::<Vec<_>>()
    );
    assert_eq!(
        py_sens.dates("end"),
        sens.iter().map(|((_, e), _)| Some(*e)).collect::<Vec<_>>()
    );
    assert_eq!(
        py_sens.numbers("d_sigma_d_vol"),
        sens.iter().map(|(_, s)| *s).collect::<Vec<_>>()
    );
    // The synthetic market's own σ comes back.
    assert!((py_sigma - 0.012).abs() < 1e-8, "fitted {py_sigma}");

    // Pin and price: the pinned market carries the model, and vega is the core's.
    let (pinned, fit) = gil(|py| {
        crate::products::calibrate_hull_white_and_pin(
            py,
            &py_market,
            &py_callable,
            0.03,
            crate::vocab::Named(helixrs::SigmaShape::Flat),
        )
    })
    .expect("fits");
    let (core_pinned, core_fit) = calibrate_hull_white_and_pin(
        &core_market,
        &core_callable,
        0.03,
        helixrs::SigmaShape::Flat,
    )
    .expect("fits");
    assert_eq!(
        pinned.try_pinned_input(&hull_white_sigma_label(usd())),
        core_fit.flat()
    );
    assert_eq!(
        pinned.try_pinned_input(&hull_white_mean_reversion_label(usd())),
        Some(0.03)
    );
    assert_eq!(pinned.try_pinned_input("nothing-pinned-here"), None);
    let book = PyBook::new().booked("CALL-001", &py_callable, 1.0).unwrap();
    let core_book = CoreBook::new().with(CoreTrade::new(
        "CALL-001",
        AnyInstrument::Callable(Box::new(core_callable)),
        1.0,
    ));
    assert_eq!(
        gil(|py| py_callable.npv(py, &pinned, None)).expect("prices"),
        core_npv(
            &AnyInstrument::Callable(Box::new(CallableBond::new(
                FixedRateBond::bullet(
                    usd(),
                    val,
                    d(2031, 1, 1),
                    0.06,
                    Frequency::Annual,
                    DayCountFraction::Thirty360,
                    100.0
                )
                .expect("well formed"),
                vec![
                    Callability::call(d(2028, 6, 15), 100.0),
                    Callability::call(d(2029, 6, 15), 100.0)
                ],
            ))),
            &core_pinned
        )
    );
    let vega = gil(|py| book.on(&pinned).market_vega(py, &fit, None)).expect("risks");
    let (_, risk) = core_book.risk_on(&core_pinned).expect("risks");
    let core_vega: Vec<((Date, Date), f64)> = market_vega(&core_fit, &risk)
        .into_iter()
        .map(|(p, v)| ((p.expiry, p.end), v))
        .collect();
    assert_eq!(
        vega.dates("expiry"),
        core_vega
            .iter()
            .map(|((e, _), _)| Some(*e))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        vega.dates("end"),
        core_vega
            .iter()
            .map(|((_, e), _)| Some(*e))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        vega.numbers("vega"),
        core_vega.iter().map(|(_, v)| *v).collect::<Vec<_>>()
    );
    assert_eq!(vega.rows(), 2);
}

// --- scenarios ---------------------------------------------------------------------------

#[test]
fn scenarios_match_the_core() {
    use crate::PyScenario;
    use helixrs::market::risk::RiskAxis;
    use helixrs::trading::{Book as CoreBook, Trade as CoreTrade};
    use helixrs::{Scenario, Selector, Shift};

    let r = d(2026, 1, 1);
    let pillars = vec![
        (d(2027, 1, 1), 0.98),
        (d(2029, 1, 1), 0.93),
        (d(2031, 1, 1), 0.88),
        (d(2036, 1, 1), 0.76),
    ];
    let py_curve = PyDiscountCurve::new(
        r,
        pillars.clone(),
        crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
        None,
        None,
        dc("ACT/365.FIXED"),
    )
    .expect("well formed");
    let m = PyMarket::new(Some(r))
        .with_discount("USD", &py_curve, None)
        .expect("a currency")
        .projecting("USD-SOFR", &py_curve)
        .expect("a registered index");
    let core_curve = Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(r, &pillars).expect("well formed"),
    ));
    let c = CoreMarket::new(r)
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&core_curve))
        .with_projection("USD-SOFR", core_curve);
    let swap = crate::vanilla_swap(
        "USD",
        r,
        d(2031, 1, 1),
        0.025,
        "USD-SOFR",
        NOTIONAL,
        Some(crate::vocab::Named::parsed("receiver")),
        None,
    )
    .expect("well specified");
    let book = PyBook::new().booked("RATES-001", &swap, 1.0).unwrap();
    let core_book = CoreBook::new().with(CoreTrade::new("RATES-001", swap.inner.clone(), 1.0));

    // Each leg form, against the core's own.
    let cases: Vec<(PyScenario, Scenario)> = vec![
        (
            PyScenario::new("up 25bp")
                .shift("rate".into(), 0.0025, None)
                .expect("an axis"),
            Scenario::new("up 25bp").with(Selector::Axis(RiskAxis::Rate), Shift::Parallel(0.0025)),
        ),
        (
            PyScenario::new("steepen")
                .slope("rate".into(), 0.0, 0.0001, 5.0, None)
                .expect("an axis"),
            Scenario::new("steepen").with(
                Selector::Axis(RiskAxis::Rate),
                Shift::Slope {
                    level: 0.0,
                    per_year: 0.0001,
                    pivot_years: 5.0,
                },
            ),
        ),
        (
            PyScenario::new("front")
                .bucket("rate".into(), r, d(2029, 1, 1), 0.001, None)
                .expect("an axis"),
            Scenario::new("front").with(
                Selector::Axis(RiskAxis::Rate),
                Shift::Bucket {
                    from: r,
                    to: d(2029, 1, 1),
                    shift: 0.001,
                },
            ),
        ),
        (
            PyScenario::new("projection only")
                .shift("projection(USD-SOFR)".into(), 0.0025, None)
                .expect("a curve"),
            Scenario::new("projection only").with(
                Selector::Curve(helixrs::market::risk::CurveId::Projection(
                    "USD-SOFR".to_owned(),
                )),
                Shift::Parallel(0.0025),
            ),
        ),
    ];
    for (py_scenario, core_scenario) in cases {
        assert_eq!(
            gil(|py| {
                book.on(&m)
                    .under(py, &py_scenario, None)
                    .and_then(|shocked| shocked.npv(py, None))
            })
            .expect("prices"),
            helixrs::npv_under(&core_book, &c, &core_scenario).expect("prices")
        );
        // The shocked market is a market: it values, and its ids are the base's.
        let shocked = gil(|py| m.under(py, &py_scenario)).expect("shocks");
        let core_shocked = c.under(&core_scenario).expect("shocks");
        assert_eq!(
            gil(|py| swap.npv(py, &shocked, None)).expect("prices"),
            core_npv(&*swap.inner, &core_shocked)
        );
        assert_eq!(
            gil(|py| book.on(&shocked).risk(py, None))
                .expect("risks")
                .risk()
                .rows(),
            gil(|py| book.on(&m).risk(py, None))
                .expect("risks")
                .risk()
                .rows()
        );
    }

    // A parallel leg is the book's DV01, not a rescale of its value.
    let base = gil(|py| book.on(&m).npv(py, None)).expect("prices");
    let up = gil(|py| {
        book.on(&m)
            .under(
                py,
                &PyScenario::new("up 1bp")
                    .shift("rate".into(), 0.0001, None)
                    .expect("an axis"),
                None,
            )
            .and_then(|shocked| shocked.npv(py, None))
    })
    .expect("prices");
    assert!(
        (up - base + 4_747.57).abs() < 0.5,
        "one basis point moved {}",
        up - base
    );

    // The refusals.
    let Err(bad_axis) = PyScenario::new("no")
        .shift("fx_vol".into(), -1.0, None)
        .and_then(|s| gil(|py| m.under(py, &s)))
    else {
        panic!("a -100% vol move is refused")
    };
    assert!(bad_axis.to_string().contains("fx_vol"), "{bad_axis}");
    let Err(bad_selector) = PyScenario::new("no").shift("vega".into(), 0.001, None) else {
        panic!("vega names nothing")
    };
    assert!(
        bad_selector.to_string().contains("discount(KEY)"),
        "{bad_selector}"
    );
    let Err(bad_shape) = PyScenario::new("no")
        .slope("credit".into(), 0.0, 0.0001, 5.0, None)
        .and_then(|s| {
            let named = m
                .with_credit_curve(
                    "ACME/SeniorUnSec/XR14/USD",
                    &crate::stores::PySurvivalCurve::flat_hazard(r, 0.02, dc(ACT365))
                        .expect("well formed"),
                    Some(0.4),
                )
                .expect("the curve is as of the market");
            gil(|py| named.under(py, &s))
        })
    else {
        panic!("hazards shock in parallel")
    };
    assert!(bad_shape.to_string().contains("slope"), "{bad_shape}");
}

// --- options and cashflow variants -------------------------------------------------------

/// The swaption fixture's market: a USD SOFR curve from zero rates and a normal
/// swaption surface over 1/2/3/5y × 2/5/10y.
fn swaption_fixture() -> (PyMarket, CoreMarket, PyInstrument, AnyInstrument) {
    use helixrs::marketdata::rate_vol::{RateVolSurface, VolConvention};
    let val = d(2026, 1, 1);
    let zeros: [(Date, f64); 4] = [
        (d(2027, 1, 1), 0.0280),
        (d(2031, 1, 1), 0.0310),
        (d(2036, 1, 1), 0.0330),
        (d(2041, 1, 1), 0.0340),
    ];
    let pillars: Vec<(Date, f64)> = zeros
        .iter()
        .map(|(date, z)| {
            let t = DayCountFraction::Act365Fixed.year_fraction(val, *date);
            (*date, (-z * t).exp())
        })
        .collect();
    let expiries = vec![1.0, 2.0, 3.0, 5.0];
    let tenors = vec![2.0, 5.0, 10.0];
    let vols = vec![
        vec![0.0090, 0.0100, 0.0110],
        vec![0.0095, 0.0105, 0.0115],
        vec![0.0100, 0.0110, 0.0120],
        vec![0.0105, 0.0115, 0.0125],
    ];
    let py_curve = PyDiscountCurve::new(
        val,
        pillars.clone(),
        crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
        None,
        None,
        dc("ACT/365.FIXED"),
    )
    .expect("well formed");
    let py_surface = PyRateVolSurface::new(
        expiries.clone(),
        tenors.clone(),
        vols.clone(),
        vc("normal"),
        crate::calendars::DayCount::parsed("ACT/365.FIXED"),
    )
    .expect("well formed");
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_curve, None)
        .expect("a currency")
        .projecting("USD-SOFR", &py_curve)
        .expect("a registered index")
        .with_swaption_vols("USD", (&py_surface).into())
        .expect("a currency");
    let core_curve = Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(val, &pillars).expect("well formed"),
    ));
    let c = CoreMarket::new(val)
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&core_curve))
        .with_projection("USD-SOFR", core_curve)
        .with_swaption_vols(
            usd(),
            RateVolSurface::new(expiries, tenors, &vols, VolConvention::Normal)
                .expect("well formed"),
        );
    // The fixture's underlying: a payer-fixed SOFR swap, spot plus one year.
    let swap = crate::vanilla_swap(
        "USD",
        d(2027, 1, 5),
        d(2032, 1, 5),
        0.030,
        "USD-SOFR",
        NOTIONAL,
        Some(crate::vocab::Named(helixrs::Side::Payer)),
        None,
    )
    .expect("well specified");
    let core_swap = (*swap.inner).clone();
    (m, c, swap, core_swap)
}

#[test]
fn the_option_families_match_the_core() {
    use crate::products::{
        asset_swap, bermudan_swaption, bond_option_on, european_swaption, payment_in_kind_bond,
    };
    use helixrs::Side;
    use helixrs::{
        AssetSwap, BermudanSwaption, BondOption, BondStrike, EuropeanSwaption, PaymentInKindBond,
        SwaptionUnderlying,
    };
    let (m, c, swap, core_swap) = swaption_fixture();
    let underlying = || match &core_swap {
        AnyInstrument::Ois(s) => SwaptionUnderlying::Ois(s.clone()),
        AnyInstrument::Vanilla(s) => SwaptionUnderlying::Vanilla(s.clone()),
        other => panic!("a swap, not a {}", other.product_name()),
    };
    let (expiry, strike) = (d(2027, 1, 5), 0.030);

    // The European, on both engines.
    for engine in ["surface", "hull_white"] {
        let m = if engine == "hull_white" {
            m.with_hull_white("USD", 0.03, crate::PyHullWhitePin::Flat(0.010_780_951_457))
                .expect("a currency")
        } else {
            m.clone()
        };
        let c = if engine == "hull_white" {
            c.clone()
                .with_pinned_input(hull_white_mean_reversion_label(usd()), 0.03)
                .with_pinned_input(hull_white_sigma_label(usd()), 0.010_780_951_457)
        } else {
            c.clone()
        };
        let py = european_swaption(
            &swap,
            expiry,
            strike,
            skd("payer"),
            seng(engine),
            sst("physical"),
        )
        .expect("well specified");
        let mut core = EuropeanSwaption::new(underlying(), expiry, strike, Side::Payer)
            .expect("well specified");
        if engine == "hull_white" {
            core = core.with_engine(helixrs::SwaptionEngine::HullWhite);
        }
        assert_eq!(py_npv(&py, &m), core_npv(&core, &c), "{engine}");
    }
    // The recorded present value, through the package.
    let payer = european_swaption(
        &swap,
        expiry,
        strike,
        skd("payer"),
        seng("surface"),
        sst("physical"),
    )
    .expect("well specified");
    assert!(
        (py_npv(&payer, &m) - 240_093.068_073_625_3).abs() < 1e-6,
        "{}",
        py_npv(&payer, &m)
    );

    // The Bermudan, on the lattice.
    let hw = m
        .with_hull_white("USD", 0.03, crate::PyHullWhitePin::Flat(0.010_780_951_457))
        .expect("a currency");
    let core_hw = c
        .clone()
        .with_pinned_input(hull_white_mean_reversion_label(usd()), 0.03)
        .with_pinned_input(hull_white_sigma_label(usd()), 0.010_780_951_457);
    let dates = vec![d(2027, 1, 5), d(2028, 1, 5), d(2029, 1, 5)];
    let py = bermudan_swaption(&swap, dates.clone(), strike, skd("payer")).expect("well specified");
    let core =
        BermudanSwaption::new(underlying(), dates, strike, Side::Payer).expect("well specified");
    assert_eq!(py_npv(&py, &hw), core_npv(&core, &core_hw));

    // A wrong underlying is named.
    let cds = credit_default_swap(
        trade(),
        "ACME",
        "USD",
        five_years(),
        None,
        NOTIONAL,
        0.01,
        crate::vocab::Named::parsed("buyer"),
        None,
        None,
        crate::vocab::Named::parsed("proportional"),
        None,
    )
    .expect("well specified");
    let Err(refused) = european_swaption(
        &cds,
        expiry,
        strike,
        skd("payer"),
        seng("surface"),
        sst("physical"),
    ) else {
        panic!("a CDS is not a swap")
    };
    assert!(
        refused.to_string().contains("CreditDefaultSwap"),
        "{refused}"
    );

    // The bond option, the PIK bond and the asset swap against their cores.
    let val = d(2026, 1, 1);
    let dates_c = [d(2028, 1, 1), d(2033, 1, 1)];
    let bond = PyFixedRateBond::new(
        "USD",
        val,
        d(2031, 1, 1),
        0.05,
        fq("Annual"),
        dc("30/360"),
        100.0,
    )
    .expect("well formed");
    let core_bond = FixedRateBond::bullet(
        usd(),
        val,
        d(2031, 1, 1),
        0.05,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    let bullet = callable_bond(
        &bond,
        vec![],
        None,
        None,
        Vec::new(),
        crate::vocab::Named::parsed("bermudan"),
    )
    .expect("well specified");
    let core_bullet = CallableBond::new(core_bond, vec![]);

    let py = bond_option_on(
        &bullet,
        d(2028, 1, 1),
        98.0,
        bsk("clean"),
        okd("call"),
        None,
        boe("yield_vol"),
        None,
        None,
    )
    .expect("well specified");
    let core = BondOption::new(
        core_bullet.clone(),
        d(2028, 1, 1),
        BondStrike::Clean(98.0),
        OptionKind::Call,
    )
    .expect("well specified");
    let surface = PyRateVolSurface::new(
        vec![0.5, 5.0],
        vec![1.0, 12.0],
        vec![vec![0.0080, 0.0080], vec![0.0080, 0.0080]],
        vc("normal"),
        crate::calendars::DayCount::parsed("ACT/365.FIXED"),
    )
    .expect("well formed");
    let bm = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.04, &dates_c), None)
        .expect("a currency")
        .with_bond_yield_vols("USD", &surface);
    let core_bm = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.04, &dates_c)),
        )
        .with_bond_yield_vols(
            "USD",
            helixrs::marketdata::rate_vol::RateVolSurface::new(
                vec![0.5, 5.0],
                vec![1.0, 12.0],
                &[vec![0.0080, 0.0080], vec![0.0080, 0.0080]],
                helixrs::marketdata::rate_vol::VolConvention::Normal,
            )
            .expect("well formed"),
        );
    assert_eq!(py_npv(&py, &bm), core_npv(&core, &core_bm));

    let py = payment_in_kind_bond(
        "USD",
        val,
        d(2031, 1, 1),
        0.05,
        fq("Annual"),
        dc("30/360"),
        100.0,
        None,
        None,
        bdc("following"),
        None,
        None,
    )
    .expect("well specified");
    let core = PaymentInKindBond::new(
        usd(),
        val,
        d(2031, 1, 1),
        0.05,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well specified");
    let plain = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.04, &dates_c), None)
        .expect("a currency");
    let core_plain = CoreMarket::new(val).with_discount(
        CollateralSpec::Currency(usd()),
        Arc::new(core_flat(val, 0.04, &dates_c)),
    );
    assert_eq!(py_npv(&py, &plain), core_npv(&core, &core_plain));

    for (kind, sold) in [("par_par", false), ("proceeds", true)] {
        // A package settling after the valuation date, against a projection
        // curve apart from the discount curve, so the proceeds are discounted
        // and the index leg is valued rather than cancelled.
        let start = val + jiff::Span::new().days(45);
        let py = asset_swap(
            &bullet,
            start,
            "USD-SOFR",
            pd("6M"),
            1_000_000.0,
            101.0,
            0.0025,
            ask(kind),
            crate::vocab::Named::parsed(if sold { "short" } else { "long" }),
            None,
        )
        .expect("well specified");
        let mut core = AssetSwap::new(
            core_bullet.clone(),
            start,
            "USD-SOFR",
            helixrs::statics::time::period::Period::new(6, PeriodUnit::Month),
            1_000_000.0,
            101.0,
            0.0025,
        )
        .expect("well specified");
        if kind == "proceeds" {
            core = core.with_kind(helixrs::AssetSwapKind::Proceeds);
        }
        if sold {
            core = core.with_position(helixrs::Position::Short);
        }
        let m = plain
            .projecting("USD-SOFR", &py_flat(val, 0.035, &dates_c))
            .expect("a registered index");
        let cm = core_plain
            .clone()
            .with_projection("USD-SOFR", Arc::new(core_flat(val, 0.035, &dates_c)));
        assert_eq!(py_npv(&py, &m), core_npv(&core, &cm), "{kind}");
    }
}

/// The bond future's basket analysis and the bond option's diagnostics
/// through the package are the core's, for the same arguments.
#[test]
fn the_bond_derivative_analytics_match_the_core() {
    use crate::products::{bond_future, bond_future_analysis, bond_option_on};
    use helixrs::{BondFuture, BondOption, BondStrike, CallableBond, Deliverable};

    // The basket: the fixture's three deliverables, off one flat curve.
    let val = d(2026, 7, 1);
    let delivery = d(2026, 9, 30);
    let issue = d(2025, 5, 15);
    let dates = [d(2027, 1, 1), d(2036, 1, 1)];
    let basket = [
        ("US0000000001", 0.8123, 0.030, d(2035, 5, 15)),
        ("US0000000002", 0.8567, 0.035, d(2034, 11, 15)),
        ("US0000000003", 0.9011, 0.040, d(2033, 8, 15)),
    ];
    let py_basket: Vec<(PyFixedRateBond, f64, Option<String>)> = basket
        .iter()
        .map(|(key, cf, coupon, maturity)| {
            let bond = PyFixedRateBond::new(
                "USD",
                issue,
                *maturity,
                *coupon,
                fq("SemiAnnual"),
                dc("ACT/ACT.ICMA"),
                100.0,
            )
            .expect("well formed");
            (bond, *cf, Some((*key).to_owned()))
        })
        .collect();
    let deliverables: Vec<Deliverable> = basket
        .iter()
        .map(|(key, cf, coupon, maturity)| Deliverable {
            key: (*key).to_owned(),
            bond: FixedRateBond::bullet(
                usd(),
                issue,
                *maturity,
                *coupon,
                Frequency::SemiAnnual,
                DayCountFraction::ActActIcma,
                100.0,
            )
            .expect("well formed"),
            conversion_factor: *cf,
            repo_group: None,
        })
        .collect();
    let py_future = bond_future(
        delivery,
        py_basket
            .into_iter()
            .map(|(bond, cf, key)| crate::products::PyBasketRow(bond, cf, key))
            .collect(),
        None,
    )
    .expect("well specified");
    let core_future = BondFuture::new(
        delivery,
        basket
            .iter()
            .map(|(key, cf, _, _)| ((*key).to_owned(), *cf))
            .collect(),
    )
    .expect("well specified");

    let py_m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.042, &dates), None)
        .expect("a currency")
        .with_repo_curve("US0000000003", &py_flat(val, 0.020, &dates))
        .expect("the curve is as of the market");
    let core_m = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.042, &dates)),
        )
        .with_repo_curve("US0000000003", Arc::new(core_flat(val, 0.020, &dates)));

    let py_a = gil(|py| bond_future_analysis(py, &py_future, &py_m, 110.0)).expect("analyses");
    let core_a = core_future
        .analyze_resolved(&core_m, &deliverables, 110.0)
        .expect("analyses");
    assert_eq!(py_a.rows().len(), core_a.rows.len());
    for (row, core_row) in py_a.rows().iter().zip(&core_a.rows) {
        assert_eq!(row.key(), core_row.key);
        assert_eq!(row.conversion_factor(), core_row.conversion_factor);
        assert_eq!(row.spot_clean(), core_row.spot_clean);
        assert_eq!(row.forward_clean(), core_row.forward_clean);
        assert_eq!(row.basis(), core_row.basis);
        assert_eq!(row.net_basis(), core_row.net_basis);
        assert_eq!(row.implied_repo(), core_row.implied_repo);
    }
    assert_eq!(
        py_a.rows()[2].carry_tier().map(|t| t.to_string()),
        Some("security".to_owned())
    );
    assert_eq!(py_a.rows()[0].carry_tier(), None);
    assert_eq!(py_a.ctd(), core_a.ctd);
    assert_eq!(py_a.theoretical_price(), core_a.theoretical_price);

    // The bond option's diagnostics, on the option fixture's market.
    let oval = d(2026, 1, 1);
    let odates = [d(2028, 1, 1), d(2033, 1, 1)];
    let bond = PyFixedRateBond::new(
        "USD",
        oval,
        d(2031, 1, 1),
        0.05,
        fq("Annual"),
        dc("30/360"),
        100.0,
    )
    .expect("well formed");
    let core_bond = FixedRateBond::bullet(
        usd(),
        oval,
        d(2031, 1, 1),
        0.05,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    let bullet = callable_bond(
        &bond,
        vec![],
        None,
        None,
        Vec::new(),
        crate::vocab::Named::parsed("bermudan"),
    )
    .expect("well specified");
    let py_opt = bond_option_on(
        &bullet,
        d(2028, 1, 1),
        98.0,
        bsk("clean"),
        okd("call"),
        None,
        boe("yield_vol"),
        None,
        None,
    )
    .expect("well specified");
    let core_opt = BondOption::new(
        CallableBond::new(core_bond, vec![]),
        d(2028, 1, 1),
        BondStrike::Clean(98.0),
        OptionKind::Call,
    )
    .expect("well specified");
    let surface = PyRateVolSurface::new(
        vec![0.5, 5.0],
        vec![1.0, 12.0],
        vec![vec![0.0080, 0.0080], vec![0.0080, 0.0080]],
        vc("normal"),
        crate::calendars::DayCount::parsed("ACT/365.FIXED"),
    )
    .expect("well formed");
    let py_om = PyMarket::new(Some(oval))
        .with_discount("USD", &py_flat(oval, 0.04, &odates), None)
        .expect("a currency")
        .with_bond_yield_vols("USD", &surface);
    let core_om = CoreMarket::new(oval)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(oval, 0.04, &odates)),
        )
        .with_bond_yield_vols(
            "USD",
            helixrs::marketdata::rate_vol::RateVolSurface::new(
                vec![0.5, 5.0],
                vec![1.0, 12.0],
                &[vec![0.0080, 0.0080], vec![0.0080, 0.0080]],
                helixrs::marketdata::rate_vol::VolConvention::Normal,
            )
            .expect("well formed"),
        );
    let py_dg =
        gil(|py| py_diagnostics::<crate::products::PyBondOptionDiagnostics>(py, &py_opt, &py_om))
            .expect("diagnoses");
    let core_dg = resolved(&core_opt, &core_om, |v| {
        core_opt.npv_with_diagnostics(v).expect("diagnoses").1
    });
    assert_eq!(py_dg.forward_dirty(), core_dg.forward_dirty);
    assert_eq!(py_dg.forward_yield(), core_dg.forward_yield);
    assert_eq!(py_dg.forward_duration(), core_dg.forward_duration);
    assert_eq!(py_dg.yield_vol(), core_dg.yield_vol);
    assert_eq!(py_dg.price_vol(), core_dg.price_vol);
    assert_eq!(py_dg.accrued_at_exercise(), core_dg.accrued_at_exercise);
    assert_eq!(py_dg.dirty_strike(), core_dg.dirty_strike);
    assert_eq!(py_dg.expiry_years(), core_dg.expiry_years);
}

/// A curve built through the package under a named scheme is the core's curve
/// under that scheme — every scheme, at every query.
#[test]
fn the_interpolation_schemes_match_the_core() {
    use helixrs::curves::discount::{PiecewiseDiscount, YieldCurve};
    use helixrs::curves::interp::Interpolation;

    let reference = d(2026, 1, 1);
    let pillars = [
        (d(2027, 1, 1), 0.9700),
        (d(2029, 1, 1), 0.9000),
        (d(2031, 1, 1), 0.8400),
        (d(2036, 1, 1), 0.7000),
    ];
    let queries = [
        d(2026, 6, 1),
        d(2028, 3, 15),
        d(2030, 6, 1),
        d(2033, 9, 1),
        d(2037, 1, 1),
    ];
    for scheme in Interpolation::ALL {
        // Every scheme crosses as the typed value: the three that carry
        // values have no bare spelling.
        let py = PyDiscountCurve::new(
            reference,
            pillars.to_vec(),
            crate::vocab::Named(scheme),
            None,
            None,
            dc("ACT/365.FIXED"),
        )
        .expect("well formed");
        assert_eq!(py.interpolation().to_string(), scheme.code());
        let core = PiecewiseDiscount::from_discount_factors(reference, &pillars)
            .expect("well formed")
            .with_interpolation(scheme)
            .expect("usable parameters");
        for at in queries {
            let want: f64 = core.view::<f64>().discount(at).expect("prices");
            let got = py.discount(at).expect("prices");
            assert_eq!(got, want, "{scheme} at {at}");
        }
    }
}

/// A ladder calibrated through the package is the core's ladder, under a
/// spline as under the default.
#[test]
fn the_calibration_scheme_matches_the_core() {
    use helixrs::curves::discount::YieldCurve;
    let (py_calibration_instruments, core_calibration_instruments) =
        ladders("USD", "USD-SOFR", "USD-SOFR-OIS", &SOFR);
    // Both carry this template-built ladder, which is a property of the
    // ladder as much as of the scheme.
    for scheme in [Interpolation::NaturalCubic, Interpolation::MonotoneCubic] {
        let py = gil(|py| {
            calibrate(
                py,
                valuation(),
                crate::calibration_instrument_inputs(py_calibration_instruments.clone()),
                None,
                None,
                crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed(
                    scheme.code(),
                ),
                None,
            )
        })
        .expect("solves");
        let core = helixrs::calibrate_on(
            &helixrs::MarketContext::new(valuation()),
            &core_calibration_instruments,
            &helixrs::CalibrationOptions {
                scheme,
                ..Default::default()
            },
        )
        .expect("solves");
        assert_eq!(py.interpolation().to_string(), scheme.code());
        let core_view = core.curve.view::<f64>();
        for at in [d(2027, 6, 1), d(2031, 3, 15), d(2035, 1, 1)] {
            let want: f64 = core_view.discount(at).expect("prices");
            assert_eq!(py.curve().discount(at).expect("prices"), want, "{scheme}");
        }
    }
}

/// A mixed curve built through the package is the core's mixed curve.
#[test]
fn the_mixed_interpolation_matches_the_core() {
    use helixrs::curves::discount::{PiecewiseDiscount, YieldCurve};
    use helixrs::curves::interp::Interpolation;

    let reference = d(2026, 1, 1);
    let pillars = [
        (d(2027, 1, 1), 0.9700),
        (d(2029, 1, 1), 0.9000),
        (d(2031, 1, 1), 0.8400),
        (d(2036, 1, 1), 0.7000),
    ];
    let changeover = d(2029, 1, 1);
    for (short, long) in [
        (Interpolation::LogLinear, Interpolation::NaturalCubic),
        (Interpolation::NaturalCubic, Interpolation::MonotoneConvex),
        (Interpolation::ForwardFlat, Interpolation::NotAKnotCubic),
    ] {
        let py = PyDiscountCurve::new(
            reference,
            pillars.to_vec(),
            crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed(short.code()),
            Some(
                crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed(long.code()),
            ),
            Some(changeover),
            dc("ACT/365.FIXED"),
        )
        .expect("well formed");
        assert_eq!(
            py.long_interpolation().map(|(s, d)| (s.to_string(), d)),
            Some((long.code().to_owned(), changeover))
        );
        let core = PiecewiseDiscount::from_discount_factors(reference, &pillars)
            .expect("well formed")
            .with_interpolation(short)
            .expect("valid")
            .with_long_interpolation(long, changeover)
            .expect("a pillar");
        for at in [d(2026, 6, 1), d(2028, 3, 15), d(2029, 1, 1), d(2033, 9, 1)] {
            let want: f64 = core.view::<f64>().discount(at).expect("prices");
            assert_eq!(
                py.discount(at).expect("prices"),
                want,
                "{short}/{long} at {at}"
            );
        }
    }
}

/// A bond future option through the package is the core's, bit for bit, in
/// every premium-style × exercise-style cell, and so are its diagnostics.
#[test]
fn the_bond_future_option_matches_the_core() {
    use crate::products::bond_future_option;
    use crate::stores::PyFutureOptionVolSurface;
    use crate::vocab::Named;
    use helixrs::marketdata::future_option_vol::FutureOptionVolSurface;
    use helixrs::{BondFutureOption, ExerciseStyle, ListedFutureId, PremiumStyle};

    let val = d(2026, 10, 7);
    let dates = [d(2027, 1, 4), d(2028, 1, 4)];
    let contract = "CBOT-ZN-2027-03";
    let expiries = vec![d(2026, 11, 20), d(2027, 2, 19)];
    let strikes = vec![108.0, 112.0, 116.0];
    let vols = vec![vec![0.064, 0.060, 0.062], vec![0.066, 0.061, 0.063]];
    let py_surface = PyFutureOptionVolSurface::new(
        val,
        expiries.clone(),
        strikes.clone(),
        vols.clone(),
        Named::parsed("lognormal"),
        crate::calendars::DayCount::parsed("ACT/365.FIXED"),
    )
    .expect("well formed");
    let py_m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.045, &dates), None)
        .expect("a currency")
        .with_future_price(contract, 111.25)
        .expect("a price")
        .with_future_option_vols(contract, &py_surface)
        .expect("a contract");
    let id: ListedFutureId = contract.parse().expect("spelled");
    let core_m = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.045, &dates)),
        )
        .with_future_price(id.clone(), 111.25)
        .expect("a price")
        .with_future_option_vols(
            id.clone(),
            FutureOptionVolSurface::new(
                val,
                expiries,
                strikes,
                &vols,
                helixrs::marketdata::rate_vol::VolConvention::Lognormal,
            )
            .expect("well formed"),
        );
    for (premium_style, exercise) in [
        ("futures_style", "european"),
        ("futures_style", "american"),
        ("paid", "european"),
        ("paid", "american"),
    ] {
        let py_opt = bond_future_option(
            contract,
            d(2027, 2, 19),
            116.0,
            "USD",
            Named::parsed(premium_style),
            Named::parsed("put"),
            Named::parsed(exercise),
            10.0,
            100_000.0,
            0.5,
            crate::vocab::Named::parsed("long"),
        )
        .expect("well formed");
        let core_opt = BondFutureOption::new(
            id.clone(),
            d(2027, 2, 19),
            116.0,
            OptionKind::Put,
            premium_style.parse::<PremiumStyle>().expect("a style"),
            exercise.parse::<ExerciseStyle>().expect("a style"),
            usd(),
        )
        .expect("well formed")
        .with_contracts(10.0)
        .expect("positive")
        .with_traded_premium(0.5)
        .expect("a premium");
        assert_eq!(
            py_npv(&py_opt, &py_m),
            core_npv(&core_opt, &core_m),
            "{premium_style} {exercise}"
        );
        let py_dg = gil(|py| {
            py_diagnostics::<crate::products::PyBondFutureOptionDiagnostics>(py, &py_opt, &py_m)
        })
        .expect("diagnoses");
        let core_dg = resolved(&core_opt, &core_m, |v| {
            core_opt.npv_with_diagnostics(v).expect("diagnoses").1
        });
        assert_eq!(
            py_dg.european(),
            core_dg.european,
            "{premium_style} {exercise}"
        );
        assert_eq!(py_dg.early_exercise(), core_dg.early_exercise);
        assert_eq!(py_dg.critical_price(), core_dg.critical_price);
        assert_eq!(py_dg.vol(), core_dg.vol);
        assert_eq!(py_dg.discount(), core_dg.discount);
    }
}

/// The repo crosses whole: built and read through Python, it values, quotes
/// its par rate and reads its margin exactly as the core trade on the core
/// market — and the spread chain pinned through Python is the core's chain.
#[test]
fn a_repo_crosses_identically() {
    use helixrs::{CouponTreatment, Repo, RepoRate, RepoSide, RepoTerms};
    let val = d(2026, 7, 1);
    let dates = [
        val + jiff::Span::new().days(730),
        val + jiff::Span::new().days(4380),
    ];
    let isin = "US0000000003";
    let bond = PyFixedRateBond::new(
        "USD",
        d(2025, 5, 15),
        d(2033, 8, 15),
        0.04,
        fq("SemiAnnual"),
        dc("ACT/ACT.ICMA"),
        100.0,
    )
    .expect("well formed");
    let core_bond = bond.inner.clone();
    let gc = [(d(2026, 8, 1), 0.0003), (d(2026, 10, 1), 0.0005)];
    let special = [(d(2026, 8, 1), -0.0220), (d(2026, 10, 1), -0.0150)];
    let m = gil(|py| {
        let base = PyMarket::new(Some(val))
            .with_discount("USD", &py_flat(val, 0.042, &dates), None)
            .expect("a currency");
        let gc_curve = pyo3::Bound::new(
            py,
            crate::stores::PyRepoSpreadCurve::new(val, gc.to_vec(), dc("ACT/360"))?,
        )?;
        let special_curve = pyo3::Bound::new(
            py,
            crate::stores::PyRepoSpreadCurve::new(val, special.to_vec(), dc("ACT/360"))?,
        )?;
        base.with_repo_spread("USD", gc_curve.as_any(), "discount(USD)")?
            .with_repo_spread(isin, special_curve.as_any(), "repo(USD)")
    })
    .expect("pins");
    let spread = |p: &[(Date, f64)]| {
        Arc::new(helixrs::Curve::RepoSpread(
            helixrs::curves::spread::RepoSpread::new(val, p, DayCountFraction::Act360)
                .expect("spread"),
        ))
    };
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.042, &dates)),
        )
        .with_repo_spread(
            "USD",
            spread(&gc),
            helixrs::CurveId::Discount(CollateralSpec::Currency(usd())),
        )
        .with_repo_spread(
            isin,
            spread(&special),
            helixrs::CurveId::Repo("USD".to_owned()),
        );
    assert!(
        m.inner == c,
        "the chain pinned through Python is the core's"
    );

    let py_repo = gil(|py| {
        let end = crate::to_python(py, d(2026, 9, 30))
            .expect("convert test input")
            .into_bound(py);
        template_by_code("USD-GC-REPO")?.repo(
            d(2026, 7, 2),
            &end,
            crate::vocab::Named::parsed("reverse"),
            &bond,
            99.5,
            Some(0.02),
            None,
            Some(10_000_000.0),
            None,
            Some(1.02),
            None,
            crate::vocab::Named::parsed("buy_sell_back"),
            None,
            Some(isin),
            None,
            None,
            None,
            None,
            None,
            false,
        )
    })
    .expect("drafts");
    let terms = RepoTerms {
        side: RepoSide::ReverseRepo,
        currency: usd(),
        start: d(2026, 7, 2),
        end: d(2026, 9, 30),
        rate: RepoRate::Fixed(0.02),
        day_count: DayCountFraction::Act360,
        margin_ratio: 1.02,
        margin_basis: helixrs::PriceBasis::Dirty,
    };
    let core_repo = Repo::new(
        terms,
        core_bond,
        helixrs::RepoAmount::Nominal(10_000_000.0),
        99.5,
    )
    .expect("built")
    .with_coupons(CouponTreatment::BuySellBack)
    .financed_on_security(isin, None);
    assert_eq!(py_npv(&py_repo, &m), core_npv(&core_repo, &c));
    assert_eq!(
        gil(|py| py_repo.par_rate(py, &m)).expect("par"),
        core_par(&core_repo, &c)
    );
    let core_margin = core_repo.margin(&c).expect("margin");
    let py_margin = py_on(|py| crate::products::repo_margin(py, &py_repo, &m, None));
    assert_eq!(py_margin.exposure, core_margin.exposure);
    assert_eq!(py_margin.collateral_value, core_margin.collateral_value);
    assert_eq!(py_margin.required, core_margin.required);
    assert_eq!(py_margin.excess, core_margin.excess);
    assert_eq!(py_margin.haircut, core_margin.haircut);
    assert_eq!(
        py_on(|py| crate::products::package_value(py, &py_repo, &m)),
        core_repo.package_value(&c).expect("package")
    );
    assert_eq!(
        py_on(|py| crate::products::package_par_rate(py, &py_repo, &m)),
        core_repo.package_par_rate(&c).expect("package rate")
    );
}

// --- every bookable product is compared --------------------------------------

thread_local! {
    /// The products the binding built on this thread, by core product name.
    static BUILT: std::cell::RefCell<std::collections::BTreeSet<&'static str>> =
        const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
}

/// Called by `products::wrap` under test: one product the binding built.
pub(crate) fn built(product: &'static str) {
    BUILT.with(|b| b.borrow_mut().insert(product));
}

#[test]
fn mortgage_projections_match_the_core() {
    use helixrs::instruments::mortgage::{MortgagePool, MortgageTerms, Prepayment};
    let m = PyMarket::new(Some(trade()))
        .with_discount("USD", &py_flat(trade(), 0.03, &credit_dates()), None)
        .unwrap();
    let c = CoreMarket::new(trade()).with_discount(
        CollateralSpec::Currency(usd()),
        Arc::new(core_flat(trade(), 0.03, &credit_dates())),
    );
    let t = MortgageTerms {
        currency: usd(),
        start: trade(),
        original_months: 60,
        remaining_months: 48,
        original_balance: 300_000.0,
        factor: 0.84,
        wac: 0.047,
        pass_through: 0.04,
        delay_days: 8,
    };
    let p = MortgagePool::new(t, Prepayment::Psa(115.0)).unwrap();
    let py = crate::products::mortgage_pool(
        "USD",
        trade(),
        60,
        48,
        300_000.0,
        0.047,
        0.04,
        0.84,
        8,
        None,
        Some(115.0),
        crate::vocab::Named::parsed("Monthly"),
        None,
        None,
        crate::vocab::Named::parsed("NONE"),
        false,
    )
    .unwrap();
    assert_eq!(py_npv(&py, &m), core_npv(&p, &c));
    assert_eq!(
        crate::products::mortgage_wal(&py, trade()).unwrap(),
        p.mortgage_wal(trade()).unwrap()
    );
    let price = crate::products::mortgage_price(&py, trade(), 0.036).unwrap();
    assert_eq!(price, p.mortgage_price(trade(), 0.036).unwrap());
    assert_eq!(
        crate::products::mortgage_yield(&py, trade(), price).unwrap(),
        p.mortgage_yield(trade(), price).unwrap()
    );
    let faster = crate::products::mortgage_scenario(&py, Some(0.25), None).unwrap();
    assert_eq!(
        py_npv(&faster, &m),
        core_npv(&p.mortgage_scenario(Prepayment::Cpr(0.25)).unwrap(), &c)
    );
}

/// Every family above. A new family goes here too, or the products it
/// compares read as uncompared.
const FAMILIES: &[fn()] = &[
    mortgage_projections_match_the_core,
    credit_products_match_the_core,
    calibration_matches_the_core_pillar_for_pillar,
    rates_products_match_the_core,
    the_template_swap_matches_the_index_swap,
    fx_products_match_the_core,
    bond_products_match_the_core,
    the_zero_coupon_bond_matches_the_core,
    inflation_swaps_match_the_core,
    financing_products_match_the_core,
    store_accessors_are_the_passive_instantiation,
    an_instrument_and_a_one_trade_book_agree,
    market_data_needs_reports_the_whole_declaration,
    the_cross_currency_swap_matches_the_core,
    fx_bond_and_credit_analytics_match_the_core,
    pnl_attribution_and_scenarios_match_the_core,
    lenses_and_reports_match_the_core,
    fx_option_analytics_match_the_core,
    the_hull_white_fit_matches_the_core,
    scenarios_match_the_core,
    the_option_families_match_the_core,
    the_bond_derivative_analytics_match_the_core,
    the_interpolation_schemes_match_the_core,
    the_calibration_scheme_matches_the_core,
    the_mixed_interpolation_matches_the_core,
    the_bond_future_option_matches_the_core,
    a_repo_crosses_identically,
    notes_and_packages::notes_and_packages_match_the_core,
    equity::equity_products_match_the_core,
    credit_options_and_money_markets::credit_options_and_money_markets_match_the_core,
    repos_and_futures::repos_and_futures_match_the_core,
    rates_options::rates_options_match_the_core,
    inflation_options_and_cash::inflation_options_and_cash_match_the_core,
];

/// The products the families build through the binding, each family run on
/// this thread so what it builds is recorded here and nowhere else.
fn compared_products() -> std::collections::BTreeSet<&'static str> {
    BUILT.with(|b| b.borrow_mut().clear());
    for family in FAMILIES {
        family();
    }
    BUILT.with(|b| b.borrow().clone())
}

/// Every bookable product is built through the binding by some family above,
/// and so compared with the core. A product added to the core arrives with its
/// family, or this fails naming it.
#[test]
fn every_bookable_product_is_compared_with_the_core() {
    let compared = compared_products();
    let uncompared: Vec<&str> = AnyInstrument::PRODUCT_NAMES
        .iter()
        .copied()
        .filter(|p| !compared.contains(p))
        .collect();
    assert!(
        uncompared.is_empty(),
        "no family here builds these bookable products through the binding and \
         compares them with the core; add one: {uncompared:?}"
    );
}

/// `Scenario.parallel` builds the core's parallel scenario: one leg, the rate
/// axis moved by the shift.
#[test]
fn scenario_parallel_matches_the_core() {
    use crate::PyScenario;
    use helixrs::{RiskAxis, Scenario};

    let py = PyScenario::parallel("up", 1e-4);
    assert_eq!(py.inner, Scenario::parallel("up", 1e-4));
    assert_eq!(py.inner, Scenario::new("up").shift(RiskAxis::Rate, 1e-4));
}
