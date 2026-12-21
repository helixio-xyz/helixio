//! Expected cashflows of a homogeneous fixed-rate mortgage pool.
//! Prepayment is exogenous. Curve moves discount the same projected principal.

use crate::cashflows::{
    coupons::{AnyCoupon, FixedRateCoupon, Redemption},
    legs::Leg,
};
use crate::market::context::CollateralSpec;
use crate::statics::money::Currency;
use crate::{BusinessDayConvention, Calendar, DayCountFraction, Direction, Frequency};
use jiff::civil::Date;

/// Annual prepayment assumptions. CPR is a fraction and PSA is a percentage.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Prepayment {
    /// Constant annual conditional prepayment rate in [0, 1].
    Cpr(f64),
    /// 100 means the standard ramp of 20 bp per loan month up to 6% CPR.
    Psa(f64),
}

/// Projection rules. The default is a monthly pool with equal coupon periods.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MortgageConventions {
    /// Payment frequency in whole months. Stub periods are unsupported.
    pub frequency: Frequency,
    /// Investor interest basis on unadjusted dates. None uses equal periods.
    pub day_count: Option<DayCountFraction>,
    /// Optional holiday calendar code. Defaults to weekends only.
    pub payment_calendar: Option<String>,
    /// Applied after the contractual delay.
    pub payment_convention: BusinessDayConvention,
    /// Allow an extra initial month with PSA age one repeated.
    pub same_month: bool,
}

impl Default for MortgageConventions {
    fn default() -> Self {
        Self {
            frequency: Frequency::Monthly,
            day_count: None,
            payment_calendar: None,
            payment_convention: BusinessDayConvention::Unadjusted,
            same_month: false,
        }
    }
}

impl MortgageConventions {
    pub(crate) fn months(&self) -> Result<u32, MortgageError> {
        match self.frequency {
            Frequency::Monthly => Ok(1),
            Frequency::BiMonthly => Ok(2),
            Frequency::Quarterly => Ok(3),
            Frequency::SemiAnnual => Ok(6),
            Frequency::Annual => Ok(12),
            _ => Err(MortgageError::Frequency),
        }
    }
}

impl Prepayment {
    fn cpr(self, age: u32) -> f64 {
        match self {
            Self::Cpr(c) => c,
            Self::Psa(p) => (p / 100.0 * (0.002 * f64::from(age.min(30)))).min(1.0),
        }
    }

    pub(crate) fn period_speed(self, age: u32, months: u32, uplift: f64) -> f64 {
        let log_survival: f64 = (0..months)
            .map(|i| {
                let cpr = (self.cpr(age.saturating_sub(i).max(1)) + uplift).min(1.);
                (-cpr).ln_1p()
            })
            .sum();
        -(log_survival / 12.).exp_m1()
    }
}

/// Contract as of the beginning of the first projected accrual period.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MortgageTerms {
    /// Pool currency, also the collateral currency.
    pub currency: Currency,
    /// First accrual start. Monthly dates use this day, clamped in shorter months.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub start: Date,
    /// Original loan term in months.
    pub original_months: u32,
    /// Months left. Original minus remaining gives seasoning.
    pub remaining_months: u32,
    /// Original principal in currency units.
    pub original_balance: f64,
    /// Current balance divided by original principal.
    pub factor: f64,
    /// Weighted average annual loan coupon, decimal.
    pub wac: f64,
    /// Annual coupon delivered to holders after fees, decimal.
    pub pass_through: f64,
    /// Calendar days after each unadjusted due date.
    pub delay_days: u32,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct Period {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub(crate) due: Date,
    pub(crate) accrual: f64,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub(crate) pay: Date,
    pub(crate) age: u32,
    pub(crate) opening: f64,
    pub(crate) interest: f64,
    pub(crate) scheduled: f64,
    pub(crate) prepaid: f64,
    pub(crate) closing: f64,
    pub(crate) cpr: f64,
    pub(crate) smm: f64,
}

// Derived data is excluded from persistence and economic equality.
#[derive(Clone, Debug, Default)]
pub(crate) struct LifeCache(pub(crate) std::sync::OnceLock<Vec<f64>>);
impl PartialEq for LifeCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// A received pass-through. Legs in order are interest, scheduled principal
/// and voluntary principal. Each has one row per surviving payment month.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MortgagePool {
    pub(crate) terms: MortgageTerms,
    pub(crate) conventions: MortgageConventions,
    pub(crate) assumption: Prepayment,
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) life: LifeCache,
    pub(crate) collateral: CollateralSpec,
    pub(crate) flows: Vec<Period>,
    legs: [Leg; 3],
}

