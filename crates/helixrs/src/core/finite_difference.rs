//! Backward pricing in elapsed time from expiry. Spatial coordinates are passive.
//! Coefficients, continuation values and boundaries retain the pricing scalar.
use super::scalar::Scalar;

type Result<T> = std::result::Result<T, &'static str>;

/// A price and evidence from successive spatial and temporal refinements.
#[derive(Debug)]
pub struct GridRow {
    /// Spatial intervals per axis and nominal time steps.
    pub intervals: u32,
    /// Signed premium.
    pub price: f64,
    /// Resolution, stability or oscillation warning.
    pub warning: bool,
    /// Signed price minus independent reference.
    pub error: Option<f64>,
    /// Log ratio of absolute errors divided by log refinement ratio.
    pub order: Option<f64>,
}

/// Smoothly concentrate nodes around a focus using a sinh map.
/// # Errors
/// Requires finite ordered endpoints, positive width and distinct nodes.
pub fn axis(low: f64, high: f64, focus: f64, width: f64, n: u32) -> Result<Vec<f64>> {
    if !((2..=65536).contains(&n)
        && width.is_finite()
        && width > 0.
        && (low..=high).contains(&focus))
    {
        return Err("invalid grid parameters");
    }
    let a = ((low - focus) / width).asinh();
    let b = ((high - focus) / width).asinh();
    // Reserve a node at the kink even when it is very close to one edge.
    let size = f64::from(n);
    let split = if focus == low {
        0.
    } else if focus == high {
        size
    } else {
        (-a * size / (b - a)).round().clamp(1., size - 1.)
    };
    let mut x: Vec<_> = (0..=n)
        .map(|i| {
            let j = f64::from(i);
            let u = if j < split {
                a * (split - j) / split
            } else if j > split {
                b * (j - split) / (size - split)
            } else {
                0.
            };
            focus + width * u.sinh()
        })
        .collect();
    x[0] = low;
    x[n as usize] = high;
    validate(&x)?;
    Ok(x)
}

fn validate(x: &[f64]) -> Result<()> {
    if x.len() < 3 || x.iter().any(|s| !s.is_finite()) || x.windows(2).any(|p| p[0] >= p[1]) {
        return Err("expected increasing finite grid");
    }
    Ok(())
}

/// Time discretization between dated events.
#[derive(Clone, Copy)]
pub enum Scheme {
    /// Backward Euler.
    Implicit,
    /// Two implicit half steps after expiry and each event, then trapezoidal.
    Damped,
    /// Two pairs of implicit half steps for jumps in the value itself.
    DampedJump,
}

/// Subdivide each event interval. The callback receives elapsed end time,
/// step size, implicit weight and the index of any event at that endpoint.
/// Equal dates retain input order, including events at expiry (zero step).
/// # Errors
/// Rejects unordered or out-of-range times and propagates callback failures.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn march(
    total: f64,
    n: u32,
    scheme: Scheme,
    events: &[f64],
    mut step: impl FnMut(f64, f64, f64, Option<usize>) -> Result<()>,
) -> Result<()> {
    if !(total.is_finite() && total > 0.)
        || n == 0
        || events.iter().any(|e| !(0. ..=total).contains(e))
        || events.windows(2).any(|p| p[0] > p[1])
    {
        return Err("invalid event timeline");
    }
    let mut start = 0.;
    for (index, end) in events.iter().copied().chain([total]).enumerate() {
        let event = (index < events.len()).then_some(index);
        if end == start {
            if event.is_some() {
                step(end, 0., 1., event)?;
            }
            continue;
        }
        let count = ((end - start) / total * f64::from(n)).ceil() as u32;
        let dt = (end - start) / f64::from(count);
        if count == 0 || dt * 0.5 == 0. {
            return Err("unresolvable time step");
        }
        for i in 1..=count {
            let time = if i == count {
                end
            } else {
                start + dt * f64::from(i)
            };
            let last = event.filter(|_| i == count);
            match scheme {
                Scheme::Implicit => step(time, dt, 1., last)?,
                Scheme::Damped | Scheme::DampedJump
                    if i == 1 || (matches!(scheme, Scheme::DampedJump) && i == 2) =>
                {
                    step(time - dt * 0.5, dt * 0.5, 1., None)?;
                    step(time, dt * 0.5, 1., last)?;
                }
                Scheme::Damped | Scheme::DampedJump => step(time, dt, 0.5, last)?,
            }
        }
        start = end;
    }
    Ok(())
}

