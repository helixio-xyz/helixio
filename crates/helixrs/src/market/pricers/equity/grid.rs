//! Product payoffs and dated conditions on the shared discretizations.
use super::{PricingError, PricingRiskFactors, Scalar, YieldCurve};
use crate::core::finite_difference::{self as fd, Factors, GridRow, Line, Scheme};
use crate::dates::ordinal;
use crate::statics::listed_future::ExerciseStyle;
use crate::{AnyInstrument, BarrierKind, BasketPayoff, EquityOption, MarketContext, VolConvention};
use jiff::civil::Date;

pub(super) fn invalid(msg: &str) -> PricingError {
    PricingError::MalformedDeclaration {
        product: "finite difference",
        detail: msg.into(),
    }
}

impl AnyInstrument {
    /// Grid prices for equity options or two-asset exchange options. Supply
    /// increasing interval counts. Extra exercise dates make a European
    /// vanilla Bermudan. Empty monitoring means continuous, otherwise only
    /// the given dates are monitored. Optional reference is a signed premium.
    /// # Errors
    /// Invalid schedules, expired contracts, unsupported terms or solver failures.
    pub fn grid_prices(
        &self,
        market: &MarketContext,
        intervals: &[u32],
        exercise: &[Date],
        monitor: &[Date],
        reference: Option<f64>,
    ) -> Result<Vec<GridRow>, PricingError> {
        let limit = if matches!(self, Self::BasketOption(_)) {
            256
        } else {
            1024
        };
        if intervals.is_empty()
            || intervals.iter().any(|n| !(4..=limit).contains(n))
            || intervals.windows(2).any(|w| w[0] >= w[1])
            || reference.is_some_and(|p| !p.is_finite())
        {
            return Err(invalid(
                "expected increasing grids (4–1024, exchange up to 256) and finite reference",
            ));
        }
        market.priced(&self.risk_factors()?, |v| {
            let mut rows: Vec<GridRow> = vec![];
            for &n in intervals {
                let (price, warning) = match self {
                    Self::EquityOption(o) => {
                        if o.expiry <= v.as_of
                            || exercise
                                .iter()
                                .chain(monitor)
                                .any(|&d| d <= v.as_of || d > o.expiry)
                            || (!exercise.is_empty()
                                && (o.barrier.is_some() || o.exercise == ExerciseStyle::American))
                            || (!monitor.is_empty() && o.barrier.is_none())
                        {
                            return Err(invalid("incompatible exercise or monitoring schedule"));
                        }
                        let spot = *v
                            .equity_spots
                            .first()
                            .ok_or_else(|| invalid("missing spot"))?;
                        let vols = v
                            .equity_vol
                            .as_ref()
                            .filter(|s| s.convention() == VolConvention::Lognormal)
                            .ok_or_else(|| invalid("expected lognormal volatility"))?;
                        let t = vols.year_fraction(o.expiry);
                        let contract = Contract {
                            option: o,
                            spot,
                            rate: -v.disc.discount(o.expiry)?.ln() / t,
                            vol: vols.vol(o.expiry, o.strike),
                            t,
                            as_of: v.as_of,
                            exercise,
                            monitor,
                        };
                        let (p, w) = contract.price(n as usize, true).map_err(invalid)?;
                        (p * o.quantity, w)
                    }
                    Self::BasketOption(o)
                        if o.payoff == BasketPayoff::Exchange
                            && exercise.is_empty()
                            && monitor.is_empty()
                            && o.expiry > v.as_of =>
                    {
                        let t = f64::from((o.expiry - v.as_of).get_days()) / 365.;
                        let [a, b] = o.assets.as_slice() else {
                            return Err(invalid("expected two assets"));
                        };
                        let [s, z] = v.equity_spots.as_slice() else {
                            return Err(invalid("expected two spots"));
                        };
                        let f = [
                            s * a.weight * (-a.yield_rate * t).exp(),
                            z * b.weight * (-b.yield_rate * t).exp(),
                        ];
                        exchange(
                            n,
                            t,
                            f,
                            [a.volatility, b.volatility],
                            o.factor[1][0],
                            o.kind.sign(),
                        )
                        .map_err(invalid)?
                    }
                    _ => return Err(invalid("expected live equity or exchange option")),
                };
                rows.push(diagnostic(n, price, warning, reference, rows.last())?);
            }
            Ok(rows)
        })
    }
}

