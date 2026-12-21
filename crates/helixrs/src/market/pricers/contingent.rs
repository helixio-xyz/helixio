//! Present values conditional on unexercised and untriggered contracts.
use crate::{
    DayCountFraction,
    core::scalar::Scalar,
    curves::discount::YieldCurve,
    instruments::{
        bonds::curve_npv,
        contingent::{CatastropheBond, ConvertibleBond, FloatFloatSwaption},
    },
    market::context::{Priceable, PricingError, PricingRiskFactors, PricingView, RiskFactors},
    models::analytic::{OptionKind, bachelier},
};

macro_rules! no_par {
    ($ty:ident) => {
        fn par_rate(&self, _: &PricingView<'_, R>) -> Result<R, PricingError> {
            Err(PricingError::UnsupportedForProduct {
                entry_point: "par_rate",
                product: stringify!($ty),
            })
        }
    };
}
impl PricingRiskFactors for FloatFloatSwaption {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        self.swap.risk_factors()
    }
}
impl<R: Scalar> Priceable<R> for FloatFloatSwaption {
    no_par!(FloatFloatSwaption);
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if self.expiry <= view.as_of {
            return Ok(R::additive_identity());
        }
        let annuity = self.swap.spread_leg.bpv(&view.disc)? / 1e-4;
        if annuity.value() <= 0.0 {
            return Err(PricingError::MalformedDeclaration {
                product: "FloatFloatSwaption",
                detail: "require positive spread annuity".into(),
            });
        }
        // PV/A = contractual spread minus fair spread. A receiver owns a put on the fair spread.
        let forward = -self.swap.npv(view)? / annuity + self.swap.spread;
        let kind = if self.receive_spread {
            OptionKind::Put
        } else {
            OptionKind::Call
        };
        Ok(annuity
            * bachelier(
                forward,
                self.swap.spread,
                R::from(self.normal_vol),
                DayCountFraction::Act365Fixed.year_fraction(view.as_of, self.expiry),
                kind,
            ))
    }
}
impl PricingRiskFactors for ConvertibleBond {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        self.conversion.risk_factors()
    }
}
impl<R: Scalar> Priceable<R> for ConvertibleBond {
    no_par!(ConvertibleBond);
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Ok(curve_npv(&self.bond, &view.disc, view.as_of)? + self.conversion.npv(view)?)
    }
}
impl PricingRiskFactors for CatastropheBond {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral))
    }
}
impl<R: Scalar> Priceable<R> for CatastropheBond {
    no_par!(CatastropheBond);
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let start = view.as_of.max(self.bond.schedule[0]);
        let mut pv = R::additive_identity();
        for (date, amount) in self.bond.dated_flows_per_100(view.as_of) {
            let years = DayCountFraction::Act365Fixed.year_fraction(start, date);
            let remaining = 1.0 + self.loss_fraction * (-self.intensity * years).exp_m1();
            pv = pv + view.disc.discount(date)? * (amount * remaining * self.bond.face / 100.0);
        }
        Ok(pv)
    }
}

use crate::LatticeConvertible;
impl PricingRiskFactors for LatticeConvertible {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        self.conversion.risk_factors()
    }
}
fn tree_error(detail: &str) -> PricingError {
    PricingError::MalformedDeclaration {
        product: "LatticeConvertible",
        detail: detail.into(),
    }
}
impl LatticeConvertible {
    fn tree_inputs<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<(R, R), PricingError> {
        let option = &self.conversion;
        let spot = *view
            .equity_spots
            .first()
            .ok_or_else(|| PricingError::MissingEquitySpot {
                name: option.name.clone(),
            })?;
        let surface = view
            .equity_vol
            .as_ref()
            .ok_or_else(|| PricingError::MissingEquityVols {
                name: option.name.clone(),
            })?;
        if surface.convention() != crate::VolConvention::Lognormal || spot.value() <= 0. {
            return Err(tree_error(
                "require positive equity spot and a lognormal volatility surface",
            ));
        }
        let vol = surface.vol(option.expiry, option.strike);
        Ok((spot, vol))
    }
}
impl<R: Scalar> Priceable<R> for LatticeConvertible {
    no_par!(LatticeConvertible);
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let option = &self.conversion;
        if view.as_of >= option.expiry {
            return Ok(R::additive_identity());
        }
        let (spot, vol) = self.tree_inputs(view)?;
        let t = DayCountFraction::Act365Fixed.year_fraction(view.as_of, option.expiry);
        let r = -view.disc.discount(option.expiry)?.ln() / t;
        self.node_price(
            view.as_of,
            spot,
            vol,
            r,
            self.steps,
            &self.exercise_grid(view.as_of, self.steps)?,
            &self.spreads,
            0.,
            self.trigger,
            self.protection,
        )
    }
}

