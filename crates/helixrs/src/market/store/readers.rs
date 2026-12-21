//! The reading contract: for every input `x`, `with_x` sets it, `x` returns
//! it or refuses with the missing-input error, and `try_x` returns nothing
//! where it is absent.
//!
//! The refusal carries the key and the remedy, which `None` cannot; `try_x`
//! is for the caller who asks whether an input is there.

use std::sync::Arc;

use super::MarketContext;
use super::state::Term;
use crate::curves::family::Curve;
use crate::market::context::{
    PricingError, credit_crisis_default_label, credit_crisis_jump_mean_label,
    credit_crisis_rate_label, credit_intensity_mean_reversion_label, credit_intensity_vol_label,
    credit_rate_correlation_label, fx_credit_correlation_label, fx_rate_correlation_label,
    hull_white_mean_reversion_label, hull_white_sigma_label, rate_rate_correlation_label,
};
use crate::market::risk::CurveId;
use crate::marketdata::fx::CurrencyPair;
use crate::statics::collateral::CollateralSpec;
use crate::statics::counterparty::Counterparty;
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::meetings::{CentralBank, MeetingSchedule};
use crate::statics::money::Currency;

use super::SigmaPin;
use crate::statics::recipes::CurveRecipe;

/// The refusal for the first of `labels` this market pins nothing under.
fn first_missing(market: &MarketContext, labels: &[String]) -> PricingError {
    let label = labels
        .iter()
        .find(|label| market.try_pinned_input(label).is_none())
        .or(labels.first())
        .cloned()
        .unwrap_or_default();
    PricingError::MissingExogenous { label }
}

impl MarketContext {
    /// A watched scalar's stored value.
    ///
    /// # Errors
    /// [`PricingError::MissingExogenous`] naming `label` where nothing is
    /// pinned under it.
    pub fn pinned_input(&self, label: &str) -> Result<f64, PricingError> {
        self.try_pinned_input(label)
            .ok_or_else(|| PricingError::MissingExogenous {
                label: label.to_owned(),
            })
    }

    /// The Hull–White parameters pinned for `currency`, as
    /// [`with_hull_white`](Self::with_hull_white) took them.
    ///
    /// # Errors
    /// [`PricingError::MissingExogenous`] naming the mean reversion or the
    /// volatility label, whichever is missing first.
    pub fn hull_white(&self, currency: Currency) -> Result<(f64, SigmaPin), PricingError> {
        self.try_hull_white(currency).ok_or_else(|| {
            first_missing(
                self,
                &[
                    hull_white_mean_reversion_label(currency),
                    hull_white_sigma_label(currency),
                ],
            )
        })
    }

    /// The Gaussian intensity pinned for `reference` against `currency`'s
    /// Hull–White factor, as `(mean_reversion, vol, correlation)`.
    ///
    /// # Errors
    /// [`PricingError::MissingExogenous`] naming the first of the three
    /// labels that is missing.
    pub fn credit_intensity(
        &self,
        reference: &CreditCurveId,
        currency: Currency,
    ) -> Result<(f64, f64, f64), PricingError> {
        self.try_credit_intensity(reference, currency)
            .ok_or_else(|| {
                first_missing(
                    self,
                    &[
                        credit_intensity_mean_reversion_label(reference),
                        credit_intensity_vol_label(reference),
                        credit_rate_correlation_label(currency, reference),
                    ],
                )
            })
    }

    /// The crises pinned for `reference`, as `(rate, jump_mean,
    /// default_probability)`.
    ///
    /// # Errors
    /// [`PricingError::MissingExogenous`] naming the first of the three
    /// labels that is missing.
    pub fn credit_crisis(
        &self,
        reference: &CreditCurveId,
    ) -> Result<(f64, f64, f64), PricingError> {
        self.try_credit_crisis(reference).ok_or_else(|| {
            first_missing(
                self,
                &[
                    credit_crisis_rate_label(reference),
                    credit_crisis_jump_mean_label(reference),
                    credit_crisis_default_label(reference),
                ],
            )
        })
    }

    /// The correlation pinned between the FX pair and `currency`'s
    /// Hull–White factor.
    ///
    /// # Errors
    /// [`PricingError::MissingExogenous`] naming its label.
    pub fn fx_rate_correlation(
        &self,
        pair: CurrencyPair,
        currency: Currency,
    ) -> Result<f64, PricingError> {
        self.pinned_input(&fx_rate_correlation_label(pair, currency))
    }

    /// The correlation pinned between the FX pair and `reference`'s
    /// intensity.
    ///
    /// # Errors
    /// [`PricingError::MissingExogenous`] naming its label.
    pub fn fx_credit_correlation(
        &self,
        pair: CurrencyPair,
        reference: &CreditCurveId,
    ) -> Result<f64, PricingError> {
        self.pinned_input(&fx_credit_correlation_label(pair, reference))
    }

    /// The correlation pinned between two currencies' Hull–White factors, in
    /// either order.
    ///
    /// # Errors
    /// [`PricingError::MissingExogenous`] naming its label.
    pub fn rate_correlation(&self, first: Currency, second: Currency) -> Result<f64, PricingError> {
        self.pinned_input(&rate_rate_correlation_label(first, second))
    }

    /// The schedule pinned for `bank`, or the seed where none is pinned.
    ///
    /// # Errors
    /// [`PricingError::MissingReferenceData`] for a bank with neither.
    pub fn meetings(&self, bank: &CentralBank) -> Result<MeetingSchedule, PricingError> {
        self.try_meetings(bank)
            .ok_or_else(|| PricingError::MissingReferenceData {
                kind: "meeting schedule",
                key: bank.code().to_owned(),
                remedy: "carry one with with_meetings",
            })
    }

