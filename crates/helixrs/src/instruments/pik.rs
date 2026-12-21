//! The accretion seam and the fixed-rate payment-in-kind bond.
//!
//! An accreting-principal bond is modelled as **par cashflows on a constant
//! face multiplied by a per-flow ratio**, never as a per-period notional: the
//! face stays scalar and the whole per-100 surface stays on one basis. The
//! inflation-linked bond takes its ratio from a market index; a PIK takes it
//! from a contractual rule — the coupon capitalises into the principal each
//! period instead of paying in cash, so the face grows by `∏(1 + c·τᵢ)` and
//! the single cash event is the accreted redemption at maturity.
//!
//! Because the accretion is contractual it needs **no market data**: every
//! factor is fixed by the bond's own terms, so the accreted face at any date
//! is computable with no curve, and the ratio is passive — it enters the
//! pricing mode as a constant, never as an input.
//!
//! **Quote bases.** Price, yield and accrued are offered on two named bases —
//! per 100 of **accreted** face (the market convention) and per 100 of
//! **par** face — with explicit conversion by the accretion ratio at
//! settlement. No entry point returns a price whose basis a caller must
//! infer.
//!
//! A PIK is not credit-taggable here: the defaulted claim is the accreted
//! face at default, a time-varying notional the recovery kernel does not
//! express, so there is no `issued_by` to misuse. Floating and elective
//! (toggle) capitalisation are not representable by the type at all.

use std::fmt;

use jiff::civil::Date;

use crate::curves::discount::CurveError;
use crate::instruments::bonds::{FixedRateBond, yield_discount};
use crate::market::context::CollateralSpec;
use crate::statics::conventions::{Compounding, Frequency, YieldBasis};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;

/// A payment-in-kind bond that cannot be built.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PikError {
    /// The capitalisation rate is not finite and strictly positive.
    NonPositiveRate,
    /// The underlying bullet could not be built.
    Bond(CurveError),
}

impl fmt::Display for PikError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PikError::NonPositiveRate => {
                write!(
                    f,
                    "a payment-in-kind capitalisation rate must be strictly positive"
                )
            }
            PikError::Bond(e) => write!(f, "payment-in-kind bond: {e}"),
        }
    }
}

impl std::error::Error for PikError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Bond(error) => Some(error),
            _ => None,
        }
    }
}

/// One capitalisation: the coupon rolled into the principal rather than paid,
/// carrying the rate applied and the face it produced. Reported so the
/// accretion is reconstructable from the events; never a cash flow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capitalisation {
    /// The capitalisation date — the date the coupon would otherwise have paid.
    pub date: Date,
    /// The annual rate applied.
    pub rate: f64,
    /// The accrual year fraction for the period ending on `date`.
    pub year_fraction: f64,
    /// The accreted face entering the period.
    pub face_before: f64,
    /// The accreted face leaving it — `face_before · (1 + rate · year_fraction)`.
    pub face_after: f64,
}

impl Capitalisation {
    /// The interest capitalised — `face_after − face_before`.
    #[must_use]
    pub fn amount(&self) -> f64 {
        self.face_after - self.face_before
    }
}

/// A contractual accretion rule: par face grown by the compounded period
/// factors `∏(1 + c·τᵢ)` over the capitalisation dates elapsed to a date.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ContractualAccretion {
    /// Capitalisation dates, ascending — the schedule boundaries after the first.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    dates: Vec<Date>,
    /// Growth factor per capitalisation: `1 + rate · τᵢ`.
    factors: Vec<f64>,
    /// Accrual year fraction per capitalisation.
    taus: Vec<f64>,
    /// The annual capitalisation rate.
    rate: f64,
}

impl ContractualAccretion {
    /// The rule a bullet's own schedule and coupon define: each boundary after
    /// the first is a capitalisation at `1 + coupon · τ` on the period's own
    /// accrual basis.
    #[must_use]
    pub fn from_bond(bond: &FixedRateBond) -> Self {
        let mut dates = Vec::with_capacity(bond.schedule.len().saturating_sub(1));
        let mut factors = Vec::with_capacity(dates.capacity());
        let mut taus = Vec::with_capacity(dates.capacity());
        for w in bond.schedule.windows(2) {
            let tau = bond.period_accrual(w[0], w[1]);
            dates.push(w[1]);
            factors.push(1.0 + bond.coupon * tau);
            taus.push(tau);
        }
        Self {
            dates,
            factors,
            taus,
            rate: bond.coupon,
        }
    }

    /// The annual capitalisation rate.
    #[must_use]
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// The accretion factor at `date`: the product of the growth factors
    /// whose capitalisation date is on or before it. Exactly `1.0` before the
    /// first capitalisation — a bond at issue is at par. Compounded, not
    /// summed: two 5% half-years give `1.05² = 1.050625`.
    #[must_use]
    pub fn factor_at(&self, date: Date) -> f64 {
        self.dates
            .iter()
            .zip(&self.factors)
            .take_while(|(d, _)| **d <= date)
            .map(|(_, f)| f)
            .product()
    }

