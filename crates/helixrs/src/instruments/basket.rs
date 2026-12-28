//! European options on jointly observed domestic prices.
use crate::{CollateralSpec, Currency, OptionKind};
use jiff::civil::Date;

/// A price quoted in payout currency per share or foreign unit.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BasketAsset {
    /// Named spot in the equity spot store, including for an FX quote.
    pub name: String,
    /// Quote currency. No implicit conversion or quanto adjustment.
    pub currency: Currency,
    /// Units of the asset, without normalization.
    pub weight: f64,
    /// Flat annual lognormal volatility, decimal.
    pub volatility: f64,
    /// Continuous dividend yield or foreign interest rate, decimal.
    pub yield_rate: f64,
}

/// How to combine the weighted expiry prices before applying strike and side.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BasketPayoff {
    /// Signed sum. Zero weights are dropped.
    Basket,
    /// Highest weighted price.
    BestOf,
    /// Lowest weighted price.
    WorstOf,
    /// First less second.
    Spread,
    /// Spread with zero strike.
    Exchange,
    /// Option on the second price only when the first is strictly above
    /// the trigger for a call, or strictly below it for a put.
    Correlation(f64),
}

/// Shared economic terms, independent of asset order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BasketTerms {
    /// Payment and quote currency.
    pub currency: Currency,
    /// Sole observation and payment date.
    pub expiry: Date,
    /// Call or put on the combined price.
    pub kind: OptionKind,
    /// Cash strike in payout currency.
    pub strike: f64,
    /// Aggregation or exercise condition.
    pub payoff: BasketPayoff,
}

/// Invalid terms for a basket option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BasketOptionError(&'static str);

impl std::fmt::Display for BasketOptionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for BasketOptionError {}

/// One cash-settled option. All names fix and pay on the same expiry.
/// The correlation matrix and flat model parameters are passive inputs.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BasketOption {
    pub(crate) names: Vec<String>,
    pub(crate) assets: Vec<BasketAsset>,
    pub(crate) factor: Vec<Vec<f64>>,
    pub(crate) currency: Currency,
    pub(crate) collateral: CollateralSpec,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub(crate) expiry: Date,
    pub(crate) kind: OptionKind,
    pub(crate) strike: f64,
    pub(crate) payoff: BasketPayoff,
}

impl BasketOption {
    /// Correlations are instantaneous log-return correlations in asset order.
    /// Positive units for every payoff except the signed basket. A basket
    /// may reduce to one asset. A spread may have a negative strike.
    ///
    /// # Errors
    /// Rejects empty exposures, inconsistent currencies, malformed terms
    /// and non-positive-semidefinite correlation matrices.
    pub fn new(
        terms: BasketTerms,
        assets: Vec<BasketAsset>,
        correlations: &[Vec<f64>],
    ) -> Result<Self, BasketOptionError> {
        use BasketPayoff::{Basket, BestOf, Correlation, Exchange, Spread, WorstOf};
        let BasketTerms {
            currency,
            expiry,
            kind,
            strike,
            payoff,
        } = terms;
        let n = assets.len();
        if n == 0 || (!matches!(payoff, Basket | BestOf | WorstOf) && n != 2) {
            return Err(BasketOptionError(
                "expected a nonempty basket or exactly two assets for a pair payoff",
            ));
        }
        if !strike.is_finite()
            || (strike < 0. && payoff != Spread)
            || (payoff == Exchange && strike != 0.)
            || matches!(payoff, Correlation(k) if !k.is_finite() || k <= 0.)
        {
            return Err(BasketOptionError(
                "invalid strike or trigger (exchange requires zero strike)",
            ));
        }
        for (i, a) in assets.iter().enumerate() {
            if a.currency != currency {
                return Err(BasketOptionError(
                    "quote currency must equal payout currency",
                ));
            }
            if a.name.trim().is_empty() {
                return Err(BasketOptionError("empty quote name"));
            }
            if !a.weight.is_finite() || (payoff != Basket && a.weight <= 0.) {
                return Err(BasketOptionError(
                    "weights must be finite and positive outside signed baskets",
                ));
            }
            if !a.volatility.is_finite() || a.volatility < 0. {
                return Err(BasketOptionError(
                    "volatility must be finite and nonnegative",
                ));
            }
            if !a.yield_rate.is_finite() {
                return Err(BasketOptionError("yield must be finite"));
            }
            if assets[..i].iter().any(|b| b.name == a.name) {
                return Err(BasketOptionError(
                    "use distinct quote names and combine repeated basket weights",
                ));
            }
        }
        if correlations.len() != n || correlations.iter().any(|row| row.len() != n) {
            return Err(BasketOptionError(
                "expected a square correlation matrix in asset order",
            ));
        }
        let mut root = factor(correlations)?;
        let active: Vec<_> = (0..n).filter(|&i| assets[i].weight != 0.).collect();
        if active.is_empty() {
            return Err(BasketOptionError("at least one weight must be nonzero"));
        }
        if active.len() != n {
            let matrix: Vec<Vec<_>> = active
                .iter()
                .map(|&i| active.iter().map(|&j| correlations[i][j]).collect())
                .collect();
            root = factor(&matrix)?;
        }
        let assets: Vec<_> = assets.into_iter().filter(|a| a.weight != 0.).collect();
        Ok(Self {
            names: assets.iter().map(|a| a.name.clone()).collect(),
            assets,
            factor: root,
            currency,
            collateral: CollateralSpec::Currency(currency),
            expiry,
            kind,
            strike,
            payoff,
        })
    }
}

// Cholesky with zero pivots for perfectly dependent assets.
fn factor(c: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, BasketOptionError> {
    let mut l = vec![vec![0.; c.len()]; c.len()];
    for i in 0..c.len() {
        for j in 0..=i {
            let r = c[i][j];
            if !(-1.0..=1.0).contains(&r) || r != c[j][i] || (i == j && r != 1.) {
                return Err(BasketOptionError(
                    "correlation must be symmetric in [-1,1] with unit diagonal",
                ));
            }
            let residual = r - (0..j).map(|k| l[i][k] * l[j][k]).sum::<f64>();
            if i == j && residual >= -1e-12 {
                l[i][j] = residual.max(0.).sqrt();
            } else if i != j && l[j][j] > 0. {
                l[i][j] = residual / l[j][j];
            } else if residual.abs() > 1e-12 {
                return Err(BasketOptionError(
                    "correlation matrix must be positive semidefinite",
                ));
            }
        }
    }
    Ok(l)
}

impl crate::instruments::Product for BasketOption {
    fn currency(&self) -> Currency {
        self.currency
    }
    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        vec![("expiry", self.expiry)]
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}