/// Why a mortgage pool could not be built from its terms, or read at a
/// settlement date.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum MortgageError {
    /// The remaining term is zero, or longer than the original.
    Months {
        /// The original term, in months.
        original: u32,
        /// The remaining term, in months.
        remaining: u32,
    },
    /// The original balance is not positive and finite, or the factor is
    /// outside `(0, 1]`.
    Balance {
        /// The original balance.
        original_balance: f64,
        /// The pool factor.
        factor: f64,
    },
    /// The coupons are not finite annual decimals with
    /// `0 <= pass_through <= wac`.
    Coupons {
        /// The weighted-average coupon.
        wac: f64,
        /// The pass-through rate.
        pass_through: f64,
    },
    /// A CPR outside `[0, 1]`.
    Cpr(f64),
    /// A PSA speed that is negative or not finite.
    Psa(f64),
    /// A month's due date falls outside the calendar.
    DueDate,
    /// A month's payment date falls outside the calendar.
    PaymentDate,
    /// A month's payment is not a finite amount.
    Overflow,
    /// The pool has repaid in full by the settlement date.
    NoPrincipalLeft,
    /// A yield that is not finite, or at or below -1200%.
    Yield,
    /// A price that is not finite and positive.
    Price,
    /// The yield asked for gives no finite positive price.
    PriceOutOfRange,
    /// No yield reprices the pool to the price asked for.
    YieldNotFound,
    /// The yield search did not converge.
    YieldNotSolved,
    /// `same_month` without one extra remaining month.
    SameMonthTerm,
    /// A payment frequency that is not a whole number of months.
    Frequency,
    /// A term that is not whole payment periods, or `same_month` off a monthly frequency.
    PaymentPeriods,
    /// A payment calendar the library does not know.
    PaymentCalendar,
    /// Payment dates that do not increase.
    PaymentDates,
    /// An accrual that is not a finite nonnegative amount.
    Accrual,
    /// A bond-equivalent yield that is not finite, or at or below -200%.
    BondEquivalentYield,
    /// A yield asked for with no time left to discount over.
    DiscountTime,
    /// A settlement date before the pool starts.
    SettlementBeforeStart,
    /// No due date falls after settlement.
    NoDueDates,
    /// A yield the compounding conversion cannot represent.
    CompoundingDomain,
}

impl std::fmt::Display for MortgageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Months {
                original,
                remaining,
            } => write!(
                f,
                "remaining_months must be positive and no greater than original_months, got {remaining} of {original}"
            ),
            Self::Balance {
                original_balance,
                factor,
            } => write!(
                f,
                "original_balance must be positive and finite and factor in (0,1], got {original_balance} and {factor}"
            ),
            Self::Coupons { wac, pass_through } => write!(
                f,
                "require finite annual decimal coupons with 0 <= pass_through <= wac, got pass_through {pass_through} and wac {wac}"
            ),
            Self::Cpr(cpr) => write!(f, "CPR must be in [0,1], got {cpr}"),
            Self::Psa(psa) => write!(f, "PSA must be finite and nonnegative, got {psa}"),
            Self::DueDate => f.write_str("mortgage due date out of range"),
            Self::PaymentDate => f.write_str("mortgage payment date out of range"),
            Self::Overflow => f.write_str("mortgage payment overflow"),
            Self::NoPrincipalLeft => f.write_str("mortgage has no principal left at settlement"),
            Self::Yield => f.write_str("annual_yield must be finite and above -12"),
            Self::Price => f.write_str("price must be finite and positive"),
            Self::PriceOutOfRange => f.write_str("mortgage price out of range"),
            Self::YieldNotFound => f.write_str("mortgage yield failed to reprice"),
            Self::YieldNotSolved => f.write_str("mortgage yield could not be solved"),
            Self::SameMonthTerm => f.write_str("same_month requires one extra remaining month"),
            Self::Frequency => f.write_str("mortgage frequency must be in whole months"),
            Self::PaymentPeriods => {
                f.write_str("require whole payment periods and monthly frequency for same_month")
            }
            Self::PaymentCalendar => f.write_str("unknown mortgage payment calendar"),
            Self::PaymentDates => f.write_str("mortgage payment dates must increase"),
            Self::Accrual => f.write_str("invalid mortgage accrual"),
            Self::BondEquivalentYield => {
                f.write_str("bond-equivalent yield must be finite and above -2")
            }
            Self::DiscountTime => f.write_str("mortgage yield requires positive discount time"),
            Self::SettlementBeforeStart => f.write_str("settlement precedes mortgage start"),
            Self::NoDueDates => f.write_str("no future mortgage due dates"),
            Self::CompoundingDomain => f.write_str("mortgage yield outside compounding domain"),
        }
    }
}

