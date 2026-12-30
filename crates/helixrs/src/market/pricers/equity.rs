//! Equity swaps, options and straddles.

use crate::core::scalar::Scalar;
use crate::curves::discount::YieldCurve;
use crate::market::context::{
    Priceable, PricingError, PricingRiskFactors, PricingView, RiskFactors,
};

mod barrier;
mod grid;

// --- EquityTotalReturnSwap --------------------------------------------------

impl PricingRiskFactors for crate::instruments::financing::EquityTotalReturnSwap {
    /// The funding collateral's discount curve and each constituent's spot.
    /// The funding index is read only for its past fixing, so no projection.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.funding_collateral).on_equities(&self.names))
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::financing::EquityTotalReturnSwap {
    /// The accrued value of the period under way: each
    /// constituent's shares at spot against the period's start price, plus
    /// its dividends, less the funding accrued in the period under way,
    /// undiscounted; nothing from the last reset on.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        const PRODUCT: &str = "EquityTotalReturnSwap";
        let as_of = view.as_of;
        let resets = &self.reset_schedule;
        if as_of >= resets[resets.len() - 1] {
            return Ok(R::additive_identity());
        }
        // The period under way, or the first before the trade starts.
        let period = resets.windows(2).position(|w| as_of < w[1]).unwrap_or(0);
        let start = resets[period];
        if view.equity_spots.len() != self.names.len() {
            return Err(PricingError::MissingEquitySpot {
                name: self.names[view.equity_spots.len().min(self.names.len() - 1)].clone(),
            });
        }
        let mut asset = R::additive_identity();
        for (i, name) in self.names.iter().enumerate() {
            let spot = view.equity_spots[i];
            // A later period starts from the equity's print at its reset; on
            // the reset date itself an unprinted fixing is today's spot.
            let key = crate::marketdata::fixings::equity_key(name);
            let start_price = if period == 0 {
                R::from(self.initial_prices[i])
            } else if start < as_of {
                view.fixings.fixing(&key, start)?
            } else {
                view.fixings.try_fixing(&key, start).unwrap_or(spot)
            };
            // Dividends with ex-date in (start, today]: after the period's
            // start, up to and including today.
            let dividends = if start < as_of {
                let key = crate::marketdata::fixings::dividend_key(name);
                view.fixings.sum_between(&key, start, as_of) * self.dividend_payout_ratio
            } else {
                R::additive_identity()
            };
            asset = asset + (spot - start_price + dividends) * self.quantities[i];
        }
        let funding = if let (Some(on), true) = (&self.funding_overnight, start < as_of) {
            // The prints from the period's start to today, accumulated: the
            // interest accrued so far, the margin on top of it.
            let index = self
                .funding_index
                .as_deref()
                .ok_or(PricingError::UnfixedFunding {
                    product: PRODUCT,
                    start,
                })?;
            let calendar = crate::statics::calendars::lookup(&on.calendar).map_err(|e| {
                PricingError::MalformedDeclaration {
                    product: PRODUCT,
                    detail: e.to_string(),
                }
            })?;
            let mut growth = R::multiplicative_identity();
            let mut sum = R::additive_identity();
            for obs in
                on.conventions
                    .observations(calendar.as_ref(), start, as_of, on.index_day_count)
            {
                let mut rate = view.fixings.fixing(index, obs.start)?;
                if let Some(cap) = on.conventions.cap {
                    rate = rate.min(&R::from(cap));
                }
                if let Some(floor) = on.conventions.floor {
                    rate = rate.max(&R::from(floor));
                }
                growth = growth * (rate * obs.weight + 1.0);
                sum = sum + rate * obs.weight;
            }
            let interest = match on.accumulation {
                crate::statics::conventions::AccrualCompounding::Simple => sum,
                _ => growth - 1.0,
            };
            (interest * self.funding_gearing
                + R::from(self.funding_margin * self.funding_day_count.year_fraction(start, as_of)))
                * self.funded_notional()
        } else if start < as_of {
            let rate = if self.funding_gearing == 0.0 {
                R::from(self.funding_margin)
            } else {
                let index = self
                    .funding_index
                    .as_deref()
                    .ok_or(PricingError::UnfixedFunding {
                        product: PRODUCT,
                        start,
                    })?;
                view.fixings.fixing(index, start)? * self.funding_gearing
                    + R::from(self.funding_margin)
            };
            rate * (self.funded_notional() * self.funding_day_count.year_fraction(start, as_of))
        } else {
            R::additive_identity()
        };
        let value = asset - funding;
        Ok(if self.pay_total_return { -value } else { value })
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "EquityTotalReturnSwap",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "EquityTotalReturnSwap",
        })
    }
}

