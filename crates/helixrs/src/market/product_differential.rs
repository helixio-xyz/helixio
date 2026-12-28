//! The product-level differential harness: every sensitivity a booked product
//! reports, against a central difference of a bumped market input.
//!
//! The curve-level harness one layer down checks that a curve's adjoints are
//! right. This checks something it cannot: that the *risk pass* attributes them
//! to the right places. A curve can differentiate perfectly while the market lift
//! labels the answer with the wrong pillar, drops an axis, or resolves the
//! product against a curve it did not mean — and every one of those leaves the
//! valuation itself correct, so nothing but a differential check finds them.
//!
//! Three properties, and the second and third are what make the first honest.
//!
//! 1. **Every input is checked.** For each product family, every lifted market
//!    input is bumped and repriced, and the resulting central difference is
//!    compared against what the risk pass reported for it.
//!
//! 2. **The sweep iterates inputs, not frame rows.** A harness that walked the
//!    reported ladder could only ever check rows the ladder already had; a
//!    pillar the frame silently dropped would never be looked at. This one walks
//!    the *market's* inputs and treats a missing row as the zero it claims to
//!    be — so a dropped pillar fails against a reprice that moves.
//!    [`a_dropped_row_fails_the_sweep`] is the mutation test for that: it removes
//!    a row and shows the comparison catches it.
//!
//! 3. **Each family must move an axis it is supposed to move.** Totals tying out
//!    is not enough — a swap whose projection axis was silently zeroed still ties
//!    out against a discount-only bump if the two curves happen to agree. Each
//!    family declares the axes it must be non-trivially exposed to, and the sweep
//!    asserts them.
//!
//! The matrix asserts its own cell count, so a sweep that stops iterating fails
//! rather than passing vacuously.

use std::sync::Arc;

use crate::qad::{Adjoint, FirstOrderForward, SecondOrderForward, Tape};
use jiff::civil::Date;

use super::context::{CollateralSpec, hull_white_mean_reversion_label, hull_white_sigma_label};
use super::risk::{AxisSet, CurveId, MarketInputId, RiskAxis, RiskVector, axis_of};
use super::store::{MarketContext, risk_with};
use crate::cashflows::coupons::Direction;
use crate::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg, overnight_leg};
use crate::curves::discount::PiecewiseDiscount;
use crate::curves::family::Curve;
use crate::curves::inflation::{Inflation, LevelInterpolation, PiecewiseInflation};
use crate::curves::survival::{IsdaSurvival, Survival};
use crate::instruments::AnyInstrument;
use crate::instruments::asset_swap::AssetSwap;
use crate::instruments::bond_derivatives::{
    BondFuturePosition, BondOption, BondStrike, Deliverable,
};
use crate::instruments::bonds::zero_coupon::ZeroCouponBond;
use crate::instruments::bonds::{
    CallKind, CallPrice, Callability, CallableBond, FixedRateBond, FloatingRateNote,
    InflationLinkedBond,
};
use crate::instruments::cap_floor::{CapFloorKind, InterestRateCapFloor};
use crate::instruments::credit::{
    CdoTranche, CreditDefaultSwap, CreditLinkedNote, IndexCreditDefaultSwap, NthToDefaultSwap,
};
use crate::instruments::curve_pin::{CurvePin, CurveReading};
use crate::instruments::financing::{BondForward, BondTotalReturnSwap, EquityTotalReturnSwap};
use crate::instruments::fx::{FxForward, FxOption, FxSwap, Strike};
use crate::instruments::money_market::{MoneyMarket, MoneyMarketDirection, MoneyMarketKind};
use crate::instruments::pik::PaymentInKindBond;
use crate::instruments::rates::{
    CrossCurrencyLeg, CrossCurrencySwap, ForwardRateAgreement, OvernightIndexedSwap, RateFuture,
    TenorBasisSwap, VanillaSwap, YoyInflationSwap, ZeroCouponInflationSwap, ZeroCouponSwap,
};
use crate::instruments::swaptions::{BermudanSwaption, EuropeanSwaption, SwaptionUnderlying};
use crate::marketdata::base_correlation::BaseCorrelation;
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::{CurrencyPair, FxRates};
use crate::marketdata::fx_vol::{DeltaConvention, FxVolSmile, FxVolSurface};
use crate::marketdata::rate_vol::{RateVolSurface, VolConvention};
use crate::models::analytic::OptionKind;
use crate::statics::calendars::center;
use crate::statics::conventions::AccrualCompounding;
use crate::statics::conventions::{Frequency, Side};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::indices::{AnyIndex, registry as index_registry};
use crate::statics::money::Currency;
use crate::statics::schedules::Schedule;
use crate::statics::templates::{AnyTemplate, registry};
use crate::statics::time::period::{Period, PeriodUnit};

/// The market's key for a credit named in a test: a spelling that already
/// is an identity is kept; a bare entity is the standard North American
/// contract's tier and clause in USD; a bare index is its first version.
pub(crate) fn cid(name: &str) -> crate::statics::credit_identity::CreditCurveId {
    if let Ok(id) = name.parse::<crate::statics::credit_identity::CreditCurveId>() {
        return id;
    }
    let spelled = if name.contains('.') {
        format!("{name}v1")
    } else {
        format!("{name}/SeniorUnSec/XR14/USD")
    };
    spelled.parse().expect("a credit identity")
}

pub(crate) const IDX: &str = "USD-SOFR";
pub(crate) const ENTITY: &str = "ACME";
const NOTIONAL: f64 = 10_000_000.0;
/// The repo tier a financing family carries, and an input every other family
/// must be genuinely zero on.
pub(crate) const REPO_KEY: &str = "UST";
/// The security-spread key, likewise.
pub(crate) const ISSUER: &str = "ACMECORP";
/// The price index the inflation term structure is pinned under.
pub(crate) const PRICE_INDEX: &str = "USD-CPI";
/// The credit index the base correlation is pinned under.
pub(crate) const CREDIT_INDEX: &str = "CDX.NA.IG.45v2";
/// The other basket names the nth-to-default family needs.
pub(crate) const BETA: &str = "BETACO";
pub(crate) const GAMMA: &str = "GAMMACO";
/// The term indices the zero-coupon and tenor-basis templates project off.
pub(crate) const EUR3M: &str = "EUR-EURIBOR-3M";
pub(crate) const EUR6M: &str = "EUR-EURIBOR-6M";

/// The bump, in the parameter's own units. The stored parameters are log
/// discount factors, segment hazards, published rates and a spot — all `O(1)` or
/// smaller — so one absolute step serves them all.
///
/// Sized against the *noise*, not against the truncation. A central difference
/// of a book worth `V` carries a cancellation error of about `eps*V/h`, and
/// these books are worth millions: at `1e-7` that floor is `2e-4`, which swamps
/// the smallest sensitivities the sweep checks — a long-end discount pillar a
/// CDS barely touches reports around `-2`. At `1e-5` the noise falls to `2e-6`
/// while the truncation term, cubic in the parameter over `h^2/6`, is still
/// around `1e-11` relative on exponentials of `O(0.1)` parameters. Two orders
/// of headroom either way.
const H: f64 = 1e-5;

fn d(y: i32, m: u32, day: u32) -> Date {
    crate::dates::from_ymd(y, m, day).expect("valid date")
}
fn r() -> Date {
    d(2026, 1, 1)
}
fn usd() -> Currency {
    "USD".parse().expect("a currency")
}
fn eur() -> Currency {
    "EUR".parse().expect("a currency")
}

fn piecewise(shape: &[(Date, f64)]) -> Curve {
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(r(), shape).expect("well formed"))
}
fn discount_shape() -> Vec<(Date, f64)> {
    vec![
        (d(2027, 1, 1), 0.9700),
        (d(2029, 1, 1), 0.9000),
        (d(2031, 1, 1), 0.8400),
        (d(2036, 1, 1), 0.7000),
    ]
}
fn projection_shape() -> Vec<(Date, f64)> {
    vec![
        (d(2027, 1, 1), 0.9660),
        (d(2029, 1, 1), 0.8930),
        (d(2031, 1, 1), 0.8310),
        (d(2036, 1, 1), 0.6890),
    ]
}
fn survival() -> Survival {
    Survival::Isda(
        IsdaSurvival::new(
            r(),
            &[
                (d(2029, 1, 1), 0.0120),
                (d(2031, 1, 1), 0.0160),
                (d(2036, 1, 1), 0.0190),
            ],
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    )
}

/// A survival curve at a flat hazard, for the basket names the correlation
/// families need beside [`ENTITY`].
fn survival_at(hazard: f64) -> Survival {
    Survival::Isda(
        IsdaSurvival::new(
            r(),
            &[
                (d(2029, 1, 1), hazard),
                (d(2031, 1, 1), hazard + 0.0040),
                (d(2036, 1, 1), hazard + 0.0070),
            ],
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    )
}

fn foreign_shape() -> Vec<(Date, f64)> {
    vec![
        (d(2027, 1, 1), 0.9820),
        (d(2029, 1, 1), 0.9410),
        (d(2031, 1, 1), 0.9020),
        (d(2036, 1, 1), 0.8100),
    ]
}
fn repo_shape() -> Vec<(Date, f64)> {
    vec![
        (d(2027, 1, 1), 0.9685),
        (d(2029, 1, 1), 0.8975),
        (d(2031, 1, 1), 0.8365),
        (d(2036, 1, 1), 0.6960),
    ]
}
fn eur6m_shape() -> Vec<(Date, f64)> {
    vec![
        (d(2027, 1, 1), 0.9805),
        (d(2029, 1, 1), 0.9380),
        (d(2031, 1, 1), 0.8975),
        (d(2036, 1, 1), 0.8030),
    ]
}
fn spread_shape() -> Vec<(Date, f64)> {
    vec![
        (d(2027, 1, 1), 0.9940),
        (d(2029, 1, 1), 0.9810),
        (d(2031, 1, 1), 0.9680),
        (d(2036, 1, 1), 0.9350),
    ]
}

/// The market every family is priced against.
///
/// Deliberately **more** than any one product needs — and, since the harness
/// covers the whole product set, more than *all* of them need between them: a
/// foreign discount curve, a repo curve, a security spread, an inflation term
/// structure, three vol surfaces and a published fixing that most of this book
/// never reads. A sweep over a market tailored to the product could not tell a
/// correctly-zero axis from an axis that was never lifted, which is the whole
/// of property 2.
///
/// Every family is therefore swept against every input here, including the ones
/// it has no business reading. A swap that reports a sensitivity to an FX vol
/// node fails, and that is the point.
///
/// **Base correlation is swept like every other input.** Each quoted point is
/// a lifted parameter, so a CDO tranche's correlation sensitivity is checked
/// against a central difference at every detachment, and every other family
/// against the zero it must report.
pub(crate) fn market() -> MarketContext {
    MarketContext::new(r())
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(piecewise(&discount_shape())),
        )
        .with_discount(
            CollateralSpec::Currency(eur()),
            Arc::new(piecewise(&foreign_shape())),
        )
        .with_projection(IDX, Arc::new(piecewise(&projection_shape())))
        .with_projection(EUR3M, Arc::new(piecewise(&foreign_shape())))
        .with_projection(EUR6M, Arc::new(piecewise(&eur6m_shape())))
        .with_repo_curve(REPO_KEY, Arc::new(piecewise(&repo_shape())))
        .with_security_spread(ISSUER, Arc::new(piecewise(&spread_shape())))
        .with_credit_curve(cid(ENTITY), Arc::new(survival()), Some(0.40))
        .with_credit_curve(cid(BETA), Arc::new(survival_at(0.0090)), Some(0.40))
        .with_credit_curve(cid(GAMMA), Arc::new(survival_at(0.0150)), Some(0.35))
        .with_credit_curve(
            CREDIT_INDEX.parse().unwrap(),
            Arc::new(survival_at(0.0120)),
            Some(0.40),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.08)]).expect("well formed"),
        )
        .with_inflation_curve(PRICE_INDEX, Arc::new(inflation()))
        .with_fx_vols(fx_vols())
        .with_swaption_vols(usd(), rate_vols())
        .with_swaption_vols(eur(), rate_vols())
        .with_bond_yield_vols("USD", rate_vols())
        .with_cap_vols(eur(), sabr_cap_vols())
        .with_yoy_vols(
            PRICE_INDEX,
            crate::marketdata::inflation_vol::YoyVolSurface::flat(
                0.0110,
                crate::marketdata::rate_vol::VolConvention::Normal,
            )
            .expect("well formed"),
        )
        .with_cpi_vols(
            PRICE_INDEX,
            crate::marketdata::inflation_vol::CpiVolSurface::flat(
                0.0150,
                crate::marketdata::rate_vol::VolConvention::Lognormal,
            )
            .expect("well formed"),
        )
        .with_base_correlation(CREDIT_INDEX.parse().unwrap(), Arc::new(base_correlation()))
        .with_credit_vols(
            cid(ENTITY),
            crate::marketdata::credit_vol::CreditVolSurface::new(&[(0.5, 0.45), (2.0, 0.55)])
                .expect("well formed"),
        )
        .with_fixings(
            // The price index's prints before the curve's first node: an
            // observation lagged past the node is history, read off the store.
            FixingStore::from_observations(&[
                ("EUR-ESTR", d(2025, 12, 31), 0.0225),
                (PRICE_INDEX, d(2025, 10, 1), 300.0),
                (PRICE_INDEX, d(2025, 11, 1), 300.0),
                (PRICE_INDEX, d(2025, 12, 1), 300.0),
            ])
            .expect("well formed"),
        )
        .with_future_option_vols(
            future_contract(),
            crate::marketdata::future_option_vol::FutureOptionVolSurface::new(
                r(),
                vec![d(2026, 2, 20), d(2026, 5, 22)],
                vec![108.0, 111.0, 114.0],
                &[vec![0.062, 0.058, 0.060], vec![0.066, 0.061, 0.063]],
                VolConvention::Lognormal,
            )
            .expect("well formed"),
        )
        .with_future_price(future_contract(), 111.25)
        .expect("a price")
        .with_equity_spot("SECOND", 108.)
        .expect("second spot")
        .with_equity_spot(EQUITY, 104.0)
        .expect("a spot")
        .with_equity_vols(
            EQUITY,
            crate::marketdata::future_option_vol::FutureOptionVolSurface::flat(
                r(),
                0.25,
                VolConvention::Lognormal,
            )
            .expect("well formed"),
        )
        .with_pinned_input("recovery:ACME", 0.40)
        // The lattice families price under Hull-White; without these the
        // callable, the swaptions and the bond option cannot resolve at all.
        // Both are watched scalars, so they lift as inputs and the sweep checks
        // every other family is genuinely zero on them.
        .with_pinned_input(hull_white_mean_reversion_label(usd()), 0.03)
        .with_pinned_input(hull_white_sigma_label(usd()), 0.0090)
        // The correlated repack gap reads the issuer's Gaussian intensity.
        .with_credit_intensity(&cid(ENTITY), usd(), 0.10, 0.0080, -0.35)
}

