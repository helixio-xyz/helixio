//! Two-factor Gaussian pricing under a single terminal forward measure.
//! Discounted cash flows use time-zero currency units throughout regression.
use super::{BermudanSwaption, PricingError, RiskFactors, YieldCurve, exercise_payments};
use crate::{CallableBy, MarketContext, models::repack_sim::Stream};
use jiff::civil::Date;

fn invalid(detail: &str) -> PricingError {
    PricingError::MalformedDeclaration {
        product: "Gaussian2",
        detail: detail.into(),
    }
}

type Step = ([f64; 3], Option<f64>, f64);
type Estimate = Result<(f64, f64), PricingError>;
const K: usize = 10;
fn basis([x, y, z]: [f64; 3]) -> [f64; K] {
    [1., x, y, z, x * x, y * y, z * z, x * y, x * z, y * z]
}

#[allow(clippy::cast_precision_loss)] // Sample counts are bounded before allocation.
fn estimate(values: &[f64]) -> Estimate {
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let error = (values.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n * (n - 1.))).sqrt();
    if !mean.is_finite() || !error.is_finite() {
        return Err(invalid("nonfinite Monte Carlo result"));
    }
    Ok((mean, error))
}

// Ridge-stabilized normal equations on scaled columns. The intercept is
// unpenalized. Zero and redundant factors are common in one-factor limits.
#[allow(clippy::needless_range_loop)]
fn regress(row: &[Step], targets: &[f64]) -> Result<[f64; K], PricingError> {
    let mut scale = [0_f64; 3];
    for (x, _, _) in row {
        for j in 0..3 {
            scale[j] = scale[j].max(x[j].abs());
        }
    }
    let scaled = basis(scale.map(|v| v.max(1e-12)));
    let mut a = [[0.; K]; K];
    let mut rhs = [0.; K];
    for ((state, _, _), &target) in row.iter().zip(targets) {
        let mut phi = basis(*state);
        for j in 0..K {
            phi[j] /= scaled[j];
            rhs[j] += target * phi[j];
            for k in 0..=j {
                a[j][k] += phi[j] * phi[k];
            }
        }
    }
    let ridge = a[0][0] * 1e-10;
    for j in 0..K {
        if j != 0 {
            a[j][j] += ridge;
        }
        for k in 0..=j {
            let mut v = a[j][k];
            for m in 0..k {
                v -= a[j][m] * a[k][m];
            }
            if j == k {
                if !(v > 0. && v.is_finite()) {
                    return Err(invalid("singular continuation fit"));
                }
                a[j][k] = v.sqrt();
            } else {
                a[j][k] = v / a[k][k];
                rhs[j] -= a[j][k] * rhs[k];
            }
        }
        rhs[j] /= a[j][j];
    }
    for j in (0..K).rev() {
        for k in j + 1..K {
            rhs[j] -= a[k][j] * rhs[k];
        }
        rhs[j] /= a[j][j];
    }
    for j in 0..K {
        rhs[j] /= scaled[j];
    }
    if !rhs.iter().all(|v| v.is_finite()) {
        return Err(invalid("nonfinite continuation fit"));
    }
    Ok(rhs)
}

fn validate_size(n: usize, dates: usize) -> Result<(), PricingError> {
    if n < 64 || dates == 0 || n.saturating_mul(dates) > 4_000_000 {
        return Err(invalid(
            "need at least 64 paths, one date and at most four million path dates",
        ));
    }
    Ok(())
}

/// Longstaff–Schwartz regression on three observable state coordinates.
/// Supply rows by date, then independent path, with (state, optional exercise
/// amount, cash if continued) in time-zero numeraire units. An entire date
/// must share eligibility. Exercise replaces all remaining flows. The first
/// half trains the policy and the remainder estimates value and conditional
/// standard error. Trailing continuation after the last row is zero.
///
/// # Errors
/// Ragged paths, mixed eligibility, nonfinite values or invalid sample counts.
pub fn least_squares_mc(rows: &[Vec<Step>]) -> Estimate {
    backward(rows, false)
}

