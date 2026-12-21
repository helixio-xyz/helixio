//! A structured note: a leg of composed coupons and the face it redeems.
//!
//! The coupon layer composes every observation — IBOR, overnight, CMS and a
//! spread of two CMS rates — with every payoff, collars and digitals, and
//! range accruals besides. A note paying such a leg is that leg plus its face
//! at maturity, built from arbitrary cashflows:
//! a CMS 10Y − 2Y steepener floored at zero, a capped floater, a digital
//! note. There is no coupon-type switch; what the leg composes, the note pays.

use jiff::civil::Date;

use crate::Direction;
use crate::cashflows::coupons::{AnyCoupon, Redemption};
use crate::cashflows::legs::Leg;
use crate::core::scalar::Scalar;
use crate::curves::discount::YieldCurve;
use crate::market::context::{
    CollateralSpec, Priceable, PricingError, PricingRiskFactors, PricingView, RiskFactors,
};
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::money::Currency;

/// Settlement and principal conventions for a bond constructed from a leg.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct BondTerms {
    pub template: String,
    pub issue: Option<i32>,
    pub settlement_days: u16,
    pub include_today: bool,
    pub compounds_per_year: u16,
    pub inferred: bool,
    pub ex_days: u16,
}

/// A note paying a received leg of composed coupons and redeeming its face
/// on the last payment date, discounted on its collateral.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StructuredNote {
    /// The note's currency, its coupons'.
    pub currency: Currency,
    /// The discounting key.
    pub collateral: CollateralSpec,
    /// The face redeemed at maturity.
    pub face: f64,
    /// The maturity: the leg's last payment date, where the face is redeemed.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub maturity: Date,
    /// The coupons and the redemption, received.
    pub coupons: Leg,
    /// The issuer, when the note is valued risky: each flow weighted by its
    /// survival, recovery on the face paid within each coupon period.
    pub issuer: Option<CreditCurveId>,
    /// A security-spread key composed onto the discounting — never onto the
    /// projection.
    pub security_spread: Option<String>,
    /// Additional settlement terms of an explicitly scheduled bond.
    pub(crate) bond_terms: Option<BondTerms>,
    /// Every index the coupons read, each once in the order read: the first
    /// two declared in the projection slots, the rest in the basket.
    indices: Vec<String>,
}

/// Why a structured note could not be built.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum StructuredNoteError {
    /// The leg holds no coupon.
    EmptyLeg,
    /// The leg is paid; a note's holder receives its coupons.
    PaidLeg,
    /// The leg accumulates into one payment rather than paying per coupon.
    AccumulatingLeg,
    /// The face is not a finite positive amount.
    NonPositiveFace(f64),
}

impl std::fmt::Display for StructuredNoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyLeg => write!(f, "a structured note needs at least one coupon"),
            Self::PaidLeg => write!(
                f,
                "a structured note's holder receives its coupons; the leg is paid"
            ),
            Self::AccumulatingLeg => write!(
                f,
                "a structured note's coupons pay each on its own date; the leg accumulates"
            ),
            Self::NonPositiveFace(face) => {
                write!(f, "a structured note's face must be positive, not {face}")
            }
        }
    }
}

impl std::error::Error for StructuredNoteError {}