fn inflation() -> Inflation {
    let nodes: Vec<(Date, f64)> = (0..=10)
        .map(|i| (d(2026 + i, 1, 1), 300.0 * 1.025_f64.powi(i)))
        .collect();
    Inflation::Piecewise(
        PiecewiseInflation::new(
            r(),
            &nodes,
            LevelInterpolation::Linear,
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    )
}

fn rate_vols() -> RateVolSurface {
    RateVolSurface::new(
        vec![1.0, 2.0, 3.0, 5.0],
        vec![2.0, 5.0, 10.0],
        &[
            vec![0.0090, 0.0100, 0.0110],
            vec![0.0095, 0.0105, 0.0115],
            vec![0.0100, 0.0110, 0.0120],
            vec![0.0105, 0.0115, 0.0125],
        ],
        VolConvention::Normal,
    )
    .expect("well formed")
}

/// The cap registry holds a SABR smile — σ_ATM at the grid's own vols, a
/// skew and a vol of vol — so every family reading caplets is swept through
/// the SABR read: its σ_ATM, ρ and ν nodes, and the forward carried through
/// the vol into the curve rows.
fn sabr_cap_vols() -> crate::marketdata::sabr::SabrVolSurface {
    let atm: Vec<Vec<f64>> = (0..4)
        .map(|e| rate_vols().parameters()[e * 3..e * 3 + 3].to_vec())
        .collect();
    crate::marketdata::sabr::SabrVolSurface::new(crate::SabrVolSurfaceTerms {
        expiries: vec![1.0, 2.0, 3.0, 5.0],
        tenors: vec![2.0, 5.0, 10.0],
        formula: crate::models::sabr::SabrFormula::HaganNormal,
        beta: 0.5,
        shift: 0.01,
        atm_vols: &atm,
        rhos: &vec![vec![-0.2, -0.15, -0.1]; 4],
        nus: &vec![vec![0.40, 0.35, 0.30]; 4],
    })
    .expect("well formed")
}

fn fx_vols() -> FxVolSurface {
    FxVolSurface::new(
        CurrencyPair::new(eur(), usd()),
        DeltaConvention::Fwd,
        r(),
        vec![
            (
                d(2027, 1, 1),
                FxVolSmile::from_quotes(0.10, 0.02, 0.004).expect("well formed"),
            ),
            (
                d(2029, 1, 1),
                FxVolSmile::from_quotes(0.11, 0.02, 0.004).expect("well formed"),
            ),
        ],
    )
    .expect("well formed")
}

fn base_correlation() -> BaseCorrelation {
    BaseCorrelation::new(&[(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)]).expect("well formed")
}

fn annual(years: i32) -> Schedule {
    Schedule::builder(
        r(),
        d(2026 + years, 1, 1),
        Period::new(1, PeriodUnit::Year),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule")
}
fn terms(direction: Direction) -> LegTerms {
    LegTerms {
        notional: NOTIONAL,
        day_count: DayCountFraction::Act360,
        currency: usd(),
        direction,
        payment: PaymentRule::none(),
    }
}

/// The product families under test, each with the axes it must be exposed to.
///
/// The axis list is the whole of property 3. A family listed here with an axis
/// it does not actually move fails, which is what stops an axis being quietly
/// zeroed while the totals still reconcile.
///
/// Grouped only so no one function carries the whole list; the sweep sees one
/// flat list, and [`every_bookable_product_has_a_family`] holds it to the closed
/// product set.
pub(crate) fn families() -> Vec<(&'static str, AnyInstrument, Vec<RiskAxis>)> {
    let mut all = core_families();
    all.extend(linear_families());
    all.extend(fx_families());
    all.extend(credit_families());
    all.extend(bond_families());
    all.extend(inflation_families());
    all.extend(option_families());
    all.extend(composed_families());
    all
}

/// Products composed of others or of fixed amounts: the straddle, the loan
/// and the fee.
fn composed_families() -> Vec<(&'static str, AnyInstrument, Vec<RiskAxis>)> {
    vec![
        // A straddle on the fixture's FX option: the pair's spot, both
        // curves and its vol surface, as the option alone.
        (
            "Straddle",
            AnyInstrument::Straddle(Box::new(
                crate::instruments::straddle::Straddle::new(
                    AnyInstrument::FxOption(fx_option()),
                    AnyInstrument::FxOption(FxOption {
                        kind: OptionKind::Put,
                        ..fx_option()
                    }),
                )
                .expect("one strategy"),
            )),
            vec![RiskAxis::Rate, RiskAxis::Fx, RiskAxis::FxVol],
        ),
        // A fixed-rate loan valued on its borrower's credit: drawdown, interest
        // and repayment, all fixed.
        (
            "CreditLinkedMoneyMarket",
            AnyInstrument::CreditLinkedMoneyMarket(Box::new(
                loan(MoneyMarketDirection::Lend)
                    .credit_linked(cid(ENTITY))
                    .expect("a trade on the discount curve"),
            )),
            vec![RiskAxis::Rate, RiskAxis::Credit],
        ),
        // A loan the borrower may prepay at par, on the Hull-White lattice:
        // rate only, for the Bermudan's reason — its sigma risk lands on a
        // watched scalar no axis maps.
        (
            "CallableMoneyMarket",
            AnyInstrument::CallableMoneyMarket(Box::new(
                crate::instruments::money_market::CallableMoneyMarket::new(
                    loan(MoneyMarketDirection::Lend),
                    vec![crate::instruments::bonds::Callability::call(
                        annual(3).dates[2],
                        100.0,
                    )],
                )
                .expect("a fixed loan"),
            )),
            vec![RiskAxis::Rate],
        ),
        // One amount, discounted: the discount curve alone.
        (
            "Fee",
            AnyInstrument::Fee(Box::new(crate::instruments::fee::Fee::new(
                usd(),
                d(2027, 3, 15),
                -250_000.0,
            ))),
            vec![RiskAxis::Rate],
        ),
    ]
}

/// The core family: the vanilla and overnight swaps and the single-name CDS,
/// plain and configured.
fn core_families() -> Vec<(&'static str, AnyInstrument, Vec<RiskAxis>)> {
    let sched = annual(5);
    let vanilla = VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), 0.0300),
        ibor_leg(&sched, &terms(Direction::Pay), IDX, 1.0, 0.0),
        usd(),
        IDX,
        CollateralSpec::Currency(usd()),
    );
    // Use daily compounding to exercise both realised and projected rates.
    let ois = OvernightIndexedSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), 0.0300),
        overnight_leg(
            &sched,
            &terms(Direction::Pay),
            IDX,
            1.0,
            0.0,
            center("USNY").as_ref(),
            DayCountFraction::Act360,
            AccrualCompounding::Compounded,
        ),
        usd(),
        IDX,
        CollateralSpec::Currency(usd()),
    );
    let cds = cds_on(ENTITY, 0.0100);
    vec![
        (
            "VanillaSwap",
            AnyInstrument::Vanilla(vanilla),
            vec![RiskAxis::Rate],
        ),
        (
            "OvernightIndexedSwap",
            AnyInstrument::Ois(ois),
            vec![RiskAxis::Rate],
        ),
        (
            "ConfiguredCds",
            cds.clone()
                .with_cds_config(crate::IsdaCdsConfig::no_bias_flat()),
            vec![RiskAxis::Rate, RiskAxis::Credit],
        ),
        (
            "CreditDefaultSwap",
            AnyInstrument::Cds(cds),
            vec![RiskAxis::Rate, RiskAxis::Credit],
        ),
    ]
}