fn diagnostic(
    n: u32,
    price: f64,
    warning: bool,
    reference: Option<f64>,
    previous: Option<&GridRow>,
) -> Result<GridRow, PricingError> {
    let error = reference.map(|r| price - r);
    if !price.is_finite() || error.is_some_and(|e| !e.is_finite()) {
        return Err(invalid("nonfinite grid price or error"));
    }
    let order = previous.and_then(|prev| {
        let ratio = f64::from(n) / f64::from(prev.intervals);
        let p = (prev.error?.abs().ln() - error?.abs().ln()) / ratio.ln();
        p.is_finite().then_some(p)
    });
    Ok(GridRow {
        intervals: n,
        price,
        warning: warning || n < 16,
        error,
        order,
    })
}

pub(super) struct Contract<'a, R> {
    pub option: &'a EquityOption,
    pub spot: R,
    pub rate: R,
    pub vol: R,
    pub t: f64,
    pub as_of: Date,
    pub exercise: &'a [Date],
    pub monitor: &'a [Date],
}

#[derive(Clone, Copy)]
enum Event {
    Cash(f64),
    Exercise,
    Observe,
}

fn interpolate<R: Scalar>(x: &[f64], v: &[R], s: R) -> Result<R, &'static str> {
    if !(x[0]..=x[x.len() - 1]).contains(&s.value()) {
        return Err("spot outside grid");
    }
    let j = x.partition_point(|&p| p < s.value()).max(1);
    Ok(v[j - 1] + (v[j] - v[j - 1]) * ((s - x[j - 1]) / (x[j] - x[j - 1])))
}

impl<R: Scalar> Contract<'_, R> {
    pub(super) fn price(&self, n: usize, adaptive: bool) -> Result<(R, bool), &'static str> {
        let start = ordinal(self.as_of);
        let end = ordinal(self.option.expiry);
        // Backwards on a common date: observe ex-dividend, shift, then
        // allow exercise on the cum-dividend price.
        let mut events: Vec<_> = self
            .monitor
            .iter()
            .map(|&d| (ordinal(d), Event::Observe))
            .collect();
        if let Some(c) = &self.option.carry {
            events.extend(
                c.dividends
                    .iter()
                    .filter(|e| e.0 > start)
                    .map(|&(d, c)| (d, Event::Cash(c))),
            );
        }
        events.extend(self.exercise.iter().map(|&d| (ordinal(d), Event::Exercise)));
        events.sort_by_key(|e| std::cmp::Reverse(e.0));
        let dates: Vec<_> = events
            .iter()
            .map(|e| self.t * (f64::from(end - e.0) / f64::from(end - start)))
            .collect();
        let n = u32::try_from(n).map_err(|_| "grid too large")?;
        let solve = |killed, net| self.solve(n, adaptive, killed, net, &events, &dates);
        if self
            .option
            .barrier
            .is_some_and(|b| matches!(b.kind, BarrierKind::DownIn | BarrierKind::UpIn))
        {
            let (plain, a) = solve(false, false)?;
            let (out, b) = solve(true, true)?;
            Ok((plain - out, a || b))
        } else {
            solve(self.option.barrier.is_some(), false)
        }
    }

    fn mesh(
        &self,
        count: u32,
        adaptive: bool,
        barrier: Option<crate::Barrier>,
    ) -> Result<Vec<f64>, &'static str> {
        let o = self.option;
        let continuous = barrier.filter(|_| self.monitor.is_empty());
        let down = continuous.is_some_and(|b| b.kind.is_down());
        let up = continuous.is_some() && !down;
        let low = continuous.filter(|_| down).map_or(0., |b| b.level);
        let high = continuous.filter(|_| up).map_or_else(
            || {
                4. * o
                    .strike
                    .max(low)
                    .max(2_f64.powf(self.spot.value().log2().floor()))
                    .max(barrier.map_or(0., |b| b.level))
            },
            |b| b.level,
        );
        if self.spot.value() <= low || self.spot.value() >= high {
            return Err("spot outside live domain");
        }

        let x = if adaptive {
            let focus = if (low..=high).contains(&o.strike) {
                o.strike
            } else {
                self.spot.value()
            };
            fd::axis(low, high, focus, (high - low) / 10., count)?
        } else {
            (0..=count)
                .map(|i| low + f64::from(i) * ((high - low) / f64::from(count)))
                .collect()
        };
        Ok(x)
    }

    fn solve(
        &self,
        count: u32,
        adaptive: bool,
        killed: bool,
        net: bool,
        events: &[(i32, Event)],
        dates: &[f64],
    ) -> Result<(R, bool), &'static str> {
        let o = self.option;
        let q = o.carry.as_ref().map_or(0., |c| c.yield_rate);
        let barrier = o.barrier.filter(|_| killed);
        let continuous = barrier.filter(|_| self.monitor.is_empty());
        let down = continuous.is_some_and(|b| b.kind.is_down());
        let up = continuous.is_some() && !down;
        let n = count as usize;
        let x = self.mesh(count, adaptive, barrier)?;
        let low = x[0];
        let high = x[n];
        let rebate = barrier.map_or(0., |b| b.rebate);
        let hit = R::from(if net { 0. } else { rebate });
        let payoff = |s: f64| {
            R::from(((s - o.strike) * o.kind.sign()).max(0.) - if net { rebate } else { 0. })
        };
        let mut v: Vec<_> = x.iter().copied().map(payoff).collect();
        if down {
            v[0] = hit;
        }
        if up {
            v[n] = hit;
        }
        let mut line = Line::new();
        let mut warning = false;
        fd::march(
            self.t,
            count,
            Scheme::Damped,
            dates,
            |_, h, theta, index| {
                if h > 0. {
                    let df = (-self.rate * h).exponential();
                    let left = if down { hit } else { v[0] * df };
                    let right = if up {
                        hit
                    } else {
                        v[n] * df
                            + (v[n] - v[n - 1])
                                * (high / (x[n] - x[n - 1]))
                                * (R::from((-q * h).exp()) - df)
                    };
                    warning |= line.advance(&x, &mut v, h, theta, [left, right], |s| {
                        (
                            self.vol * self.vol * (s * s),
                            (self.rate - q) * s,
                            self.rate,
                        )
                    })?;
                }
                let event = index.map(|i| events[i].1);
                match event {
                    Some(Event::Cash(cash)) => {
                        for i in (1..=n).rev() {
                            // A jump through the lower absorbing boundary pays the rebate.
                            v[i] = if x[i] - cash <= low {
                                v[0]
                            } else {
                                interpolate(&x, &v, R::from(x[i] - cash))?
                            };
                        }
                        if up {
                            v[n] = hit;
                        }
                    }
                    Some(Event::Observe) if killed => {
                        if let Some(b) = barrier {
                            for (&s, p) in x.iter().zip(&mut v) {
                                if if b.kind.is_down() {
                                    s <= b.level
                                } else {
                                    s >= b.level
                                } {
                                    *p = hit;
                                }
                            }
                        }
                    }
                    _ => {}
                }
                if o.exercise == ExerciseStyle::American || matches!(event, Some(Event::Exercise)) {
                    for (&s, p) in x.iter().zip(&mut v) {
                        *p = (*p).max(&payoff(s));
                    }
                }
                if event.is_some() {
                    line = Line::new();
                }
                Ok(())
            },
        )?;
        Ok((interpolate(&x, &v, self.spot)?, warning))
    }
}

