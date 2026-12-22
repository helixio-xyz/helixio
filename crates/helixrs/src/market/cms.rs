//! Constant-maturity swap rates: a swap index observed on a fixing date and
//! paid on another, adjusted for convexity by the linear terminal swap rate
//! model.
//!
//! A CMS coupon pays the swap rate `S_T` observed at `T`, at `T_p`. Under the
//! annuity measure `S_T` has mean `S₀`, but the payment is worth
//! `A₀ · E^A[S_T · P(T, T_p) / A(T)]`, and the ratio `P(T, T_p) / A(T)` moves
//! with the rate. Linear TSR approximates it by `α(S) = α₀ + a·(S − S₀)`,
//! `α₀ = P(0, T_p) / A₀`, which makes the rate the payment is worth
//!
//! ```text
//! S₀ + a · Var^A(S_T) / α₀
//! ```
//!
//! With no smile the variance is the swaption surface's ATM variance to the
//! fixing — `σ²T` for a normal surface, `S₀²(e^{σ²T} − 1)` for a lognormal
//! one — and the slope `a` is the one a one-factor Gaussian shift of the curve
//! with mean reversion κ implies.
//!
//! With a smile the variance is **replicated** off it: the payoff `S·α(S)` has
//! the constant second derivative `2a`, so static replication of the coupon
//! is exact in the variance, and the variance of any distribution is twice
//! the integral of its out-of-the-money options over strike,
//!
//! ```text
//! Var^A(S_T) = 2 · [ ∫_{−∞}^{S₀} Put(K) dK + ∫_{S₀}^{∞} Call(K) dK ]
//! ```
//!
//! each option priced undiscounted under the annuity measure at the smile's
//! vol for its strike. Between the smile's strike pillars the vol is linear
//! and the integral is taken by Gauss–Legendre; beyond them it is flat, and
//! the tail integral is in closed form. A flat smile gives back the ATM
//! variance.

use std::sync::{Arc, OnceLock};

use jiff::civil::Date;

use crate::cashflows::coupons::CmsUnderlying;
use crate::core::scalar::Scalar;
use crate::curves::discount::YieldCurve;
use crate::market::context::{PricingError, PricingView, RiskFactors};
use crate::marketdata::rate_vol::VolConvention;
use crate::products::swap_builder_on_template;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::templates::{AnyTemplate, SwapTemplate, registry, spot_effective_date};
use crate::statics::time::period::Period;
use crate::{AnyInstrument, CollateralSpec};

/// The swap a CMS rate observes: a registered fixed-versus-IBOR swap template
/// and a tenor.
#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SwapIndex {
    template: SwapTemplate,
    tenor: Period,
    collateral: CollateralSpec,
    /// The index's swap on one fixing date, where a coupon carries it built.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    held: Option<(Date, Arc<CmsUnderlying>)>,
}

impl std::fmt::Debug for SwapIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SwapIndex")
            .field("template", &self.template.name)
            .field("tenor", &self.tenor)
            .finish_non_exhaustive()
    }
}

/// Why a swap index could not be built.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SwapIndexError {
    /// The code names no registered fixed-versus-IBOR swap template.
    NotAFixedIborTemplate {
        /// The code given.
        code: String,
    },
}

impl std::fmt::Display for SwapIndexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAFixedIborTemplate { code } => write!(
                f,
                "a swap index observes a fixed-versus-IBOR swap, and {code:?} names no \
                 registered template of that kind"
            ),
        }
    }
}

impl std::error::Error for SwapIndexError {}

impl From<&SwapIndex> for crate::marketdata::fixings::FixingKey {
    /// The index in hand: its prints are stored under [`SwapIndex::code`].
    fn from(index: &SwapIndex) -> Self {
        Self::Resolved(index.code())
    }
}

/// A CMS rate: the index swap's forward and the rate a payment on it is worth.
#[derive(Clone, Copy, Debug)]
pub struct CmsRate<R> {
    /// The forward swap rate `S₀` of the index's swap.
    pub forward: R,
    /// The convexity-adjusted rate, `S₀ + a · Var / α₀`.
    pub rate: R,
}

impl SwapIndex {
    /// The swap index on `template` (a registered fixed-versus-IBOR swap
    /// template code) at `tenor`.
    ///
    /// # Errors
    /// [`SwapIndexError::NotAFixedIborTemplate`] for any other code.
    ///
    /// # Panics
    /// If a registered template's floating index carries a currency code that
    /// is not ISO 4217, which the registry does not hold.
    pub fn new(template: &str, tenor: Period) -> Result<Self, SwapIndexError> {
        let Some(AnyTemplate::Vanilla(swap)) = registry::lookup(template) else {
            return Err(SwapIndexError::NotAFixedIborTemplate {
                code: template.to_owned(),
            });
        };
        let collateral = CollateralSpec::Currency(
            swap.float_index
                .currency
                .parse()
                .expect("a registered index carries an ISO currency code"),
        );
        Ok(Self {
            template: swap,
            tenor,
            collateral,
            held: None,
        })
    }

    /// This index holding its swap on `fixing` already built — what a coupon
    /// carries — so a rate on that date reads it instead of building it.
    #[must_use]
    pub(crate) fn holding(mut self, fixing: Date, legs: Option<&Arc<CmsUnderlying>>) -> Self {
        self.held = legs.map(|legs| (fixing, Arc::clone(legs)));
        self
    }

    /// The swap this index holds built for `fixing`, if it holds that date's.
    fn held_on(&self, fixing: Date) -> Option<&CmsUnderlying> {
        match &self.held {
            Some((date, legs)) if *date == fixing => Some(legs),
            _ => None,
        }
    }

    /// The legs of the swap the index observes at `fixing`.
    ///
    /// # Errors
    /// As [`underlying`](Self::underlying).
    pub(crate) fn underlying_legs(&self, fixing: Date) -> Result<CmsUnderlying, PricingError> {
        let swap = self.underlying(fixing)?;
        Ok(CmsUnderlying {
            fixed: swap.fixed,
            floating: swap.floating,
        })
    }

    /// The key the index's published rates are stored and read under: the
    /// template's code and the tenor in its largest exact unit, so a 12M and a
    /// 1Y index read the same prints — `"EUR-EURIBOR-6M-IRS-10Y"`.
    #[must_use]
    pub fn code(&self) -> String {
        format!("{}-{}", self.template.name, self.tenor.normalize())
    }

    /// The index the swap's floating leg projects.
    #[must_use]
    pub fn projection(&self) -> String {
        self.template.float_index.code()
    }

    /// What a CMS rate on this index is priced against: the currency's cash
    /// discount curve, the floating index's projection and the currency's
    /// swaption vols.
    #[must_use]
    pub fn risk_factors<'a>(&'a self, projection: &'a str) -> RiskFactors<'a> {
        let CollateralSpec::Currency(currency) = &self.collateral else {
            unreachable!("a swap index is collateralised in its own currency")
        };
        RiskFactors::discounted_by(&self.collateral)
            .projecting(projection)
            .with_swaption_vols(*currency)
    }

