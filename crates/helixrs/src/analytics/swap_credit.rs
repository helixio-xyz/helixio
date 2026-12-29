//! Standalone bilateral CVA and DVA of an uncollateralised vanilla swap.
//!
//! The clean value ignores default. This report prices what default can cost
//! each party, from options the library already values: at a fixed-leg boundary
//! the right to walk away from a remaining swap that has turned against us is a
//! swaption struck at the contractual coupon.
//!
//! # Method
//!
//! Default is watched over the intervals between fixed-leg boundaries, from the
//! valuation date to the last payment. Each interval holds the exposure at its
//! **start**:
//!
//! - The first interval holds today's clean value, positive or negative. It
//!   carries the coupon under way, so a published reset, the overnight rates
//!   accrued so far and a front stub enter at their known amounts.
//! - Every later interval holds the European payer and receiver swaptions that
//!   expire at its start into the coupons not yet begun, at the contractual
//!   fixed rate and the currency's swaption vols.
//!
//! A swaption's value is already discounted to the valuation date, so no
//! further discount factor is applied. For a swap paying fixed the payer is the
//! positive exposure; for one receiving fixed, the receiver is.
//!
//! Default intensities are independent of rates and of each other, and constant
//! within an interval, as in
//! [`ExposureProfile::adjustments`](super::exposure::ExposureProfile::adjustments).
//! CVA counts a counterparty default only while we survive and DVA ours only
//! while the counterparty does, so the first default closes the trade.
//! Simultaneous default is ignored. [`LIMITATIONS`] lists what else is.

use std::fmt;

use jiff::civil::Date;

use super::exposure::{MarginAgreement, mean_joint_survival};
use crate::cashflows::coupons::{AnyCoupon, Direction};
use crate::cashflows::legs::{Accumulation, Leg};
use crate::curves::survival::SurvivalProbability;
use crate::instruments::AnyInstrument;
use crate::instruments::rates::{OvernightIndexedSwap, VanillaSwap};
use crate::instruments::swaptions::{EuropeanSwaption, SwaptionUnderlying};
use crate::market::context::PricingError;
use crate::market::frame::{Column, Records};
use crate::market::store::{MarketContext, MarketView};
use crate::statics::conventions::Side;
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::money::Currency;

/// When default is observed, as a report states it.
pub const DEFAULT_CONVENTION: &str = "Default is observed between fixed-leg boundaries, from the \
     valuation date to the last payment. Each interval holds the exposure at its start. Default \
     intensities are constant within an interval.";

/// What the approximation leaves out, one statement each.
pub const LIMITATIONS: &[&str] = &[
    "First-to-default is included: each party's default counts only while the other survives.",
    "Simultaneous default of both parties is ignored.",
    "Default is independent of interest rates, so there is no wrong-way or right-way risk.",
    "The trade stands alone and unsecured: no netting, margin or other collateral.",
    "Closeout is at the clean value, with no replacement cost or funding adjustment.",
    "Exposure is held from the start of each interval, so its moves inside one are not seen.",
    "The first interval holds today's clean value and gives it no volatility.",
    "A coupon that has ended but is not yet paid at a later boundary is left out there.",
    "A floating spread is read as part of the forward swap rate the volatility applies to.",
];

/// The terms a report is asked under. Every field is stated by the caller:
/// a swap's own collateral only names its discount curve, so it cannot say
/// whether the trade is secured or netted.
#[derive(Clone, Debug)]
pub struct CreditAdjustmentRequest<'a> {
    /// Whose books the values are signed for, by the name of its credit curve.
    pub reporting_party: CreditCurveId,
    /// The other party, by the name of its credit curve.
    pub counterparty: CreditCurveId,
    /// The share of a claim on the reporting party recovered on its default,
    /// in `[0, 1]`; `None` reads the recovery pinned with its curve.
    pub own_recovery: Option<f64>,
    /// As `own_recovery`, for a claim on the counterparty.
    pub counterparty_recovery: Option<f64>,
    /// The margin agreement over the trade. Only `None`, unsecured, is
    /// supported; anything else is refused.
    pub margin: Option<&'a MarginAgreement>,
    /// The other trades closed out net with this one. Only an empty list is
    /// supported; anything else is refused.
    pub netted_with: &'a [AnyInstrument],
}