// --- EquityOption -------------------------------------------------------------

impl PricingRiskFactors for crate::instruments::equity::EquityOption {
    /// The collateral's discount curve, the equity's spot and its vol surface.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral)
            .on_equities(std::slice::from_ref(&self.name))
            .with_equity_vols(&self.name))
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::equity::EquityOption {
    /// Black-Scholes on the dividend-free forward `F = S / P(T)`:
    /// `Q · P(T) · Black76(F, K, σ(T, K), τ)`, or the closed-form single-barrier
    /// value with a barrier, or Barone-Adesi–Whaley on that spot and forward
    /// when American (where only a put gains: a call on a share paying no
    /// dividend is never exercised early); zero on and after expiry.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if self.expiry <= view.as_of {
            return Ok(R::additive_identity());
        }
        let spot = *view
            .equity_spots
            .first()
            .ok_or_else(|| PricingError::MissingEquitySpot {
                name: self.name.clone(),
            })?;
        let vols = view
            .equity_vol
            .as_ref()
            .ok_or_else(|| PricingError::MissingEquityVols {
                name: self.name.clone(),
            })?;
        if vols.convention() != crate::marketdata::rate_vol::VolConvention::Lognormal {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "a normal vol surface",
                product: "EquityOption",
            });
        }
        let discount = view.disc.discount(self.expiry)?;
        if let Some(barrier) = self.barrier {
            // helixio holds no record of a touch, so a spot already through
            // the barrier is refused rather than priced as if untouched.
            let through = if barrier.kind.is_down() {
                spot.value() <= barrier.level
            } else {
                spot.value() >= barrier.level
            };
            if through {
                return Err(PricingError::UnsupportedForProduct {
                    entry_point: "a spot already through the barrier",
                    product: "EquityOption",
                });
            }
            let value = self.barrier_value(
                spot,
                discount,
                vols.vol(self.expiry, self.strike),
                vols.year_fraction(self.expiry),
                view.as_of,
                barrier,
            )?;
            return Ok(value * self.quantity);
        }
        let forward = spot / discount;
        let not_lognormal = |_| PricingError::UnsupportedForProduct {
            entry_point: "a non-positive forward under a lognormal surface",
            product: "EquityOption",
        };
        if self.exercise == crate::statics::listed_future::ExerciseStyle::American {
            let american = crate::models::analytic::barone_adesi_whaley(
                spot,
                forward,
                self.strike,
                vols.vol(self.expiry, self.strike),
                vols.year_fraction(self.expiry),
                discount,
                self.kind,
            )
            .map_err(not_lognormal)?;
            return Ok(american.value * self.quantity);
        }
        let undiscounted = crate::models::analytic::black76(
            forward,
            self.strike,
            vols.vol(self.expiry, self.strike),
            vols.year_fraction(self.expiry),
            self.kind,
        )
        .map_err(not_lognormal)?;
        Ok(undiscounted * discount * self.quantity)
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "EquityOption",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "EquityOption",
        })
    }
}

// --- Straddle -------------------------------------------------------------------

impl PricingRiskFactors for crate::instruments::straddle::Straddle {
    /// The one market both options read, checked equal at construction.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        self.first.risk_factors()
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::straddle::Straddle {
    /// The two options' values, summed.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Ok(Priceable::<R>::npv(&self.first, view)? + Priceable::<R>::npv(&self.second, view)?)
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "Straddle",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "Straddle",
        })
    }
}