    /// The swap the index observes at `fixing`: from the fixing's spot date to
    /// that date plus the tenor, built from the template as its own swaps are.
    ///
    /// # Errors
    /// [`PricingError`] if the template cannot build the swap.
    pub fn underlying(&self, fixing: Date) -> Result<crate::VanillaSwap, PricingError> {
        let t = &self.template;
        let start = spot_effective_date(&t.calendar, fixing, t.spot_lag, t.business_day_convention);
        // Unadjusted, as a tenor-dated swap's own termination is: the schedule
        // measures back from it and rolls it, rather than from a rolled day.
        let end = t.calendar.advance(
            start,
            self.tenor,
            crate::statics::conventions::BusinessDayConvention::Unadjusted,
            false,
        );
        let built = swap_builder_on_template(
            start,
            end,
            &AnyTemplate::Vanilla(t.clone()),
            &t.float_index.code(),
        )
        .map_err(PricingError::Curve)?
        .with_notional(1.0)
        .with_fixed_rate(0.0)
        .build()
        .map_err(PricingError::Curve)?;
        let AnyInstrument::Vanilla(swap) = built else {
            unreachable!("a fixed-versus-IBOR template builds a vanilla swap")
        };
        Ok(swap)
    }
}

/// `(1 − e^{−κτ}) / κ`, `τ` itself at zero mean reversion.
fn gaussian_g(kappa: f64, tau: f64) -> f64 {
    if kappa.abs() < 1e-12 {
        tau
    } else {
        (1.0 - (-kappa * tau).exp()) / kappa
    }
}

/// The linear TSR model a CMS payment on `index` fixing on `fixing` and paid
/// on `payment` is valued under, at mean reversion `mean_reversion`.
/// `projection` is `index.projection()`, taken by the caller so a leg of
/// coupons on one index spells it once.
///
/// # Errors
/// As [`cms_rate`].
fn cms_model<'v, 'x, R: Scalar>(
    index: &SwapIndex,
    projection: &str,
    held: Option<&CmsUnderlying>,
    fixing: Date,
    payment: Date,
    mean_reversion: f64,
    view: &'v PricingView<'x, R>,
) -> Result<CmsModel<'v, 'x, R>, PricingError> {
    if fixing < view.as_of {
        return Err(PricingError::UnsupportedForProduct {
            entry_point: "a CMS rate after its fixing date",
            product: "SwapIndex",
        });
    }
    // The index swap on the fixing date: the one the caller holds built, or
    // the index's own, else built here.
    let built;
    let swap: &CmsUnderlying = if let Some(legs) = held.or_else(|| index.held_on(fixing)) {
        legs
    } else {
        built = index.underlying_legs(fixing)?;
        &built
    };
    let curves = view.curve_for(projection)?;
    // The annuity, and each fixed payment's date and weight for γ.
    let mut annuity = R::additive_identity();
    let mut gx = R::additive_identity();
    let mut last = None;
    for coupon in swap.fixed.coupons() {
        let paid = coupon.payment_date();
        // By the ordinal the coupon stores: the same factor as by the date.
        let weight =
            view.disc.discount_at_ordinal(coupon.payment_ordinal())? * coupon.year_fraction();
        let g = gaussian_g(
            mean_reversion,
            DayCountFraction::Act365Fixed.year_fraction(fixing, paid),
        );
        annuity = annuity + weight;
        gx = gx + weight * g;
        last = Some(paid);
    }
    let last = last.ok_or(PricingError::UnsupportedForProduct {
        entry_point: "a CMS rate on a swap with no fixed payment",
        product: "SwapIndex",
    })?;
    let floating =
        swap.floating.npv(&view.disc, &curves, &view.fixings)? * swap.floating.direction().sign();
    let forward = floating / annuity;

    let surface = view
        .swaption_vol
        .as_ref()
        .ok_or_else(|| match &index.collateral {
            CollateralSpec::Currency(currency) => PricingError::MissingSwaptionVols {
                currency: *currency,
            },
            _ => unreachable!("a swap index is collateralised in its own currency"),
        })?;
    // A CMS adjustment integrates the smile out to far strikes. A grid's wing
    // is its flat extrapolation; a SABR smile's far wing needs its own
    // treatment (a cutoff and an extrapolated tail), which is not built yet —
    // so a SABR swaption smile is refused here rather than integrated untreated.
    let Some(surface) = surface.grid() else {
        return Err(PricingError::UnsupportedForProduct {
            entry_point: "CMS replication off a SABR swaption smile (its far wing is not yet treated)",
            product: "SwapIndex",
        });
    };
    let expiry = DayCountFraction::Act365Fixed.year_fraction(view.as_of, fixing);
    let underlying_tenor = DayCountFraction::Act365Fixed.year_fraction(
        swap.fixed.coupons()[0].accrual_start().unwrap_or(fixing),
        last,
    );
    if surface.convention() == VolConvention::Lognormal && forward.value() <= 0.0 {
        return Err(PricingError::UnsupportedForProduct {
            entry_point: "a lognormal CMS adjustment on a non-positive forward",
            product: "SwapIndex",
        });
    }
    let tau = |date: Date| DayCountFraction::Act365Fixed.year_fraction(fixing, date);
    let gamma = gx / annuity;
    let p_pay = view.disc.discount(payment)?;
    let p_last = view.disc.discount(last)?;
    let g_pay = gaussian_g(mean_reversion, tau(payment));
    let g_last = gaussian_g(mean_reversion, tau(last));
    let slope = p_pay * (gamma - g_pay) / (p_last * g_last + forward * annuity * gamma);
    let alpha = p_pay / annuity;
    Ok(CmsModel {
        forward,
        alpha,
        slope,
        convention: surface.convention(),
        expiry,
        underlying_tenor,
        surface,
    })
}

/// The CMS rate on `index` fixing on `fixing_date` and paid on `payment_date`, under the
/// linear terminal swap rate model with mean reversion `mean_reversion`.
///
/// `view` must be resolved for [`SwapIndex::risk_factors`].
///
/// # Errors
/// [`PricingError`] for a fixing before the view's date (a fixed CMS rate is
/// a published print, not a model value — on the date itself the variance is
/// nil and the rate is the forward), a missing swaption surface
/// or projection, a lognormal surface on a non-positive forward, or a curve
/// query.
pub fn cms_rate<R: Scalar>(
    index: &SwapIndex,
    fixing_date: Date,
    payment_date: Date,
    mean_reversion: f64,
    view: &PricingView<'_, R>,
) -> Result<CmsRate<R>, PricingError> {
    let model = cms_model(
        index,
        &index.projection(),
        None,
        fixing_date,
        payment_date,
        mean_reversion,
        view,
    )?;
    let variance = model.variance()?;
    Ok(CmsRate {
        forward: model.forward,
        rate: model.forward + model.slope * variance / model.alpha,
    })
}

impl crate::cashflows::coupons::CmsCoupon {
    /// Move the fixing and rebuild the cached swap for that observation.
    /// # Errors
    /// The coupon must refer to a registered single swap index.
    pub(crate) fn set_observation(
        &mut self,
        arrears: bool,
        days: Option<u16>,
    ) -> Result<(), crate::ScheduledProductError> {
        if self.spread_against.is_some() {
            return Err(crate::ScheduledProductError::NotASingleCmsIndex);
        }
        let index = SwapIndex::new(&self.template, self.tenor)
            .map_err(|_| crate::ScheduledProductError::CmsIndex)?;
        let reference = if arrears {
            self.accrual_end
        } else {
            self.accrual_start
        };
        let ibor = &index.template.float_index;
        self.fixing_date = days.map_or_else(
            || ibor.fixing_date(reference),
            |d| {
                ibor.fixing_calendar
                    .add_business_days(reference, -i64::from(d))
            },
        );
        self.underlying =
            Some(Arc::new(index.underlying_legs(self.fixing_date).map_err(
                |_| crate::ScheduledProductError::CmsFixingWindow,
            )?));
        Ok(())
    }