// Before conversion opens, a step without cash rights has no stock decision.
// Keep discounting separate so consecutive nodes can be evaluated together.
fn rollback<R: Scalar>(value: &mut [R], prob: &mut [R], r: R, dt: f64, up: R, credit: Option<f64>) {
    let down = -up + 1.;
    let parents = value.len() - 1;
    if let Some(spread) = credit {
        // Discount each child once before either parent consumes it.
        for (v, &p) in value.iter_mut().zip(prob.iter()) {
            *v = *v / ((r + (-p + 1.) * spread) * dt + 1.);
        }
        for j in 0..parents {
            value[j] = down * value[j] + up * value[j + 1];
            prob[j] = down * prob[j] + up * prob[j + 1];
        }
    } else {
        let discount = r * dt + 1.;
        for j in 0..parents {
            value[j] = (down * value[j] + up * value[j + 1]) / discount;
        }
    }
}

fn up_probability<R: Scalar>(dx: R, drift: R, rate_step: f64) -> Result<R, PricingError> {
    let up = if dx.value() == 0. {
        R::from(0.5)
    } else {
        drift / dx * 0.5 + 0.5
    };
    if !(0.0..=1.0).contains(&up.value()) || rate_step <= -1. || dx.value() < 0. {
        return Err(tree_error(
            "invalid tree probability or discount, increase steps",
        ));
    }
    Ok(up)
}

struct ExerciseGrid<'a> {
    coupon: Vec<f64>,
    redemption: f64,
    rights: Vec<Option<&'a crate::ConvertibleRight>>,
    first: usize,
}

