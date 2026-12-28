//! Joint lognormal terminal prices, under the payout currency measure.
use crate::{
    BasketOption, BasketPayoff,
    core::scalar::Scalar,
    curves::discount::YieldCurve,
    market::context::{Priceable, PricingError, PricingRiskFactors, PricingView, RiskFactors},
    models::{credit::covariance_nodes, repack_sim::Stream},
};

impl PricingRiskFactors for BasketOption {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral).on_equities(&self.names))
    }
}

// Margrabe, also Black when the second leg is deterministic.
fn exchange<R: Scalar>(a: R, b: R, sd: f64, sign: f64) -> R {
    if sd == 0. || b.value() == 0. || a.value() <= 0. {
        return ((a - b) * sign).max(&R::additive_identity());
    }
    let d = (a / b).ln() / sd + 0.5 * sd;
    (a * (d * sign).normal_cdf() - b * ((d - sd) * sign).normal_cdf()) * sign
}

// Plackett integral, reflecting the second variate for negative correlation.
fn joint<R: Scalar>(x: R, y: R, rho: f64) -> R {
    if rho == 1. {
        return x.min(&y).normal_cdf();
    }
    if rho == -1. {
        return (x.normal_cdf() + y.normal_cdf() - 1.).max(&R::additive_identity());
    }
    let mut p = x.normal_cdf() * y.normal_cdf();
    if rho != 0. {
        let y = y * rho.signum();
        let diff = (x - y) * (x - y);
        let sum = (x + y) * (x + y);
        for (a, b, w) in covariance_nodes((1. - rho.abs()).sqrt()) {
            p = p + (diff * a + sum * b).exponential() * (w * rho.signum());
        }
    }
    p
}

// Under the second asset numeraire the normals shift by (rho*s2, s2).
fn correlation<R: Scalar>(f: &[R], sd: &[f64], rho: f64, k: R, trigger: R, sign: f64) -> R {
    if sd[0] == 0. {
        return if (f[0] - trigger).value() * sign > 0. {
            exchange(f[1], k, sd[1], sign)
        } else {
            R::additive_identity()
        };
    }
    let x = ((f[0] / trigger).ln() / sd[0] - 0.5 * sd[0]) * sign;
    if sd[1] == 0. || k.value() == 0. {
        return exchange(f[1], k, sd[1], sign) * (x + sign * rho * sd[1]).normal_cdf();
    }
    let y = ((f[1] / k).ln() / sd[1] - 0.5 * sd[1]) * sign;
    ((f[1] * joint(x + sign * rho * sd[1], y + sign * sd[1], rho) - k * joint(x, y, rho)) * sign)
        .max(&R::additive_identity())
}

impl BasketOption {
    // Prices already include units. During pricing all amounts are discounted.
    pub(crate) fn cash<R: Scalar>(&self, prices: &[R], discount: R) -> R {
        let sign = self.kind.sign();
        let level = match self.payoff {
            BasketPayoff::Basket => prices.iter().fold(R::additive_identity(), |a, &b| a + b),
            BasketPayoff::BestOf => prices[1..].iter().fold(prices[0], |a, b| a.max(b)),
            BasketPayoff::WorstOf => prices[1..].iter().fold(prices[0], |a, b| a.min(b)),
            BasketPayoff::Spread | BasketPayoff::Exchange => prices[0] - prices[1],
            BasketPayoff::Correlation(t) => {
                if (prices[0] - discount * t).value() * sign <= 0. {
                    return R::additive_identity();
                }
                prices[1]
            }
        };
        ((level - discount * self.strike) * sign).max(&R::additive_identity())
    }

    // A fixed stream keeps paths common to AD and bumped repricings.
    fn simulate<R: Scalar>(&self, f: &[R], sd: &[f64], discount: R) -> R {
        const PAIRS: u32 = 16384;
        let mut stream = Stream::new(130, 0, false);
        let mut z = vec![0.; f.len()];
        let mut up = f.to_vec();
        let mut down = f.to_vec();
        let mut sum = R::additive_identity();
        for _ in 0..PAIRS {
            for i in 0..f.len() {
                z[i] = stream.normal();
                let shock = sd[i]
                    * self.factor[i][..=i]
                        .iter()
                        .zip(&z)
                        .map(|(a, b)| a * b)
                        .sum::<f64>();
                let drift = -0.5 * sd[i] * sd[i];
                up[i] = f[i] * (drift + shock).exp();
                down[i] = f[i] * (drift - shock).exp();
            }
            sum = sum + self.cash(&up, discount) + self.cash(&down, discount);
        }
        sum / f64::from(2 * PAIRS)
    }
}

impl<R: Scalar> Priceable<R> for BasketOption {
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if view.as_of >= self.expiry {
            return Ok(R::additive_identity());
        }
        if view.equity_spots.len() != self.names.len() {
            return Err(PricingError::MalformedDeclaration {
                product: "BasketOption",
                detail: "expected one spot per active asset".into(),
            });
        }
        let t = f64::from((self.expiry - view.as_of).get_days()) / 365.;
        let d = view.disc.discount(self.expiry)?;
        let f: Vec<_> = self
            .assets
            .iter()
            .zip(&view.equity_spots)
            .map(|(a, &s)| s * (a.weight * (-a.yield_rate * t).exp()))
            .collect();
        let sd: Vec<_> = self
            .assets
            .iter()
            .map(|a| a.volatility * t.sqrt())
            .collect();
        let sign = self.kind.sign();
        let k = d * self.strike;
        if f.len() == 1 {
            return Ok(exchange(f[0], k, sd[0], sign));
        }
        if matches!(self.payoff, BasketPayoff::BestOf | BasketPayoff::WorstOf)
            && self
                .factor
                .iter()
                .zip(&sd)
                .all(|(row, &v)| row[0] == 1. && v == sd[0])
        {
            let level = f[1..].iter().fold(f[0], |a, b| {
                if self.payoff == BasketPayoff::BestOf {
                    a.max(b)
                } else {
                    a.min(b)
                }
            });
            return Ok(exchange(level, k, sd[0], sign));
        }
        Ok(match self.payoff {
            BasketPayoff::Exchange | BasketPayoff::Spread if self.strike == 0. => {
                let variance =
                    (sd[0] - sd[1]).powi(2) + 2. * sd[0] * sd[1] * (1. - self.factor[1][0]);
                exchange(f[0], f[1], variance.sqrt(), sign)
            }
            BasketPayoff::Correlation(trigger) => {
                correlation(&f, &sd, self.factor[1][0], k, d * trigger, sign)
            }
            _ => self.simulate(&f, &sd, d),
        })
    }
    fn par_rate(&self, _: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "BasketOption",
        })
    }
    fn par_spread(&self, _: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "BasketOption",
        })
    }
}