    /// A CMS coupon on `index` accruing from `start` to `end` on `day_count`,
    /// paid on `payment`: its rate fixes the index's fixing lag before
    /// `start`, as a [`CmsSwap`]'s periods do, and is `gearing · CMS +
    /// spread`, convexity-adjusted at `mean_reversion`.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn on_index(
        index: &SwapIndex,
        start: Date,
        end: Date,
        payment: Date,
        notional: f64,
        gearing: f64,
        spread: f64,
        day_count: DayCountFraction,
        mean_reversion: f64,
    ) -> Self {
        let currency = match &index.collateral {
            CollateralSpec::Currency(currency) => *currency,
            _ => unreachable!("a swap index is collateralised in its own currency"),
        };
        let fixing_date = index.template.float_index.fixing_date(start);
        Self {
            accrual_start: start,
            accrual_end: end,
            payment_date: payment,
            payment_ordinal: crate::dates::ordinal(payment),
            fixing_date,
            notional,
            gearing,
            spread,
            day_count,
            accrual: day_count.year_fraction(start, end),
            currency,
            template: index.template.name.clone(),
            tenor: index.tenor,
            projection: index.projection(),
            fixing_key: index.code(),
            mean_reversion,
            payoff: None,
            spread_against: None,
            underlying: index.underlying_legs(fixing_date).ok().map(Arc::new),
        }
    }

    /// A CMS spread coupon: `gearing · (CMS(index) − CMS(minus)) + spread`,
    /// both rates fixing on `index`'s lag before `start`, their correlation
    /// `correlation` — a contract number, or the market's mark for the pair.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn on_spread(
        index: &SwapIndex,
        minus: &SwapIndex,
        correlation: impl Into<crate::cashflows::coupons::CmsSpreadCorrelation>,
        start: Date,
        end: Date,
        payment: Date,
        notional: f64,
        gearing: f64,
        spread: f64,
        day_count: DayCountFraction,
        mean_reversion: f64,
    ) -> Self {
        Self {
            spread_against: Some(Box::new(crate::cashflows::coupons::CmsSpreadLeg {
                template: minus.template.name.clone(),
                tenor: minus.tenor,
                projection: minus.projection(),
                fixing_key: minus.code(),
                correlation: correlation.into(),
                underlying: minus
                    .underlying_legs(index.template.float_index.fixing_date(start))
                    .ok()
                    .map(Arc::new),
            })),
            ..Self::on_index(
                index,
                start,
                end,
                payment,
                notional,
                gearing,
                spread,
                day_count,
                mean_reversion,
            )
        }
    }
}

/// A leg of CMS spread coupons over `schedule`, `CMS(index) − CMS(minus)`,
/// each period fixing in advance. `correlation`
/// is a contract number (an `f64` converts) or
/// [`CmsSpreadCorrelation::Market`](crate::cashflows::coupons::CmsSpreadCorrelation::Market).
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn cms_spread_leg(
    schedule: &crate::statics::schedules::Schedule,
    terms: &crate::cashflows::legs::LegTerms,
    index: &SwapIndex,
    minus: &SwapIndex,
    correlation: impl Into<crate::cashflows::coupons::CmsSpreadCorrelation>,
    gearing: f64,
    spread: f64,
    mean_reversion: f64,
) -> crate::Leg {
    let correlation = correlation.into();
    let coupons = schedule
        .dates
        .windows(2)
        .map(|w| {
            crate::AnyCoupon::Cms(crate::cashflows::coupons::CmsCoupon::on_spread(
                index,
                minus,
                correlation,
                w[0],
                w[1],
                terms.payment.payment_date(w[1]),
                terms.notional,
                gearing,
                spread,
                terms.day_count,
                mean_reversion,
            ))
        })
        .collect();
    crate::Leg::new(coupons, terms.direction)
}

/// A leg of CMS coupons over `schedule` on `index`, each period fixing in
/// advance and paying on its end — the CMS leg of a [`CmsSwap`] as a leg of
/// coupons. `terms` supplies the notional, the accrual
/// day count, the side and the payment rule's date.
#[must_use]
pub fn cms_leg(
    schedule: &crate::statics::schedules::Schedule,
    terms: &crate::cashflows::legs::LegTerms,
    index: &SwapIndex,
    gearing: f64,
    spread: f64,
    mean_reversion: f64,
) -> crate::Leg {
    let coupons = schedule
        .dates
        .windows(2)
        .map(|w| {
            crate::AnyCoupon::Cms(crate::cashflows::coupons::CmsCoupon::on_index(
                index,
                w[0],
                w[1],
                terms.payment.payment_date(w[1]),
                terms.notional,
                gearing,
                spread,
                terms.day_count,
                mean_reversion,
            ))
        })
        .collect();
    crate::Leg::new(coupons, terms.direction)
}

/// A CMS caplet (`Call`) or floorlet (`Put`) on `index` at `strike`, fixing
/// on `fixing` and paid on `payment`, as a rate: what `(S − K)⁺` (or
/// `(K − S)⁺`) observed at the fixing is worth paid on the payment date, per
/// unit of accrual and of the payment date's discount factor, under the
/// linear terminal swap rate model with mean reversion `mean_reversion`.
///
/// Replicated off the swaption smile: the linear TSR payoff `α(S)·(S − K)⁺`
/// is `α(K)` swaptions at the strike plus `2a` times the integral of the
/// swaptions above it, `[α(K)·C(K) + 2a·∫ₖ^∞ C]/α₀`; the floorlet is
/// `[α(K)·P(K) − 2a·∫^K P]/α₀`. The caplet less the floorlet is the CMS rate
/// less the strike. A fixing today is the option's intrinsic value.
///
/// # Errors
/// As [`cms_rate`].
pub fn cms_option<R: Scalar>(
    index: &SwapIndex,
    fixing: Date,
    payment: Date,
    mean_reversion: f64,
    strike: f64,
    kind: crate::models::analytic::OptionKind,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    cms_model(
        index,
        &index.projection(),
        None,
        fixing,
        payment,
        mean_reversion,
        view,
    )?
    .option(strike, kind)
}

/// What one CMS coupon on `index` still to fix pays, as a rate: `g·CMS + s`
/// with the CMS rate fixing on `fixing_date` and paid on `payment_date`, and `payoff`
/// on it when there is one — composed over [`cms_option`] by the payoff axis
/// every floating coupon shares, so a collar caps and floors the rate and a
/// digital is its call spread.
///
/// # Errors
/// As [`cms_rate`], or the cashflow error naming a payoff that is not one.
#[allow(clippy::too_many_arguments)]
pub fn cms_coupon_rate<R: Scalar>(
    index: &SwapIndex,
    fixing_date: Date,
    payment_date: Date,
    mean_reversion: f64,
    gearing: f64,
    spread: f64,
    payoff: Option<&crate::cashflows::coupons::RatePayoff>,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    coupon_rate_on(
        index,
        &index.projection(),
        None,
        fixing_date,
        payment_date,
        mean_reversion,
        gearing,
        spread,
        payoff,
        view,
    )
}

/// [`cms_coupon_rate`] reading the index swap from `held` where the caller
/// carries it built for `fixing`.
#[allow(clippy::too_many_arguments)]
fn coupon_rate_on<R: Scalar>(
    index: &SwapIndex,
    projection: &str,
    held: Option<&CmsUnderlying>,
    fixing: Date,
    payment: Date,
    mean_reversion: f64,
    gearing: f64,
    spread: f64,
    payoff: Option<&crate::cashflows::coupons::RatePayoff>,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    let model = cms_model(
        index,
        projection,
        held,
        fixing,
        payment,
        mean_reversion,
        view,
    )?;
    let variance = model.variance()?;
    let rate = (model.forward + model.slope * variance / model.alpha) * gearing + spread;
    match payoff {
        None => Ok(rate),
        Some(payoff) => {
            payoff.check().map_err(|e| {
                PricingError::from(crate::cashflows::primitives::CashflowError::MalformedPayoff(e))
            })?;
            if gearing == 0.0 {
                return Ok(payoff.settle(rate));
            }
            crate::cashflows::coupons::compose_payoff(
                payoff,
                rate,
                gearing,
                spread,
                |strike, kind| model.option(strike, kind),
            )
        }
    }
}