impl CreditAdjustmentRequest<'_> {
    /// The same request made by the other party.
    #[must_use]
    pub fn reversed(&self) -> Self {
        Self {
            reporting_party: self.counterparty.clone(),
            counterparty: self.reporting_party.clone(),
            own_recovery: self.counterparty_recovery,
            counterparty_recovery: self.own_recovery,
            margin: self.margin,
            netted_with: self.netted_with,
        }
    }
}

/// A credit adjustment that cannot be reported.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CreditAdjustmentError {
    /// The instrument is not a fixed-for-floating single-currency swap.
    NotAVanillaSwap {
        /// The product given.
        product: &'static str,
    },
    /// The request states a margin agreement.
    Margined,
    /// The request nets the trade with others.
    Netted,
    /// The trade discounts under a CSA in another currency.
    CrossCurrencyCollateral {
        /// The trade's discount key.
        collateral: String,
    },
    /// Both parties are the same credit.
    SameParty {
        /// The credit named twice.
        credit: CreditCurveId,
    },
    /// A recovery is outside `[0, 1]`.
    Recovery {
        /// The credit it is for.
        credit: CreditCurveId,
        /// The recovery given.
        recovery: f64,
    },
    /// The swap's coupons are outside what the swaptions can represent.
    UnsupportedSchedule {
        /// What is not supported.
        reason: &'static str,
        /// The date it was found at, where it has one.
        date: Option<Date>,
    },
    /// An input is missing from the market, or a valuation refused.
    Pricing(PricingError),
}

impl fmt::Display for CreditAdjustmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAVanillaSwap { product } => write!(
                f,
                "credit adjustments take a fixed-for-floating swap, not a {product}"
            ),
            Self::Margined => write!(
                f,
                "credit adjustments are for an uncollateralised swap: a margin agreement is not \
                 supported, so margin must be None"
            ),
            Self::Netted => write!(
                f,
                "credit adjustments are for one standalone swap: netting with other trades is \
                 not supported, so netted_with must be empty"
            ),
            Self::CrossCurrencyCollateral { collateral } => write!(
                f,
                "credit adjustments are for an uncollateralised swap: this one discounts under \
                 the CSA {collateral}"
            ),
            Self::SameParty { credit } => write!(
                f,
                "the reporting party and the counterparty are both {credit}; their defaults \
                 must be independent"
            ),
            Self::Recovery { credit, recovery } => write!(
                f,
                "the recovery on {credit} must be in [0, 1], not {recovery}"
            ),
            Self::UnsupportedSchedule { reason, date } => {
                write!(f, "unsupported swap schedule: {reason}")?;
                date.map_or(Ok(()), |d| write!(f, " ({d})"))
            }
            Self::Pricing(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for CreditAdjustmentError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Pricing(e) => Some(e),
            _ => None,
        }
    }
}

impl From<PricingError> for CreditAdjustmentError {
    fn from(e: PricingError) -> Self {
        Self::Pricing(e)
    }
}

fn unsupported(reason: &'static str, date: Option<Date>) -> CreditAdjustmentError {
    CreditAdjustmentError::UnsupportedSchedule { reason, date }
}

/// One default interval. Amounts are present values in the swap's currency.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CreditInterval {
    /// Where the interval starts and its exposure is measured.
    pub start: Date,
    /// Where it ends.
    pub end: Date,
    /// What the counterparty is expected to owe, never negative.
    pub positive_exposure: f64,
    /// What the reporting party is expected to owe, as a magnitude.
    pub negative_exposure: f64,
    /// Probability that the counterparty defaults here, and first.
    pub counterparty_default: f64,
    /// Probability that the reporting party defaults here, and first.
    pub own_default: f64,
    /// Expected loss on the counterparty's default, a positive cost.
    pub cva: f64,
    /// Expected benefit on own default, a positive amount.
    pub dva: f64,
}