    /// The counterparty under `acronym`.
    ///
    /// # Errors
    /// [`PricingError::MissingReferenceData`] on a market given no master or
    /// an acronym it does not hold.
    pub fn counterparty(&self, acronym: &str) -> Result<&Counterparty, PricingError> {
        self.try_counterparty(acronym)
            .ok_or_else(|| PricingError::MissingReferenceData {
                kind: "counterparty",
                key: acronym.to_owned(),
                remedy: "carry the master with with_counterparties",
            })
    }

    /// The effective recipe for `key`: how a curve under that key would be
    /// built.
    ///
    /// # Errors
    /// [`PricingError::MissingReferenceData`] where this market carries none.
    pub fn recipe(&self, key: impl Into<CollateralSpec>) -> Result<CurveRecipe, PricingError> {
        let key = key.into();
        self.try_recipe(&key)
            .ok_or_else(|| PricingError::MissingReferenceData {
                kind: "curve recipe",
                key: key.to_string(),
                remedy: "carry one with with_recipes",
            })
    }

    /// The rate curve pinned under `id`, or `None`.
    fn try_rate(&self, id: &CurveId) -> Option<Arc<Curve>> {
        self.curve(id).map(|(curve, _)| curve)
    }

    /// The rate curve pinned under `id`, or the missing-curve refusal.
    fn rate(&self, id: &CurveId) -> Result<Arc<Curve>, PricingError> {
        self.try_rate(id).ok_or_else(|| self.missing_curve(id))
    }

    /// The discount curve pinned under `collateral`, or `None`.
    #[must_use]
    pub fn try_discount(&self, collateral: &CollateralSpec) -> Option<Arc<Curve>> {
        self.try_rate(&CurveId::Discount(collateral.clone()))
    }

    /// The discount curve pinned under `collateral` — what
    /// [`with_discount`](Self::with_discount) took.
    ///
    /// # Errors
    /// The market's missing-curve refusal naming `discount(<collateral>)`.
    pub fn discount(&self, collateral: &CollateralSpec) -> Result<Arc<Curve>, PricingError> {
        self.rate(&CurveId::Discount(collateral.clone()))
    }

    /// The projection curve pinned under `index`, or `None`.
    #[must_use]
    pub fn try_projection(&self, index: &str) -> Option<Arc<Curve>> {
        self.try_rate(&CurveId::Projection(index.to_owned()))
    }

    /// The projection curve pinned under `index` — what
    /// [`with_projection`](Self::with_projection) took.
    ///
    /// # Errors
    /// The market's missing-curve refusal naming `projection(<index>)`.
    pub fn projection(&self, index: &str) -> Result<Arc<Curve>, PricingError> {
        self.rate(&CurveId::Projection(index.to_owned()))
    }

    /// The whole repo curve pinned under `key`, or `None` — also for a key
    /// that holds a spread, which [`try_repo_spread`](Self::try_repo_spread)
    /// reads.
    #[must_use]
    pub fn try_repo_curve(&self, key: &str) -> Option<Arc<Curve>> {
        if self.try_repo_spread(key).is_some() {
            return None;
        }
        self.try_rate(&CurveId::Repo(key.to_owned()))
    }

    /// The whole repo curve pinned under `key` — what
    /// [`with_repo_curve`](Self::with_repo_curve) took.
    ///
    /// # Errors
    /// The market's missing-curve refusal naming `repo(<key>)`.
    pub fn repo_curve(&self, key: &str) -> Result<Arc<Curve>, PricingError> {
        self.try_repo_curve(key)
            .ok_or_else(|| self.missing_curve(&CurveId::Repo(key.to_owned())))
    }

    /// The spread pinned under `repo(key)` and the key it sits over, or
    /// `None` — also for a key that holds a whole curve.
    #[must_use]
    pub fn try_repo_spread(&self, key: &str) -> Option<(Arc<Curve>, CurveId)> {
        let id = CurveId::Repo(key.to_owned());
        match self.state.terms.get_ref(id.as_ref())? {
            Term::RepoSpread { spread, over } => Some((Arc::clone(spread), over.clone())),
            _ => None,
        }
    }

    /// The spread pinned under `repo(key)` and the key it sits over — what
    /// [`with_repo_spread`](Self::with_repo_spread) took.
    ///
    /// # Errors
    /// The market's missing-curve refusal naming `repo(<key>)`.
    pub fn repo_spread(&self, key: &str) -> Result<(Arc<Curve>, CurveId), PricingError> {
        self.try_repo_spread(key)
            .ok_or_else(|| self.missing_curve(&CurveId::Repo(key.to_owned())))
    }

    /// The security spread curve pinned under `key`, or `None`.
    #[must_use]
    pub fn try_security_spread(&self, key: &str) -> Option<Arc<Curve>> {
        self.try_rate(&CurveId::SecuritySpread(key.to_owned()))
    }

    /// The security spread curve pinned under `key` — what
    /// [`with_security_spread`](Self::with_security_spread) took.
    ///
    /// # Errors
    /// The market's missing-curve refusal naming `security_spread(<key>)`.
    pub fn security_spread(&self, key: &str) -> Result<Arc<Curve>, PricingError> {
        self.rate(&CurveId::SecuritySpread(key.to_owned()))
    }
}