impl LatticeConvertible {
    fn exercise_grid(
        &self,
        today: jiff::civil::Date,
        steps: u32,
    ) -> Result<ExerciseGrid<'_>, PricingError> {
        let n = steps as usize;
        // Integer calendar days avoid rounding an exact conversion boundary up.
        let days = |d: jiff::civil::Date| u64::try_from((d - today).get_days()).unwrap_or_default();
        let total = days(self.conversion.expiry);
        let grid = |date, rounding| {
            usize::try_from((days(date) * u64::from(steps) + rounding) / total)
                .map_err(|_| tree_error("exercise date outside grid"))
        };
        let mut coupon = vec![0.; n + 1];
        let mut redemption = 0.;
        for (_, pay, c, p) in self.bond.accrued_coupons_and_principal_per_100(today) {
            let i = grid(pay, total / 2)?;
            coupon[i.clamp(1, n)] += c;
            redemption += p;
        }
        let mut rights = vec![None; n + 1];
        for right in self.rights.iter().filter(|x| x.date >= today) {
            let i = grid(right.date, total / 2)?;
            if i >= n || (i == 0 && right.date > today) || rights[i].replace(right).is_some() {
                return Err(tree_error("exercise dates collide on grid, increase steps"));
            }
        }
        let first = grid(self.from, total - 1)?;
        Ok(ExerciseGrid {
            coupon,
            redemption,
            rights,
            first,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn node_price<R: Scalar>(
        &self,
        today: jiff::civil::Date,
        spot: R,
        vol: R,
        r: R,
        steps: u32,
        events: &ExerciseGrid<'_>,
        spreads: &[(f64, f64)],
        shift: f64,
        trigger: f64,
        protection: f64,
    ) -> Result<R, PricingError> {
        let option = &self.conversion;
        let years = |d| DayCountFraction::Act365Fixed.year_fraction(today, d);
        let n = steps as usize;
        let t = years(option.expiry);
        let dt = t / f64::from(steps);

        let dx = vol * dt.sqrt();
        let drift = (r - self.dividend - vol * vol * 0.5) * dt;
        let up = up_probability(dx, drift, r.value() * dt)?;
        let coupon = &events.coupon;
        let rights = &events.rights;
        let first = events.first;
        let mut value = vec![R::from(events.redemption); n + 1];
        let mut prob = vec![R::additive_identity(); n + 1];
        let jump = (dx * 2.).exponential();
        let parity = spot * (100. / option.strike);
        // Discount the two child values at their own probability-weighted
        // credit rates. A cash exercise resets conversion probability to zero.
        for step in (0..=steps).rev() {
            let level = f64::from(step);
            let i = step as usize;
            let spread = forward_spread(spreads, self.spread, level * dt, dt) + shift;
            let credit = spread != 0. || !spreads.is_empty();
            if i < first && rights[i].is_none() {
                rollback(
                    &mut value[..i + 2],
                    &mut prob[..i + 2],
                    r,
                    dt,
                    up,
                    credit.then_some(spread),
                );
                if coupon[i] != 0. {
                    for v in &mut value[..=i] {
                        *v = *v + coupon[i];
                    }
                }
                continue;
            }
            let adjustment = (self.dividend.max(0.) * protection * level * dt).exp();
            let mut stock = parity
                * (if dx.value() == 0. {
                    drift * level
                } else {
                    -dx * level
                })
                .exponential();
            let down = -up + 1.;
            // Conversion-only dates need no cash-right or coupon logic.
            if i < n && i >= first && rights[i].is_none() && coupon[i] == 0. && credit {
                let pv = |v: R, p: R| v / ((r + (-p + 1.) * spread) * dt + 1.);
                let mut left = pv(value[0], prob[0]);
                for j in 0..=i {
                    let right = pv(value[j + 1], prob[j + 1]);
                    let hold = down * left + up * right;
                    let convert = stock * adjustment;
                    let conversion_prob = down * prob[j] + up * prob[j + 1];
                    (value[j], prob[j]) = if convert.value() >= hold.value() {
                        (convert, R::from(1.))
                    } else {
                        (hold, conversion_prob)
                    };
                    left = right;
                    stock = stock * jump;
                }
                continue;
            }
            for j in 0..=i {
                if i < n {
                    if spread == 0. && spreads.is_empty() {
                        value[j] = (down * value[j] + up * value[j + 1]) / (r * dt + 1.);
                    } else {
                        let pv = |k: usize| value[k] / ((r + (-prob[k] + 1.) * spread) * dt + 1.);
                        value[j] = down * pv(j) + up * pv(j + 1);
                        prob[j] = down * prob[j] + up * prob[j + 1];
                    }
                }
                if let Some(x) = rights[i]
                    && (!x.call || stock.value() >= trigger * (100. / option.strike))
                    && if x.call {
                        value[j].value() > x.price
                    } else {
                        value[j].value() < x.price
                    }
                {
                    value[j] = R::from(x.price);
                    prob[j] = R::additive_identity();
                }
                if i >= first && stock.value() * adjustment >= value[j].value() {
                    value[j] = stock * adjustment;
                    prob[j] = R::from(1.);
                }
                // Coupons due at exercise are retained.
                value[j] = value[j] + coupon[i];
                stock = stock * jump;
            }
        }
        let result = value[0] * (self.bond.face / 100.);
        if !result.value().is_finite() {
            return Err(tree_error("nonfinite lattice value"));
        }
        Ok(result)
    }
}

impl LatticeConvertible {
    /// Grid study and full repricing sensitivities. Spreads are annual
    /// forwards through each ACT/365F end year, flat after the last one.
    /// A call requires the specified share price on its date. Protection
    /// reinvests a fraction of positive continuous dividends from settlement.
    /// Vega and CS01 are changes for +1 vol point and +1 bp respectively.
    ///
    /// # Errors
    /// Requires a live contract, positive spot, volatility and valid grids,
    /// forward spread schedule, trigger and protection fraction.
    #[allow(clippy::too_many_arguments)]
    pub fn convertible_risk(
        &self,
        curve: &impl YieldCurve<f64>,
        spot: f64,
        volatility: f64,
        spreads: &[(f64, f64)],
        trigger: f64,
        protection: f64,
        grids: &[u32],
        spot_bump: f64,
    ) -> Result<crate::market::frame::Records, PricingError> {
        self.convertible_risk_with_overrides(
            curve,
            spot,
            volatility,
            Some(spreads),
            Some(trigger),
            Some(protection),
            grids,
            spot_bump,
        )
    }

    /// Reprice the booked instrument. Each omitted scenario input inherits its booked value.
    /// An explicit empty schedule selects the original flat spread.
    ///
    /// # Errors
    /// As for [Self::convertible_risk].
    #[allow(clippy::too_many_arguments)]
    pub fn convertible_risk_with_overrides(
        &self,
        curve: &impl YieldCurve<f64>,
        spot: f64,
        volatility: f64,
        spreads: Option<&[(f64, f64)]>,
        trigger: Option<f64>,
        protection: Option<f64>,
        grids: &[u32],
        spot_bump: f64,
    ) -> Result<crate::market::frame::Records, PricingError> {
        use crate::market::frame::{Column, Records};
        let spreads = spreads.unwrap_or(&self.spreads);
        let trigger = trigger.unwrap_or(self.trigger);
        let protection = protection.unwrap_or(self.protection);
        Self::validate_terms(spreads, trigger, protection)?;
        let today = curve.reference_date();
        let expiry = self.conversion.expiry;
        let t = DayCountFraction::Act365Fixed.year_fraction(today, expiry);
        if t <= 0.
            || ![spot, volatility, spot_bump].iter().all(|x| x.is_finite())
            || spot <= 0.
            || volatility <= 0.
            || spot_bump <= 0.
            || spot_bump >= 1.
            || grids.iter().any(|n| !(2..=2048).contains(n))
        {
            return Err(tree_error("invalid convertible scenario or maturity"));
        }
        let rate = -curve.discount(expiry)?.ln() / t;
        let default = [self.steps];
        let grids = if grids.is_empty() {
            &default[..]
        } else {
            grids
        };
        let mut rows = Vec::new();
        for &steps in grids {
            let events = self.exercise_grid(today, steps)?;
            let price = |s, v, h| {
                self.node_price(
                    today, s, v, rate, steps, &events, spreads, h, trigger, protection,
                )
            };
            let h = spot * spot_bump;
            let base = price(spot, volatility, 0.)?;
            let lo = price(spot - h, volatility, 0.)?;
            let hi = price(spot + h, volatility, 0.)?;
            let row = [
                f64::from(steps),
                base,
                (hi - lo) / (2. * h),
                ((hi - base) + (lo - base)) / (h * h),
                price(spot, volatility + 0.01, 0.)? - base,
                price(spot, volatility, 0.0001)? - base,
            ];
            if !row.iter().all(|x| x.is_finite()) {
                return Err(tree_error("nonfinite sensitivity"));
            }
            rows.push(row);
        }
        Ok(Records::new(
            ["steps", "price", "delta", "gamma", "vega", "cs01"]
                .into_iter()
                .enumerate()
                .map(|(i, name)| (name, Column::Number(rows.iter().map(|r| r[i]).collect())))
                .collect(),
        ))
    }
}

// Average the annual forward spread over the step, including any stub
// on the far side of a pillar that falls between consecutive nodes.
fn forward_spread(spreads: &[(f64, f64)], flat: f64, start: f64, dt: f64) -> f64 {
    let Some(&(_, last)) = spreads.last() else {
        return flat;
    };
    let mut at = start;
    let mut total = 0.;
    for &(end, s) in &spreads[spreads.partition_point(|x| x.0 <= start)..] {
        if end >= start + dt {
            return (total + (dt - (at - start)) * s) / dt;
        }
        total += (end - at) * s;
        at = end;
    }
    (total + (dt - (at - start)) * last) / dt
}