fn backward(rows: &[Vec<Step>], option: bool) -> Estimate {
    let n = rows.first().map_or(0, Vec::len);
    validate_size(n, rows.len())?;
    let split = n / 2;
    let mut pv = vec![0.; n];
    for row in rows.iter().rev() {
        if row.len() != n
            || row.iter().any(|(state, exercise, cash)| {
                !cash.is_finite()
                    || state.iter().any(|x| !x.is_finite())
                    || exercise.is_some_and(|x| !x.is_finite())
                    || exercise.is_some() != row[0].1.is_some()
            })
        {
            return Err(invalid("invalid path or inconsistent exercise eligibility"));
        }
        for (v, (_, _, cash)) in pv.iter_mut().zip(row) {
            *v += cash;
        }
        if row[0].1.is_none() {
            continue;
        }
        // A swaption can lapse for zero. Fit on in-the-money training
        // states when there are enough to estimate the quadratic basis.
        // Cancellation, in contrast, can rationally settle at a loss.
        let coeff = if option {
            let (active, targets): (Vec<_>, Vec<_>) = row[..split]
                .iter()
                .copied()
                .zip(pv[..split].iter().copied())
                .filter(|((_, exercise, _), _)| exercise.is_some_and(|v| v > 0.))
                .unzip();
            if active.len() >= K * 3 {
                regress(&active, &targets)?
            } else {
                regress(&row[..split], &pv[..split])?
            }
        } else {
            regress(&row[..split], &pv[..split])?
        };
        for ((state, exercise, _), v) in row.iter().zip(&mut pv) {
            let cont = basis(*state)
                .iter()
                .zip(coeff)
                .map(|(x, b)| x * b)
                .sum::<f64>();
            if !cont.is_finite() {
                return Err(invalid("nonfinite continuation estimate"));
            }
            if let Some(amount) = exercise
                && (!option || *amount > 0.)
                && *amount > cont
            {
                *v = *amount;
            }
        }
    }
    estimate(&pv[split..])
}

/// Constant-parameter G2++ with an initial term structure fitted by bond ratios.
#[derive(Clone, Copy, Debug)]
pub struct Gaussian2 {
    a: f64,
    b: f64,
    sigma: f64,
    eta: f64,
    rho: f64,
}

fn loading(a: f64, t: f64) -> f64 {
    if a == 0. { t } else { -(-a * t).exp_m1() / a }
}

#[derive(Clone, Copy)]
struct Ratio {
    pv: f64,
    u: f64,
    v: f64,
}
impl Ratio {
    fn at(self, [x, y]: [f64; 2]) -> f64 {
        self.pv * (-self.u * x - self.v * y).exp()
    }
}

impl Gaussian2 {
    /// Two annual mean reversions, two annual volatilities and Brownian correlation.
    /// # Errors
    /// Reject negative rates of reversion or volatilities, invalid correlation and nonfinite inputs.
    pub fn new(a: f64, b: f64, sigma: f64, eta: f64, rho: f64) -> Result<Self, PricingError> {
        if [a, b, sigma, eta].iter().any(|x| !x.is_finite() || *x < 0.)
            || !(-1.0..=1.0).contains(&rho)
        {
            return Err(invalid("invalid Gaussian factor parameters"));
        }
        Ok(Self {
            a,
            b,
            sigma,
            eta,
            rho,
        })
    }
    fn covariance(&self, t: f64) -> [f64; 3] {
        [
            self.sigma.powi(2) * loading(2. * self.a, t),
            self.eta.powi(2) * loading(2. * self.b, t),
            self.rho * self.sigma * self.eta * loading(self.a + self.b, t),
        ]
    }
    // Under the H-forward measure, P(t,T)/P(t,H) is a martingale.
    // The convexity correction is half the variance of its log loading.
    fn ratio(&self, t: f64, maturity: f64, horizon: f64, df: f64) -> Ratio {
        let u = loading(self.a, maturity - t) - loading(self.a, horizon - t);
        let v = loading(self.b, maturity - t) - loading(self.b, horizon - t);
        let [xx, yy, xy] = self.covariance(t);
        Ratio {
            pv: df * (-0.5 * (u * u * xx + v * v * yy + 2. * u * v * xy)).exp(),
            u,
            v,
        }
    }
    fn simulate(
        &self,
        times: &[f64],
        n: usize,
        seed: u64,
        option: bool,
        mut step: impl FnMut(usize, [f64; 2], &mut f64) -> Step,
    ) -> Estimate {
        validate_size(n, times.len())?;
        let mut states = vec![([0., 0.], 0.); n];
        let mut rng = Stream::new(seed, 0, false);
        let mut prev = 0.;
        let mut rows = Vec::with_capacity(times.len());
        for (i, &t) in times.iter().enumerate() {
            let dt = t - prev;
            let [xx, yy, xy] = self.covariance(dt);
            let sx = xx.sqrt();
            let shared = if sx > 0. { xy / sx } else { 0. };
            let sy = (yy - shared * shared).max(0.).sqrt();
            let decay = [(-self.a * dt).exp(), (-self.b * dt).exp()];
            let mut row = Vec::with_capacity(n);
            for (state, memory) in &mut states {
                let z = rng.normal();
                state[0] = state[0] * decay[0] + sx * z;
                state[1] = state[1] * decay[1] + shared * z + sy * rng.normal();
                row.push(step(i, *state, memory));
            }
            rows.push(row);
            prev = t;
        }
        backward(&rows, option)
    }

