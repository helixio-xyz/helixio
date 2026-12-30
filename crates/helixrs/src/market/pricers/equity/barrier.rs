//! Bounded inversion and event-aligned finite differences for cash dividends.
use super::grid::{Contract, invalid};
use super::{PricingError, PricingRiskFactors, Scalar, YieldCurve};
use crate::dates::ordinal;
use crate::instruments::equity::{Barrier, EquityOption};
use jiff::civil::Date;

impl crate::AnyInstrument {
    /// Solve for the flat volatility of a signed barrier premium in a chosen bracket.
    /// # Errors
    /// Rejects expired, touched and non-barrier options and unbracketed targets.
    pub fn barrier_implied_vol(
        &self,
        market: &crate::MarketContext,
        premium: Option<f64>,
        min_vol: f64,
        max_vol: f64,
        accuracy: f64,
        max_evaluations: usize,
    ) -> Result<f64, PricingError> {
        use crate::core::solve::{SolveTolerance, brent_monotone};
        let invalid = |msg: &str| PricingError::MalformedDeclaration {
            product: "EquityOption",
            detail: msg.to_owned(),
        };
        let Self::EquityOption(o) = self else {
            return Err(invalid("expected a barrier option"));
        };
        let barrier = o
            .barrier
            .ok_or_else(|| invalid("expected a barrier option"))?;
        if !(min_vol > 0.
            && max_vol.is_finite()
            && max_vol > min_vol
            && accuracy.is_finite()
            && accuracy > 0.
            && max_evaluations >= 3)
            || premium.is_some_and(|x| !x.is_finite())
        {
            return Err(invalid("invalid premium or volatility solver limits"));
        }
        market.priced(&self.risk_factors()?, |v| {
            if o.expiry <= v.as_of {
                return Err(invalid("expired barrier option"));
            }
            let spot = *v
                .equity_spots
                .first()
                .ok_or_else(|| invalid("missing spot"))?;
            if (barrier.kind.is_down() && spot <= barrier.level)
                || (!barrier.kind.is_down() && spot >= barrier.level)
            {
                return Err(invalid("barrier already touched"));
            }
            let vols = v
                .equity_vol
                .as_ref()
                .ok_or_else(|| invalid("missing volatility"))?;
            if vols.convention() != crate::marketdata::rate_vol::VolConvention::Lognormal {
                return Err(invalid("expected lognormal volatility"));
            }
            let discount = v.disc.discount(o.expiry)?;
            let t = vols.year_fraction(o.expiry);
            let price = |vol| {
                o.barrier_value(spot, discount, vol, t, v.as_of, barrier)
                    .map(|p| o.quantity * p)
            };
            let target = match premium {
                Some(p) => p,
                None => price(vols.vol(o.expiry, o.strike))?,
            };
            if !target.is_finite() {
                return Err(invalid("nonfinite target premium"));
            }
            let tol = SolveTolerance {
                residual: f64::MIN_POSITIVE,
                step: accuracy / max_vol.max(1.),
            };
            // Brent accepts only scalar evaluations. Preserve any grid error
            // and reject the entire inversion even if the search terminates.
            let mut failure = None;
            let result = brent_monotone(
                |vol| {
                    price(vol).unwrap_or_else(|e| {
                        failure = Some(e);
                        target
                    })
                },
                min_vol,
                max_vol,
                target,
                tol,
                max_evaluations - 1,
            );
            if let Some(e) = failure {
                return Err(e);
            }
            let root = result.map_err(|_| {
                invalid("volatility root not bracketed or evaluation limit reached")
            })?;
            Ok(root.value)
        })
    }
}

impl EquityOption {
    pub(super) fn barrier_value<R: Scalar>(
        &self,
        spot: R,
        discount: R,
        vol: R,
        t: f64,
        as_of: Date,
        b: Barrier,
    ) -> Result<R, PricingError> {
        let q = self.carry.as_ref().map_or(0., |c| c.yield_rate);
        if let Some(c) = &self.carry
            && c.dividends.iter().any(|x| x.0 > ordinal(as_of))
        {
            let contract = Contract {
                option: self,
                spot,
                rate: -discount.ln() / t,
                vol,
                t,
                as_of,
                exercise: &[],
                monitor: &[],
            };
            return contract.price(c.grid, false).map(|p| p.0).map_err(invalid);
        }
        Ok(crate::models::analytic::barrier_with_carry(
            spot,
            self.strike,
            b.level,
            b.rebate,
            discount,
            q,
            vol,
            t,
            self.kind,
            b.kind,
        ))
    }
}
