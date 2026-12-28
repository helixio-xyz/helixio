//! Generic product valuations over resolved market views.
//! Each family uses the same scalar-generic implementation for values and sensitivities.

mod bond_derivatives;
mod bonds;
mod common;
mod contingent;
mod credit;
pub(crate) use credit::{CdsBatch, comparison_protection};
mod basket;
mod equity;
mod financing;
mod fx;
mod inflation;
mod money_market;
pub(crate) mod mortgage;
mod rates;
mod repack;
mod swaptions;
pub use swaptions::BasketMethod;
pub use swaptions::{BermudanPortfolio, ExerciseRegion, Gaussian2, least_squares_mc};
#[cfg(test)]
mod tests;

use crate::core::scalar::Scalar;
use crate::instruments::AnyInstrument;
use crate::market::context::{
    Priceable, PricingError, PricingRiskFactors, PricingView, RiskFactors,
};

pub use bonds::{
    LatticeMoments, callable_oas_with, clean_price_at_oas_with, note_z_spread_with, z_spread_with,
};
pub(crate) use credit::{CdsLegs, CdsSolveCache};
pub use credit::{
    CdsOptionValue, IndexIntrinsic, IndexSkew, NoteComponents, cds_jump_to_default,
    cds_option_implied_vol, cds_option_value, index_intrinsic, index_skew,
};
pub use financing::fair_margin_with;
pub use fx::fair_forward_rate;
pub(crate) use fx::today_rate_between;
pub(crate) use money_market::{money_market_clean_price_at_oas_with, money_market_oas_with};
pub use rates::{Caplet, OptionletGreeks, fra_settlement, futures_convexity, futures_price};
pub(crate) use rates::{SideCurves, conversion, fra_rate, leg_boundaries};

impl PricingRiskFactors for AnyInstrument {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        crate::instruments::dispatch!(self, product => product.risk_factors())
    }
}

impl<R: Scalar> Priceable<R> for AnyInstrument {
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        crate::instruments::dispatch!(self, product => product.npv(view))
    }

    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        crate::instruments::dispatch!(self, product => product.par_rate(view))
    }

    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        crate::instruments::dispatch!(self, product => product.par_spread(view))
    }
}
pub use mortgage::Refinancing;