impl StructuredNote {
    /// A note paying `coupons` and redeeming `face` on their last payment
    /// date, discounted on `collateral`.
    ///
    /// # Errors
    /// [`StructuredNoteError`] for an empty, paid or accumulating leg, or a
    /// face that is not positive.
    pub fn new(
        coupons: &Leg,
        face: f64,
        collateral: CollateralSpec,
    ) -> Result<Self, StructuredNoteError> {
        if !(face.is_finite() && face > 0.0) {
            return Err(StructuredNoteError::NonPositiveFace(face));
        }
        if coupons.direction() != Direction::Receive {
            return Err(StructuredNoteError::PaidLeg);
        }
        if !matches!(
            coupons.accumulation(),
            crate::cashflows::legs::Accumulation::PerCoupon
        ) {
            return Err(StructuredNoteError::AccumulatingLeg);
        }
        let (Some(currency), Some(maturity)) = (
            coupons.currency(),
            coupons.coupons().iter().map(AnyCoupon::payment_date).max(),
        ) else {
            return Err(StructuredNoteError::EmptyLeg);
        };
        let mut indices: Vec<String> = Vec::new();
        for coupon in coupons.coupons() {
            for code in coupon.indices() {
                if !indices.iter().any(|i| i == code) {
                    indices.push(code.to_owned());
                }
            }
        }
        let mut all = coupons.coupons().to_vec();
        all.push(AnyCoupon::Redemption(Redemption {
            payment_date: maturity,
            payment_ordinal: crate::dates::ordinal(maturity),
            amount: face,
            currency,
        }));
        Ok(Self {
            currency,
            collateral,
            face,
            maturity,
            coupons: Leg::new(all, Direction::Receive),
            issuer: None,
            security_spread: None,
            bond_terms: None,
            indices,
        })
    }

    /// Tags the note to `issuer`'s credit: each promised flow pays only if
    /// the issuer survives to its date, and a default within a coupon period
    /// pays the market's recovery on the face at the period's midpoint.
    #[must_use]
    pub fn issued_by(mut self, issuer: CreditCurveId) -> Self {
        self.issuer = Some(issuer);
        self
    }

    /// Composes the security spread under `key` onto the note's discounting.
    /// The coupons still project off the risk-free curves: the spread marks
    /// what the issuer's promise is worth, not where its indices fix.
    #[must_use]
    pub fn spread_by(mut self, key: impl Into<String>) -> Self {
        self.security_spread = Some(key.into());
        self
    }

    /// Where the note's default walk begins: the valuation date, or the first
    /// accrual start of a note that has not yet begun accruing.
    fn default_from(&self, as_of: jiff::civil::Date) -> jiff::civil::Date {
        self.coupons
            .coupons()
            .iter()
            .filter_map(AnyCoupon::accrual_start)
            .min()
            .map_or(as_of, |start| start.max(as_of))
    }

    /// Each unpaid flow, the redemption among them, projected through
    /// `curves`: the amount the leg walk would discount, collar and CMS
    /// convexity included.
    fn projected_flows<R: Scalar>(
        &self,
        curves: &PricingView<'_, R>,
        as_of: jiff::civil::Date,
    ) -> Result<Vec<(jiff::civil::Date, R)>, PricingError> {
        let mut flows = Vec::new();
        for coupon in self.coupons.coupons() {
            if coupon.payment_date() <= as_of {
                continue;
            }
            let flow = coupon.project_with(curves, &curves.fixings, as_of)?;
            flows.push((coupon.payment_date(), flow.amount));
        }
        Ok(flows)
    }

    /// The survival-weighted value: the flows at `S(t)·DF(t)`, and recovery on
    /// the face over each coupon period `[d₀, d₁]` at
    /// `R·F·(S(d₀) − S(d₁))·DF(midpoint)`, the first period starting at
    /// [`default_from`](Self::default_from).
    fn risky_npv<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        curves: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let as_of = view.as_of;
        let credit = view
            .credit
            .as_ref()
            .ok_or(PricingError::UnsupportedForProduct {
                entry_point: "npv without a resolved credit curve",
                product: "StructuredNote",
            })?;
        let recovery = credit
            .recovery()
            .ok_or(PricingError::UnsupportedForProduct {
                entry_point: "npv without a market recovery",
                product: "StructuredNote",
            })?;
        let flows = self.projected_flows(curves, as_of)?;
        // The coupon periods' ends: every unpaid coupon's payment date, the
        // redemption excluded — it pays with the last coupon.
        let mut ends: Vec<jiff::civil::Date> = self
            .coupons
            .coupons()
            .iter()
            .filter(|c| !matches!(c, AnyCoupon::Redemption(_)) && c.payment_date() > as_of)
            .map(AnyCoupon::payment_date)
            .collect();
        ends.sort_unstable();
        let face = R::from(self.face);
        Ok(crate::instruments::bonds::risky_value_over(
            &flows,
            |_| face,
            std::iter::once(self.default_from(as_of)).chain(ends),
            &view.disc,
            credit,
            recovery,
            crate::instruments::credit::DefaultPaymentTime::AtDefault,
            &|date| date,
        )?)
    }

    /// The note's value per 100 of face — its dirty price.
    ///
    /// # Errors
    /// As [`Priceable::npv`].
    pub fn dirty_price_with<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        Ok(self.npv(view)? * (100.0 / self.face))
    }
}

