//! Local valuation conventions for single-name CDSs.
//!
//! The options and their names follow QuantLib's `IsdaCdsEngine`
//! (`NumericalFix`, `AccrualBias`, `ForwardsInCouponPeriod`), so a valuation
//! can be set up the way that engine is; see `THIRD_PARTY_LICENSES.txt`.
use crate::core::vocabulary::impl_vocabulary;

/// CDS accrual bias.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AccrualBias {
    /// Add half a day to the accrued time at default.
    #[default]
    HalfDay,

    /// Measure accrual from the unshifted origin.
    None,
}
impl_vocabulary! {
    AccrualBias, "accrual_bias";
    HalfDay => "half_day";
    None => "none";
}

/// CDS forwards in coupon period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ForwardsInCouponPeriod {
    /// Subdivide at discount and survival pillars.
    #[default]
    Piecewise,

    /// Use the active coupon interval endpoints.
    Flat,
}
impl_vocabulary! {
    ForwardsInCouponPeriod, "forwards_in_coupon_period";
    Piecewise => "piecewise";
    Flat => "flat";
}

/// CDS numerical fix.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum NumericalFix {
    /// Retain the native small-interval thresholds.
    #[default]
    Automatic,

    /// Use a signed 1e-4 threshold on both integrals.
    Taylor,

    /// Use direct endpoint differences, which lose precision near zero.
    None,
}
impl_vocabulary! {
    NumericalFix, "numerical_fix";
    Automatic => "automatic";
    Taylor => "taylor";
    None => "none";
}

/// CDS settlement date flows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SettlementDateFlows {
    /// Skip payments exactly at their cutoffs.
    #[default]
    Exclude,

    /// Count payments exactly at their cutoffs.
    Include,
}
impl_vocabulary! {
    SettlementDateFlows, "settlement_date_flows";
    Exclude => "exclude";
    Include => "include";
}

/// CDS valuation choices. The defaults are the library's native valuation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IsdaCdsConfig {
    /// Subtract half a day from the proportional accrual origin or leave it unchanged.
    pub accrual_bias: AccrualBias,
    /// Split default accrual at curve pillars or use coupon endpoints.
    pub forwards_in_coupon_period: ForwardsInCouponPeriod,
    /// Automatic retains native thresholds. Taylor uses a signed 1e-4 cutoff.
    /// None evaluates endpoint differences directly and can lose precision near zero.
    pub numerical_fix: NumericalFix,
    /// Include or exclude payments exactly on their respective cutoffs.
    pub settlement_date_flows: SettlementDateFlows,
}
impl IsdaCdsConfig {
    /// The library's native settings.
    #[must_use]
    pub fn helixio_default() -> Self {
        Self::default()
    }
    /// Taylor integration with a half-day offset and coupon endpoints.
    #[must_use]
    pub fn half_day_flat() -> Self {
        Self {
            numerical_fix: NumericalFix::Taylor,
            forwards_in_coupon_period: ForwardsInCouponPeriod::Flat,
            ..Self::default()
        }
    }
    /// Taylor integration with no offset and coupon endpoints.
    #[must_use]
    pub fn no_bias_flat() -> Self {
        Self {
            accrual_bias: AccrualBias::None,
            ..Self::half_day_flat()
        }
    }
    /// Taylor integration with no offset and all curve pillars.
    #[must_use]
    pub fn no_bias_piecewise() -> Self {
        Self {
            forwards_in_coupon_period: ForwardsInCouponPeriod::Piecewise,
            ..Self::no_bias_flat()
        }
    }
}

use super::CreditDefaultSwap;
use crate::instruments::{AnyInstrument, Product};

/// An owned valuation request. The contract and its settings travel together
/// through generic risk dispatch and serialized calibration instruments.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ConfiguredCds {
    /// Original contract.
    pub trade: CreditDefaultSwap,
    /// Valuation settings.
    pub config: IsdaCdsConfig,
}
impl CreditDefaultSwap {
    /// Bind valuation settings without changing contract terms.
    #[must_use]
    pub fn with_cds_config(self, config: IsdaCdsConfig) -> AnyInstrument {
        AnyInstrument::ConfiguredCds(Box::new(ConfiguredCds {
            trade: self,
            config,
        }))
    }
}
impl AnyInstrument {
    /// The resolved settings of a single-name CDS valuation.
    #[must_use]
    pub fn cds_config(&self) -> Option<IsdaCdsConfig> {
        match self {
            Self::Cds(_) => Some(IsdaCdsConfig::default()),
            Self::ConfiguredCds(c) => Some(c.config),
            _ => None,
        }
    }
}
impl Product for ConfiguredCds {
    fn currency(&self) -> crate::statics::money::Currency {
        self.trade.currency
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        Product::legs(&self.trade)
    }
    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        self.trade.contract_dates()
    }
    fn restruck_at_rate(&self, rate: f64) -> Option<AnyInstrument> {
        Some(
            self.trade
                .clone()
                .with_running_coupon(rate)
                .with_cds_config(self.config),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AccrualBias, ForwardsInCouponPeriod, IsdaCdsConfig, NumericalFix, SettlementDateFlows,
    };

    #[test]
    fn cds_presets() {
        for (cfg, bias, forward, fix) in [
            (
                IsdaCdsConfig::helixio_default(),
                AccrualBias::HalfDay,
                ForwardsInCouponPeriod::Piecewise,
                NumericalFix::Automatic,
            ),
            (
                IsdaCdsConfig::half_day_flat(),
                AccrualBias::HalfDay,
                ForwardsInCouponPeriod::Flat,
                NumericalFix::Taylor,
            ),
            (
                IsdaCdsConfig::no_bias_flat(),
                AccrualBias::None,
                ForwardsInCouponPeriod::Flat,
                NumericalFix::Taylor,
            ),
            (
                IsdaCdsConfig::no_bias_piecewise(),
                AccrualBias::None,
                ForwardsInCouponPeriod::Piecewise,
                NumericalFix::Taylor,
            ),
        ] {
            assert_eq!(
                cfg,
                IsdaCdsConfig {
                    accrual_bias: bias,
                    forwards_in_coupon_period: forward,
                    numerical_fix: fix,
                    settlement_date_flows: SettlementDateFlows::Exclude
                }
            );
        }
    }
}