// Discounted forwards are martingales. Both axes use the same log mesh
// so the payoff kink lies on the diagonal. Far-field intrinsic boundaries.
fn exchange(
    n: u32,
    t: f64,
    f: [f64; 2],
    vol: [f64; 2],
    rho: f64,
    sign: f64,
) -> Result<(f64, bool), &'static str> {
    let [a, b] = f.map(f64::ln);
    let center = a.midpoint(b);
    let sd = vol[0].max(vol[1]) * t.sqrt();
    let radius = (a - b).abs() * 0.5 + (7. * sd + 0.5 * sd * sd).max(0.1);
    let x = fd::axis(center - radius, center + radius, center, radius * 0.6, n)?;
    let payoff = |s: f64, z: f64| ((s.exp() - z.exp()) * sign).max(0.);
    let mut v: Vec<_> = x
        .iter()
        .flat_map(|&z| x.iter().map(move |&s| payoff(s, z)))
        .collect();
    let variance = vol.map(|s| s * s);
    let factors = Factors {
        variance,
        drift: variance.map(|v| -0.5 * v),
        covariance: rho * vol[0] * vol[1],
        rate: 0.,
    };
    let mut previous = vec![];
    let mut warning = false;
    fd::march(t, n, Scheme::Damped, &[], |_, h, theta, _| {
        warning |= fd::advance_plane(
            &x,
            &x,
            &mut v,
            h,
            theta,
            payoff,
            |_, _| factors,
            &mut previous,
        )?;
        Ok(())
    })?;
    let row = v
        .chunks_exact(x.len())
        .map(|z| interpolate(&x, z, a))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((interpolate(&x, &row, b)?, warning))
}