    /// Every capitalisation on the bond's life, in order, growing `par_face`.
    #[must_use]
    pub fn capitalisations(&self, par_face: f64) -> Vec<Capitalisation> {
        let mut face = par_face;
        self.dates
            .iter()
            .zip(&self.factors)
            .zip(&self.taus)
            .map(|((date, factor), tau)| {
                let before = face;
                face = before * factor;
                Capitalisation {
                    date: *date,
                    rate: self.rate,
                    year_fraction: *tau,
                    face_before: before,
                    face_after: face,
                }
            })
            .collect()
    }
}

/// The closed set of accretion sources a par-flow bond scales by. One variant
/// today; a market-indexed source is the inflation-linked bond's own ratio.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Accretion {
    /// A contractual rule — passive, market-data-free.
    Contractual(ContractualAccretion),
}

impl Accretion {
    /// The accretion factor at `date`.
    #[must_use]
    pub fn factor_at(&self, date: Date) -> f64 {
        match self {
            Accretion::Contractual(c) => c.factor_at(date),
        }
    }

    /// Every capitalisation growing `par_face`.
    #[must_use]
    pub fn capitalisations(&self, par_face: f64) -> Vec<Capitalisation> {
        match self {
            Accretion::Contractual(c) => c.capitalisations(par_face),
        }
    }
}

/// A fixed-rate payment-in-kind bond.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PaymentInKindBond {
    /// The **par** bullet: its coupon is the capitalisation rate, its schedule
    /// the capitalisation dates, its face the par face. It pays nothing in
    /// cash; it states the terms.
    pub bond: FixedRateBond,
    /// The accretion rule the par flows scale by.
    pub accretion: Accretion,
    /// The discounting key.
    pub collateral: CollateralSpec,
    /// A security-spread key composed onto the discounting.
    pub security_spread: Option<String>,
}