/// An option on the spread of two CMS rates, `S₁ − S₂`, fixing on `fixing`
/// and paid on `payment`, as a rate: a call pays `(S₁ − S₂ − K)⁺`, a put
/// `(K − S₁ + S₂)⁺`, each rate normal or lognormal as the surface quotes it.
///
/// Each rate is taken at its linear-TSR adjusted mean `mᵢ`, with the
/// surface's at-the-money vol at the fixing and its own tenor, and the two
/// are joined by `correlation` — a contract number (an `f64` converts), or
/// the market's mark for the pair, read in the mode from a view resolved
/// with it declared. On a normal surface the spread is normal:
/// Bachelier on `m₁ − m₂` with standard deviation
/// `√(σ₁² + σ₂² − 2ρσ₁σ₂)·√T`. On a lognormal surface, conditioning on the
/// first rate leaves a Black put on the second, integrated over the first by
/// Gauss–Hermite quadrature. The put follows by parity.
///
/// # Errors
/// As [`cms_rate`] for either index, a lognormal surface on a non-positive
/// adjusted rate, and [`PricingError::MissingCmsSpreadCorrelation`] for a
/// market correlation the view does not hold.
#[allow(clippy::too_many_arguments)]
pub fn cms_spread_option<R: Scalar>(
    index: &SwapIndex,
    minus: &SwapIndex,
    fixing: Date,
    payment: Date,
    mean_reversion: f64,
    correlation: impl Into<crate::cashflows::coupons::CmsSpreadCorrelation>,
    strike: f64,
    kind: crate::models::analytic::OptionKind,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    spread_model(
        index,
        minus,
        fixing,
        payment,
        mean_reversion,
        correlation.into(),
        strike,
        view,
    )
    .map(|model| model.option(strike, kind))
}

/// What one CMS spread coupon still to fix pays, as a rate: `g·(m₁ − m₂) +
/// s` on the two adjusted rates, with `payoff` on it composed over
/// [`cms_spread_option`] when there is one.
///
/// # Errors
/// As [`cms_spread_option`], or the cashflow error naming a payoff that is
/// not one.
#[allow(clippy::too_many_arguments)]
pub fn cms_spread_coupon_rate<R: Scalar>(
    index: &SwapIndex,
    minus: &SwapIndex,
    fixing_date: Date,
    payment_date: Date,
    mean_reversion: f64,
    correlation: impl Into<crate::cashflows::coupons::CmsSpreadCorrelation>,
    gearing: f64,
    spread: f64,
    payoff: Option<&crate::cashflows::coupons::RatePayoff>,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    let corr = correlation.into();
    let rate = {
        let model = spread_model(
            index,
            minus,
            fixing_date,
            payment_date,
            mean_reversion,
            corr,
            0.0, // strike for the mean; the payoff composes its own strikes
            view,
        )?;
        model.mean() * gearing + spread
    };
    match payoff {
        None => Ok(rate),
        Some(payoff) => {
            payoff.check().map_err(|e| {
                PricingError::from(crate::cashflows::primitives::CashflowError::MalformedPayoff(e))
            })?;
            if gearing == 0.0 {
                return Ok(payoff.settle(rate));
            }
            crate::cashflows::coupons::compose_payoff(payoff, rate, gearing, spread, |k, kind| {
                let model = spread_model(
                    index,
                    minus,
                    fixing_date,
                    payment_date,
                    mean_reversion,
                    corr,
                    k,
                    view,
                )?;
                Ok::<R, PricingError>(model.option(k, kind))
            })
        }
    }
}

/// The two rates a CMS spread observes: their adjusted means, their total
/// standard deviations to the fixing, and the correlation joining them.
struct SpreadModel<R: Scalar> {
    means: (R, R),
    sds: (R, R),
    correlation: R,
    convention: VolConvention,
}

/// A pair of swap-index codes in the order the market keys its spread
/// correlation by: a correlation is symmetric, so `(a, b)` and `(b, a)` are
/// one mark.
pub(crate) fn correlation_pair<'a>(a: &'a str, b: &'a str) -> (&'a str, &'a str) {
    if a <= b { (a, b) } else { (b, a) }
}

#[allow(clippy::too_many_arguments)]
fn spread_model<R: Scalar>(
    index: &SwapIndex,
    minus: &SwapIndex,
    fixing: Date,
    payment: Date,
    mean_reversion: f64,
    correlation: crate::cashflows::coupons::CmsSpreadCorrelation,
    strike: f64,
    view: &PricingView<'_, R>,
) -> Result<SpreadModel<R>, PricingError> {
    let expiry = DayCountFraction::Act365Fixed.year_fraction(view.as_of, fixing);
    let correlation = match correlation {
        crate::cashflows::coupons::CmsSpreadCorrelation::Contract(rho) => R::from(rho),
        crate::cashflows::coupons::CmsSpreadCorrelation::Market => {
            // Read at the option's expiry — the fixing, on the axis the
            // coupon's vols are read on — not at the payment. The strike is
            // passed through so a surface correlation reads at the option's strike.
            view.cms_spread_correlation_for(&index.code(), &minus.code(), expiry, Some(strike))?
        }
    };
    let leg = |index: &SwapIndex| -> Result<(R, R, VolConvention), PricingError> {
        let model = cms_model(
            index,
            &index.projection(),
            None,
            fixing,
            payment,
            mean_reversion,
            view,
        )?;
        let mean = model.forward + model.slope * model.variance()? / model.alpha;
        let vol = model
            .surface
            .vol_at_spread(model.expiry, model.underlying_tenor, 0.0)
            .map_err(|e| PricingError::MarketData(crate::marketdata::MarketDataError::from(e)))?;
        Ok((mean, vol * model.expiry.max(0.0).sqrt(), model.convention))
    };
    let (m1, sd1, convention) = leg(index)?;
    let (m2, sd2, _) = leg(minus)?;
    if convention == VolConvention::Lognormal && (m1.value() <= 0.0 || m2.value() <= 0.0) {
        return Err(PricingError::UnsupportedForProduct {
            entry_point: "a lognormal CMS spread on a non-positive adjusted rate",
            product: "SwapIndex",
        });
    }
    Ok(SpreadModel {
        means: (m1, m2),
        sds: (sd1, sd2),
        correlation,
        convention,
    })
}

/// Gauss–Hermite points the lognormal spread integral takes.
const SPREAD_NODES: usize = 16;

impl<R: Scalar> SpreadModel<R> {
    /// The spread's mean, `m₁ − m₂`.
    fn mean(&self) -> R {
        self.means.0 - self.means.1
    }

    fn option(&self, strike: f64, kind: crate::models::analytic::OptionKind) -> R {
        let call = self.call(strike);
        match kind {
            crate::models::analytic::OptionKind::Call => call,
            // Parity: E[S₁ − S₂] is the spread's mean.
            crate::models::analytic::OptionKind::Put => call - (self.mean() - strike),
        }
    }