/// The clean and credit-adjusted value of one swap, with the assumptions and
/// the intervals they were built from. See the [module](self) for the method.
#[derive(Clone, Debug, PartialEq)]
pub struct SwapCreditAdjustments {
    /// The valuation date.
    pub as_of: Date,
    /// Whose books the values are signed for, and its credit curve.
    pub reporting_party: CreditCurveId,
    /// The other party, and its credit curve.
    pub counterparty: CreditCurveId,
    /// The recovery applied on the reporting party's default.
    pub own_recovery: f64,
    /// The recovery applied on the counterparty's default.
    pub counterparty_recovery: f64,
    /// The currency of every amount.
    pub currency: Currency,
    /// The key of the discount curve, as the market lists it.
    pub discount_curve: String,
    /// The contractual fixed rate, the strike of every swaption.
    pub fixed_rate: f64,
    /// The swap's value without default, as a book reports it.
    pub clean_npv: f64,
    /// The default intervals in date order; none once the swap has matured.
    pub intervals: Vec<CreditInterval>,
}

impl SwapCreditAdjustments {
    /// Expected loss on the counterparty's default, a positive cost.
    #[must_use]
    pub fn cva(&self) -> f64 {
        self.intervals.iter().fold(0.0, |sum, i| sum + i.cva)
    }

    /// Expected benefit on own default, a positive amount.
    #[must_use]
    pub fn dva(&self) -> f64 {
        self.intervals.iter().fold(0.0, |sum, i| sum + i.dva)
    }

    /// Clean value less CVA plus DVA.
    #[must_use]
    pub fn adjusted_npv(&self) -> f64 {
        self.clean_npv - self.cva() + self.dva()
    }

    /// One row per default interval, its columns the fields of
    /// [`CreditInterval`].
    #[must_use]
    pub fn records(&self) -> Records {
        let dates = |read: fn(&CreditInterval) -> Date| {
            Column::Date(self.intervals.iter().map(|i| Some(read(i))).collect())
        };
        let numbers = |read: fn(&CreditInterval) -> f64| {
            Column::Number(self.intervals.iter().map(read).collect())
        };
        Records::new(vec![
            ("start", dates(|i| i.start)),
            ("end", dates(|i| i.end)),
            ("positive_exposure", numbers(|i| i.positive_exposure)),
            ("negative_exposure", numbers(|i| i.negative_exposure)),
            ("counterparty_default", numbers(|i| i.counterparty_default)),
            ("own_default", numbers(|i| i.own_default)),
            ("cva", numbers(|i| i.cva)),
            ("dva", numbers(|i| i.dva)),
        ])
    }
}

/// The schedule facts the exposures are built from.
struct Terms {
    fixed_rate: f64,
    pays_fixed: bool,
    /// The fixed periods' starts after the valuation date, ascending.
    boundaries: Vec<Date>,
    /// The last payment of either leg.
    horizon: Date,
}

/// The accrual periods of a leg, refused unless they tile without a gap.
fn periods(leg: &Leg) -> Result<Vec<(Date, Date)>, CreditAdjustmentError> {
    let mut out: Vec<(Date, Date)> = Vec::with_capacity(leg.coupons().len());
    for coupon in leg.coupons() {
        let (Some(start), Some(end)) = (coupon.accrual_start(), coupon.accrual_end()) else {
            return Err(unsupported(
                "a leg exchanges principal",
                Some(coupon.payment_date()),
            ));
        };
        if start >= end || out.last().is_some_and(|(_, last)| *last != start) {
            return Err(unsupported(
                "a leg's accrual periods do not follow on from each other",
                Some(start),
            ));
        }
        if coupon.payment_date() < end {
            return Err(unsupported(
                "a coupon is paid before its accrual ends",
                Some(coupon.payment_date()),
            ));
        }
        out.push((start, end));
    }
    if out.is_empty() {
        return Err(unsupported("a leg has no coupons", None));
    }
    Ok(out)
}

/// Refuses fixed coupons that do not share one rate, the swaptions' strike.
fn check_fixed(coupons: &[AnyCoupon]) -> Result<(), CreditAdjustmentError> {
    let mut rate: Option<f64> = None;
    for coupon in coupons {
        let AnyCoupon::Fixed(c) = coupon else {
            return Err(unsupported(
                "the fixed leg carries a coupon that is not fixed",
                coupon.accrual_start(),
            ));
        };
        let changed = rate
            .replace(c.fixed_rate)
            .is_some_and(|r| r.to_bits() != c.fixed_rate.to_bits());
        if changed || !c.fixed_rate.is_finite() {
            return Err(unsupported(
                "the fixed rate is not one finite rate",
                Some(c.accrual_start),
            ));
        }
    }
    Ok(())
}