impl std::error::Error for MortgageError {}

impl MortgageTerms {
    fn validate(self, assumption: Prepayment, same_month: bool) -> Result<(), MortgageError> {
        if self.original_months == 0
            || self.remaining_months == 0
            || (!same_month && self.remaining_months > self.original_months)
        {
            return Err(MortgageError::Months {
                original: self.original_months,
                remaining: self.remaining_months,
            });
        }
        if same_month && self.original_months.checked_add(1) != Some(self.remaining_months) {
            return Err(MortgageError::SameMonthTerm);
        }
        if !(self.original_balance.is_finite()
            && self.original_balance > 0.0
            && self.factor > 0.0
            && self.factor <= 1.0
            && self.original_balance * self.factor > 0.0)
        {
            return Err(MortgageError::Balance {
                original_balance: self.original_balance,
                factor: self.factor,
            });
        }
        if !(self.wac.is_finite() && self.pass_through >= 0.0 && self.pass_through <= self.wac) {
            return Err(MortgageError::Coupons {
                wac: self.wac,
                pass_through: self.pass_through,
            });
        }
        match assumption {
            Prepayment::Cpr(c) if !(0.0..=1.0).contains(&c) => return Err(MortgageError::Cpr(c)),
            Prepayment::Psa(p) if !p.is_finite() || p < 0.0 => {
                return Err(MortgageError::Psa(p));
            }
            _ => {}
        }
        self.dates(self.remaining_months)?;
        Ok(())
    }

    fn dates(self, n: u32) -> Result<(Date, Date), MortgageError> {
        let due = jiff::Span::new()
            .try_months(n)
            .and_then(|span| self.start.checked_add(span))
            .map_err(|_| MortgageError::DueDate)?;
        let pay = jiff::Span::new()
            .try_days(self.delay_days)
            .and_then(|span| due.checked_add(span))
            .map_err(|_| MortgageError::PaymentDate)?;
        Ok((due, pay))
    }

    fn project(
        self,
        assumption: Prepayment,
        rules: &MortgageConventions,
    ) -> Result<Vec<Period>, MortgageError> {
        self.validate(assumption, rules.same_month)?;
        let step = rules.months()?;
        if !self.remaining_months.is_multiple_of(step) || (rules.same_month && step != 1) {
            return Err(MortgageError::PaymentPeriods);
        }
        let calendar: std::sync::Arc<dyn Calendar> = match &rules.payment_calendar {
            Some(code) => crate::calendar(code).map_err(|_| MortgageError::PaymentCalendar)?,
            None => std::sync::Arc::new(crate::WeekendsOnly),
        };
        let mut opening = self.original_balance * self.factor;
        let frequency = 12. / f64::from(step);
        let r = self.wac / frequency;
        let mut flows = Vec::new();
        let mut start = self.start;
        let mut previous = self.start;
        for n in 1..=self.remaining_months / step {
            let month = n * step;
            let age = self
                .original_months
                .saturating_sub(self.remaining_months - month)
                .max(1);
            let (due, delayed) = self.dates(month)?;
            let pay = calendar.adjust(delayed, rules.payment_convention);
            if pay <= previous {
                return Err(MortgageError::PaymentDates);
            }
            previous = pay;
            let accrual = rules
                .day_count
                .map_or(1. / frequency, |dc| dc.year_fraction(start, due));
            if !accrual.is_finite() || accrual <= 0. {
                return Err(MortgageError::Accrual);
            }
            start = due;
            let cpr = assumption.cpr(age);
            let smm = -((-cpr).ln_1p() / 12.0).exp_m1();
            let speed = if step == 1 {
                smm
            } else {
                assumption.period_speed(age, step, 0.)
            };
            let left = f64::from(self.remaining_months / step - n + 1);
            // Principal portion of the level payment, recalculated for survivors.
            let scheduled = if month == self.remaining_months {
                opening
            } else if r == 0.0 {
                opening / left
            } else {
                opening * (r / (left * r.ln_1p()).exp_m1()).min(1.0)
            };
            let after = opening - scheduled;
            let prepaid = after * speed;
            let closing = after - prepaid;
            let interest = opening
                * rules.day_count.map_or(self.pass_through / frequency, |_| {
                    self.pass_through * accrual
                });
            if !(interest + scheduled + prepaid).is_finite() {
                return Err(MortgageError::Overflow);
            }
            flows.push(Period {
                due,
                accrual,
                pay,
                age,
                opening,
                interest,
                scheduled,
                prepaid,
                closing,
                cpr,
                smm,
            });
            if closing == 0.0 {
                break;
            }
            opening = closing;
        }
        Ok(flows)
    }
}