impl crate::instruments::Product for StructuredNote {
    fn currency(&self) -> Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&Leg>> {
        Some(vec![&self.coupons])
    }
}

impl PricingRiskFactors for StructuredNote {
    /// Read off the coupons: the discount curve; every projection they read,
    /// the first two in their slots and the rest in the basket; the cap vols
    /// an optioned IBOR or overnight coupon or a range accrual reads; the
    /// swaption vols a CMS coupon reads, and the correlation of a CMS spread
    /// coupon on the market's mark; the price index a CPI coupon reads.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut base = RiskFactors::discounted_by(&self.collateral);
        if let Some((first, rest)) = self.indices.split_first() {
            base = base.projecting(first);
            if let Some((second, basket)) = rest.split_first() {
                base = base.also_projecting(second);
                if !basket.is_empty() {
                    base = base.projecting_basket(basket);
                }
            }
        }
        if let Some(currency) = self.coupons.option_currency() {
            base = base.with_cap_vols(currency);
        }
        if let Some(currency) = self.coupons.swaption_currency() {
            base = base.with_swaption_vols(currency);
        }
        if let Some((first, second)) = self.coupons.cms_spread_correlation() {
            base = base.with_cms_spread_correlation(first, second);
        }
        if let Some(index) = self.coupons.price_index() {
            base = base.indexed_on(index);
        }
        if let Some(index) = self.coupons.yoy_vol_index() {
            base = base.with_yoy_vols(index);
        }
        if let Some(index) = self.coupons.cpi_vol_index() {
            base = base.with_cpi_vols(index);
        }
        if let Some(key) = &self.security_spread {
            base = base.spread_by(key);
        }
        if let Some(issuer) = &self.issuer {
            base = base.referencing(issuer);
            base.needs_market_recovery = true;
        }
        Ok(base)
    }
}

impl<R: Scalar> Priceable<R> for StructuredNote {
    /// The leg, the redemption among its coupons, each coupon read through
    /// the view: its own index's curve, and the vols its payoff reads. A
    /// spread-marked note discounts on the spread-composed curve and projects
    /// through the spread-free view; a tagged one is survival-weighted with
    /// recovery of face.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let spread_free = self.security_spread.as_ref().map(|_| view.spread_free());
        let curves = spread_free.as_ref().unwrap_or(view);
        if self.issuer.is_some() {
            return self.risky_npv(view, curves);
        }
        if let Some(terms) = &self.bond_terms
            && (terms.include_today || terms.ex_days > 0)
        {
            let Ok(crate::AnyTemplate::Vanilla(template)) = crate::template(&terms.template) else {
                return Err(PricingError::MalformedDeclaration {
                    product: "GenericBond",
                    detail: "missing calendar".into(),
                });
            };

            let mut value = R::additive_identity();
            for c in self.coupons.coupons() {
                let date = c.payment_date();
                if date < view.as_of || (date == view.as_of && !terms.include_today) {
                    continue;
                }
                if terms.ex_days > 0
                    && c.accrual_start().is_some()
                    && template
                        .calendar
                        .add_business_days(date, -i64::from(terms.ex_days))
                        <= view.as_of
                {
                    continue;
                }
                value = value
                    + c.project_with(curves, &view.fixings, view.as_of)?.amount
                        * view.disc.discount(date)?;
            }
            return Ok(value);
        }
        self.coupons
            .npv(&view.disc, curves, &view.fixings)
            .map_err(Into::into)
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "StructuredNote",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "StructuredNote",
        })
    }
}