impl crate::instruments::Product for PaymentInKindBond {
    fn currency(&self) -> crate::statics::money::Currency {
        self.bond.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

impl PaymentInKindBond {
    /// A PIK capitalising `rate` at `frequency` from `issue` to `maturity` on
    /// `face` of par, collateralised in its own currency.
    ///
    /// # Errors
    /// [`PikError::NonPositiveRate`] for a rate that is not finite and
    /// strictly positive; [`PikError::Bond`] if the bullet cannot be built.
    pub fn new(
        currency: Currency,
        issue: Date,
        maturity: Date,
        rate: f64,
        frequency: Frequency,
        day_count: DayCountFraction,
        face: f64,
    ) -> Result<Self, PikError> {
        if !rate.is_finite() || rate <= 0.0 {
            return Err(PikError::NonPositiveRate);
        }
        let bond =
            FixedRateBond::bullet(currency, issue, maturity, rate, frequency, day_count, face)
                .map_err(PikError::Bond)?;
        let accretion = Accretion::Contractual(ContractualAccretion::from_bond(&bond));
        Ok(Self {
            bond,
            accretion,
            collateral: CollateralSpec::Currency(currency),
            security_spread: None,
        })
    }

    /// Composes the security spread under `key` onto the discounting.
    #[must_use]
    pub fn spread_by(mut self, key: impl Into<String>) -> Self {
        self.security_spread = Some(key.into());
        self
    }

    /// This bond capitalising over boundaries rolled on `calendar` under
    /// `convention`, as
    /// [`FixedRateBond::with_accrual_adjustment`] rolls them. The contractual accretion is rebuilt
    /// on the rolled periods.
    #[must_use]
    pub fn with_accrual_adjustment(
        mut self,
        calendar: std::sync::Arc<dyn crate::statics::calendars::Calendar>,
        convention: crate::statics::conventions::BusinessDayConvention,
    ) -> Self {
        self.bond = self.bond.with_accrual_adjustment(calendar, convention);
        self.accretion = Accretion::Contractual(ContractualAccretion::from_bond(&self.bond));
        self
    }

    /// This bond settling `days` business days on `calendar` after it trades,
    /// by forwarding to its par bullet's
    /// [`with_settlement_lag`](FixedRateBond::with_settlement_lag).
    #[must_use]
    pub fn with_settlement_lag(
        mut self,
        days: i32,
        calendar: std::sync::Arc<dyn crate::statics::calendars::Calendar>,
    ) -> Self {
        self.bond = self.bond.with_settlement_lag(days, calendar);
        self
    }

    /// The date a trade on `trade_date` settles on: the settlement lag walked
    /// from it, never before issue.
    #[must_use]
    pub fn settlement_date(&self, trade_date: Date) -> Date {
        self.bond.settlement_date(trade_date)
    }

    /// The capitalisation boundary dates, issue first.
    #[must_use]
    pub fn schedule(&self) -> &[Date] {
        &self.bond.schedule
    }

    /// Every capitalisation on the bond's life, growing the par face.
    #[must_use]
    pub fn capitalisations(&self) -> Vec<Capitalisation> {
        self.accretion.capitalisations(self.bond.face)
    }

    /// The accretion factor at `date` — `current_face / par face`, and the
    /// conversion factor between the two quote bases.
    #[must_use]
    pub fn accretion_factor(&self, date: Date) -> f64 {
        self.accretion.factor_at(date)
    }

    /// The accreted face at `date`. A face, not a trade notional: reaching
    /// for it as one reintroduces the per-100 ambiguity the ratio avoids.
    #[must_use]
    pub fn current_face(&self, date: Date) -> f64 {
        self.bond.face * self.accretion_factor(date)
    }

    /// The single cash flow per 100 of par face: the accreted redemption at
    /// maturity.
    #[must_use]
    pub fn redemption_per_100(&self) -> f64 {
        100.0 * self.accretion_factor(self.bond.maturity())
    }

    /// Converts a quantity per 100 **accreted** face to per 100 **par** face
    /// at `settlement`.
    #[must_use]
    pub fn to_par_basis(&self, on_accreted_face: f64, settlement: Date) -> f64 {
        on_accreted_face * self.accretion_factor(settlement)
    }

    /// Converts a quantity per 100 **par** face to per 100 **accreted** face
    /// at `settlement`.
    #[must_use]
    pub fn to_accreted_basis(&self, on_par_face: f64, settlement: Date) -> f64 {
        on_par_face / self.accretion_factor(settlement)
    }

    /// Accrued per 100 of **accreted** face: the interest capitalising in the
    /// current period. Between capitalisations the face is constant, so on
    /// its own basis this is the plain coupon accrual.
    #[must_use]
    pub fn accrued_on_accreted_face(&self, settlement: Date) -> f64 {
        self.bond.accrued(settlement)
    }

    /// Accrued per 100 of **par** face — the accreted basis grown by the
    /// accretion in force.
    #[must_use]
    pub fn accrued_on_par_face(&self, settlement: Date) -> f64 {
        self.to_par_basis(self.accrued_on_accreted_face(settlement), settlement)
    }

    /// The year fraction from `settlement` to maturity on the bond's basis.
    fn time_to_maturity(&self, settlement: Date) -> f64 {
        self.bond
            .day_count
            .year_fraction(settlement, self.bond.maturity())
    }

    /// Dirty price per 100 of **par** face at yield `y`: the accreted
    /// redemption discounted at `y` under `basis`.
    #[must_use]
    pub fn dirty_price_on_par_face(&self, y: f64, settlement: Date, basis: YieldBasis) -> f64 {
        let t = self.time_to_maturity(settlement);
        self.redemption_per_100() * yield_discount::<f64>(basis, y, t)
    }

    /// Dirty price per 100 of **accreted** face — the market convention.
    #[must_use]
    pub fn dirty_price_on_accreted_face(&self, y: f64, settlement: Date, basis: YieldBasis) -> f64 {
        self.to_accreted_basis(
            self.dirty_price_on_par_face(y, settlement, basis),
            settlement,
        )
    }

    /// Clean price per 100 of **par** face — dirty less accrued on the same
    /// basis.
    #[must_use]
    pub fn clean_price_on_par_face(&self, y: f64, settlement: Date, basis: YieldBasis) -> f64 {
        self.dirty_price_on_par_face(y, settlement, basis) - self.accrued_on_par_face(settlement)
    }

    /// Clean price per 100 of **accreted** face.
    #[must_use]
    pub fn clean_price_on_accreted_face(&self, y: f64, settlement: Date, basis: YieldBasis) -> f64 {
        self.dirty_price_on_accreted_face(y, settlement, basis)
            - self.accrued_on_accreted_face(settlement)
    }

    /// The yield repricing a dirty price per 100 of **par** face — exact,
    /// since the bond is one flow: the discount factor is inverted in closed
    /// form. Zero at or past maturity.
    #[must_use]
    pub fn yield_from_par_face(&self, dirty: f64, settlement: Date, basis: YieldBasis) -> f64 {
        let t = self.time_to_maturity(settlement);
        if t <= 0.0 {
            return 0.0;
        }
        let df = dirty / self.redemption_per_100();
        let per_year = basis.per_year;
        match basis.compounding {
            Compounding::Compounded => per_year * (df.powf(-1.0 / (per_year * t)) - 1.0),
            Compounding::Continuous => -df.ln() / t,
            Compounding::Simple => (1.0 / df - 1.0) / t,
        }
    }

    /// The yield repricing a dirty price per 100 of **accreted** face.
    #[must_use]
    pub fn yield_from_accreted_face(&self, dirty: f64, settlement: Date, basis: YieldBasis) -> f64 {
        self.yield_from_par_face(self.to_par_basis(dirty, settlement), settlement, basis)
    }
}