impl MortgagePool {
    /// Build a monthly schedule. Full prepayment ends the pool immediately.
    ///
    /// # Errors
    /// Invalid terms, prepayment speed, date or unrepresentable cashflow.
    pub fn new(terms: MortgageTerms, assumption: Prepayment) -> Result<Self, MortgageError> {
        Self::with_conventions(terms, assumption, MortgageConventions::default())
    }

    /// Build a pass-through using explicit projection conventions.
    ///
    /// # Errors
    /// Invalid terms, calendar, payment schedule or cashflows.
    pub fn with_conventions(
        terms: MortgageTerms,
        assumption: Prepayment,
        conventions: MortgageConventions,
    ) -> Result<Self, MortgageError> {
        let flows = terms.project(assumption, &conventions)?;
        let currency = terms.currency;
        let mut components = [Vec::new(), Vec::new(), Vec::new()];
        let mut start = terms.start;
        for f in &flows {
            let payment_ordinal = crate::dates::ordinal(f.pay);
            components[0].push(AnyCoupon::Fixed(FixedRateCoupon {
                accrual_start: start,
                accrual_end: f.due,
                payment_date: f.pay,
                payment_ordinal,
                notional: f.opening,
                fixed_rate: terms.pass_through,
                accrual: f.accrual,
                day_count: conventions.day_count.unwrap_or(DayCountFraction::Thirty360),
                currency,
            }));
            for (leg, amount) in [(1, f.scheduled), (2, f.prepaid)] {
                components[leg].push(AnyCoupon::Redemption(Redemption {
                    payment_date: f.pay,
                    payment_ordinal,
                    amount,
                    currency,
                }));
            }
            start = f.due;
        }
        Ok(Self {
            life: LifeCache::default(),
            terms,
            conventions,
            assumption,
            collateral: CollateralSpec::Currency(currency),
            flows,
            legs: components.map(|v| Leg::new(v, Direction::Receive)),
        })
    }

    /// Reproject from the same initial balance, age and coupons.
    ///
    /// # Errors
    /// As for [Self::new].
    pub fn mortgage_scenario(&self, assumption: Prepayment) -> Result<Self, MortgageError> {
        Self::with_conventions(self.terms, assumption, self.conventions.clone())
    }
}

impl super::Product for MortgagePool {
    fn currency(&self) -> Currency {
        self.terms.currency
    }
    fn legs(&self) -> Option<Vec<&Leg>> {
        Some(self.legs.iter().collect())
    }
    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        vec![("start", self.terms.start)]
    }
    fn final_payment_date(&self) -> Option<Date> {
        self.flows.last().map(|f| f.pay)
    }
}

/// Convert an annual nominal monthly yield to a semiannual bond-equivalent yield.
///
/// # Errors
/// Invalid input or unrepresentable yield.
pub fn mortgage_bond_equivalent_yield(monthly: f64) -> Result<f64, MortgageError> {
    convert_yield(monthly, 12., 2.)
}

/// Convert a semiannual bond-equivalent yield to an annual nominal monthly yield.
///
/// # Errors
/// Invalid input or unrepresentable yield.
pub fn mortgage_monthly_yield(bond_equivalent: f64) -> Result<f64, MortgageError> {
    convert_yield(bond_equivalent, 2., 12.)
}

fn convert_yield(y: f64, from: f64, to: f64) -> Result<f64, MortgageError> {
    let converted = to * ((from / to) * (y / from).ln_1p()).exp_m1();
    if y > -from && converted.is_finite() && converted > -to {
        Ok(converted)
    } else {
        Err(MortgageError::CompoundingDomain)
    }
}