/// Refuses coupons that do not all accrue on one positive notional in
/// `currency`.
fn check_amounts<'a>(
    coupons: impl Iterator<Item = &'a AnyCoupon>,
    currency: Currency,
) -> Result<(), CreditAdjustmentError> {
    let mut notional: Option<f64> = None;
    for coupon in coupons {
        let n = coupon.notional();
        let changed = notional
            .replace(n)
            .is_some_and(|m| m.to_bits() != n.to_bits());
        if changed || !(n.is_finite() && n > 0.0) {
            return Err(unsupported(
                "the notional is not one positive amount on both legs",
                coupon.accrual_start(),
            ));
        }
        if coupon.currency() != currency {
            return Err(unsupported(
                "a coupon is not in the swap's currency",
                coupon.accrual_start(),
            ));
        }
    }
    Ok(())
}

/// Refuses a floating coupon that is not one plain rate plus a spread.
fn check_floating(coupon: &AnyCoupon, as_of: Date) -> Result<(), CreditAdjustmentError> {
    let start = coupon.accrual_start();
    let (gearing, option) = match coupon {
        AnyCoupon::Ibor(c) => {
            if c.fixing_date.is_some_and(|fixing| fixing > c.accrual_start) {
                return Err(unsupported("a floating coupon resets in arrears", start));
            }
            // A stub under way is in the clean value. One still to start
            // would need both of its indices inside a swaption.
            if c.interpolation.is_some() && c.accrual_start > as_of {
                return Err(unsupported(
                    "a floating stub still to start interpolates between two indices",
                    start,
                ));
            }
            (c.gearing, c.payoff.is_some())
        }
        AnyCoupon::Overnight(c) => (
            c.gearing,
            c.payoff.is_some() || c.observation_cap.is_some() || c.observation_floor.is_some(),
        ),
        _ => {
            return Err(unsupported(
                "a floating coupon is neither a term rate nor a compounded overnight rate",
                start,
            ));
        }
    };
    if option {
        return Err(unsupported("a floating coupon carries an option", start));
    }
    if gearing.to_bits() != 1.0_f64.to_bits() {
        return Err(unsupported("a floating coupon is geared", start));
    }
    Ok(())
}

/// The facts of `swap`, or the reason its swaptions would not represent it.
fn terms(swap: &SwaptionUnderlying, as_of: Date) -> Result<Terms, CreditAdjustmentError> {
    let (fixed, floating) = (swap.fixed(), swap.floating());
    let legs = [fixed, floating];
    if legs.iter().any(|l| l.non_deliverable().is_some()) {
        return Err(unsupported("the swap settles in another currency", None));
    }
    if legs
        .iter()
        .any(|l| l.accumulation() != Accumulation::PerCoupon)
    {
        return Err(unsupported("a leg accumulates into one payment", None));
    }
    if fixed.direction() == floating.direction() {
        return Err(unsupported("both legs pay the same way", None));
    }
    let fixed_periods = periods(fixed)?;
    let floating_periods = periods(floating)?;
    let ends = |p: &[(Date, Date)]| (p[0].0, p[p.len() - 1].1);
    if ends(&fixed_periods) != ends(&floating_periods) {
        return Err(unsupported(
            "the legs do not start and end together",
            Some(ends(&floating_periods).0),
        ));
    }

    // What has been paid no longer matters, so terms are compared over the rest.
    let unpaid = |leg: &Leg| -> Vec<AnyCoupon> {
        let left = leg.coupons().iter().filter(|c| c.payment_date() > as_of);
        left.cloned().collect()
    };
    let (fixed_left, floating_left) = (unpaid(fixed), unpaid(floating));
    check_fixed(&fixed_left)?;
    for coupon in &floating_left {
        check_floating(coupon, as_of)?;
    }
    check_amounts(fixed_left.iter().chain(&floating_left), swap.currency())?;

    let boundaries: Vec<Date> = fixed_periods
        .iter()
        .map(|(start, _)| *start)
        .filter(|start| *start > as_of)
        .collect();
    if let Some(split) = boundaries
        .iter()
        .find(|b| !floating_periods.iter().any(|(start, _)| start == *b))
    {
        return Err(unsupported(
            "a floating period runs across a fixed-leg boundary",
            Some(*split),
        ));
    }
    // A payment still due one boundary later would be missing from a whole
    // interval's exposure rather than from the few days of a usual lag.
    for coupon in fixed_left.iter().chain(&floating_left) {
        let next = boundaries
            .iter()
            .find(|b| coupon.accrual_end().is_some_and(|end| **b > end));
        if next.is_some_and(|b| coupon.payment_date() >= *b) {
            return Err(unsupported(
                "a coupon is paid after the next fixed-leg boundary",
                Some(coupon.payment_date()),
            ));
        }
    }
    let last = |leg: &Leg| leg.coupons().iter().map(AnyCoupon::payment_date).max();
    Ok(Terms {
        fixed_rate: fixed
            .coupons()
            .iter()
            .rev()
            .find_map(AnyCoupon::contract_rate)
            .ok_or_else(|| unsupported("the fixed leg carries a coupon that is not fixed", None))?,
        pays_fixed: fixed.direction() == Direction::Pay,
        boundaries,
        horizon: last(fixed).max(last(floating)).unwrap_or(as_of),
    })
}

