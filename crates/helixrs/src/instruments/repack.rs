//! The single-asset repack note: what a limited-recourse SPV holds and owes.
//!
//! An SPV buys a credit-risky bond, asset-swaps it with a bank and issues notes
//! against the package. The SPV owns nothing but the bond, so its default *is*
//! the bond issuer's, and what it can pay on that default is what the bond
//! recovers. The bank ranks first; when the swap's close-out value owed to it
//! exceeds the recovery, the shortfall is the **repack gap** — the bank's
//! credit-contingent risk facing the SPV, and, through limited recourse, a
//! value transfer to the noteholders:
//!
//! ```text
//!   PV(note) + PV(bank swap) = PV(collateral)       (conservation)
//!   PV(bank swap)            = V − G                 V the swap, G the gap
//! ```
//!
//! The note is a pure **contract**: the swap — an [`AssetSwap`] the SPV is the
//! buyer of, on the collateral's own risk-free flows, unchanged — the issuer
//! whose default ends it, the notional and the termination events. On
//! termination the bank's swap claim is paid first and the notes from what
//! is left. Model parameters never live here: the gap is priced by the engine
//! the note names, off the market.

use std::fmt;

use jiff::civil::Date;

use crate::core::vocabulary::impl_vocabulary;
use crate::instruments::asset_swap::AssetSwap;
use crate::statics::credit_identity::CreditCurveId;

/// Who holds the booked note.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RepackRole {
    /// The bank's swap facing the SPV: the swap less the gap.
    #[default]
    SwapCounterparty,
    /// The notes, per unit notional: the collateral less the swap plus the gap.
    Noteholder,
}

impl_vocabulary! {
    RepackRole, "repack role";
    SwapCounterparty => "swap_counterparty";
    Noteholder       => "noteholder";
}

/// How the gap is priced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RepackEngine {
    /// Default timing independent of rates: a strip of Hull-White bond calls
    /// weighted by the issuer's default probabilities.
    #[default]
    Independent,
    /// A Gaussian intensity correlated with the Hull-White factor, in closed
    /// form; equal to [`Independent`](Self::Independent) at zero correlation.
    Correlated,
}

impl_vocabulary! {
    RepackEngine, "repack engine";
    Independent => "independent";
    Correlated  => "correlated";
}

/// A valuation trigger: the deal terminates when the collateral's market value
/// falls below `level` of notional on a monitoring date, and the collateral is
/// sold `liquidation_lag_days` later.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ValuationTrigger {
    /// The trigger level as a fraction of notional, in `(0, 1)`.
    pub level: f64,
    /// The monitoring dates, ascending.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub monitoring: Vec<Date>,
    /// Calendar days from a breach to the sale.
    pub liquidation_lag_days: u32,
}

/// A repack note that cannot be built.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum RepackError {
    /// The note's notional is not the swap's.
    NotionalMismatch {
        /// The note's notional.
        note: f64,
        /// The swap's notional.
        swap: f64,
    },
    /// The trigger level is not in `(0, 1)`.
    TriggerLevel(f64),
    /// The trigger's monitoring dates are empty or not strictly ascending.
    TriggerMonitoring,
    /// The swap is held from the seller's side; the SPV is the asset-swap
    /// buyer.
    SwapNotBought,
}

impl fmt::Display for RepackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RepackError::NotionalMismatch { note, swap } => write!(
                f,
                "a repack note's notional {note} must be its swap's notional {swap}"
            ),
            RepackError::TriggerLevel(level) => write!(
                f,
                "a valuation trigger's level {level} must be a fraction of notional in (0, 1)"
            ),
            RepackError::TriggerMonitoring => write!(
                f,
                "a valuation trigger needs monitoring dates, strictly ascending"
            ),
            RepackError::SwapNotBought => write!(
                f,
                "a repack note's swap is the SPV's: the asset-swap buyer's side"
            ),
        }
    }
}

impl std::error::Error for RepackError {}

/// A single-asset repack note: the SPV's asset swap with the bank, the issuer
/// whose default is the SPV's, the notional, the termination events, the role it is booked from and the engine its gap is priced by.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RepackNote {
    /// The SPV's asset swap with the bank. The SPV is its buyer; its bond is
    /// the collateral, valued risk-free inside the swap as the swap's own
    /// convention requires.
    pub swap: AssetSwap,
    /// The collateral's issuer: its default is the SPV's.
    pub issuer: CreditCurveId,
    /// The note notional — the swap's.
    pub notional: f64,
    /// A valuation trigger, if the note has one. Collateral default always
    /// terminates the note.
    pub trigger: Option<ValuationTrigger>,
    /// The side the note is booked from.
    pub role: RepackRole,
    /// How the gap is priced.
    pub engine: RepackEngine,
    /// For a note in another currency than its collateral, the floating
    /// leg's currency, the contract rate and the two discount keys of the
    /// SPV's cross-currency asset swap. Priced by simulation alone.
    pub cross_currency: Option<CrossCurrencyTerms>,
}