/// The linear rates family, with a float-float swaption, a convertible bond,
/// a catastrophe bond and a curve pin beside it.
fn linear_families() -> Vec<(&'static str, AnyInstrument, Vec<RiskAxis>)> {
    vec![
        (
            "ForwardRateAgreement",
            AnyInstrument::Fra(fra()),
            vec![RiskAxis::Rate],
        ),
        (
            "MoneyMarket",
            AnyInstrument::MoneyMarket(Box::new(deposit())),
            vec![RiskAxis::Rate],
        ),
        (
            "ZeroCouponBond",
            AnyInstrument::ZeroCouponBond(Box::new(zero_coupon_bond())),
            vec![RiskAxis::Rate],
        ),
        (
            "RateFuture",
            AnyInstrument::RateFuture(rate_future()),
            vec![RiskAxis::Rate],
        ),
        (
            "ZeroCouponSwap",
            AnyInstrument::Zcs(Box::new(zcs())),
            vec![RiskAxis::Rate],
        ),
        (
            "FloatFloatSwaption",
            AnyInstrument::FloatFloatSwaption(Box::new(
                crate::FloatFloatSwaption::new(tenor_basis(), d(2026, 1, 5), 0.03, true).unwrap(),
            )),
            vec![RiskAxis::Rate],
        ),
        (
            "LatticeConvertible",
            AnyInstrument::LatticeConvertible(Box::new(
                crate::ConvertibleBond::new(bullet(0.04), EQUITY, 1.1)
                    .unwrap()
                    .lattice(d(2026, 1, 1), 0.012, 0.01, 32, vec![])
                    .unwrap(),
            )),
            vec![RiskAxis::Rate, RiskAxis::Equity, RiskAxis::EquityVol],
        ),
        (
            "ConvertibleBond",
            AnyInstrument::ConvertibleBond(Box::new(
                crate::ConvertibleBond::new(bullet(0.04), EQUITY, 1.0).unwrap(),
            )),
            vec![RiskAxis::Rate, RiskAxis::Equity, RiskAxis::EquityVol],
        ),
        (
            "CatastropheBond",
            AnyInstrument::CatastropheBond(Box::new(
                crate::CatastropheBond::new(bullet(0.04), 0.03, 0.8).unwrap(),
            )),
            vec![RiskAxis::Rate],
        ),
        (
            "TenorBasisSwap",
            AnyInstrument::TenorBasis(Box::new(tenor_basis())),
            vec![RiskAxis::Rate],
        ),
        (
            "CrossCurrencySwap",
            AnyInstrument::CrossCurrency(Box::new(cross_currency())),
            vec![RiskAxis::Rate, RiskAxis::Fx],
        ),
        // A curve's own reading, asked as a zero rate so its value is not the
        // discount factor a pinned node hands over unchanged.
        (
            "CurvePin",
            AnyInstrument::CurvePin(CurvePin::new(usd(), d(2029, 7, 1), CurveReading::ZeroRate)),
            vec![RiskAxis::Rate],
        ),
    ]
}

/// The inflation family: the swaps and the caps and floors quoted on a price
/// index.
///
/// Each carries `Rate` as well as `Inflation` — the index ratio is undiscounted
/// until the payment, so a rate move reaches the value through the discount
/// factor even though nothing about the index moved. A family declaring only
/// `Inflation` would pass its own sweep and hide that.
fn inflation_families() -> Vec<(&'static str, AnyInstrument, Vec<RiskAxis>)> {
    vec![
        (
            "ZeroCouponInflationSwap",
            AnyInstrument::ZeroCouponInflationSwap(Box::new(zero_coupon_inflation_swap())),
            vec![RiskAxis::Rate, RiskAxis::Inflation],
        ),
        (
            "YoyInflationSwap",
            AnyInstrument::YoyInflationSwap(Box::new(yoy_inflation_swap())),
            vec![RiskAxis::Rate, RiskAxis::Inflation],
        ),
        // Its optionlets read the index's YoY vol surface, so its vega lands
        // on the inflation_vol axis.
        (
            "YoyInflationCapFloor",
            AnyInstrument::YoyInflationCapFloor(Box::new(
                crate::instruments::yoy_cap_floor::YoyInflationCapFloor::new(
                    crate::YoyInflationCapFloorTerms {
                        currency: usd(),
                        index: PRICE_INDEX.into(),
                        base_date: d(2026, 1, 1),
                        maturity: d(2031, 1, 1),
                        notional: NOTIONAL,
                        strike: 0.0250,
                        kind: CapFloorKind::Cap,
                        lag_months: 3,
                    },
                )
                .expect("well formed"),
            )),
            vec![RiskAxis::Rate, RiskAxis::Inflation, RiskAxis::InflationVol],
        ),
        // One option on the index ratio off the index's CPI vol surface: its
        // vega lands on the inflation_vol axis too.
        (
            "ZeroCouponInflationCapFloor",
            AnyInstrument::ZeroCouponInflationCapFloor(Box::new(
                crate::instruments::cpi_cap_floor::ZeroCouponInflationCapFloor::new(
                    crate::ZeroCouponInflationCapFloorTerms {
                        currency: usd(),
                        index: PRICE_INDEX.into(),
                        base_date: d(2026, 1, 1),
                        maturity: d(2031, 1, 1),
                        notional: NOTIONAL,
                        strike: 0.0250,
                        kind: CapFloorKind::Floor,
                        lag_months: 3,
                    },
                )
                .expect("well formed"),
            )),
            vec![RiskAxis::Rate, RiskAxis::Inflation, RiskAxis::InflationVol],
        ),
    ]
}

/// The FX family.
fn fx_families() -> Vec<(&'static str, AnyInstrument, Vec<RiskAxis>)> {
    vec![
        (
            "FxForward",
            AnyInstrument::FxForward(fx_forward()),
            vec![RiskAxis::Rate, RiskAxis::Fx],
        ),
        (
            "FxSwap",
            AnyInstrument::FxSwap(fx_swap()),
            vec![RiskAxis::Rate, RiskAxis::Fx],
        ),
        (
            "FxExotic",
            AnyInstrument::FxExotic(Box::new(
                crate::FxExotic::new(
                    eur(),
                    usd(),
                    NOTIONAL,
                    OptionKind::Call,
                    d(2027, 1, 1),
                    1.10,
                    crate::FxPayoff::GeometricAsian,
                )
                .unwrap(),
            )),
            vec![RiskAxis::Rate, RiskAxis::Fx, RiskAxis::FxVol],
        ),
        (
            "FxOption",
            AnyInstrument::FxOption(fx_option()),
            vec![RiskAxis::Rate, RiskAxis::Fx, RiskAxis::FxVol],
        ),
    ]
}

/// The credit family beyond the single-name CDS: index, linked, tranche,
/// basket, option and repack products.
fn credit_families() -> Vec<(&'static str, AnyInstrument, Vec<RiskAxis>)> {
    vec![
        (
            "IndexCreditDefaultSwap",
            AnyInstrument::IndexCds(Box::new(index_cds())),
            vec![RiskAxis::Rate, RiskAxis::Credit],
        ),
        (
            "CreditLinkedNote",
            AnyInstrument::CreditLinkedNote(Box::new(credit_linked_note())),
            vec![RiskAxis::Rate, RiskAxis::Credit],
        ),
        (
            "CreditLinkedSwap",
            AnyInstrument::CreditLinkedSwap(Box::new(credit_linked_swap())),
            vec![RiskAxis::Rate, RiskAxis::Credit, RiskAxis::Recovery],
        ),
        (
            "CdoTranche",
            AnyInstrument::CdoTranche(Box::new(cdo_tranche())),
            vec![RiskAxis::Rate, RiskAxis::Credit],
        ),
        (
            "NthToDefaultSwap",
            AnyInstrument::NthToDefault(Box::new(nth_to_default())),
            vec![RiskAxis::Rate, RiskAxis::Credit],
        ),
        (
            "CreditDefaultSwapOption",
            AnyInstrument::CdsOption(Box::new(cds_option())),
            vec![RiskAxis::Rate, RiskAxis::Credit, RiskAxis::CreditVol],
        ),
        (
            "RepackNote",
            AnyInstrument::RepackNote(Box::new(repack_note())),
            vec![RiskAxis::Rate, RiskAxis::Credit],
        ),
    ]
}

/// An asset swap on a deep-premium bond repacked on [`ENTITY`], bank side,
/// its gap priced under the correlated engine so every input — the
/// intensity's three labels included — is swept. The premium is what puts
/// the claim over par plus the 40% recovery, so the gap, and its credit
/// risk, are not zero.
fn repack_note() -> crate::instruments::repack::RepackNote {
    let bond = bullet(0.18);
    let start = bond.issue();
    let swap = AssetSwap::new(
        CallableBond::new(bond, Vec::new()),
        start,
        IDX,
        Period::new(6, PeriodUnit::Month),
        NOTIONAL,
        158.0,
        0.0020,
    )
    .expect("well formed");
    crate::instruments::repack::RepackNote::new(swap, cid(ENTITY), NOTIONAL)
        .expect("well formed")
        .with_engine(crate::instruments::repack::RepackEngine::Correlated)
}

/// A two-bond deliverable basket. One row names the fixture's repo curve and
/// one names a key the market does not hold, so the sweep exercises both the
/// resolved basket entry and the discount fall back.
fn future_position() -> BondFuturePosition {
    BondFuturePosition::from_deliverables(
        d(2027, 3, 31),
        vec![
            Deliverable {
                key: "US0000000007".to_owned(),
                bond: bullet(0.0425),
                conversion_factor: 0.8512,
                repo_group: Some(REPO_KEY.to_owned()),
            },
            Deliverable {
                key: "US0000000008".to_owned(),
                bond: bullet(0.0375),
                conversion_factor: 0.8104,
                repo_group: None,
            },
        ],
        100.0,
        100_000.0,
        98.75,
    )
}

/// The bond-shaped family, with the financing and equity products beside it.
#[allow(clippy::too_many_lines)]
fn bond_families() -> Vec<(&'static str, AnyInstrument, Vec<RiskAxis>)> {
    vec![
        (
            "BondFuturePosition",
            AnyInstrument::BondFuturePosition(Box::new(future_position())),
            vec![RiskAxis::Rate, RiskAxis::Repo],
        ),
        (
            "CallableBond",
            AnyInstrument::Callable(Box::new(callable())),
            vec![RiskAxis::Rate, RiskAxis::SecuritySpread],
        ),
        (
            "FloatingRateNote",
            AnyInstrument::FloatingRateNote(Box::new(frn())),
            vec![RiskAxis::Rate],
        ),
        (
            "InflationLinkedBond",
            AnyInstrument::InflationLinkedBond(Box::new(linker())),
            vec![RiskAxis::Rate, RiskAxis::Inflation],
        ),
        (
            "PaymentInKindBond",
            AnyInstrument::PaymentInKindBond(Box::new(pik())),
            vec![RiskAxis::Rate],
        ),
        (
            "AssetSwap",
            AnyInstrument::AssetSwap(Box::new(asset_swap())),
            vec![RiskAxis::Rate],
        ),
        (
            "CrossCurrencyAssetSwap",
            AnyInstrument::CrossCurrencyAssetSwap(Box::new(cross_currency_asset_swap())),
            vec![RiskAxis::Rate, RiskAxis::Fx],
        ),
        (
            "MortgagePool",
            AnyInstrument::MortgagePool(Box::new({
                use crate::instruments::mortgage::{MortgagePool, MortgageTerms, Prepayment};
                MortgagePool::new(
                    MortgageTerms {
                        currency: eur(),
                        start: d(2026, 1, 1),
                        original_months: 60,
                        remaining_months: 36,
                        original_balance: NOTIONAL,
                        factor: 0.6,
                        wac: 0.05,
                        pass_through: 0.045,
                        delay_days: 14,
                    },
                    Prepayment::Psa(125.0),
                )
                .unwrap()
            })),
            vec![RiskAxis::Rate],
        ),
        (
            "StructuredNote",
            AnyInstrument::StructuredNote(Box::new(structured_note())),
            vec![RiskAxis::Rate, RiskAxis::SecuritySpread, RiskAxis::Credit],
        ),
        (
            "BondForward",
            AnyInstrument::BondForward(Box::new(bond_forward())),
            vec![RiskAxis::Rate, RiskAxis::Repo],
        ),
        (
            "BondTotalReturnSwap",
            AnyInstrument::BondTotalReturnSwap(Box::new(bond_trs())),
            vec![RiskAxis::Rate, RiskAxis::Repo],
        ),
        // The accrual value: the shares at spot and the funding accrued,
        // undiscounted, so the spot is its only input.
        (
            "EquityTotalReturnSwap",
            AnyInstrument::EquityTotalReturnSwap(Box::new(equity_trs())),
            vec![RiskAxis::Equity],
        ),
        // A 10,000-unit position keeps both spot bumps above roundoff
        // when differencing the whole mixed book.
        (
            "BasketOption",
            crate::BasketOption::new(
                crate::BasketTerms {
                    currency: usd(),
                    expiry: d(2026, 12, 31),
                    kind: crate::OptionKind::Call,
                    strike: 1_000_000.,
                    payoff: crate::BasketPayoff::Correlation(1_010_000.),
                },
                vec![
                    crate::BasketAsset {
                        name: EQUITY.into(),
                        currency: usd(),
                        weight: 10_000.,
                        volatility: 0.2,
                        yield_rate: 0.01,
                    },
                    crate::BasketAsset {
                        name: "SECOND".into(),
                        currency: usd(),
                        weight: 10_000.,
                        volatility: 0.3,
                        yield_rate: 0.,
                    },
                ],
                &[vec![1., 0.4], vec![0.4, 1.]],
            )
            .unwrap()
            .into(),
            vec![RiskAxis::Rate, RiskAxis::Equity],
        ),
        // Black-Scholes on the dividend-free forward: the spot, the discount
        // curve the forward and the premium read, and the one vol node.
        (
            "EquityOption",
            AnyInstrument::EquityOption(Box::new(
                crate::instruments::equity::EquityOption::new(
                    EQUITY,
                    usd(),
                    crate::models::analytic::OptionKind::Call,
                    100.0,
                    d(2026, 12, 31),
                    100.0,
                )
                .expect("well formed"),
            )),
            vec![RiskAxis::Rate, RiskAxis::Equity, RiskAxis::EquityVol],
        ),
        (
            "Repo",
            AnyInstrument::Repo(Box::new(repo())),
            vec![RiskAxis::Repo],
        ),
        (
            "TriPartyRepo",
            AnyInstrument::TriPartyRepo(Box::new(tri_party())),
            vec![RiskAxis::Repo],
        ),
        (
            "SecuritiesLoan",
            AnyInstrument::SecuritiesLoan(Box::new(
                crate::instruments::repo::SecuritiesLoan::new(
                    repo().with_coupons(crate::instruments::repo::CouponTreatment::Classic),
                    0.0040,
                    crate::LoanCollateral::Cash,
                )
                .expect("a loan"),
            )),
            vec![RiskAxis::Rate, RiskAxis::Repo],
        ),
        (
            "OpenRepo",
            AnyInstrument::OpenRepo(Box::new(
                crate::instruments::repo::OpenRepo::new(repo(), "USNY").expect("held open"),
            )),
            vec![RiskAxis::Repo],
        ),
    ]
}

