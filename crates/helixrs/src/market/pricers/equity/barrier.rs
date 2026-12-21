//! Bounded inversion and event-aligned finite differences for cash dividends.
use super::{PricingError, PricingRiskFactors, Scalar, YieldCurve};
use crate::dates::ordinal;
use crate::instruments::equity::{Barrier, EquityOption};
use crate::models::analytic::{BarrierKind, OptionKind};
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
            let price =
                |vol| o.quantity * o.barrier_value(spot, discount, vol, t, v.as_of, barrier);
            let target = premium.unwrap_or_else(|| price(vols.vol(o.expiry, o.strike)));
            if !target.is_finite() {
                return Err(invalid("nonfinite target premium"));
            }
            let tol = SolveTolerance {
                residual: f64::MIN_POSITIVE,
                step: accuracy / max_vol.max(1.),
            };
            let root = brent_monotone(price, min_vol, max_vol, target, tol, max_evaluations - 1)
                .map_err(|_| {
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
    ) -> R {
        let q = self.carry.as_ref().map_or(0., |c| c.yield_rate);
        if let Some(c) = &self.carry
            && c.dividends.iter().any(|x| x.0 > ordinal(as_of))
        {
            let start = ordinal(as_of);
            let end = ordinal(self.expiry);
            let mut events: Vec<_> = c
                .dividends
                .iter()
                .rev()
                .filter(|x| x.0 > start)
                .map(|&(day, cash)| (t * f64::from(end - day) / f64::from(end - start), cash))
                .collect();
            events.push((t, 0.));
            let grid = Grid {
                spot,
                rate: -discount.ln() / t,
                vol,
                q,
                events,
                n: c.grid,
                barrier: b,
                strike: self.strike,
                kind: self.kind,
            };
            // A knock-in is vanilla less the surviving payoff net of the expiry rebate.
            if matches!(b.kind, BarrierKind::DownIn | BarrierKind::UpIn) {
                return grid.solve(false, false) - grid.solve(true, true);
            }
            return grid.solve(true, false);
        }
        crate::models::analytic::barrier_with_carry(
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
        )
    }
}

struct Grid<R> {
    spot: R,
    rate: R,
    vol: R,
    q: f64,
    events: Vec<(f64, f64)>,
    n: usize,
    barrier: Barrier,
    strike: f64,
    kind: OptionKind,
}

impl<R: Scalar> Grid<R> {
    // Uniform spot grid. Pin the monitored boundary exactly. March backwards
    // with two implicit half steps after each discontinuity, then Crank-Nicolson.
    // Positions are clamped to the grid and its interval count is bounded by 1024.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    fn solve(&self, killed: bool, net: bool) -> R {
        let b = self.barrier;
        let down = killed && b.kind.is_down();
        let up = killed && !down;
        let low = if down { b.level } else { 0. };
        let high = if up {
            b.level
        } else {
            self.strike
                .max(low)
                .max(2.0_f64.powf(self.spot.value().log2().floor()))
                * 4.
        };
        let n = self.n;
        let dx = (high - low) / n as f64;
        let hit = R::from(if net { 0. } else { b.rebate });
        let adj = if net { b.rebate } else { 0. };
        let call = matches!(self.kind, OptionKind::Call);
        let mut v: Vec<R> = (0..=n)
            .map(|i| {
                let x = low + i as f64 * dx - self.strike;
                R::from((if call { x } else { -x }).max(0.) - adj)
            })
            .collect();
        if down {
            v[0] = hit;
        }
        if up {
            v[n] = hit;
        }
        let mut rhs = vec![R::additive_identity(); n + 1];
        let mut upper = rhs.clone();
        let mut elapsed = 0.;
        let total = self.events.last().map_or(1., |x| x.0);
        for &(end, cash) in &self.events {
            let steps = (((end - elapsed) / total * n as f64).ceil() as usize).max(1);
            let dt = (end - elapsed) / steps as f64;
            for k in 0..=steps {
                let (h, theta) = if k < 2 { (dt * 0.5, 1.) } else { (dt, 0.5) };
                let df = (-self.rate * h).exponential();
                rhs[0] = if down { hit } else { v[0] * df };
                // At large spot the continuation is affine in spot.
                rhs[n] = if up {
                    hit
                } else {
                    v[n] * df
                        + (v[n] - v[n - 1]) * (high / dx) * (R::from((-self.q * h).exp()) - df)
                };
                for i in 1..n {
                    let x = low / dx + i as f64;
                    let var = self.vol * self.vol * (x * x);
                    let drift = (self.rate - self.q) * x;
                    // Switch to one-sided drift if centered weights turn negative.
                    let (l, u) = if var.value() < drift.value().abs() {
                        if drift.value() > 0. {
                            (var * 0.5, var * 0.5 + drift)
                        } else {
                            (var * 0.5 - drift, var * 0.5)
                        }
                    } else {
                        ((var - drift) * 0.5, (var + drift) * 0.5)
                    };
                    let diag = l + u + self.rate;
                    let w = h * theta;
                    let d = R::from(1.) + diag * w - l * w * upper[i - 1];
                    upper[i] = u * w / d;
                    rhs[i] = (v[i]
                        + (l * v[i - 1] + u * v[i + 1] - diag * v[i]) * (h - w)
                        + l * w * rhs[i - 1])
                        / d;
                }
                for i in (1..n).rev() {
                    rhs[i] = rhs[i] + upper[i] * rhs[i + 1];
                }
                std::mem::swap(&mut v, &mut rhs);
            }
            if cash > 0. {
                // Pre-dividend value V(S) = post-dividend V(max(S-D,0)).
                for i in (1..=n).rev() {
                    let pos = (i as f64 - cash / dx).max(0.);
                    let j = (pos as usize).min(n - 1);
                    v[i] = v[j] + (v[j + 1] - v[j]) * (pos - j as f64);
                }
                if up {
                    v[n] = hit;
                }
            }
            elapsed = end;
        }
        let pos = (self.spot - low) / dx;
        let i = (pos.value() as usize).min(n - 1);
        v[i] + (v[i + 1] - v[i]) * (pos - i as f64)
    }
}