    /// Price physical exercise by out-of-sample regression, returning value
    /// and sampling error. Uses the same frozen basis as the lattice.
    /// # Errors
    /// Invalid path counts, unsupported terms or missing curves.
    pub fn bermudan_lsm(
        &self,
        market: &MarketContext,
        option: &BermudanSwaption,
        paths: usize,
        seed: u64,
    ) -> Estimate {
        let underlying = &option.underlying;
        let lift = market.lift::<f64>();
        let mv = market.view(&lift)?;
        let factors =
            RiskFactors::discounted_by(underlying.collateral()).projecting(underlying.index());
        let view = mv.resolve(&factors)?;
        let time = |date| crate::DayCountFraction::Act365Fixed.year_fraction(view.as_of, date);
        let h = time(
            *option
                .exercise_dates
                .last()
                .ok_or_else(|| invalid("empty exercise schedule"))?,
        );
        let scale = underlying.notional() * if option.is_payer() { -1. } else { 1. };
        let mut times = Vec::new();
        let mut payments = Vec::new();
        for (i, &date) in option.exercise_dates.iter().enumerate() {
            if date <= view.as_of {
                continue;
            }
            let t = time(date);
            let mut terms = Vec::new();
            for (pay, c) in exercise_payments(option, i, date, &view)? {
                terms.push(self.ratio(t, time(pay), h, view.disc.discount(pay)? * c * scale));
            }
            if !terms.is_empty() {
                times.push(t);
                payments.push(terms);
            }
        }
        if times.is_empty() {
            return Ok((0., 0.));
        }
        self.simulate(&times, paths, seed, true, |i, x, _| {
            let payoff = payments[i].iter().map(|p| p.at(x)).sum::<f64>();
            ([x[0], x[1], 0.], Some(payoff), 0.)
        })
    }

    /// Receive ratcheted simple forwards and pay fixed. Consecutive dates
    /// delimit accruals paid at their end. Each period gives (year fraction,
    /// positive notional, fixed rate, optional cancellation settlement).
    /// Settlement is signed to the holder and paid at reset before accrual.
    /// Limits are (previous paid rate, maximum rise, maximum fall).
    /// Returns holder PV and conditional sampling error in currency units.
    /// # Errors
    /// Invalid reset dates, limits, periods, discount factors or path counts.
    #[allow(clippy::too_many_arguments)]
    pub fn ratchet_swap(
        &self,
        curve: &dyn YieldCurve<f64>,
        dates: &[Date],
        periods: &[(f64, f64, f64, Option<f64>)],
        limits: (f64, f64, f64),
        owner: CallableBy,
        paths: usize,
        seed: u64,
    ) -> Estimate {
        let (initial, up, down) = limits;
        validate_size(paths, periods.len())?;
        if dates.len() != periods.len() + 1
            || dates[0] < curve.reference_date()
            || dates.windows(2).any(|w| w[0] >= w[1])
            || periods.iter().any(|&(tau, n, k, fee)| {
                !tau.is_finite()
                    || tau <= 0.
                    || !n.is_finite()
                    || n <= 0.
                    || !k.is_finite()
                    || fee.is_some_and(|f| !f.is_finite())
            })
            || crate::cashflows::coupons::ratchet_bounds(initial, up, down).is_err()
        {
            return Err(invalid("invalid ratchet schedule, period or limits"));
        }
        let times: Vec<_> = dates
            .iter()
            .map(|&d| crate::DayCountFraction::Act365Fixed.year_fraction(curve.reference_date(), d))
            .collect();
        let last = periods.len();
        let mut bonds = Vec::with_capacity(last);
        for i in 0..last {
            let start = times[i];
            let bond = |j: usize| -> Result<Ratio, PricingError> {
                let df = curve.discount(dates[j])?;
                if df <= 0. || !df.is_finite() {
                    return Err(invalid("invalid discount factor"));
                }
                Ok(self.ratio(start, times[j], times[last], df))
            };
            bonds.push((bond(i)?, bond(i + 1)?));
        }
        let sign = if matches!(owner, CallableBy::Holder) {
            1.
        } else {
            -1.
        };
        let (mean, error) = self.simulate(&times[..last], paths, seed, false, |i, x, memory| {
            let prev = if i == 0 { initial } else { *memory };
            let (tau, n, k, fee) = periods[i];
            let start = bonds[i].0.at(x);
            let end = bonds[i].1.at(x);
            let rate = ((start / end - 1.) / tau).clamp(prev - down, prev + up);
            *memory = rate;
            (
                [x[0], x[1], prev],
                fee.map(|f| sign * f * start),
                sign * n * tau * (rate - k) * end,
            )
        })?;
        Ok((sign * mean, error))
    }
}