/// The option family — those that price on a lattice or a surface.
fn option_families() -> Vec<(&'static str, AnyInstrument, Vec<RiskAxis>)> {
    vec![
        // A paid-premium American put deep enough in the money that
        // Barone-Adesi-Whaley adds an early-exercise premium: it reads the
        // quoted futures price, two expiries of the contract's surface (it
        // expires between them) and the discount curve to expiry.
        (
            "BondFutureOption",
            AnyInstrument::BondFutureOption(Box::new(bond_future_option(
                crate::instruments::bond_derivatives::PremiumStyle::Paid,
                OptionKind::Put,
                116.0,
            ))),
            vec![RiskAxis::Rate, RiskAxis::FuturePrice, RiskAxis::RateVol],
        ),
        (
            "EuropeanSwaption",
            AnyInstrument::EuropeanSwaption(Box::new(european_swaption())),
            vec![RiskAxis::Rate, RiskAxis::RateVol],
        ),
        // Rate only, and the omission of `RateVol` is the finding, not an
        // oversight. The European swaption reads the vol *surface*, so its vega
        // lands on `RateVolNode` and `axis_of` gives it `RateVol`. The Bermudan
        // prices on the Hull-White lattice, so its vega lands on the watched
        // scalar `HW-USD-SIGMA` — a `MarketInputId::Exogenous`, which `axis_of`
        // maps to `None`.
        //
        // Both sensitivities are real, reported, and agree with a central
        // difference: this family reports a non-zero row on sigma and on mean
        // reversion. But a book holding both swaptions and reading
        // `delta:ratevol` sums only the European's. The Bermudan's vega is
        // visible to `risk.get(sigma_id)` and invisible to every axis-based
        // aggregation, with nothing raised.
        //
        // That is a gap in the axis taxonomy, not a wrong number — recorded
        // here rather than papered over by declaring an axis the family does
        // not move.
        (
            "BermudanSwaption",
            AnyInstrument::BermudanSwaption(Box::new(bermudan_swaption())),
            vec![RiskAxis::Rate],
        ),
        // The swap and its cancellation right on the Bermudan's lattice: rate
        // only, for the Bermudan's reason above.
        (
            "CallableSwap",
            AnyInstrument::CallableSwap(Box::new(callable_swap())),
            vec![RiskAxis::Rate],
        ),
        // Reads the EUR swaption surface through its convexity adjustment, so
        // its vega lands on the vol nodes as the European swaption's does.
        (
            "CmsSwap",
            AnyInstrument::CmsSwap(Box::new(cms_swap())),
            vec![RiskAxis::Rate, RiskAxis::RateVol],
        ),
        (
            "BondOption",
            AnyInstrument::BondOption(Box::new(bond_option())),
            vec![RiskAxis::Rate, RiskAxis::RateVol],
        ),
        (
            "InterestRateCapFloor",
            AnyInstrument::InterestRateCapFloor(Box::new(cap_floor())),
            vec![RiskAxis::Rate, RiskAxis::RateVol],
        ),
    ]
}

/// A two-year cap on the EUR term index, struck near the money.
pub(crate) fn cap_floor() -> InterestRateCapFloor {
    let Some(AnyIndex::Ibor(index)) = index_registry::lookup(EUR3M) else {
        panic!("{EUR3M} is a registered term index");
    };
    // Starts a month on, so every fixing is still to come: a strip whose first
    // coupon had already fixed would ask the store for it.
    InterestRateCapFloor::new(
        &index,
        d(2026, 2, 1),
        d(2028, 2, 1),
        NOTIONAL,
        0.0250,
        CapFloorKind::Cap,
    )
    .expect("well formed")
}

/// A schedule starting `defer` years out — the swaptions need a
/// forward-starting underlying, since expiry must precede the swap.
fn forward_annual(defer: i32, years: i32) -> Schedule {
    Schedule::builder(
        d(2026 + defer, 1, 1),
        d(2026 + defer + years, 1, 1),
        Period::new(1, PeriodUnit::Year),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule")
}

/// A EUR CMS 10Y leg over a year-forward three-year annual schedule, against
/// a fixed leg.
fn cms_swap() -> crate::market::cms::CmsSwap {
    let sched = forward_annual(1, 3);
    let index =
        crate::market::cms::SwapIndex::new("EUR-EURIBOR-6M-IRS", Period::new(10, PeriodUnit::Year))
            .expect("a registered fixed-versus-IBOR template");
    let fixed = fixed_rate_leg(
        &sched,
        &LegTerms {
            currency: eur(),
            day_count: DayCountFraction::Thirty360,
            ..terms(Direction::Pay)
        },
        0.0300,
    );
    crate::market::cms::CmsSwap::new(crate::CmsSwapTerms {
        index,
        schedule: &sched,
        day_count: DayCountFraction::Act360,
        notional: NOTIONAL,
        gearing: 1.0,
        spread: 0.0,
        mean_reversion: 0.01,
        direction: Direction::Receive,
        other: fixed,
    })
    .expect("a CMS swap")
}

/// The 2y-into-5y the two swaption families share.
fn swaption_underlying() -> SwaptionUnderlying {
    let sched = forward_annual(2, 5);
    SwaptionUnderlying::Vanilla(VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Pay), 0.0300),
        ibor_leg(&sched, &terms(Direction::Receive), IDX, 1.0, 0.0),
        usd(),
        IDX,
        CollateralSpec::Currency(usd()),
    ))
}

/// Priced off the swaption vol surface — the default engine.
pub(crate) fn european_swaption() -> EuropeanSwaption {
    EuropeanSwaption::new(swaption_underlying(), d(2028, 1, 1), 0.0300, Side::Payer)
        .expect("well formed")
}

/// Priced on the Hull-White lattice, so its vol sensitivity runs through the
/// watched sigma rather than the surface.
fn bermudan_swaption() -> BermudanSwaption {
    BermudanSwaption::new(
        swaption_underlying(),
        vec![d(2028, 1, 1), d(2029, 1, 1), d(2030, 1, 1)],
        // Off the 3% the underlying carries: struck there, a node's exercise
        // decision flips within the ±1e-5 sigma bump and the central
        // difference straddles the lattice's kink (it meets the adjoint at 1e-7).
        0.0299,
        Side::Payer,
    )
    .expect("well formed")
}

/// A payer swap cancellable by its holder on the Bermudan's dates, so a
/// receiver struck at the swap's own 2.99% — off the 3% forward for the
/// lattice-kink reason the Bermudan fixture is.
fn callable_swap() -> crate::instruments::swaptions::CallableSwap {
    let sched = forward_annual(2, 5);
    let swap = SwaptionUnderlying::Vanilla(VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Pay), 0.0299),
        ibor_leg(&sched, &terms(Direction::Receive), IDX, 1.0, 0.0),
        usd(),
        IDX,
        CollateralSpec::Currency(usd()),
    ));
    crate::instruments::swaptions::CallableSwap::new(
        swap,
        vec![d(2028, 1, 1), d(2029, 1, 1), d(2030, 1, 1)],
        crate::instruments::swaptions::CallableBy::Holder,
    )
    .expect("well formed")
}

/// The listed bond future the futures fixtures quote and the option is on.
pub(crate) fn future_contract() -> crate::statics::listed_future::ListedFutureId {
    "CBOT-ZN-2026-06".parse().expect("spelled")
}

/// An American option on [`future_contract`], twenty-five contracts with a
/// traded premium, in the premium style, kind and strike a family asks for.
fn bond_future_option(
    premium_style: crate::instruments::bond_derivatives::PremiumStyle,
    kind: OptionKind,
    strike: f64,
) -> crate::instruments::bond_derivatives::BondFutureOption {
    crate::instruments::bond_derivatives::BondFutureOption::new(
        future_contract(),
        d(2026, 4, 24),
        strike,
        kind,
        premium_style,
        crate::instruments::bond_derivatives::ExerciseStyle::American,
        usd(),
    )
    .expect("well formed")
    .with_contracts(25.0)
    .expect("positive")
    .with_traded_premium(0.75)
    .expect("a premium")
}

/// A call on the 4% bullet struck at a clean 99. The underlying carries no
/// call schedule and no issuer; the option reads the bond-yield vol surface.
pub(crate) fn bond_option() -> BondOption {
    BondOption::new(
        CallableBond::new(bullet(0.0400), Vec::new()),
        d(2028, 1, 1),
        BondStrike::Clean(99.0),
        OptionKind::Call,
    )
    .expect("well formed")
}

/// The bullet every bond-shaped family is built from or around.
pub(crate) fn bullet(coupon: f64) -> FixedRateBond {
    FixedRateBond::bullet(
        usd(),
        d(2026, 1, 1),
        d(2031, 1, 1),
        coupon,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        NOTIONAL,
    )
    .expect("well formed")
}

/// Spread-composed as well as callable, so the family carries security-spread
/// risk and the spread curve is not an input nothing reads.
pub(crate) fn callable() -> CallableBond {
    CallableBond::new(
        bullet(0.0400),
        vec![Callability {
            date: d(2029, 1, 1),
            price: CallPrice::Clean(100.0),
            kind: CallKind::Call,
        }],
    )
    .spread_by(ISSUER)
}