/// What a cross-currency note's swap adds to its package: the notes'
/// currency, the contract rate it was struck at (note units per collateral
/// unit), and the keys each side discounts on.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CrossCurrencyTerms {
    /// The notes' and the floating leg's currency.
    pub float_currency: crate::statics::money::Currency,
    /// Note units per collateral unit.
    pub fx_rate: f64,
    /// The notes' currency's own discount key.
    pub float_discount: crate::statics::collateral::CollateralSpec,
    /// The collateral's currency under the notes' currency's CSA.
    pub bond_discount: crate::statics::collateral::CollateralSpec,
}

impl RepackNote {
    /// A bank-side note on `swap`, the collateral issued by `issuer`, of
    /// `notional` — the swap's — bank-senior, terminating on collateral
    /// default, priced independently.
    ///
    /// # Errors
    /// [`RepackError::NotionalMismatch`] when `notional` is not the swap's;
    /// [`RepackError::SwapNotBought`] for a swap held from the seller's side.
    pub fn new(swap: AssetSwap, issuer: CreditCurveId, notional: f64) -> Result<Self, RepackError> {
        if swap.position == crate::core::sides::Position::Short {
            return Err(RepackError::SwapNotBought);
        }
        if (notional - swap.notional).abs() > 1e-9 * swap.notional.abs().max(1.0) {
            return Err(RepackError::NotionalMismatch {
                note: notional,
                swap: swap.notional,
            });
        }
        Ok(Self {
            swap,
            issuer,
            notional,
            trigger: None,
            role: RepackRole::SwapCounterparty,
            engine: RepackEngine::Independent,
            cross_currency: None,
        })
    }

    /// A bank-side note on the SPV's cross-currency asset swap `swap`: the
    /// collateral in one currency, the notes in the floating leg's, of
    /// `notional` collateral face. Its gap is priced by simulation alone;
    /// the closed forms refuse it.
    ///
    /// # Errors
    /// As [`new`](Self::new).
    pub fn cross_currency(
        swap: crate::instruments::asset_swap::CrossCurrencyAssetSwap,
        issuer: CreditCurveId,
        notional: f64,
    ) -> Result<Self, RepackError> {
        let mut note = Self::new(swap.package, issuer, notional)?;
        note.cross_currency = Some(CrossCurrencyTerms {
            float_currency: swap.float_currency,
            fx_rate: swap.fx_rate,
            float_discount: swap.float_discount,
            bond_discount: swap.bond_discount,
        });
        Ok(note)
    }

    /// This note booked from `role`.
    #[must_use]
    pub fn with_role(mut self, role: RepackRole) -> Self {
        self.role = role;
        self
    }

    /// This note's gap priced under `engine`.
    #[must_use]
    pub fn with_engine(mut self, engine: RepackEngine) -> Self {
        self.engine = engine;
        self
    }

    /// This note with a valuation trigger.
    ///
    /// # Errors
    /// [`RepackError::TriggerLevel`] for a level outside `(0, 1)`;
    /// [`RepackError::TriggerMonitoring`] for empty or unsorted dates.
    pub fn with_trigger(mut self, trigger: ValuationTrigger) -> Result<Self, RepackError> {
        if !(trigger.level > 0.0 && trigger.level < 1.0) {
            return Err(RepackError::TriggerLevel(trigger.level));
        }
        if trigger.monitoring.is_empty() || trigger.monitoring.windows(2).any(|w| w[0] >= w[1]) {
            return Err(RepackError::TriggerMonitoring);
        }
        self.trigger = Some(trigger);
        Ok(self)
    }

    /// The collateral's maturity — the note's.
    #[must_use]
    pub fn maturity(&self) -> Date {
        self.swap.bond.bond.maturity()
    }
}

impl crate::instruments::Product for RepackNote {
    fn currency(&self) -> crate::statics::money::Currency {
        self.cross_currency
            .as_ref()
            .map_or(self.swap.bond.bond.currency, |c| c.float_currency)
    }

    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        vec![("start", self.swap.start), ("maturity", self.maturity())]
    }

    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    fn final_payment_date(&self) -> Option<Date> {
        Some(self.maturity())
    }
}