/// The swap left to run from `start`: every coupon accruing from it on.
fn remaining(swap: &SwaptionUnderlying, start: Date) -> SwaptionUnderlying {
    let tail = |leg: &Leg| {
        let coupons = leg
            .coupons()
            .iter()
            .filter(|c| c.accrual_start().is_some_and(|s| s >= start))
            .cloned()
            .collect();
        Leg::new(coupons, leg.direction())
    };
    let (fixed, floating) = (tail(swap.fixed()), tail(swap.floating()));
    let (currency, index) = (swap.currency(), swap.index());
    let collateral = swap.collateral().clone();
    match swap {
        SwaptionUnderlying::Ois(_) => SwaptionUnderlying::Ois(OvernightIndexedSwap::new(
            fixed, floating, currency, index, collateral,
        )),
        SwaptionUnderlying::Vanilla(_) | SwaptionUnderlying::Nonstandard(..) => {
            SwaptionUnderlying::Vanilla(VanillaSwap::new(
                fixed, floating, currency, index, collateral,
            ))
        }
    }
}

/// The positive and negative exposure of the swap left at `start`, both
/// already discounted to the valuation date.
fn option_exposures(
    view: &MarketView<'_, f64>,
    swap: &SwaptionUnderlying,
    terms: &Terms,
    start: Date,
) -> Result<(f64, f64), CreditAdjustmentError> {
    let left = remaining(swap, start);
    let value = |side: Side| -> Result<f64, CreditAdjustmentError> {
        let option = EuropeanSwaption::new(left.clone(), start, terms.fixed_rate, side)
            .map_err(|_| unsupported("no swaption expires into the remaining swap", Some(start)))?;
        Ok(view.npv(&option)?)
    };
    let (payer, receiver) = (value(Side::Payer)?, value(Side::Receiver)?);
    Ok(if terms.pays_fixed {
        (payer, receiver)
    } else {
        (receiver, payer)
    })
}

/// The recovery stated for `credit`, or the one pinned with its curve.
fn recovery(
    credit: &CreditCurveId,
    stated: Option<f64>,
    pinned: Option<f64>,
) -> Result<f64, CreditAdjustmentError> {
    let recovery = stated
        .or(pinned)
        .ok_or_else(|| PricingError::MissingRecovery {
            credit: credit.clone(),
        })?;
    if (0.0..=1.0).contains(&recovery) {
        Ok(recovery)
    } else {
        Err(CreditAdjustmentError::Recovery {
            credit: credit.clone(),
            recovery,
        })
    }
}