/// A leveraged floater: the floating-rate note's coupon strip geared by 1.5
/// — the leg read through the view, the redemption the note appends. Geared,
/// so it is not the floating-rate note under another tag; marked with the
/// issuer's security spread and tagged to its credit, so the sweep reaches
/// both.
fn structured_note() -> crate::instruments::structured::StructuredNote {
    use crate::cashflows::coupons::AnyCoupon;
    let strip = frn()
        .coupons
        .coupons()
        .iter()
        .filter(|c| !matches!(c, AnyCoupon::Redemption(_)))
        .cloned()
        .map(|c| match c {
            AnyCoupon::Ibor(mut i) => {
                i.gearing = 1.5;
                AnyCoupon::Ibor(i)
            }
            other => other,
        })
        .collect();
    crate::instruments::structured::StructuredNote::new(
        &crate::cashflows::legs::Leg::new(strip, crate::Direction::Receive),
        NOTIONAL,
        crate::market::context::CollateralSpec::Currency(eur()),
    )
    .expect("a note")
    .spread_by(ISSUER)
    .issued_by(cid(ENTITY))
}

pub(crate) fn frn() -> FloatingRateNote {
    let Some(AnyIndex::Ibor(index)) = index_registry::lookup(EUR3M) else {
        panic!("a registered term index")
    };
    FloatingRateNote::new(&index, d(2026, 1, 6), d(2031, 1, 6), 0.0025, NOTIONAL)
        .expect("a well-formed note")
}

pub(crate) fn linker() -> InflationLinkedBond {
    InflationLinkedBond::new(
        usd(),
        PRICE_INDEX,
        300.0,
        0.0125,
        3,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        NOTIONAL,
        d(2026, 1, 1),
        d(2031, 1, 1),
    )
    .expect("well formed")
}

fn zero_coupon_inflation_swap() -> ZeroCouponInflationSwap {
    ZeroCouponInflationSwap::new(
        usd(),
        PRICE_INDEX,
        d(2026, 1, 1),
        d(2031, 1, 1),
        NOTIONAL,
        0.0240,
        3,
    )
}

fn yoy_inflation_swap() -> YoyInflationSwap {
    YoyInflationSwap::new(
        usd(),
        PRICE_INDEX,
        d(2026, 1, 1),
        d(2031, 1, 1),
        NOTIONAL,
        0.0240,
        3,
    )
}

fn pik() -> PaymentInKindBond {
    PaymentInKindBond::new(
        usd(),
        d(2026, 1, 1),
        d(2031, 1, 1),
        0.0700,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        NOTIONAL,
    )
    .expect("well formed")
}

/// A EUR bullet against the USD index at a contract 1.10, its bond on the
/// fixture's EUR curve.
fn cross_currency_asset_swap() -> crate::instruments::asset_swap::CrossCurrencyAssetSwap {
    let bond = FixedRateBond::bullet(
        eur(),
        d(2026, 1, 1),
        d(2031, 1, 1),
        0.0300,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        NOTIONAL,
    )
    .expect("well formed");
    let start = bond.issue();
    let package = AssetSwap::new(
        CallableBond::new(bond, Vec::new()),
        start,
        IDX,
        Period::new(6, PeriodUnit::Month),
        NOTIONAL,
        99.0,
        0.0030,
    )
    .expect("well formed");
    let mut swap =
        crate::instruments::asset_swap::CrossCurrencyAssetSwap::new(package, usd(), 1.10)
            .expect("two currencies");
    swap.bond_discount = CollateralSpec::Currency(eur());
    swap
}

pub(crate) fn asset_swap() -> AssetSwap {
    let bond = bullet(0.0450);
    let start = bond.issue();
    AssetSwap::new(
        CallableBond::new(bond, Vec::new()),
        start,
        IDX,
        Period::new(6, PeriodUnit::Month),
        NOTIONAL,
        101.5,
        0.0020,
    )
    .expect("well formed")
}

pub(crate) fn bond_forward() -> BondForward {
    BondForward::new(
        bullet(0.0400),
        NOTIONAL,
        99.0,
        d(2027, 1, 1),
        d(2027, 1, 5),
        REPO_KEY,
    )
    .expect("well formed")
}

/// A floating buy/sell-back across the July coupon, so the netted coupon's
/// reinvestment and the SOFR strip both carry risk the difference sees.
fn repo() -> crate::instruments::repo::Repo {
    use crate::instruments::repo::{CouponTreatment, Repo, RepoRate, RepoSide, RepoTerms};
    Repo::new(
        RepoTerms {
            side: RepoSide::ReverseRepo,
            currency: usd(),
            start: d(2026, 1, 2),
            end: d(2026, 9, 30),
            rate: RepoRate::Fixed(0.03),
            day_count: DayCountFraction::Act360,
            margin_ratio: 1.02,
            margin_basis: crate::statics::securities::PriceBasis::Dirty,
        },
        bullet(0.0400),
        crate::RepoAmount::Nominal(NOTIONAL),
        100.5,
    )
    .expect("well formed")
    .financed_on(REPO_KEY)
    .with_coupons(CouponTreatment::BuySellBack)
}

/// The repo's cash leg against one allocated bond at a 2% haircut, on the
/// fixture's one repo curve.
fn tri_party() -> crate::instruments::repo::TriPartyRepo {
    let leg = repo();
    let mut tri = crate::instruments::repo::TriPartyRepo::new(
        leg.terms.clone(),
        leg.cash,
        REPO_KEY,
        vec![crate::instruments::repo::TriPartyAllocation {
            bond: bullet(0.0400),
            face: NOTIONAL,
            haircut: 0.02,
        }],
    )
    .expect("a tri-party repo");
    tri.cash_leg.repo_keys = vec![REPO_KEY.to_owned()];
    tri
}

pub(crate) fn bond_trs() -> BondTotalReturnSwap {
    BondTotalReturnSwap::new(
        bullet(0.0400),
        NOTIONAL,
        100.5,
        vec![d(2026, 1, 1), d(2026, 7, 1), d(2027, 1, 1)],
        REPO_KEY,
    )
    .expect("well formed")
}

pub(crate) const EQUITY: &str = "ACME-EQ";

/// A receiver one day into its first period, on fixed funding.
fn equity_trs() -> EquityTotalReturnSwap {
    let mut trs = EquityTotalReturnSwap::new(
        EQUITY,
        usd(),
        10_000.0,
        100.0,
        vec![d(2025, 12, 31), d(2026, 7, 1)],
    )
    .expect("well formed");
    trs.funding_gearing = 0.0;
    trs.funding_margin = 0.005;
    trs
}

/// The single-name contract the four correlation families each wrap.
fn cds_on(entity: &str, spread: f64) -> CreditDefaultSwap {
    let sched = annual(5);
    CreditDefaultSwap {
        premium: fixed_rate_leg(&sched, &terms(Direction::Pay), spread),
        notional: NOTIONAL,
        effective: sched.dates[0],
        protection_grid: sched.dates.clone(),
        accrual_on_default: crate::instruments::credit::AccrualOnDefault::Proportional,
        upfront: 0.0,
        cash_settlement: None,
        fixed_recovery: Some(0.40),
        credit: cid(entity),
        currency: usd(),
        collateral: CollateralSpec::Currency(usd()),
    }
}