    /// `E[(S₁ − S₂ − K)⁺]`.
    fn call(&self, strike: f64) -> R {
        let ((m1, m2), (s1, s2), rho) = (self.means, self.sds, self.correlation);
        let intrinsic = |x: R| {
            if x.value() > 0.0 {
                x
            } else {
                R::additive_identity()
            }
        };
        match self.convention {
            VolConvention::Normal => {
                let variance = s1 * s1 + s2 * s2 - s1 * s2 * (rho * 2.0);
                let moneyness = m1 - m2 - strike;
                if variance.value() <= 0.0 {
                    return intrinsic(moneyness);
                }
                let sd = variance.sqrt();
                let d = moneyness / sd;
                moneyness * d.normal_cdf() + sd * d.normal_density()
            }
            VolConvention::Lognormal => {
                // Given the first rate's normal driver at x, the second is
                // lognormal about F₂(x) with the residual vol s, and the
                // payoff is a put on it struck at S₁(x) − K.
                let unexplained = -(rho * rho) + 1.0;
                let residual = if unexplained.value() > 0.0 {
                    s2 * unexplained.sqrt()
                } else {
                    R::additive_identity()
                };
                let mut total = R::additive_identity();
                for (x, w) in crate::models::credit::gauss_hermite(SPREAD_NODES) {
                    let first = m1 * (s1 * x - s1 * s1 * 0.5).exponential();
                    let struck = first - strike;
                    if struck.value() <= 0.0 {
                        continue;
                    }
                    let second = m2 * (s2 * (rho * x) - s2 * s2 * (rho * 0.5 * rho)).exponential();
                    let put = if residual.value() <= 0.0 {
                        intrinsic(struck - second)
                    } else {
                        let d1 = (second / struck).ln() / residual + residual * 0.5;
                        let d2 = d1 - residual;
                        struck * (-d2).normal_cdf() - second * (-d1).normal_cdf()
                    };
                    total = total + put * w;
                }
                total
            }
        }
    }
}

/// What a CMS payment observes under linear TSR: the index swap's forward,
/// the annuity mapping `α(S) = α₀ + a·(S − S₀)`, and the swaption smile at
/// the fixing.
struct CmsModel<'v, 'x, R: Scalar> {
    forward: R,
    alpha: R,
    slope: R,
    convention: VolConvention,
    expiry: f64,
    underlying_tenor: f64,
    surface: &'v crate::marketdata::rate_vol::RateVolView<'x, R>,
}

impl<R: Scalar> CmsModel<'_, '_, R> {
    /// The annuity-measure variance of the swap rate at the fixing.
    fn variance(&self) -> Result<R, PricingError> {
        if let Some(spreads) = self.surface.strikes() {
            let smile = |spread: f64| {
                self.surface
                    .vol_at_spread(self.expiry, self.underlying_tenor, spread)
                    .map_err(|e| {
                        PricingError::MarketData(crate::marketdata::MarketDataError::from(e))
                    })
            };
            replicated_variance(self.convention, self.forward, self.expiry, spreads, smile)
        } else {
            let vol = self.surface.vol(self.expiry, self.underlying_tenor);
            Ok(match self.convention {
                VolConvention::Normal => vol * vol * self.expiry,
                VolConvention::Lognormal => {
                    self.forward * self.forward * ((vol * vol * self.expiry).exponential() - 1.0)
                }
            })
        }
    }

    /// The caplet or floorlet at `strike`: see [`cms_option`].
    fn option(
        &self,
        strike: f64,
        kind: crate::models::analytic::OptionKind,
    ) -> Result<R, PricingError> {
        let call = kind == crate::models::analytic::OptionKind::Call;
        let forward = self.forward;
        let root_t = self.expiry.max(0.0).sqrt();
        if root_t == 0.0 {
            // No variance left: the rate is the forward, and `α(S₀) = α₀`.
            let intrinsic = if call {
                forward - strike
            } else {
                R::from(strike) - forward
            };
            return Ok(if intrinsic.value() > 0.0 {
                intrinsic
            } else {
                R::additive_identity()
            });
        }
        let sd_at = |spread: f64| -> Result<R, PricingError> {
            let vol = self
                .surface
                .vol_at_spread(self.expiry, self.underlying_tenor, spread)
                .map_err(|e| {
                    PricingError::MarketData(crate::marketdata::MarketDataError::from(e))
                })?;
            Ok(vol * root_t)
        };
        // The strike's spread to the forward, in the mode: the bound the
        // integral starts at moves with the forward.
        let at = R::from(strike) - forward;
        let price = vanilla(
            self.convention,
            forward,
            R::from(strike),
            sd_at(at.value())?,
            call,
        );
        let integral = strike_integral(
            self.convention,
            forward,
            at,
            call,
            self.surface.strikes(),
            &sd_at,
        )?;
        let alpha_k = self.alpha + self.slope * at;
        let tail = self.slope * integral * 2.0;
        let worth = if call {
            alpha_k * price + tail
        } else {
            alpha_k * price - tail
        };
        Ok(worth / self.alpha)
    }
}

/// Gauss–Legendre points per piece of a smile interval.
const SMILE_NODES: usize = 16;

/// The [`SMILE_NODES`]-point Gauss-Legendre rule, solved once: its nodes and
/// weights depend on nothing but the point count.
fn smile_rule() -> &'static [(f64, f64)] {
    static RULE: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
    RULE.get_or_init(|| crate::models::credit::gauss_legendre(SMILE_NODES))
}

/// The widest piece of a smile interval, in standard deviations of the rate:
/// the integrand is smooth on that scale, so each piece is resolved to
/// rounding by [`SMILE_NODES`] points.
const SMILE_PIECE_SDS: f64 = 0.5;

/// The undiscounted out-of-the-money option at `spread` from the forward —
/// a put below it, a call above — at total standard deviation `sd` (`σ√T`).
///
/// The spread is passive, the coordinate the smile is quoted on; the forward
/// and the vol are in the mode.
fn out_of_the_money<R: Scalar>(convention: VolConvention, forward: R, spread: f64, sd: R) -> R {
    let omega = if spread < 0.0 { -1.0 } else { 1.0 };
    match convention {
        VolConvention::Normal => {
            // Bachelier on the moneyness `F − K = −spread`, passive.
            let d = R::from(-spread) / sd;
            (d * omega).normal_cdf() * (-spread * omega) + d.normal_density() * sd
        }
        VolConvention::Lognormal => {
            let strike = forward + spread;
            if strike.value() <= 0.0 {
                return R::additive_identity();
            }
            let d1 = (forward / strike).ln() / sd + sd * 0.5;
            let d2 = d1 - sd;
            (forward * (d1 * omega).normal_cdf() - strike * (d2 * omega).normal_cdf()) * omega
        }
    }
}

/// `∫` of the out-of-the-money option over the flat-vol tail beyond `edge`:
/// `½·E[((S − K)⁺)²]` above the forward (`upper`), `½·E[((K − S)⁺)²]` below
/// it, with `K` the forward plus `edge`, at total standard deviation `sd`.
fn flat_tail<R: Scalar>(convention: VolConvention, forward: R, edge: f64, sd: R, upper: bool) -> R {
    flat_tail_at(convention, forward, R::from(edge), sd, upper)
}

/// [`flat_tail`] from an edge in the mode: where a strike's spread to the
/// forward, which moves with it, bounds the integral.
fn flat_tail_at<R: Scalar>(
    convention: VolConvention,
    forward: R,
    edge: R,
    sd: R,
    upper: bool,
) -> R {
    match convention {
        VolConvention::Normal => {
            // The distance into the money of the tail's first strike.
            let m = if upper { -edge } else { edge };
            let x = m / sd;
            ((sd * sd + m * m) * x.normal_cdf() + sd * m * x.normal_density()) * 0.5
        }
        VolConvention::Lognormal => {
            let strike = forward + edge;
            if strike.value() <= 0.0 {
                // Below a zero strike the lognormal rate never goes.
                return if upper {
                    // The whole distribution: ½·E[(S − K)²] with K ≤ 0.
                    let second = forward * forward * (sd * sd).exponential();
                    (second - forward * strike * 2.0 + strike * strike) * 0.5
                } else {
                    R::additive_identity()
                };
            }
            let d1 = (forward / strike).ln() / sd + sd * 0.5;
            let d2 = d1 - sd;
            let second = forward * forward * (sd * sd).exponential();
            let omega = if upper { 1.0 } else { -1.0 };
            let part = second * ((d1 + sd) * omega).normal_cdf()
                - forward * strike * (d1 * omega).normal_cdf() * 2.0
                + strike * strike * (d2 * omega).normal_cdf();
            part * 0.5
        }
    }
}