/// CVA, DVA and credit-adjusted value of one standalone, uncollateralised
/// swap, beside its clean value. The [module](self) gives the method and
/// [`LIMITATIONS`] what it leaves out. Nothing is stored on `market` or `swap`,
/// so a book's clean value does not change.
///
/// The market holds the swap's curves and fixings, the survival curve of each
/// party and, while a fixed period is still to start, the currency's swaption
/// vols.
///
/// # Errors
/// [`CreditAdjustmentError`] for a margined or netted request, a swap outside
/// the approximation, an invalid recovery, or a missing input by its name.
pub fn swap_credit_adjustments(
    market: &MarketContext,
    swap: &AnyInstrument,
    request: &CreditAdjustmentRequest<'_>,
) -> Result<SwapCreditAdjustments, CreditAdjustmentError> {
    if request.margin.is_some() {
        return Err(CreditAdjustmentError::Margined);
    }
    if !request.netted_with.is_empty() {
        return Err(CreditAdjustmentError::Netted);
    }
    if request.reporting_party == request.counterparty {
        return Err(CreditAdjustmentError::SameParty {
            credit: request.counterparty.clone(),
        });
    }
    let underlying = match swap {
        AnyInstrument::Vanilla(s) => SwaptionUnderlying::Vanilla(s.clone()),
        AnyInstrument::Ois(s) => SwaptionUnderlying::Ois(s.clone()),
        other => {
            return Err(CreditAdjustmentError::NotAVanillaSwap {
                product: other.product_name(),
            });
        }
    };
    let collateral = underlying.collateral();
    if collateral.parts().is_some() && !collateral.is_own_collateral() {
        return Err(CreditAdjustmentError::CrossCurrencyCollateral {
            collateral: collateral.to_string(),
        });
    }
    let as_of = market.as_of().ok_or(PricingError::Undated)?;
    let terms = terms(&underlying, as_of)?;

    let (own_curve, own_pinned) = market.credit_curve(&request.reporting_party)?;
    let (other_curve, other_pinned) = market.credit_curve(&request.counterparty)?;
    let own_recovery = recovery(&request.reporting_party, request.own_recovery, own_pinned)?;
    let counterparty_recovery = recovery(
        &request.counterparty,
        request.counterparty_recovery,
        other_pinned,
    )?;

    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let clean_npv = swap.npv(market)?;

    let mut intervals = Vec::new();
    if terms.horizon > as_of {
        let (own, other) = (own_curve.view::<f64>(), other_curve.view::<f64>());
        // Survival is read given both parties are alive on the valuation date.
        let base = [
            other.log_survival(as_of).map_err(PricingError::Curve)?,
            own.log_survival(as_of).map_err(PricingError::Curve)?,
        ];
        let mut previous = [0.0_f64; 2];
        let starts = std::iter::once(as_of).chain(terms.boundaries.iter().copied());
        let ends = terms.boundaries.iter().copied().chain([terms.horizon]);
        for (start, end) in starts.zip(ends) {
            let (positive_exposure, negative_exposure) = if start == as_of {
                (clean_npv.max(0.0), (-clean_npv).max(0.0))
            } else {
                option_exposures(&view, &underlying, &terms, start)?
            };
            let next = [
                other.log_survival(end).map_err(PricingError::Curve)? - base[0],
                own.log_survival(end).map_err(PricingError::Curve)? - base[1],
            ];
            // Cumulative hazards over the interval, and the chance both reach it.
            let hazard = [previous[0] - next[0], previous[1] - next[1]];
            let alive =
                (previous[0] + previous[1]).exp() * mean_joint_survival(hazard[0] + hazard[1]);
            let (counterparty_default, own_default) = (alive * hazard[0], alive * hazard[1]);
            intervals.push(CreditInterval {
                start,
                end,
                positive_exposure,
                negative_exposure,
                counterparty_default,
                own_default,
                cva: positive_exposure * counterparty_default * (1.0 - counterparty_recovery),
                dva: negative_exposure * own_default * (1.0 - own_recovery),
            });
            previous = next;
        }
    }
    Ok(SwapCreditAdjustments {
        as_of,
        reporting_party: request.reporting_party.clone(),
        counterparty: request.counterparty.clone(),
        own_recovery,
        counterparty_recovery,
        currency: swap.currency(),
        discount_curve: collateral.to_string(),
        fixed_rate: terms.fixed_rate,
        clean_npv,
        intervals,
    })
}