// Generator row L u[i-1] - D u[i] + U u[i+1]. Upwind the drift
// only where the centered stencil would lose monotonicity.
#[derive(Clone, Copy)]
struct Row<R> {
    l: R,
    d: R,
    u: R,
}
fn row<R: Scalar>(x: &[f64], i: usize, variance: R, drift: R, rate: R) -> Result<Row<R>> {
    if variance.value() < 0. {
        return Err("negative diffusion variance");
    }
    let a = x[i] - x[i - 1];
    let b = x[i + 1] - x[i];
    let v = variance / (a + b);
    let m = drift / (a + b);
    let mut l = (v - m * b) / a;
    let mut u = (v + m * a) / b;
    if l.value() < 0. || u.value() < 0. {
        l = v / a;
        u = v / b;
        if drift.value() > 0. {
            u = u + drift / b;
        } else {
            l = l - drift / a;
        }
    }
    Ok(Row {
        l,
        d: l + u + rate,
        u,
    })
}

impl<R: Scalar> Row<R> {
    fn apply(self, v: &[R], i: usize, stride: usize) -> R {
        self.l * v[i - stride] + self.u * v[i + stride] - self.d * v[i]
    }
    fn eliminate(self, w: f64, prev: R, rhs: R, value: R) -> Result<(R, R)> {
        let pivot = R::from(1.) + self.d * w - self.l * w * prev;
        if !pivot.value().is_finite() || pivot.value() <= f64::EPSILON {
            return Err("unstable tridiagonal pivot");
        }
        Ok((self.u * w / pivot, (value + self.l * w * rhs) / pivot))
    }
}

/// Reusable line workspace. The caller sets each endpoint independently.
pub struct Line<R> {
    rhs: Vec<R>,
    upper: Vec<R>,
    previous: Vec<[f64; 2]>,
}

impl<R: Scalar> Line<R> {
    /// Empty workspace.
    pub fn new() -> Self {
        Self::default()
    }

    /// Advance a line with endpoint values at the new time and a callback
    /// returning instantaneous (variance, drift, discount rate) at each state.
    /// Returns a warning for a nonpositive 1 + rate × h × theta or alternating increments.
    /// # Errors
    /// Invalid axes, coefficients, time weights or singular steps.
    pub fn advance(
        &mut self,
        x: &[f64],
        v: &mut [R],
        h: f64,
        theta: f64,
        bounds: [R; 2],
        coeff: impl Fn(f64) -> (R, R, R),
    ) -> Result<bool> {
        validate(x)?;
        if v.len() != x.len() || !(h > 0. && h.is_finite() && (0.5..=1.).contains(&theta)) {
            return Err("invalid line step");
        }
        let n = x.len() - 1;
        let w = h * theta;
        self.rhs.resize(n + 1, R::from(0.));
        self.upper.resize(n + 1, R::from(0.));
        self.previous.resize(n + 1, [0.; 2]);
        self.rhs[0] = bounds[0];
        self.rhs[n] = bounds[1];
        let mut warn = false;
        for i in 1..n {
            let (var, mu, r) = coeff(x[i]);
            let a = row(x, i, var, mu, r)?;
            warn |= 1. + r.value() * w <= 0.;
            let value = v[i] + a.apply(v, i, 1) * (h - w);
            (self.upper[i], self.rhs[i]) =
                a.eliminate(w, self.upper[i - 1], self.rhs[i - 1], value)?;
        }
        let scale = amplitude(v);
        for i in (1..n).rev() {
            self.rhs[i] = self.rhs[i] + self.upper[i] * self.rhs[i + 1];
            let delta = self.rhs[i].value() - v[i].value();
            warn |= alternating(&mut self.previous[i], delta, scale);
        }
        if self.rhs.iter().any(|z| !z.value().is_finite()) {
            return Err("nonfinite line result");
        }
        v.copy_from_slice(&self.rhs);
        Ok(warn)
    }
}
impl<R> Default for Line<R> {
    fn default() -> Self {
        Self {
            rhs: vec![],
            upper: vec![],
            previous: vec![],
        }
    }
}

fn amplitude<R: Scalar>(v: &[R]) -> f64 {
    v.iter().map(|p| p.value().abs()).fold(0., f64::max)
}

// Ignore reversals below one part per million of the solution amplitude.
fn alternating(history: &mut [f64; 2], delta: f64, scale: f64) -> bool {
    let [older, previous] = *history;
    *history = [previous, delta];
    older * previous < 0.
        && delta * previous < 0.
        && delta.abs() > 0.8 * previous.abs()
        && delta.abs() > 1e-6 * scale
}

/// Local generator for two factors. Variances and covariance are per year.
#[derive(Clone, Copy)]
pub struct Factors<R> {
    /// Instantaneous marginal variances.
    pub variance: [R; 2],
    /// Instantaneous drifts.
    pub drift: [R; 2],
    /// Coefficient of the cross derivative.
    pub covariance: R,
    /// Discount rate, divided equally between directions.
    pub rate: R,
}