/// `[a, b]` cut at every smile pillar strictly inside it, in order; empty
/// when `b ≤ a`.
fn between_pillars(a: f64, b: f64, spreads: &[f64]) -> Vec<(f64, f64)> {
    if b <= a {
        return Vec::new();
    }
    let mut cuts = Vec::with_capacity(spreads.len() + 1);
    let mut left = a;
    for &pillar in spreads.iter().filter(|p| **p > a && **p < b) {
        cuts.push((left, pillar));
        left = pillar;
    }
    cuts.push((left, b));
    cuts
}

/// The undiscounted call (`call`) or put at `strike` on a forward `forward`,
/// at total standard deviation `sd`: Bachelier or Black-76 by the surface's
/// convention. Below a zero strike the lognormal rate never goes, so the
/// call is the forward less the strike and the put nothing.
fn vanilla<R: Scalar>(convention: VolConvention, forward: R, strike: R, sd: R, call: bool) -> R {
    let omega = if call { 1.0 } else { -1.0 };
    match convention {
        VolConvention::Normal => {
            let m = (forward - strike) * omega;
            let d = m / sd;
            m * d.normal_cdf() + sd * d.normal_density()
        }
        VolConvention::Lognormal => {
            if strike.value() <= 0.0 {
                return if call {
                    forward - strike
                } else {
                    R::additive_identity()
                };
            }
            let d1 = (forward / strike).ln() / sd + sd * 0.5;
            let d2 = d1 - sd;
            (forward * (d1 * omega).normal_cdf() - strike * (d2 * omega).normal_cdf()) * omega
        }
    }
}

/// `∫` of the call from `at` (a spread to the forward, in the mode) up, or of
/// the put from below up to it, over the smile quoted at `spreads` (flat at
/// the at-the-money vol when there is none): the flat wings in closed form,
/// the smile between its pillars by Gauss–Legendre. The piece the strike
/// bounds is integrated in the mode, so its moving end differentiates.
fn strike_integral<R: Scalar>(
    convention: VolConvention,
    forward: R,
    at: R,
    call: bool,
    spreads: Option<&[f64]>,
    sd_at: &impl Fn(f64) -> Result<R, PricingError>,
) -> Result<R, PricingError> {
    let tail_at = |edge: R, sd: R| flat_tail_at(convention, forward, edge, sd, call);
    let tail = |edge: f64, sd: R| flat_tail(convention, forward, edge, sd, call);
    let Some(spreads) = spreads.filter(|s| !s.is_empty()) else {
        return Ok(tail_at(at, sd_at(0.0)?));
    };
    let (first, last) = (spreads[0], spreads[spreads.len() - 1]);
    let (sd_first, sd_last) = (sd_at(first)?, sd_at(last)?);
    let scale = match convention {
        VolConvention::Normal => sd_at(0.0)?.value(),
        VolConvention::Lognormal => forward.value() * sd_at(0.0)?.value(),
    };
    let rule = smile_rule();
    // Between the pillars, as the variance is; the end the strike sets
    // stays in the mode.
    let smile = |a: R, b: R| -> Result<R, PricingError> {
        let mut total = R::additive_identity();
        let cuts = between_pillars(a.value(), b.value(), spreads);
        let last = cuts.len().saturating_sub(1);
        for (i, (lo, hi)) in cuts.into_iter().enumerate() {
            let lo = if i == 0 { a } else { R::from(lo) };
            let hi = if i == last { b } else { R::from(hi) };
            let pieces = ((hi.value() - lo.value()) / (SMILE_PIECE_SDS * scale))
                .ceil()
                .max(1.0);
            let width = (hi - lo) / pieces;
            let mut piece = 0.0;
            while piece < pieces {
                let mid = lo + width * (piece + 0.5);
                let half = width * 0.5;
                for (x, w) in rule {
                    let u = mid + half * *x;
                    let option = vanilla(convention, forward, forward + u, sd_at(u.value())?, call);
                    total = total + option * half * *w;
                }
                piece += 1.0;
            }
        }
        Ok(total)
    };
    let u = at.value();
    let (first_r, last_r) = (R::from(first), R::from(last));
    Ok(if call {
        // [at, ∞): the left wing above the strike, the smile, the right wing.
        let mut total = R::additive_identity();
        if u < first {
            total = total + tail_at(at, sd_first) - tail(first, sd_first);
        }
        let lo = if u > first { at } else { first_r };
        total = total + smile(lo, last_r)?;
        total
            + if u >= last {
                tail_at(at, sd_last)
            } else {
                tail(last, sd_last)
            }
    } else {
        // (−∞, at]: mirrored.
        let mut total = R::additive_identity();
        if u > last {
            total = total + tail_at(at, sd_last) - tail(last, sd_last);
        }
        let hi = if u < last { at } else { last_r };
        total = total + smile(first_r, hi)?;
        total
            + if u <= first {
                tail_at(at, sd_first)
            } else {
                tail(first, sd_first)
            }
    })
}

/// The annuity-measure variance of the swap rate at expiry, replicated off
/// the smile `vol_at` quoted at `spreads` from the forward: see the module
/// note.
fn replicated_variance<R: Scalar>(
    convention: VolConvention,
    forward: R,
    expiry: f64,
    spreads: &[f64],
    vol_at: impl Fn(f64) -> Result<R, PricingError>,
) -> Result<R, PricingError> {
    let root_t = expiry.max(0.0).sqrt();
    if root_t == 0.0 {
        return Ok(R::additive_identity());
    }
    let sd_at = |spread: f64| -> Result<R, PricingError> { Ok(vol_at(spread)? * root_t) };
    let (first, last) = (spreads[0], spreads[spreads.len() - 1]);
    let (sd_first, sd_last) = (sd_at(first)?, sd_at(last)?);
    // The width of a rate standard deviation, which sizes the pieces.
    let scale = match convention {
        VolConvention::Normal => sd_at(0.0)?.value(),
        VolConvention::Lognormal => forward.value() * sd_at(0.0)?.value(),
    };
    let tail = |edge: f64, sd: R, upper: bool| flat_tail(convention, forward, edge, sd, upper);
    // Below the lognormal rate's zero there is nothing to integrate.
    let floor = match convention {
        VolConvention::Normal => f64::NEG_INFINITY,
        VolConvention::Lognormal => -forward.value(),
    };
    let rule = smile_rule();
    // Between the smile's pillars, where its vol is smooth: the integrand
    // kinks at each one, which a rule spanning it would not resolve.
    let piecewise = |a: f64, b: f64| -> Result<R, PricingError> {
        let (a, b) = (a.max(floor), b);
        let mut total = R::additive_identity();
        for (lo, hi) in between_pillars(a, b, spreads) {
            let pieces = ((hi - lo) / (SMILE_PIECE_SDS * scale)).ceil().max(1.0);
            let width = (hi - lo) / pieces;
            let mut left = lo;
            while left < hi - width * 0.5 {
                let (mid, half) = (left + width * 0.5, width * 0.5);
                for (x, w) in rule {
                    let spread = mid + half * x;
                    total = total
                        + out_of_the_money(convention, forward, spread, sd_at(spread)?)
                            * (w * half);
                }
                left += width;
            }
        }
        Ok(total)
    };
    // The puts, over (−∞, 0]: the flat left wing, the smile, then — when the
    // whole smile sits below the forward — the flat right wing up to it.
    let mut puts = tail(first.min(0.0), sd_first, false);
    puts = puts + piecewise(first, last.min(0.0))?;
    if last < 0.0 {
        puts = puts + tail(0.0, sd_last, false) - tail(last, sd_last, false);
    }
    // The calls, over [0, ∞), mirrored.
    let mut calls = tail(last.max(0.0), sd_last, true);
    calls = calls + piecewise(first.max(0.0), last)?;
    if first > 0.0 {
        calls = calls + tail(0.0, sd_first, true) - tail(first, sd_first, true);
    }
    Ok((puts + calls) * 2.0)
}