/// An index-style payer, so the sweep reaches the calibrated mean, the
/// exercise price and the front-end losses, on a CDS whose protection starts
/// a year out.
fn cds_option() -> crate::instruments::credit::CreditDefaultSwapOption {
    let sched = Schedule::builder(
        d(2027, 1, 1),
        d(2032, 1, 1),
        Period::new(1, PeriodUnit::Year),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule");
    let underlying = CreditDefaultSwap {
        premium: fixed_rate_leg(&sched, &terms(Direction::Pay), 0.0100),
        notional: NOTIONAL,
        effective: sched.dates[0],
        protection_grid: sched.dates.clone(),
        accrual_on_default: crate::instruments::credit::AccrualOnDefault::Proportional,
        upfront: 0.0,
        cash_settlement: None,
        fixed_recovery: None,
        credit: cid(ENTITY),
        currency: usd(),
        collateral: CollateralSpec::Currency(usd()),
    };
    crate::instruments::credit::CreditDefaultSwapOption::new(
        underlying,
        d(2026, 12, 15),
        0.0120,
        crate::statics::conventions::Side::Payer,
        false,
        crate::instruments::credit::CdsOptionStyle::Index,
    )
    .expect("well formed")
}

fn index_cds() -> IndexCreditDefaultSwap {
    IndexCreditDefaultSwap {
        cds: cds_on(CREDIT_INDEX, 0.0100),
        index_factor: 0.95,
    }
}

fn credit_linked_note() -> CreditLinkedNote {
    CreditLinkedNote {
        cds: cds_on(ENTITY, 0.0125),
        position: crate::core::sides::Position::Long,
    }
}

/// A funded shape on the market recovery: a received contingent fixed leg, a
/// received recovery leg of face on the same dates, a paid independent
/// floating leg — every role but default, and the recovery row live.
fn credit_linked_swap() -> crate::instruments::credit_linked::CreditLinkedSwap {
    use crate::cashflows::coupons::{AnyCoupon, Redemption};
    use crate::instruments::credit::{AccrualOnDefault, DefaultPaymentTime};
    use crate::instruments::credit_linked::{CreditLinkedSwap, LegRole, RoleLeg};
    let sched = annual(5);
    let cash = CollateralSpec::Currency(usd());
    let face: Vec<AnyCoupon> = sched.dates[1..]
        .iter()
        .map(|&date| {
            AnyCoupon::Redemption(Redemption {
                payment_date: date,
                payment_ordinal: crate::dates::ordinal(date),
                amount: NOTIONAL,
                currency: usd(),
            })
        })
        .collect();
    CreditLinkedSwap::new(
        cid(ENTITY),
        usd(),
        cash.clone(),
        vec![
            RoleLeg::new(
                fixed_rate_leg(&sched, &terms(Direction::Receive), 0.05),
                LegRole::Contingent,
                cash.clone(),
            ),
            RoleLeg::new(
                crate::cashflows::legs::Leg::new(face, Direction::Receive),
                LegRole::Recovery,
                cash.clone(),
            ),
            RoleLeg::new(
                ibor_leg(&sched, &terms(Direction::Pay), IDX, 1.0, 0.0),
                LegRole::Independent,
                cash,
            ),
        ],
        AccrualOnDefault::Halfway,
        None,
        DefaultPaymentTime::AtDefault,
    )
    .expect("well formed")
}

/// The tranche resolves its base correlation by its contract's entity, so the
/// entity is the index the correlation is pinned under.
fn cdo_tranche() -> CdoTranche {
    CdoTranche {
        cds: cds_on(CREDIT_INDEX, 0.0100),
        attach: 0.03,
        detach: 0.07,
        upfront: 0.0,
        index_factor: 1.0,
        recovery_model: crate::instruments::credit::TrancheRecovery::default(),
        copula: crate::instruments::credit::TrancheCopula::default(),
        names: None,
    }
}

fn nth_to_default() -> NthToDefaultSwap {
    NthToDefaultSwap {
        cds: cds_on(ENTITY, 0.0100),
        entities: [ENTITY, BETA, GAMMA].map(cid).to_vec(),
        n: 2,
        correlation: crate::instruments::credit::BasketCorrelation::Contract(0.30),
        copula: crate::models::credit::Copula::Gaussian,
        copula_dof: None,
    }
}

pub(crate) fn fx_forward() -> FxForward {
    FxForward::new(eur(), usd(), NOTIONAL, 1.10, d(2027, 1, 1))
}

/// Near and far legs at different rates, so the swap is not two cancelling
/// forwards and carries its own risk.
fn fx_swap() -> FxSwap {
    FxSwap::new(
        FxForward::new(eur(), usd(), NOTIONAL, 1.08, d(2026, 7, 1)),
        FxForward::new(eur(), usd(), -NOTIONAL, 1.10, d(2027, 1, 1)),
    )
    .expect("well formed")
}

/// Struck absolutely rather than at a delta: the sweep bumps every smile node,
/// and a delta-quoted strike would re-resolve against the bumped surface,
/// which is a different derivative from the one the risk pass reports.
pub(crate) fn fx_option() -> FxOption {
    FxOption::new(
        eur(),
        usd(),
        NOTIONAL,
        OptionKind::Call,
        d(2027, 1, 1),
        d(2027, 1, 5),
        Strike::Absolute(1.10),
    )
}

fn fra() -> ForwardRateAgreement {
    ForwardRateAgreement::new(crate::ForwardRateAgreementTerms {
        index: IDX.into(),
        currency: usd(),
        accrual_start: d(2026, 7, 1),
        accrual_end: d(2026, 10, 1),
        fixing_date: d(2026, 6, 29),
        day_count: DayCountFraction::Act360,
        notional: NOTIONAL,
        struck_rate: 0.0300,
    })
}

/// A three-month deposit. Its risk is wholly on the discount curve — it names
/// no index — so a family that moved nothing would fail the axis assertion
/// rather than pass vacuously.
fn deposit() -> MoneyMarket {
    MoneyMarket::over(
        MoneyMarketKind::Deposit,
        MoneyMarketDirection::Lend,
        usd(),
        d(2026, 1, 5),
        d(2026, 4, 6),
        DayCountFraction::Act360,
        NOTIONAL,
        0.0300,
    )
}

/// A three-year fixed-rate loan paying annually.
fn loan(direction: MoneyMarketDirection) -> MoneyMarket {
    MoneyMarket::fixed(
        MoneyMarketKind::Loan,
        direction,
        usd(),
        &annual(3),
        DayCountFraction::Act360,
        1_000_000.0,
        0.045,
    )
}

/// A French BTF — calc method 108, quoting on simple interest.
fn zero_coupon_bond() -> ZeroCouponBond {
    ZeroCouponBond::new(
        usd(),
        108,
        d(2026, 1, 5),
        d(2026, 7, 6),
        NOTIONAL,
        0.0300,
        DayCountFraction::Act360,
    )
    .expect("a registered discount-quoted method")
}

fn rate_future() -> RateFuture {
    RateFuture::new(crate::RateFutureTerms {
        index: IDX.into(),
        currency: usd(),
        accrual_start: d(2026, 3, 18),
        accrual_end: d(2026, 6, 17),
        day_count: DayCountFraction::Act360,
        contracts: 100.0,
        contract_notional: 1_000_000.0,
        contract_accrual: 0.25,
        traded_price: 96.50,
    })
}

fn zcs() -> ZeroCouponSwap {
    let AnyTemplate::Zcs(t) = registry::lookup("EUR-EURIBOR-3M-ZCS").expect("registered") else {
        panic!("a ZCS template")
    };
    // From the 6th: a strip starting on the valuation date would fix two
    // business days earlier and ask the store for a print it does not hold.
    ZeroCouponSwap::from_template(
        &t,
        d(2026, 1, 6),
        Period::new(5, PeriodUnit::Year),
        NOTIONAL,
        0.0300,
    )
}

fn tenor_basis() -> TenorBasisSwap {
    let AnyTemplate::TenorBasis(t) =
        registry::lookup("EUR-EURIBOR-6M-3M-BASIS").expect("registered")
    else {
        panic!("a basis template")
    };
    TenorBasisSwap::from_legs(
        &t.spread,
        &t.base,
        d(2026, 1, 6),
        d(2031, 1, 6),
        NOTIONAL,
        0.0015,
    )
    .expect("a basis swap")
}

/// A USD leg against a EUR leg, so the family carries FX risk as well as rate
/// risk on two curves.
fn cross_currency() -> CrossCurrencySwap {
    let sched = annual(5);
    let pay = CrossCurrencyLeg::new(
        ibor_leg(&sched, &terms(Direction::Pay), IDX, 1.0, 0.0),
        usd(),
        CollateralSpec::Currency(usd()),
        Some(IDX.to_owned()),
        NOTIONAL,
        0.0,
    );
    let recv = CrossCurrencyLeg::new(
        ibor_leg(
            &sched,
            &LegTerms {
                currency: eur(),
                direction: Direction::Receive,
                ..terms(Direction::Receive)
            },
            EUR3M,
            1.0,
            0.0,
        ),
        eur(),
        CollateralSpec::Currency(eur()),
        Some(EUR3M.to_owned()),
        NOTIONAL / 1.08,
        0.0010,
    );
    CrossCurrencySwap::new(pay, recv, 1.08)
}

/// One risk pass over `book`.
fn risk_of(m: &MarketContext, book: &[AnyInstrument]) -> (f64, RiskVector) {
    let mut tape = Tape::<f64>::empty();
    risk_with(m, &mut tape, |view| {
        let mut total = Adjoint::from(0.0);
        for trade in book {
            total += view.npv(trade)?;
        }
        Ok(total)
    })
    .expect("the market answers every key this book asks for")
}

/// The value of `book` with lifted parameter `index` moved by `bump`.
///
/// The bump goes through the **lift**, not through a mutated market: the stored
/// market is the same object on both legs of the difference, which is the one
/// way to be sure the two prices differ by the bump and by nothing else.
fn value_bumped(m: &MarketContext, book: &[AnyInstrument], index: usize, bump: f64) -> f64 {
    let mut lifted = m.lift::<f64>();
    lifted.parameters_mut()[index] += bump;
    let view = m.view(&lifted).expect("its own layout");
    let mut total = 0.0;
    for trade in book {
        total += view.npv(trade).expect("prices");
    }
    total
}

/// The central difference of `book`'s value with respect to lifted parameter
/// `index`.
fn central_difference(m: &MarketContext, book: &[AnyInstrument], index: usize) -> f64 {
    (value_bumped(m, book, index, H) - value_bumped(m, book, index, -H)) / (2.0 * H)
}

/// How far a recorded adjoint may sit from its central difference.
///
/// Relative, floored so a genuinely zero sensitivity is not compared against
/// difference noise. The floor is scaled to the book: these NPVs are millions,
/// so a difference of a few units per unit of a log discount factor is the
/// arithmetic's own resolution, not a disagreement.
fn agrees(adjoint: f64, fd: f64) -> bool {
    (adjoint - fd).abs() / fd.abs().max(1.0) < 1e-5
}

// --- the sweep ---------------------------------------------------------------

/// Every product family against every market input.
///
/// **This test is also the cost gate**, because it *is* the cost: the sweep is
/// `families × inputs × 2` full repricings for the central differences plus one
/// risk pass per family, and a separate test that measured the same loop again
/// would double the harness's wall time to report a number this one already
/// spends. A cost claim is measured; the measurement need not be paid for
/// twice.
///
/// **The count is pinned; the clock is recorded.** Every factor in the repricing
/// count is deterministic, so an exact assertion on it catches a harness that
/// grew, or a fixture market that quietly shrank.
/// A machine's wall clock is not deterministic, so pinning seconds would either
/// flake or be loose enough to pin nothing. The clock is opt-in: with the
/// `HELIXIO_TIMING_TESTS` environment variable set it is printed, and bounded
/// an order of magnitude above the measurement so a lattice grid eight times
/// finer fails here. This bound only catches large increases in total work.
///
/// Measured on an Apple M4 Pro, debug profile, which is how the gate is actually
/// run: **60 families × 161 inputs = 9660 cells, 19380 repricings**. The
/// lattice families are a small share of the cells and almost all of the wall
/// time. Affordable, so the matrix is not split by cost class: a split would
/// buy nothing here and would have to be kept honest by a third assertion that
/// the two parts' counts sum to the matrix.
#[test]
fn every_reported_sensitivity_matches_a_central_difference() {
    let started = std::time::Instant::now();
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    let ids = view.input_ids();
    assert_eq!(ids.len(), m.parameter_count());
    assert!(
        ids.len() >= 67,
        "this market is too small to be a sweep: {} inputs, and the fixture is \
         built to hold at least 67. A fixture that silently shrinks makes every \
         family's correctly-zero claim smaller without failing anything",
        ids.len()
    );

    let mut cells = 0;
    for (name, product, _) in families() {
        let book = [product];
        let (_, risk) = risk_of(&m, &book);
        // Property 2: iterate the *market's* inputs, not the reported rows. A
        // pillar the frame dropped is checked here as the zero it claims to be.
        for (index, id) in ids.iter().enumerate() {
            let reported = risk.get(id).unwrap_or(0.0);
            let fd = central_difference(&m, &book, index);
            assert!(
                agrees(reported, fd),
                "{name}: {id} reported {reported:e} against a central difference of {fd:e}"
            );
            cells += 1;
        }
    }
    assert_eq!(
        cells,
        families().len() * ids.len(),
        "the sweep stopped short of its own matrix"
    );

    // The cost, from the loop that just ran rather than from a replica of it.
    let elapsed = started.elapsed().as_secs_f64();
    let repricings = cells * 2 + families().len();
    let timed = std::env::var_os("HELIXIO_TIMING_TESTS").is_some();
    if timed {
        println!(
            "\nproduct differential sweep: {} families × {} inputs = {cells} cells, \
             {repricings} repricings",
            families().len(),
            ids.len()
        );
        println!(
            "  {elapsed:.2} s, {:.2} ms a cell",
            elapsed * 1e3 / f64::from(u32::try_from(cells).expect("a matrix this size"))
        );
    }
    assert_eq!(
        repricings,
        19380,
        "the sweep's repricing count moved: {} families × {} inputs. Both factors \
         are supposed to grow — a new product family is a good reason to update \
         this number, and a fixture market that shrank is not. Update it \
         deliberately, with the new figure measured and recorded above the test",
        families().len(),
        ids.len()
    );
    // Opt-in, under `HELIXIO_TIMING_TESTS`. The budget is the measured cost on
    // the platform the release gates run on. Elsewhere the same sweep is
    // priced by another machine class altogether — an emulated x86-64 build
    // takes two minutes — and a budget measured here says nothing about a
    // regression there.
    assert!(
        !timed || !cfg!(target_os = "macos") || elapsed < 69.0,
        "the sweep took {elapsed:.1} s against a measured 7 s. That is not \
         machine noise; something in the pricing path or in the fixture's lattice \
         grid got an order of magnitude more expensive"
    );
}

/// The same, for a book that mixes families — the case where one product's
/// attribution could bleed into another's.
#[test]
fn a_mixed_book_attributes_every_input_correctly() {
    let m = market();
    let book: Vec<AnyInstrument> = families().into_iter().map(|(_, p, _)| p).collect();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    let ids = view.input_ids();
    let (_, risk) = risk_of(&m, &book);

    for (index, id) in ids.iter().enumerate() {
        let reported = risk.get(id).unwrap_or(0.0);
        let fd = central_difference(&m, &book, index);
        assert!(
            agrees(reported, fd),
            "mixed book: {id} reported {reported:e} against {fd:e}"
        );
    }
}

// --- a non-zero expected axis per family -------------------------------------

/// Each family moves the axes it is supposed to move.
///
/// Totals reconciling is not the same as attribution being right. A swap that
/// reported its whole exposure on the discount axis and nothing on the
/// projection axis would still tie out against a parallel bump of both — this is
/// what catches that.
#[test]
fn each_family_reports_a_non_zero_expected_axis() {
    let m = market();
    for (name, product, expected) in families() {
        let (_, risk) = risk_of(&m, &[product]);
        for axis in expected {
            let total = risk.total_on(axis);
            assert!(
                total != 0.0,
                "{name} reported nothing on the {axis:?} axis it is priced against"
            );
            assert!(
                risk.on_axis(axis).iter().any(|e| e.value.abs() > 0.0),
                "{name}'s {axis:?} total is non-zero but every row on it is not"
            );
        }
    }
}

/// A rate product is exposed to **both** its curves, separately.
///
/// The single-curve failure this catches is specific: resolving the projection
/// key to the discount curve prices correctly whenever the two curves are close,
/// and reports one axis where there should be two.
#[test]
fn a_swap_carries_discount_and_projection_risk_on_separate_axes() {
    let m = market();
    let (_, risk) = risk_of(
        &m,
        &[families()
            .into_iter()
            .find(|(n, _, _)| *n == "VanillaSwap")
            .map(|(_, p, _)| p)
            .expect("the family is listed")],
    );
    let disc = CurveId::Discount(CollateralSpec::Currency(usd()));
    let proj = CurveId::Projection(IDX.to_owned());
    let on_disc: f64 = risk.on_curve(&disc).iter().map(|e| e.value).sum();
    let on_proj: f64 = risk.on_curve(&proj).iter().map(|e| e.value).sum();
    assert!(on_disc != 0.0, "no discount-curve risk");
    assert!(on_proj != 0.0, "no projection-curve risk");
    assert!(
        !risk.on_curve(&disc).is_empty() && !risk.on_curve(&proj).is_empty(),
        "one of the two curves reported no rows at all"
    );
}

/// An untouched input reports nothing, and the reprice agrees that it should.
///
/// The other half of the omission rule: absence has to mean zero, or a sparse
/// ladder would be hiding rather than summarising. A fixing on an index no
/// family trades and a watched recovery every credit family overrides belong
/// to no product in the book.
#[test]
fn an_untouched_input_is_absent_and_genuinely_zero() {
    let m = market();
    let book: Vec<AnyInstrument> = families().into_iter().map(|(_, p, _)| p).collect();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    let ids = view.input_ids();
    let (_, risk) = risk_of(&m, &book);

    // Inputs no family reads. A family may read any shared input legitimately
    // — the cross-currency family reads the FX spot — so the two here are
    // chosen to stay unread by construction rather than by accident: a fixing on an index no
    // family trades, and a watched recovery every credit family overrides with
    // its own `fixed_recovery`.
    let untouched = [
        MarketInputId::Fixing {
            index: "EUR-ESTR".into(),
            date: d(2025, 12, 31),
        },
        MarketInputId::Exogenous {
            label: "recovery:ACME".to_owned(),
        },
    ];
    for id in &untouched {
        let index = ids.iter().position(|k| k == id).expect("lifted");
        assert!(risk.get(id).is_none(), "{id} was emitted as a row");
        let fd = central_difference(&m, &book, index);
        assert!(
            fd.abs() < 1e-4,
            "{id} is absent but a reprice moves by {fd:e}"
        );
    }
}

// --- the sweep iterates inputs, not rows -------------------------------------

/// A dropped row fails the sweep — the mutation test for property 2.
///
/// The comparison in [`every_reported_sensitivity_matches_a_central_difference`]
/// reads `risk.get(id).unwrap_or(0.0)`, so an input the ladder omits is checked
/// against zero. This removes a row that should be there and shows the check
/// fires; a sweep written over `risk.entries()` would pass this happily, having
/// never looked at the missing row.
#[test]
fn a_dropped_row_fails_the_sweep() {
    let m = market();
    let book = [families()
        .into_iter()
        .find(|(n, _, _)| *n == "VanillaSwap")
        .map(|(_, p, _)| p)
        .expect("the family is listed")];
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    let ids = view.input_ids();
    let (_, risk) = risk_of(&m, &book);

    // A row the swap genuinely reports.
    let dropped = risk
        .entries()
        .iter()
        .find(|e| matches!(e.id, MarketInputId::CurveNode { .. }))
        .expect("a swap reports pillar risk")
        .id
        .clone();
    let index = ids.iter().position(|k| k == &dropped).expect("lifted");
    let mutilated = RiskVector::new(
        risk.entries()
            .iter()
            .filter(|e| e.id != dropped)
            .cloned()
            .collect(),
    );

    let fd = central_difference(&m, &book, index);
    assert!(fd.abs() > 1.0, "pick a pillar the swap actually moves");
    assert!(
        !agrees(mutilated.get(&dropped).unwrap_or(0.0), fd),
        "the sweep would accept a dropped {dropped} against a reprice of {fd:e}"
    );
    // And the unmutilated ladder passes the same comparison.
    assert!(agrees(risk.get(&dropped).unwrap_or(0.0), fd));
}

/// A row attributed to the wrong pillar fails too.
///
/// A ladder can have the right number of rows, the right total, and still be
/// labelled wrong — which reads as a hedge at the wrong tenor. Swapping two
/// pillars' values is the smallest version of that mistake.
#[test]
fn a_mislabelled_row_fails_the_sweep() {
    let m = market();
    let book = [families()
        .into_iter()
        .find(|(n, _, _)| *n == "VanillaSwap")
        .map(|(_, p, _)| p)
        .expect("the family is listed")];
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    let ids = view.input_ids();
    let (_, risk) = risk_of(&m, &book);

    let disc = CurveId::Discount(CollateralSpec::Currency(usd()));
    let rows: Vec<_> = risk.on_curve(&disc).into_iter().cloned().collect();
    assert!(rows.len() >= 2, "need two pillars to swap");

    let mut swapped = rows.clone();
    let (a, b) = (swapped[0].value, swapped[1].value);
    swapped[0].value = b;
    swapped[1].value = a;
    assert!(a != b, "two pillars with equal risk cannot show the swap");

    let mislabelled = RiskVector::new(swapped);
    let index = ids.iter().position(|k| k == &rows[0].id).expect("lifted");
    let fd = central_difference(&m, &book, index);
    assert!(
        !agrees(mislabelled.get(&rows[0].id).unwrap_or(0.0), fd),
        "swapping two pillars' risk went unnoticed"
    );
}

/// Every product converts into [`AnyInstrument`] by `From`, from the product
/// and from a box of it, and lands on its own arm with nothing changed. The
/// families are one value of every product, so this is every conversion the
/// product list generates.
#[test]
fn every_product_converts_into_the_instrument_both_ways() {
    let mut converted = 0;
    for (name, product, _) in families() {
        for back in product.clone().both_conversions() {
            assert_eq!(back, product, "{name}");
        }
        converted += 1;
    }
    assert_eq!(converted, AnyInstrument::PRODUCT_NAMES.len());
}

/// The harness covers every product the book can hold.
///
/// The family list is a hand-kept statement of the product set, and
/// `products!` carries the note about what that costs: hand-kept statements
/// of the same list are how the list drifts.
///
/// The compiler cannot force this list the way it forces a `match`, because a
/// family is a *value* — a constructed instrument and a fixture that answers its
/// keys — and no exhaustiveness check conjures a fixture. So the derivation is
/// asserted here instead, against the same `PRODUCT_NAMES` the trading surface
/// resolves against, and it names what is missing rather than counting it.
#[test]
fn every_bookable_product_has_a_family() {
    let covered: std::collections::BTreeSet<&str> = families()
        .iter()
        .map(|(_, product, _)| product.product_name())
        .collect();
    let expected: std::collections::BTreeSet<&str> =
        AnyInstrument::PRODUCT_NAMES.iter().copied().collect();

    let missing: Vec<&str> = expected.difference(&covered).copied().collect();
    assert!(
        missing.is_empty(),
        "{} of {} bookable products have no differential family, so their \
         reported risk has never been checked against a difference: {missing:?}",
        missing.len(),
        expected.len()
    );

    let stray: Vec<&str> = covered.difference(&expected).copied().collect();
    assert!(
        stray.is_empty(),
        "families for unbookable products: {stray:?}"
    );

    assert_eq!(
        families().len(),
        expected.len(),
        "one family per product — a duplicate entry would pass the set \
         comparison while leaving the matrix count wrong"
    );
}

/// No two families may value bit-identically.
///
/// Property 3 tests sensitivity to a declared axis. Two fixtures can both
/// move that axis while exercising the same pricing path. Check separately
/// that the overnight swap exercises daily compounding.
///
/// Bit-identity is deliberately the test, and a tolerance would be wrong. A
/// compounded overnight leg telescopes to the simple forward over the same
/// window — `∏(1 + r_d·τ_d)` is `DF(start)/DF(end)` when both read one curve —
/// so the OIS value differs from the vanilla swap by about `1e-14` in relative terms
/// while computing some thirteen hundred daily forwards where the other does
/// one division. Near-equal values are the honest answer here; identical bits
/// are not, because two distinct valuation paths do not accumulate rounding the
/// same way.
#[test]
fn no_two_families_are_the_same_product() {
    let m = market();
    let priced: Vec<(&'static str, f64)> = families()
        .into_iter()
        .map(|(name, product, _)| {
            let book = [product];
            (name, risk_of(&m, &book).0)
        })
        .collect();

    for (i, (a_name, a)) in priced.iter().enumerate() {
        for (b_name, b) in &priced[i + 1..] {
            assert!(
                a.to_bits() != b.to_bits(),
                "{a_name} and {b_name} value bit-identically ({a:.17e}) — one of \
                 them is the other product under a different tag, and the family \
                 that is duplicated is not being differentiated at all"
            );
        }
    }
}

// --- the same families, across every mode ------------------------------------

/// Every family values **bit-identically** in every instantiated mode.
///
/// A second hand-kept statement of the product set drifts from the first — an
/// overnight family built by `ibor_leg` makes two entries one product — so the
/// gate reuses [`families`] rather than restating it,
/// and [`every_bookable_product_has_a_family`] holds that one list to the closed
/// set.
///
/// This is the gate that certifies a change to the AD code in `qad`: a mode
/// changes which derivatives are available, never the value.
#[test]
fn every_family_values_identically_in_every_mode() {
    let m = market();

    for (name, product, _) in families() {
        let passive: f64 = {
            let lifted = m.lift::<f64>();
            let view = m.view(&lifted).expect("its own layout");
            view.npv(&product).expect("prices")
        };

        let reverse = {
            let mut tape = Tape::<f64>::empty();
            let value = {
                let _rec = tape.record();
                let lifted = m.lift::<Adjoint<f64>>();
                let view = m.view(&lifted).expect("its own layout");
                view.npv(&product).expect("prices")
            };
            value.value()
        };
        assert_eq!(passive, reverse, "{name}: reverse mode moved the value");

        let forward1 = {
            let lifted = m.lift::<FirstOrderForward<f64>>();
            let view = m.view(&lifted).expect("its own layout");
            view.npv(&product).expect("prices").value()
        };
        assert_eq!(
            passive, forward1,
            "{name}: first-order forward moved the value"
        );

        let forward2 = {
            let lifted = m.lift::<SecondOrderForward<f64>>();
            let view = m.view(&lifted).expect("its own layout");
            view.npv(&product).expect("prices").value()
        };
        assert_eq!(
            passive, forward2,
            "{name}: second-order forward moved the value"
        );
    }
}

/// Every axis a family's risk pass touches that `declare` does not declare,
/// one line per family and axis.
///
/// Takes the declaration as an argument so the guard below can be run against
/// a broken one and seen to fail: a guard nobody has watched fail is
/// decoration.
fn undeclared_axes(declare: impl Fn(&AnyInstrument) -> AxisSet) -> Vec<String> {
    let m = market();
    let mut out = Vec::new();
    for (name, product, _) in families() {
        let (_, risk) = risk_of(&m, std::slice::from_ref(&product));
        let declared = declare(&product);
        for entry in risk.entries() {
            if let Some(axis) = axis_of(&entry.id)
                && entry.value != 0.0
                && !declared.contains(axis)
            {
                out.push(format!("{name}: touches {axis}"));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A product's declared axes cover everything its risk pass touches, so
/// `Book::measures` never leaves out a measure the book can answer. Checked
/// over every bookable product, and against the axes each family is already
/// held to move.
#[test]
fn every_family_declares_the_axes_its_pass_touches() {
    let missing = undeclared_axes(|p| p.axes().expect("states its factors"));
    assert!(missing.is_empty(), "{}", missing.join("\n"));
    for (name, product, moves) in families() {
        let declared = product.axes().expect("states its factors");
        for axis in moves {
            assert!(declared.contains(axis), "{name} moves {axis} undeclared");
        }
    }
}

/// The guard above fails, naming the product and the axis, when a
/// declaration leaves one out.
#[test]
fn the_axis_guard_can_fail() {
    let missing = undeclared_axes(|p| {
        let axes = p.axes().expect("states its factors");
        if p.product_name() == "VanillaSwap" {
            axes.without(RiskAxis::Rate)
        } else {
            axes
        }
    });
    assert_eq!(missing, vec!["VanillaSwap: touches rate".to_owned()]);
}

/// The instrument's terms decide its axes: the same callable reads the spread
/// axis only when it is spread-composed.
#[test]
fn terms_decide_the_axes() {
    let plain = AnyInstrument::Callable(Box::new(CallableBond::new(
        bullet(0.0400),
        vec![Callability {
            date: d(2029, 1, 1),
            price: CallPrice::Clean(100.0),
            kind: CallKind::Call,
        }],
    )));
    let spread = AnyInstrument::Callable(Box::new(callable()));
    assert!(!plain.axes().unwrap().contains(RiskAxis::SecuritySpread));
    assert!(spread.axes().unwrap().contains(RiskAxis::SecuritySpread));
}

fn listed(book: &crate::trading::Book, market: Option<&MarketContext>) -> Vec<&'static str> {
    book.available_measures_on(market)
        .expect("states its factors")
        .into_iter()
        .map(crate::trading::Preset::name)
        .collect()
}

/// A swap book lists the value and the rate presets, and nothing another desk
/// runs.
#[test]
fn a_swap_book_lists_rates_measures_only() {
    use crate::market::risk::AssetClass;
    let (_, vanilla, _) = core_families().remove(0);
    let book = crate::trading::Book::new().with(crate::trading::Trade::new("t", vanilla, 1.0));
    let names = listed(&book, None);
    assert!(names.contains(&"NPV") && names.contains(&"DV01") && names.contains(&"PAR_LADDER"));
    for p in book.available_measures_on(None).unwrap() {
        let class = p.asset_class();
        assert!(
            class.is_none() || class == Some(AssetClass::Rates),
            "{} listed for a swap",
            p.name()
        );
        assert!(
            p.measure().axis().is_none_or(|a| a == RiskAxis::Rate),
            "{}",
            p.name()
        );
    }
}

/// A market whose curves were pinned bare drops the par readings and keeps the
/// node ones.
#[test]
fn a_market_without_ladders_drops_the_par_measures() {
    let (_, vanilla, _) = core_families().remove(0);
    let book = crate::trading::Book::new().with(crate::trading::Trade::new("t", vanilla, 1.0));
    let names = listed(&book, Some(&market()));
    assert!(!names.contains(&"PAR_DV01") && !names.contains(&"PAR_LADDER"));
    assert!(names.contains(&"DV01_LADDER"));
}

/// A CDS on a market recovery lists its recovery measures, bumped and not,
/// each saying how it is computed.
#[test]
fn a_cds_book_lists_its_recovery_measures() {
    let mut cds = cds_on(ENTITY, 0.0100);
    cds.fixed_recovery = None;
    let book = crate::trading::Book::new().with(crate::trading::Trade::new(
        "t",
        AnyInstrument::Cds(cds),
        1.0,
    ));
    let names = listed(&book, None);
    for name in [
        "CS01",
        "RECOVERY01",
        "RECOVERY_BUMPED",
        "RECOVERY_QUOTE_HELD",
    ] {
        assert!(names.contains(&name), "{name} missing from {names:?}");
    }
    let quote_held = crate::trading::presets::RECOVERY_QUOTE_HELD;
    assert_eq!(
        quote_held.how(),
        crate::trading::How::Method("credit_bumps(\"recovery-quote-held\")")
    );
}

/// Everything a book lists as a risk-pass measure against a market, that
/// market answers — over every bookable product.
#[test]
fn every_listed_measure_reports() {
    let m = market();
    for (name, product, _) in families() {
        let book = crate::trading::Book::new().with(crate::trading::Trade::new("t", product, 1.0));
        let presets: Vec<crate::trading::Preset> = book
            .available_measures_on(Some(&m))
            .expect("states its factors")
            .into_iter()
            .filter(|p| p.how() == crate::trading::How::RiskPass)
            .copied()
            .collect();
        if let Err(e) = book.report_on(&m, &presets) {
            panic!("{name}: {e}");
        }
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn scheduled_cashflows_reprice_on_every_market_axis() {
    use crate::{AnyCoupon, Leg, ResetCompounding};
    let template = crate::template("EUR-EURIBOR-6M-IRS").unwrap();
    let key = CollateralSpec::Currency(eur());
    let dates = forward_annual(1, 3);
    let receive = LegTerms {
        currency: eur(),
        notional: 25_000.0,
        ..terms(Direction::Receive)
    };
    let pay = LegTerms {
        direction: Direction::Pay,
        ..receive.clone()
    };
    let fixed = fixed_rate_leg(&dates, &pay, 0.019);
    let floating = ibor_leg(&dates, &receive, EUR6M, 1.05, 0.0014);
    let mut steps = fixed.coupons().to_vec();
    if let AnyCoupon::Fixed(x) = &mut steps[1] {
        x.fixed_rate = 0.031;
        x.notional = 22_000.0;
    }
    let swap = template
        .nonstandard_swap(
            &Leg::new(steps, Direction::Pay),
            &floating,
            key.clone(),
            true,
            true,
        )
        .unwrap();
    let option = template
        .nonstandard_swaption(&swap, dates.dates[..2].to_vec(), vec![0.0, 10.0], 0)
        .unwrap();
    let grouped = floating
        .group_resets(2, ResetCompounding::Straight)
        .unwrap();
    let multi = template
        .multiple_reset_swap(&fixed, &grouped, key.clone())
        .unwrap();
    let real = Leg::new(
        dates
            .dates
            .windows(2)
            .map(|w| {
                AnyCoupon::Cpi(crate::CpiCoupon {
                    accrual_start: w[0],
                    accrual_end: w[1],
                    payment_date: w[1],
                    payment_ordinal: crate::dates::ordinal(w[1]),
                    currency: eur(),
                    day_count: pay.day_count,
                    notional: 22_000.0,
                    accrual: pay.day_count.year_fraction(w[0], w[1]),
                    fixed_rate: 0.012,
                    index: "EUR-HICPXT".into(),
                    base_index: 305.0,
                    lag_months: 3,
                })
            })
            .collect(),
        Direction::Pay,
    );
    let cpi = template
        .periodic_cpi_swap(&real, &floating, key.clone(), true)
        .unwrap();
    let index = crate::SwapIndex::new("EUR-EURIBOR-6M-IRS", "7Y".parse().unwrap()).unwrap();
    let cms = crate::cms_leg(&dates, &receive, &index, 1.2, 0.003, 0.02);
    let bullet = template.cms_rate_bond(&cms, key.clone(), 1.0).unwrap();
    let mut coupons = cms.coupons().to_vec();
    if let AnyCoupon::Cms(x) = &mut coupons[2] {
        x.notional = 15_000.0;
    }
    let amort = template
        .amortising_cms_rate_bond(&Leg::new(coupons, Direction::Receive), key)
        .unwrap();
    let m = market()
        .with_hull_white(eur(), 0.037, 0.009)
        .with_inflation_curve("EUR-HICPXT", inflation());
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).unwrap();
    let bond = template
        .generic_bond(
            &floating,
            CollateralSpec::Currency(eur()),
            None,
            None,
            2,
            0,
            None,
            0,
            false,
        )
        .unwrap();
    let basis = crate::template("EUR-EURIBOR-6M-3M-BASIS")
        .unwrap()
        .float_float_swap(
            &cms,
            &ibor_leg(&dates, &pay, EUR3M, 0.91, 0.002),
            CollateralSpec::Currency(eur()),
            true,
            true,
        )
        .unwrap();
    let barrier = crate::EquityOption::new(
        EQUITY,
        eur(),
        crate::OptionKind::Call,
        101.,
        dates.dates[1],
        2.,
    )
    .unwrap()
    .with_barrier(crate::BarrierKind::UpOut, 147., 0.1)
    .unwrap();
    let analytic = crate::AnyInstrument::EquityOption(Box::new(
        barrier
            .clone()
            .with_barrier_carry(0.017, vec![], 100)
            .unwrap(),
    ));
    let discrete = crate::AnyInstrument::EquityOption(Box::new(
        barrier
            .with_barrier_carry(0.003, vec![(dates.dates[0], 1.2)], 48)
            .unwrap(),
    ));
    for product in [
        swap, option, multi, cpi, bullet, amort, bond, basis, analytic, discrete,
    ] {
        let book = [product];
        let (_, risk) = risk_of(&m, &book);
        for (i, id) in view.input_ids().iter().enumerate() {
            let adjoint = risk.get(id).unwrap_or(0.0);
            let fd = central_difference(&m, &book, i);
            assert!(
                agrees(adjoint, fd),
                "{} {id} adjoint {adjoint} central {fd}",
                book[0].product_name()
            );
        }
    }
}

#[test]
fn pooled_cds_risk_preserves_trade_terms_and_resets_market_state() {
    use crate::{Book, RiskPool, Trade};
    let market = Arc::new(market());
    let trades: Vec<_> = (0..555)
        .map(|i| {
            let mut c = cds_on(ENTITY, f64::from(i % 13) * 0.001);
            if i % 5 == 1 {
                c.fixed_recovery = None;
            }
            if i % 5 == 2 {
                c.accrual_on_default = crate::instruments::credit::AccrualOnDefault::Halfway;
            }
            if i % 5 == 3 {
                c.fixed_recovery = Some(0.23);
            }
            if i % 5 == 4 {
                c.cash_settlement = Some(c.effective);
            }
            c.upfront = f64::from(i % 7) * 0.0001;
            Trade::new(
                format!("cds-{i}"),
                AnyInstrument::Cds(c),
                if i % 3 == 0 { -1. } else { 1. },
            )
        })
        .collect();
    let book = Arc::new(Book::of(trades));
    let mut tape = Tape::empty();
    let (pv, gradient) = risk_with(&market, &mut tape, |v| {
        let mut sum = Adjoint::from(0.);
        for trade in book.trades() {
            sum += v.npv(trade)?;
        }
        Ok(sum)
    })
    .unwrap();
    assert_eq!(book.npv_on(&market).unwrap().to_bits(), pv.to_bits());
    for budget in [4096, 4_194_304] {
        let mut pool = RiskPool::new(3, budget).unwrap();
        let (price, actual) = pool.risk_on(&book, &market).unwrap();
        assert_eq!(price.to_bits(), pv.to_bits());
        assert_eq!(actual.len(), gradient.len());
        for entry in gradient.entries() {
            let diff = actual.get(&entry.id).unwrap() - entry.value;
            assert!(diff.abs() <= 1e-7 + 1e-11 * entry.value.abs(), "{diff}");
        }
        let empty = Arc::new(MarketContext::new(r()));
        let failure = pool.risk_on(&book, &empty).unwrap_err();
        assert!(failure.to_string().contains("cds-0"), "{failure}");
        let (_, again) = pool.risk_on(&book, &market).unwrap();
        let (_, one) = RiskPool::new(1, budget)
            .unwrap()
            .risk_on(&book, &market)
            .unwrap();
        assert_eq!(actual.entries(), again.entries());
        assert_eq!(actual.entries(), one.entries());
    }
}