fn sweep<R: Scalar>(
    v: &mut [R],
    base: &[R],
    rows: &[[Row<R>; 2]],
    shape: [usize; 2],
    direction: usize,
    w: f64,
) -> Result<()> {
    let stride = if direction == 0 { 1 } else { shape[0] };
    let lines = shape[1 - direction];
    let length = shape[direction];
    let mut upper = vec![R::from(0.); length];
    for line in 1..lines - 1 {
        let start = if direction == 0 {
            line * shape[0]
        } else {
            line
        };
        for j in 1..length - 1 {
            let k = start + j * stride;
            let a = rows[k][direction];
            let value = v[k] - a.apply(base, k, stride) * w;
            (upper[j], v[k]) = a.eliminate(w, upper[j - 1], v[k - stride], value)?;
        }
        for j in (1..length - 1).rev() {
            let k = start + j * stride;
            v[k] = v[k] + upper[j] * v[k + stride];
        }
    }
    Ok(())
}

/// Craig–Sneyd alternating directions with explicit mixed derivative and
/// correction. Values are row-major (x fastest). Supply boundary values on
/// all four faces at elapsed time t. Use implicit weighting for startup.
/// # Errors
/// Invalid grids, nonphysical covariance, nonfinite iterates or singular steps.
#[allow(clippy::too_many_arguments)]
pub fn advance_plane<R: Scalar>(
    x: &[f64],
    y: &[f64],
    v: &mut [R],
    h: f64,
    theta: f64,
    boundary: impl Fn(f64, f64) -> R,
    coeff: impl Fn(f64, f64) -> Factors<R>,
    previous: &mut Vec<[f64; 2]>,
) -> Result<bool> {
    validate(x)?;
    validate(y)?;
    let m = x.len();
    if m.checked_mul(y.len()) != Some(v.len())
        || !(h > 0. && h.is_finite() && (0.5..=1.).contains(&theta))
    {
        return Err("invalid plane step");
    }
    let zero = R::from(0.);
    let mut rows = vec![
        [Row {
            l: zero,
            u: zero,
            d: zero
        }; 2];
        v.len()
    ];
    let mut cross = vec![zero; v.len()];
    let mut predictor = v.to_vec();
    let mut warn = false;
    let mixed = |z: &[R], k: usize| z[k + m + 1] - z[k + m - 1] - z[k - m + 1] + z[k - m - 1];
    for (j, &b) in y.iter().enumerate() {
        for (i, &a) in x.iter().enumerate() {
            let k = j * m + i;
            if i == 0 || j == 0 || i + 1 == m || j + 1 == y.len() {
                predictor[k] = boundary(a, b);
                continue;
            }
            let c = coeff(a, b);
            let [vx, vy] = c.variance;
            if c.covariance.value().abs() > vx.value().sqrt() * vy.value().sqrt() * (1. + 1e-14) {
                return Err("covariance exceeds diffusion bound");
            }
            warn |= 1. + 0.5 * c.rate.value() * theta * h <= 0.;
            let rx = row(x, i, vx, c.drift[0], c.rate * 0.5)?;
            let ry = row(y, j, vy, c.drift[1], c.rate * 0.5)?;
            rows[k] = [rx, ry];
            cross[k] = c.covariance / ((x[i + 1] - x[i - 1]) * (y[j + 1] - y[j - 1]));
            predictor[k] =
                v[k] + (rx.apply(v, k, 1) + ry.apply(v, k, m) + cross[k] * mixed(v, k)) * h;
        }
    }
    let solve = |z: &mut [R]| -> Result<()> {
        for direction in 0..2 {
            sweep(z, v, &rows, [m, y.len()], direction, theta * h)?;
        }
        Ok(())
    };
    let mut trial = predictor.clone();
    solve(&mut trial)?;
    for j in 1..y.len() - 1 {
        for i in 1..m - 1 {
            let k = j * m + i;
            predictor[k] = predictor[k] + cross[k] * (mixed(&trial, k) - mixed(v, k)) * (0.5 * h);
        }
    }
    solve(&mut predictor)?;
    let scale = amplitude(v);
    previous.resize(v.len(), [0.; 2]);
    for (k, &value) in predictor.iter().enumerate() {
        if !value.value().is_finite() {
            return Err("nonfinite plane result");
        }
        let delta = value.value() - v[k].value();
        warn |= alternating(&mut previous[k], delta, scale);
    }
    v.copy_from_slice(&predictor);
    Ok(warn)
}