impl PartialEq for SwapIndex {
    /// A swap index is resolved from the registry by its template's name, so
    /// the name and the tenor are the whole of its identity.
    fn eq(&self, other: &Self) -> bool {
        self.template.name == other.template.name && self.tenor == other.tenor
    }
}

/// One period of a CMS leg: accrual, the fixing in advance and the year
/// fraction the rate accrues over.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CmsPeriod {
    /// Accrual start.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_start: Date,
    /// Accrual end, which is also the payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_end: Date,
    /// The fixing: the swap index's fixing lag before the accrual start, as
    /// its floating index fixes.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub fixing: Date,
    /// The accrual year fraction on the leg's day count.
    pub year_fraction: f64,
}

/// A CMS swap: a leg paying `N·τ·(g·CMS + s)` per period — the swap index's
/// CMS rate fixing in advance — against any other leg on the opposite side.
///
/// The mean reversion the linear TSR slope is taken at is carried by the
/// trade.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CmsSwap {
    /// The swap the CMS rate observes.
    pub index: SwapIndex,
    /// The CMS leg's periods, in order.
    pub periods: Vec<CmsPeriod>,
    /// The CMS leg's notional.
    pub notional: f64,
    /// Multiplier on the CMS rate.
    pub gearing: f64,
    /// Added to the geared CMS rate, as a decimal.
    pub spread: f64,
    /// The mean reversion the convexity adjustment's slope is taken at.
    pub mean_reversion: f64,
    /// The CMS leg's side.
    pub direction: crate::Direction,
    /// The other leg, on the opposite side.
    pub other: crate::Leg,
    /// An option every CMS coupon carries on its rate `g·CMS + s` — a cap
    /// and floor, or a digital — or `None` for a plain leg.
    pub payoff: Option<crate::cashflows::coupons::RatePayoff>,
    projection: String,
    /// The indices the other leg reads beside the swap index's own.
    others: Vec<String>,
    /// The index swap each period observes, built with the trade: one entry
    /// per period, dated by the fixing it was built for. A period whose entry
    /// is missing or dated otherwise builds its swap when priced.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    underlyings: Vec<Option<(Date, Arc<CmsUnderlying>)>>,
}

impl crate::instruments::Product for CmsSwap {
    fn currency(&self) -> crate::statics::money::Currency {
        self.currency()
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        // A CMS coupon's rate needs the discount curve and a vol surface,
        // which no coupon in a leg can read.
        None
    }
}

/// Why a CMS swap could not be built.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CmsSwapError {
    /// The schedule has fewer than two dates.
    EmptySchedule,
    /// Both legs are on the same side.
    SameSide,
}

impl std::fmt::Display for CmsSwapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptySchedule => write!(f, "a CMS leg needs a schedule of at least two dates"),
            Self::SameSide => write!(f, "a CMS swap's two legs must be on opposite sides"),
        }
    }
}

impl std::error::Error for CmsSwapError {}

/// The terms of a [`CmsSwap`], by name.
///
/// Every field is required; conventions beyond these are set on the built
/// value.
#[derive(Clone, Debug)]
pub struct CmsSwapTerms<'a> {
    /// The swap index each period fixes on.
    pub index: SwapIndex,
    /// The CMS leg's period boundaries.
    pub schedule: &'a crate::statics::schedules::Schedule,
    /// The day count the CMS leg accrues on.
    pub day_count: DayCountFraction,
    /// The notional.
    pub notional: f64,
    /// The multiplier on the swap rate.
    pub gearing: f64,
    /// The spread over the swap rate, a decimal.
    pub spread: f64,
    /// The mean reversion the convexity adjustment reads.
    pub mean_reversion: f64,
    /// Whether the CMS leg is received or paid.
    pub direction: crate::Direction,
    /// The leg the CMS leg is exchanged against.
    pub other: crate::Leg,
}

impl CmsSwap {
    /// A CMS leg over `schedule` on `index`, accruing on `day_count`, against
    /// `other`. Each period fixes the swap index's fixing lag before it starts
    /// and pays on its end.
    ///
    /// # Errors
    /// [`CmsSwapError`] for a schedule of fewer than two dates or two legs on
    /// one side.
    pub fn new(terms: CmsSwapTerms<'_>) -> Result<Self, CmsSwapError> {
        let CmsSwapTerms {
            index,
            schedule,
            day_count,
            notional,
            gearing,
            spread,
            mean_reversion,
            direction,
            other,
        } = terms;
        if schedule.dates.len() < 2 {
            return Err(CmsSwapError::EmptySchedule);
        }
        if other.direction() == direction {
            return Err(CmsSwapError::SameSide);
        }
        let projection = index.projection();
        // Every index the other leg reads beside the swap index's own, each
        // once, in the order read: the second declared as the second
        // projection, the rest in the projection basket.
        let mut others: Vec<String> = Vec::new();
        for coupon in other.coupons() {
            for code in coupon.indices() {
                if code != projection && !others.iter().any(|o| o == code) {
                    others.push(code.to_owned());
                }
            }
        }
        let t = &index.template;
        let periods: Vec<CmsPeriod> = schedule
            .dates
            .windows(2)
            .map(|w| CmsPeriod {
                accrual_start: w[0],
                accrual_end: w[1],
                fixing: t.float_index.fixing_date(w[0]),
                year_fraction: day_count.year_fraction(w[0], w[1]),
            })
            .collect();
        let underlyings = periods
            .iter()
            .map(|p: &CmsPeriod| {
                index
                    .underlying_legs(p.fixing)
                    .ok()
                    .map(|legs| (p.fixing, Arc::new(legs)))
            })
            .collect();
        Ok(Self {
            index,
            periods,
            notional,
            gearing,
            spread,
            mean_reversion,
            direction,
            other,
            payoff: None,
            projection,
            others,
            underlyings,
        })
    }

    /// The index swap held built for period `at`, where it was built for
    /// `fixing`.
    fn held_for(&self, at: usize, fixing: Date) -> Option<&CmsUnderlying> {
        match self.underlyings.get(at)? {
            Some((date, legs)) if *date == fixing => Some(legs),
            _ => None,
        }
    }

    /// This swap with `payoff` on every CMS coupon's rate `g·CMS + s`: a
    /// collar caps and floors it, a digital pays on it — each an option on
    /// the CMS rate at `(K − s)/g`, times `|g|`, replicated by
    /// [`cms_option`], as an IBOR coupon's payoff reads its index.
    ///
    /// # Errors
    /// [`PayoffError`](crate::cashflows::coupons::PayoffError) when the
    /// payoff is not one.
    pub fn with_payoff(
        mut self,
        payoff: crate::cashflows::coupons::RatePayoff,
    ) -> Result<Self, crate::cashflows::coupons::PayoffError> {
        payoff.check()?;
        self.payoff = Some(payoff);
        Ok(self)
    }

    /// This swap with its CMS leg at `spread`.
    #[must_use]
    pub fn with_spread(mut self, spread: f64) -> Self {
        self.spread = spread;
        self
    }

    /// The currency the swap pays in: its index's.
    #[must_use]
    pub fn currency(&self) -> crate::statics::money::Currency {
        match &self.index.collateral {
            CollateralSpec::Currency(currency) => *currency,
            _ => unreachable!("a swap index is collateralised in its own currency"),
        }
    }

    /// The rate the CMS leg pays for period `at`, its payoff applied: read
    /// off the print once there is one, the convexity-adjusted rate before.
    pub(crate) fn period_rate<R: Scalar>(
        &self,
        at: usize,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let period = &self.periods[at];
        // A reset before today reads its print, and must have one; one
        // today reads it if published and projects otherwise — the rule
        // every fixing in the crate observes.
        if let Some(fixed) = view
            .fixings
            .observe(&self.index.code(), period.fixing, view.as_of)?
        {
            let rate = fixed * self.gearing + self.spread;
            return Ok(self.payoff.map_or(rate, |payoff| payoff.settle(rate)));
        }
        coupon_rate_on(
            &self.index,
            &self.index.projection(),
            self.held_for(at, period.fixing),
            period.fixing,
            period.accrual_end,
            self.mean_reversion,
            self.gearing,
            self.spread,
            self.payoff.as_ref(),
            view,
        )
    }

    /// The CMS leg: its value and its annuity (the value of one unit of
    /// spread), each signed by the leg's side.
    fn cms_leg<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<(R, R), PricingError> {
        let sign = self.direction.sign();
        let mut value = R::additive_identity();
        let mut annuity = R::additive_identity();
        for (at, period) in self.periods.iter().enumerate() {
            if period.accrual_end <= view.as_of {
                continue;
            }
            let paid = self.period_rate(at, view)?;
            let weight = view.disc.discount(period.accrual_end)?
                * (self.notional * period.year_fraction * sign);
            value = value + weight * paid;
            annuity = annuity + weight;
        }
        Ok((value, annuity))
    }
}

impl crate::market::context::PricingRiskFactors for CmsSwap {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let base = self.index.risk_factors(&self.projection);
        Ok(match self.others.split_first() {
            None => base,
            Some((second, [])) => base.also_projecting(second),
            Some((second, rest)) => base.also_projecting(second).projecting_basket(rest),
        })
    }
}

impl<R: Scalar> crate::market::context::Priceable<R> for CmsSwap {
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let (cms, _) = self.cms_leg(view)?;
        let other = self.other.npv(&view.disc, view, &view.fixings)?;
        Ok(cms + other)
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "CmsSwap",
        })
    }

    /// The spread on the CMS leg that values the swap at zero: the value
    /// less the leg's spread over the leg's annuity.
    ///
    /// A leg carrying a payoff is not affine in its spread, so it has none.
    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if self.payoff.is_some() {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "par_spread on a CMS leg with a payoff",
                product: "CmsSwap",
            });
        }
        let (cms, annuity) = self.cms_leg(view)?;
        if annuity.value() == 0.0 {
            return Err(PricingError::DegenerateAnnuity {
                entry_point: "par_spread",
                product: "CmsSwap",
            });
        }
        let other = self.other.npv(&view.disc, view, &view.fixings)?;
        Ok(-(cms + other) / annuity + self.spread)
    }
}

#[cfg(test)]
mod smile_tests {
    use super::{PricingError, VolConvention, out_of_the_money, replicated_variance};

    /// A smile linear in vol between `nodes`, flat beyond them.
    fn smile(nodes: &[(f64, f64)]) -> impl Fn(f64) -> Result<f64, PricingError> + '_ {
        move |u: f64| {
            let (first, last) = (nodes[0], nodes[nodes.len() - 1]);
            if u <= first.0 {
                return Ok(first.1);
            }
            if u >= last.0 {
                return Ok(last.1);
            }
            let hi = nodes.partition_point(|n| n.0 <= u);
            let (a, b) = (nodes[hi - 1], nodes[hi]);
            Ok(a.1 + (b.1 - a.1) * (u - a.0) / (b.0 - a.0))
        }
    }

    fn spreads(nodes: &[(f64, f64)]) -> Vec<f64> {
        nodes.iter().map(|n| n.0).collect()
    }

    #[test]
    fn a_flat_smile_gives_back_the_at_the_money_variance() {
        let (forward, expiry) = (0.03, 2.0);
        for (convention, vol, exact) in [
            (VolConvention::Normal, 0.008, 0.008 * 0.008 * 2.0),
            (
                VolConvention::Lognormal,
                0.25,
                forward * forward * ((0.25_f64 * 0.25 * 2.0).exp() - 1.0),
            ),
        ] {
            // Around the forward, wholly above it, and wholly below it.
            for grid in [
                vec![-0.02, -0.005, 0.0, 0.01, 0.02],
                vec![0.004, 0.01],
                vec![-0.02, -0.01],
            ] {
                let nodes: Vec<(f64, f64)> = grid.iter().map(|u| (*u, vol)).collect();
                let got = replicated_variance(
                    convention,
                    forward,
                    expiry,
                    &spreads(&nodes),
                    smile(&nodes),
                )
                .expect("a variance");
                assert!(
                    ((got - exact) / exact).abs() < 1e-12,
                    "{convention:?} {grid:?}: {got} vs {exact}"
                );
            }
        }
    }

    #[test]
    fn a_skewed_smile_is_its_out_of_the_money_integral() {
        let (forward, expiry) = (0.03, 2.0);
        for (convention, nodes) in [
            (
                VolConvention::Normal,
                vec![
                    (-0.02, 0.0110),
                    (-0.01, 0.0110),
                    (0.0, 0.0080),
                    (0.01, 0.0090),
                    (0.02, 0.0090),
                ],
            ),
            (
                VolConvention::Lognormal,
                vec![
                    (-0.02, 0.31),
                    (-0.01, 0.31),
                    (-0.005, 0.27),
                    (0.0, 0.25),
                    (0.005, 0.24),
                    (0.01, 0.26),
                    (0.02, 0.26),
                ],
            ),
        ] {
            let got =
                replicated_variance(convention, forward, expiry, &spreads(&nodes), smile(&nodes))
                    .expect("a variance");
            // A brute-force midpoint sum over a domain far into both tails.
            let vol = smile(&nodes);
            let (lo, hi, n) = match convention {
                VolConvention::Normal => (-0.3, 0.3, 600_000),
                VolConvention::Lognormal => (-forward, 0.5, 600_000),
            };
            let h = (hi - lo) / f64::from(n);
            let brute: f64 = (0..n)
                .map(|i| {
                    let u = lo + h * (f64::from(i) + 0.5);
                    out_of_the_money(convention, forward, u, vol(u).unwrap() * expiry.sqrt())
                })
                .sum::<f64>()
                * h
                * 2.0;
            assert!(
                ((got - brute) / brute).abs() < 1e-8,
                "{convention:?}: {got} vs {brute}"
            );
            // And the skew moved it off the at-the-money variance.
            let atm = match convention {
                VolConvention::Normal => 0.008 * 0.008 * expiry,
                VolConvention::Lognormal => {
                    forward * forward * ((0.25_f64 * 0.25 * expiry).exp() - 1.0)
                }
            };
            assert!(((got - atm) / atm).abs() > 1e-2, "{convention:?}");
        }
    }
}
