//! The Hull-White trinomial lattice, written once against [`Scalar`].
//!
//! This is the general trinomial lattice — per-step `Δt` from an exact-dates
//! [`TimeGrid`], variance-matched node spacing `Δx_{i+1} = √(3·v²_i)`,
//! mean-centered branching with a precomputed branch table, and per-slice
//! displacements `α_i` fitted by Arrow-Debreu forward induction to reprice the
//! curve — and **the geometry is active**. Spacing and branch probabilities are
//! not passive `f64` with vega taken by bump-recalibration; mean reversion and volatility arrive as market inputs in
//! the pricing mode, so ∂PV/∂σ and ∂PV/∂a fall out of the ordinary risk pass and
//! `SecondOrderForward` reaches σ-gamma through this same body. The passive instantiation is
//! plain `f64` arithmetic.
//!
//! The one discrete ingredient — the branch re-centering index `k` — is an
//! *index*, not a value: it is computed from passive magnitudes (`value()`)
//! and stays an integer, while the smooth remainder `u` that feeds the
//! probabilities is computed in the mode. Derivatives are exact away from
//! re-centering boundaries, a measure-zero kink set that a bump scheme steps
//! over silently.

// Node indexing converts freely between `i64` levels, `usize` offsets and
// `f64` magnitudes. Half-widths are bounded by the step count (hundreds), so
// none of these casts can truncate, wrap, or lose precision in practice, and
// spelling each as a checked conversion would bury the geometry it addresses.
#![allow(clippy::cast_possible_truncation)]
#![allow(clippy::cast_possible_wrap)]
#![allow(clippy::cast_precision_loss)]
#![allow(clippy::cast_sign_loss)]

use jiff::civil::Date;

use crate::core::scalar::Scalar;
use crate::curves::discount::{CurveError, YieldCurve};
use crate::models::hull_white::{HullWhiteParameters, SigmaTerm};
use crate::statics::daycounts::DayCountFraction;

/// A sensible default lattice resolution: within a few × `10⁻³` of analytic
/// prices by ~70 steps/year on convergence runs; 50 balances
/// price and accuracy for production use.
pub const DEFAULT_STEPS_PER_YEAR: u32 = 50;

/// Act/365F year fraction — the lattice's time metric.
fn yf(from: Date, to: Date) -> f64 {
    DayCountFraction::Act365Fixed.year_fraction(from, to)
}

/// The lattice time grid: slice dates and their year fractions from valuation.
///
/// Built uniform ([`build`](Self::build)) or with **mandatory dates**
/// ([`build_with_mandatory`](Self::build_with_mandatory)) — schedule dates
/// (coupons, call dates) inserted as exact slices with the gaps between them
/// subdivided at the requested density, so exercise is applied on the true
/// date with no snapping error. Steps are locally non-uniform; the lattice
/// geometry handles per-step `Δt` exactly.
#[derive(Clone, Debug)]
pub struct TimeGrid {
    /// Slice dates, `dates[0]` = valuation, ascending. A mandatory date
    /// appears verbatim; interpolated slices carry the rounded calendar date
    /// of their year fraction.
    pub dates: Vec<Date>,
    /// Year fraction of each slice from valuation, ascending.
    pub times: Vec<f64>,
}

impl TimeGrid {
    /// Builds a uniform grid from `valuation` to `horizon` at `≈ steps_per_year`.
    ///
    /// # Errors
    /// [`CurveError::InvertedDates`] if `horizon` is on or before `valuation`.
    pub fn build(
        valuation: Date,
        horizon: Date,
        steps_per_year: u32,
    ) -> Result<TimeGrid, CurveError> {
        Self::build_with_mandatory(valuation, horizon, steps_per_year, &[])
    }

    /// Builds a grid whose slices contain every `mandatory` date in
    /// `(valuation, horizon)` **exactly** (plus the horizon itself), with each
    /// gap between consecutive anchors subdivided uniformly at
    /// `≈ steps_per_year` density. Mandatory dates outside the open interval
    /// are ignored — the horizon is an anchor by construction, and earlier
    /// dates are history.
    ///
    /// # Errors
    /// [`CurveError::InvertedDates`] if `horizon` is on or before `valuation`.
    pub fn build_with_mandatory(
        valuation: Date,
        horizon: Date,
        steps_per_year: u32,
        mandatory: &[Date],
    ) -> Result<TimeGrid, CurveError> {
        if horizon <= valuation {
            return Err(CurveError::InvertedDates {
                effective: valuation,
                termination: horizon,
            });
        }

        // Anchor slices: the in-range mandatory dates plus the horizon, by date.
        let mut anchors: Vec<Date> = mandatory
            .iter()
            .copied()
            .filter(|d| *d > valuation && *d < horizon)
            .collect();
        anchors.push(horizon);
        anchors.sort_unstable();
        anchors.dedup();

        // Sized once from the horizon: the subdivision can only add a slice
        // per anchor beyond the uniform count, so growth never reallocates.
        let estimate = (yf(valuation, horizon) * f64::from(steps_per_year)).ceil() as usize
            + anchors.len()
            + 2;
        let mut dates = Vec::with_capacity(estimate);
        let mut times = Vec::with_capacity(estimate);
        dates.push(valuation);
        times.push(0.0);
        let mut prev_t = 0.0;
        for anchor in anchors {
            let t = yf(valuation, anchor);
            let gap = t - prev_t;
            if gap <= 0.0 {
                continue; // same-day anchor
            }
            // Subdivide the gap at the requested density; the anchor itself is
            // the last slice of its gap, placed exactly.
            let sub = ((gap * f64::from(steps_per_year)).ceil() as usize).max(1);
            for s in 1..sub {
                let ts = prev_t + gap * s as f64 / sub as f64;
                times.push(ts);
                dates.push(valuation + jiff::Span::new().days((ts * 365.0).round() as i64));
            }
            times.push(t);
            dates.push(anchor);
            prev_t = t;
        }
        Ok(TimeGrid { dates, times })
    }

    /// The number of steps (`dates.len() − 1`).
    #[must_use]
    pub fn n_steps(&self) -> usize {
        self.dates.len() - 1
    }

    /// The step size `t_{i+1} − t_i` of step `i`.
    #[must_use]
    pub fn dt(&self, i: usize) -> f64 {
        self.times[i + 1] - self.times[i]
    }

    /// The slice index of `date`: **exact** when `date` is a grid slice (every
    /// mandatory date is), else the nearest slice by year fraction, or `None`
    /// if `date` is outside the grid.
    ///
    /// # Panics
    /// Never in practice: construction always leaves at least the valuation
    /// slice, which is what the internal expect states.
    #[must_use]
    pub fn step_of(&self, date: Date) -> Option<usize> {
        if let Ok(i) = self.dates.binary_search(&date) {
            return Some(i);
        }
        let t = yf(self.dates[0], date);
        let last = *self.times.last().expect("non-empty grid");
        if t < -1e-9 || t > last + 1e-9 {
            return None;
        }
        let hi = self.times.partition_point(|&x| x < t).min(self.n_steps());
        let lo = hi.saturating_sub(1);
        if (t - self.times[lo]).abs() <= (self.times[hi] - t).abs() {
            Some(lo)
        } else {
            Some(hi)
        }
    }
}

/// The conditional variance of `x` over one step from `t0` to `t1`:
/// `σ²(1−e^{−2a·dt})/(2a)` for a flat volatility, degenerating to `σ²·dt` as
/// `a → 0` (the branch selected on the passive value); under a term, the
/// term's own `V(t0, t1)`, so a piece boundary inside the step is integrated
/// over it rather than snapped to a slice. The arithmetic runs in the mode.
fn step_variance<R: Scalar>(params: &HullWhiteParameters<R>, t0: f64, t1: f64) -> R {
    let a = params.mean_reversion;
    match &params.sigma {
        SigmaTerm::Flat(sigma) => {
            let (sigma, dt) = (*sigma, t1 - t0);
            if a.value().abs() < 1e-10 {
                sigma * sigma * dt
            } else {
                sigma * sigma * ((-(a + a) * dt).exponential().neg() + 1.0) / (a + a)
            }
        }
        SigmaTerm::Pieces { .. } => params.variance(t0, t1),
    }
}

/// The drift convexity `C(t)` the displacement carries over the forward,
/// `α(t) = f(0, t) + C(t)`: `(σ²/2a²)(1 − e^{−at})²` for a flat volatility
/// (`½σ²t²` as `a → 0`), the term's own `C(t)` otherwise.
fn drift_convexity<R: Scalar>(params: &HullWhiteParameters<R>, t: f64) -> R {
    let a = params.mean_reversion;
    match &params.sigma {
        SigmaTerm::Flat(sigma) => {
            let sigma = *sigma;
            if a.value().abs() < 1e-10 {
                sigma * sigma * (0.5 * t * t)
            } else {
                let g = (-a * t).exponential().neg() + 1.0;
                sigma * sigma / (a * a * 2.0) * g * g
            }
        }
        SigmaTerm::Pieces { .. } => params.drift_convexity(t),
    }
}

/// The Hull-White trinomial lattice at one mode. Geometry, displacements and
/// rollback values are all `R`; only node *indices* are integers.
pub struct HullWhiteLattice<R: Scalar> {
    params: HullWhiteParameters<R>,
    grid: TimeGrid,
    /// Per-slice node spacing `Δx_i` (`x_{i,j} = j·Δx_i`); `Δx_0` unused (root).
    dx: Vec<R>,
    /// Per-slice half-width (max `|j|`).
    hw: Vec<usize>,
    /// Per-slice displacement `α_i` (`r_{i,j} = α_i + j·Δx_i`). Indices
    /// `0..n_steps−1` are fitted to reprice the curve; the terminal one is the
    /// analytic HW displacement, used only to value exercise at the last slice.
    alpha: Vec<R>,
    /// The precomputed branch table — one `[(prob, child_j); 3]` per node,
    /// step-major. Geometry only (a, σ, Δt, Δx): curve-, spread- and
    /// asset-independent, built once and shared by the fit and every rollback.
    branch: Vec<[(R, i64); 3]>,
    /// Per-step offsets into `branch`; `branch_off[n]` is the table length.
    branch_off: Vec<usize>,
    /// The per-node discount ladder `q_i^j = e^{−jΔx_iΔt_i}`, node-major on
    /// the same offsets as `branch`. Geometry only, like the branch table:
    /// computed once, so the fit and every rollback read it rather than
    /// taking the power per node per pass.
    qpow: Vec<R>,
}

impl<R: Scalar> HullWhiteLattice<R> {
    /// Builds and curve-fits a lattice over `grid` against `curve`, with the
    /// mean reversion and the volatility term in the pricing mode — market
    /// inputs, so their sensitivities flow with everything else's.
    ///
    /// # Errors
    /// [`CurveError`] from the curve queries the fit makes.
    pub fn build<C: YieldCurve<R>>(
        params: HullWhiteParameters<R>,
        grid: TimeGrid,
        curve: &C,
    ) -> Result<HullWhiteLattice<R>, CurveError> {
        let mut lattice = Self::geometry(params, grid);
        lattice.fit(curve)?;
        Ok(lattice)
    }

    /// The lattice's **geometry** alone — grid, node spacing, half-widths,
    /// branch table and the per-node discount ladder — which depends on the
    /// mean reversion, the volatility term and the grid, and on no curve.
    ///
    /// Separable from the fit on purpose: a scenario ladder over curves, or
    /// an OAS solve re-rolling one asset, builds this once and calls
    /// [`fit`](Self::fit) per curve. Until it is fitted the lattice has no
    /// displacements and cannot roll anything back.
    #[allow(clippy::needless_range_loop)]
    pub fn geometry(params: HullWhiteParameters<R>, grid: TimeGrid) -> HullWhiteLattice<R> {
        let a = params.mean_reversion;
        let n = grid.n_steps();

        // Variance-matched spacing: Δx_{i+1} = √(3·v²_i). The half-widths
        // follow from re-centered branching; both index computations read
        // passive magnitudes — indices are geometry addresses, not values.
        let mut dx = vec![R::from(0.0); n + 1];
        let mut hw = vec![0_usize; n + 1];
        for i in 0..n {
            let dt = grid.dt(i);
            let v2 = step_variance(&params, grid.times[i], grid.times[i + 1]);
            // `√` has an infinite slope at zero, so taking it of a zero
            // variance poisons every derivative component: the chain rule
            // computes `1/(2√0) · seed`, which is `∞ · 0` and so `NaN` — even
            // for a seed with nothing to do with volatility. The spacing here
            // is exactly zero and stays zero under any perturbation the
            // degenerate tree admits, so it is written rather than computed.
            //
            // The guard reads the *variance*, which is what the square root
            // consumes, rather than σ: a second path in would open the moment
            // the variance formula changed.
            //
            // One quantity is presented rather than computed by this. At σ = 0
            // the true `∂Δx/∂σ` is infinite — the spacing grows like `√(σ²dt)`
            // — and this reports zero for it. That is a stated reading of a
            // singular point, not a claim that the lattice has no vega there;
            // a caller who needs vega should ask at a volatility the market
            // could quote. Every other seed differentiates correctly.
            dx[i + 1] = if v2.value() == 0.0 {
                R::from(0.0)
            } else {
                (v2 * 3.0).sqrt()
            };
            // σ = 0 degenerates to the deterministic single-node tree.
            if dx[i + 1].value() == 0.0 {
                hw[i + 1] = 0;
                continue;
            }
            let k_max = if hw[i] == 0 {
                0
            } else {
                let m = hw[i] as f64 * dx[i].value() * (-a.value() * dt).exp();
                (m / dx[i + 1].value()).round() as i64
            };
            hw[i + 1] = k_max.unsigned_abs() as usize + 1;
        }

        // Branch table: geometry, computed once for the lattice's life. The
        // probabilities are mode-valued (they carry ∂/∂σ and ∂/∂a); the child
        // index k is re-centered on the passive mean.
        let mut branch_off = Vec::with_capacity(n + 1);
        let mut total = 0usize;
        for i in 0..n {
            branch_off.push(total);
            total += 2 * hw[i] + 1;
        }
        branch_off.push(total);
        let mut branch = Vec::with_capacity(total);
        for i in 0..n {
            let dt = grid.dt(i);
            let decay = (-a * dt).exponential();
            let hw_i = hw[i] as i64;
            for j in -hw_i..=hw_i {
                if dx[i + 1].value() == 0.0 {
                    // σ = 0: a deterministic tree — one certain middle branch.
                    branch.push([(R::from(1.0), 0), (R::from(0.0), 0), (R::from(0.0), 0)]);
                    continue;
                }
                let m = dx[i] * decay * j as f64;
                let k = (m.value() / dx[i + 1].value()).round();
                let u = m / dx[i + 1] - k;
                let k = k as i64;
                let base = (u * u * 3.0 + 1.0) / 6.0;
                let pu = base + u * 0.5;
                let pm = -(u * u) + 2.0 / 3.0;
                let pd = base - u * 0.5;
                branch.push([(pu, k + 1), (pm, k), (pd, k - 1)]);
            }
        }

        // The discount ladder: the same `q_i = e^{−Δx_iΔt_i}` and the same
        // `powi(j)` the passes evaluated per node, evaluated here once.
        let mut qpow = Vec::with_capacity(total);
        for i in 0..n {
            let q_node = (-dx[i] * grid.dt(i)).exponential();
            push_powers(&mut qpow, q_node, hw[i]);
        }

        HullWhiteLattice {
            params,
            grid,
            dx,
            hw,
            alpha: Vec::new(),
            branch,
            branch_off,
            qpow,
        }
    }

    /// The half-width (max `|j|`) of the node range at step `i`.
    fn half_width(&self, i: usize) -> usize {
        self.hw[i]
    }

    /// The number of nodes at step `i`.
    fn width(&self, i: usize) -> usize {
        2 * self.half_width(i) + 1
    }

    /// The short rate at node `(i, j)`: `α_i + j·Δx_i`, in the pricing mode.
    #[must_use]
    pub fn node_rate(&self, i: usize, j: i64) -> R {
        self.alpha[i] + self.dx[i] * j as f64
    }

    /// The instantaneous forward `f(0, t_i)` the lattice's fitted
    /// displacement at step `i` implies: `α_i − C(t_i)` — `α_i −
    /// (σ²/2a²)(1 − e^{−a·t_i})²` for a flat volatility, `α_i − ½σ²t_i²` as
    /// `a → 0` — the inverse of the analytic relation the terminal slice is
    /// built from. An affine bond price read at a node of
    /// this lattice must use this forward, not the curve's: the node rates
    /// are this lattice's, fitted over its own steps, and a bond formula keyed
    /// to a different forward misprices every node by `B·Δf`.
    pub(crate) fn implied_forward(&self, i: usize) -> R {
        self.alpha[i] - drift_convexity(&self.params, self.grid.times[i])
    }

    /// Fits `α` to the discount curve via forward induction of the Arrow-Debreu
    /// state prices `Q`: `α_i` is chosen so the tree reprices `P(0, t_{i+1})`.
    ///
    /// Callable again on the same geometry against another curve — that is
    /// what makes a scenario ladder a sequence of fits over one build.
    ///
    /// # Errors
    /// [`CurveError`] from the curve queries the fit makes.
    // `jo` indexes the current slice while branches write into the next slice's vec.
    pub fn fit<C: YieldCurve<R>>(&mut self, curve: &C) -> Result<(), CurveError> {
        let n = self.grid.n_steps();
        self.alpha = Vec::with_capacity(n + 1);
        // Two swapped max-width buffers for the whole induction — no
        // per-step allocation, as in `rollback`. Entries past a slice's width
        // are never read; the next slice is zeroed to its width before use.
        let max_w = (0..=n).map(|i| self.width(i)).max().unwrap_or(1);
        let mut q: Vec<R> = vec![R::from(0.0); max_w];
        let mut q_next: Vec<R> = vec![R::from(0.0); max_w];
        // Q at step 0: a single node j=0 with state price 1.
        q[0] = R::from(1.0);
        for i in 0..n {
            let dt = self.grid.dt(i);
            let ladder = &self.qpow[self.branch_off[i]..self.branch_off[i + 1]];
            // α_i fits the (i+1) discount:
            //   P(0,t_{i+1}) = Σ_j Q_{i,j} e^{−(α_i+jΔx_i)Δt_i}
            //   ⇒ α_i = (1/Δt_i)·ln( Σ_j Q_{i,j} e^{−jΔx_iΔt_i} / P(0,t_{i+1}) ).
            let mut span = R::from(0.0);
            for jo in 0..self.width(i) {
                span = span + q[jo] * ladder[jo];
            }
            let p_next = curve.discount(self.grid.dates[i + 1])?;
            let alpha_i = (span / p_next).ln() / dt;
            self.alpha.push(alpha_i);

            // Propagate Q to step i+1:
            //   Q_{i+1,m} += Q_{i,j}·prob·e^{−(α_i+jΔx_i)Δt_i},
            // with the node discount in factored form — one exponential per
            // step (`e^{−α_iΔt_i}`) times the per-node ladder entry.
            let base = (-alpha_i * dt).exponential();
            let hw_next = self.half_width(i + 1);
            let w_next = 2 * hw_next + 1;
            q_next[..w_next].fill(R::from(0.0));
            let branches = &self.branch[self.branch_off[i]..self.branch_off[i + 1]];
            for ((&state, &calibration_instrument), node) in q.iter().zip(ladder).zip(branches) {
                let disc_node = base * calibration_instrument;
                let weight = state * disc_node;
                for &(p, child_j) in node {
                    let child_off = (child_j + hw_next as i64) as usize;
                    q_next[child_off] = q_next[child_off] + p * weight;
                }
            }
            std::mem::swap(&mut q, &mut q_next);
        }
        // Terminal displacement α_n: the analytic HW value (there is no next
        // discount to fit it from); used only to value exercise on the last
        // slice. α(t) = f^M(0,t) + C(t): (σ²/2a²)(1−e^{−at})² for a flat
        // volatility, → f + ½σ²t² as a→0.
        // Everything here is mode arithmetic: the terminal slice's node rates
        // carry curve AND parameter sensitivities like every other slice's.
        let t_n_date = self.grid.dates[n];
        let f0 = Self::inst_fwd(curve, t_n_date)?;
        let conv = drift_convexity(&self.params, self.grid.times[n]);
        self.alpha.push(f0 + conv);
        Ok(())
    }

    /// Instantaneous forward `f^M(0, date)` from the curve — a forward
    /// difference of `−ln P(0,·)` over the one day from `date`, in the pricing
    /// mode: the rate of the segment the terminal slice enters, exactly, on a
    /// curve read log-linearly between day-dated pillars. The stencil
    /// [`instantaneous_forward`](crate::models::short_rate::instantaneous_forward)
    /// uses, so the exercise values and this displacement agree.
    fn inst_fwd<C: YieldCurve<R>>(curve: &C, date: Date) -> Result<R, CurveError> {
        let hi = date + jiff::Span::new().days(1);
        let p_lo = curve.discount(date)?.ln();
        let p_hi = curve.discount(hi)?.ln();
        Ok(-(p_hi - p_lo) / yf(date, hi))
    }

    /// Rolls `asset` backward from its last step to the root, returning the
    /// root present value. At each step the node value is the spread-discounted
    /// probability-weighted branch sum, then `asset.adjust_values` is applied.
    ///
    /// `oas` is a **continuously compounded** zero spread added to every node's
    /// short rate — the option-adjusted-spread slot. Zero is the identity.
    pub fn rollback<A: DiscretizedAsset<R> + ?Sized>(&self, asset: &A, oas: R) -> R {
        self.rollback_risky(asset, oas, None)
    }

    /// [`rollback`](Self::rollback) on an issuer's credit: each step's
    /// continuation is weighted by the survival over the step, and the
    /// recovery a default in it pays is added at the step's end, before
    /// [`DiscretizedAsset::adjust_values`] — so exercise compares against the
    /// risky continuation. `None` is the riskless rollback, the same
    /// arithmetic bit for bit.
    pub fn rollback_risky<A: DiscretizedAsset<R> + ?Sized>(
        &self,
        asset: &A,
        oas: R,
        credit: Option<&StepCredit<R>>,
    ) -> R {
        let last = asset.last_step();
        // Two swapped max-width buffers for the whole pass — no per-step
        // allocation. Entries beyond a slice's width are never read.
        let max_w = (0..=last).map(|i| self.width(i)).max().unwrap_or(1);
        let mut cur: Vec<R> = vec![R::from(0.0); max_w];
        let mut next: Vec<R> = vec![R::from(0.0); max_w];
        let mut i = last;
        asset.adjust_values(i, self, &mut cur[..self.width(i)]); // terminal payoff
        while i > 0 {
            i -= 1;
            let w = self.width(i);
            let dt = self.grid.dt(i);
            // One exponential per step — e^{−(α_i+s)Δt_i} — times the per-node
            // ladder entry `q^j`, read from the geometry.
            let base = (-(self.alpha[i] + oas) * dt).exponential();
            let span = self.branch_off[i]..self.branch_off[i + 1];
            let (ladder, branches) = (&self.qpow[span.clone()], &self.branch[span]);
            let hw_next = self.half_width(i + 1) as i64;
            // Node by node down the step's own slices of the ladder and the
            // branch table, the continuation summed in branch order from zero.
            for ((value, &q), node) in next[..w].iter_mut().zip(ladder).zip(branches) {
                let mut cont = R::from(0.0);
                for &(p, child_j) in node {
                    cont = cont + p * cur[(child_j + hw_next) as usize];
                }
                *value = match credit {
                    None => base * q * cont,
                    Some(c) => base * q * (c.survival[i] * cont + c.recovery[i]),
                };
            }
            std::mem::swap(&mut cur, &mut next);
            asset.adjust_values(i, self, &mut cur[..w]);
        }
        cur[0]
    }

    // Roll a small tile of positions through each branch together. Gather a
    // single lane only on decision slices. Shorter trades start at their own
    // terminal slice, with zero value up to that point in the backward pass.
    pub(crate) fn rollback_batch<A: DiscretizedAsset<R>, const N: usize>(
        &self,
        assets: &[A],
    ) -> Vec<R> {
        debug_assert!(assets.len() <= N);
        let last = assets
            .iter()
            .map(DiscretizedAsset::last_step)
            .max()
            .unwrap_or(0);
        let width = (0..=last).map(|i| self.width(i)).max().unwrap_or(1);
        let mut cur = vec![[R::additive_identity(); N]; width];
        let mut next = cur.clone();
        let mut scratch = vec![R::additive_identity(); width];
        for i in (0..=last).rev() {
            let w = self.width(i);
            if i < last {
                let base = (-self.alpha[i] * self.grid.dt(i)).exponential();
                let hw = self.half_width(i + 1) as i64;
                for (node, out) in next[..w].iter_mut().enumerate() {
                    let slot = self.branch_off[i] + node;
                    let [(p, j), (q, k), (r, m)] = self.branch[slot];
                    let a = &cur[(j + hw) as usize];
                    let b = &cur[(k + hw) as usize];
                    let c = &cur[(m + hw) as usize];
                    let df = base * self.qpow[slot];
                    for lane in 0..N {
                        out[lane] = df * (p * a[lane] + q * b[lane] + r * c[lane]);
                    }
                }
                std::mem::swap(&mut cur, &mut next);
            }
            for (lane, asset) in assets.iter().enumerate() {
                if !asset.adjusts_at(i) {
                    continue;
                }
                for (v, node) in scratch[..w].iter_mut().zip(&cur) {
                    *v = node[lane];
                }
                asset.adjust_values(i, self, &mut scratch[..w]);
                for (node, v) in cur[..w].iter_mut().zip(&scratch) {
                    node[lane] = *v;
                }
            }
        }
        cur[0][..assets.len()].to_vec()
    }

    /// The lattice's time grid.
    #[must_use]
    pub fn grid(&self) -> &TimeGrid {
        &self.grid
    }

    /// The node range `[−half_width, half_width]` at step `i`, as `j` values.
    pub fn levels(&self, i: usize) -> impl Iterator<Item = i64> + use<R> {
        let hw = self.half_width(i) as i64;
        -hw..=hw
    }
}

/// What one exercise slice takes out of the mass still unexercised.
pub(crate) struct ExerciseMass {
    /// Undiscounted probability of first exercise on this slice.
    pub(crate) exercised: f64,
    /// Undiscounted probability of being unexercised after it.
    pub(crate) surviving: f64,
    /// Present value of one unit paid on this slice on first exercise.
    pub(crate) digital: f64,
}

impl HullWhiteLattice<f64> {
    /// Carries unit mass forward from the root on the rollback's own branch
    /// probabilities, removing at each `(step, exercised nodes)` slice what
    /// exercises there before advancing. Slices are ascending by step. The
    /// discounted state prices travel beside the mass, never in it.
    pub(crate) fn first_exercise(&self, decisions: &[(usize, Vec<bool>)]) -> Vec<ExerciseMass> {
        let last = decisions.last().map_or(0, |d| d.0);
        let max_w = (0..=last).map(|i| self.width(i)).max().unwrap_or(1);
        // Per node: probability, state price.
        let mut cur = vec![(0.0, 0.0); max_w];
        let mut next = cur.clone();
        cur[0] = (1.0, 1.0);
        let mut out = Vec::with_capacity(decisions.len());
        let mut due = decisions.iter().peekable();
        for i in 0..=last {
            let w = self.width(i);
            if let Some((_, taken)) = due.next_if(|d| d.0 == i) {
                let mut slice = ExerciseMass {
                    exercised: 0.0,
                    surviving: 0.0,
                    digital: 0.0,
                };
                for (node, &taken) in cur[..w].iter_mut().zip(taken) {
                    if taken {
                        slice.exercised += node.0;
                        slice.digital += node.1;
                        *node = (0.0, 0.0);
                    } else {
                        slice.surviving += node.0;
                    }
                }
                out.push(slice);
            }
            if i == last {
                break;
            }
            next[..self.width(i + 1)].fill((0.0, 0.0));
            let hw_next = self.half_width(i + 1) as i64;
            let base = (-self.alpha[i] * self.grid.dt(i)).exp();
            let span = self.branch_off[i]..self.branch_off[i + 1];
            for ((&(mass, price), q), node) in cur
                .iter()
                .zip(&self.qpow[span.clone()])
                .zip(&self.branch[span])
            {
                let price = price * base * q;
                for &(p, child_j) in node {
                    let child = &mut next[(child_j + hw_next) as usize];
                    child.0 += p * mass;
                    child.1 += p * price;
                }
            }
            std::mem::swap(&mut cur, &mut next);
        }
        out
    }
}

/// Quotes a **continuously compounded** spread at a periodic frequency:
/// `s_m = m·(e^{s/m} − 1)` with `m` the periods per year. The engine's
/// canonical spread (the OAS the lattice discounts with) is continuous;
/// this conversion is presentation only.
#[must_use]
pub fn compounded_oas(oas: f64, frequency: crate::statics::conventions::Frequency) -> f64 {
    let m = frequency.periods_per_year();
    m * ((oas / m).exp() - 1.0)
}

/// An issuer's credit on a lattice's steps: for step `i` (slice `i` to
/// `i + 1`), the survival over it `S(tᵢ₊₁)/S(tᵢ)` and the recovery a default
/// in it pays at its end, `R·F(tᵢ)·(1 − S(tᵢ₊₁)/S(tᵢ))` on the face alive at
/// its start. Branch probabilities sum to one, so the recovery needs none.
#[derive(Clone, Debug)]
pub struct StepCredit<R> {
    /// Survival over each step, conditional on its start.
    pub survival: Vec<R>,
    /// The recovery cash each step's default pays at its end.
    pub recovery: Vec<R>,
}

impl<R: Scalar> StepCredit<R> {
    /// The credit on `grid`'s steps from the issuer's `survival` curve, the
    /// market `recovery` and the face alive on each date.
    ///
    /// # Errors
    /// Whatever the survival curve reports.
    pub fn on_grid<S: crate::curves::survival::SurvivalProbability<R>>(
        grid: &TimeGrid,
        survival: &S,
        recovery: R,
        face_at: impl Fn(Date) -> f64,
    ) -> Result<Self, CurveError> {
        let probabilities = grid
            .dates
            .iter()
            .map(|d| survival.survival_probability(*d))
            .collect::<Result<Vec<R>, _>>()?;
        let survival: Vec<R> = probabilities.windows(2).map(|w| w[1] / w[0]).collect();
        let recovery = survival
            .iter()
            .zip(&grid.dates)
            .map(|(q, d)| recovery * face_at(*d) * (R::from(1.0) - *q))
            .collect();
        Ok(Self { survival, recovery })
    }
}

/// A product valued by backward induction on a [`HullWhiteLattice`]. The
/// lattice rolls it back; the asset injects its cashflows and exercise at each
/// slice, in the pricing mode.
pub trait DiscretizedAsset<R: Scalar> {
    /// The last (latest) step index where the asset has value — rollback
    /// starts here.
    fn last_step(&self) -> usize;

    /// Whether this asset can change values at this slice during batched rollback.
    fn adjusts_at(&self, step: usize) -> bool {
        step <= self.last_step()
    }

    /// Adjust the slice values at `step`: inject cashflows, apply exercise.
    /// Called once at the terminal step (with zero-initialised `values`) to
    /// set the terminal payoff, then after each rollback step. `values` is
    /// indexed by node offset (`0` ⇒ `j = −half_width`).
    ///
    /// Takes `&self`: the asset is contract data the rollback reads, so a
    /// solver that re-rolls the same asset at many spreads shares one copy.
    fn adjust_values(&self, step: usize, lattice: &HullWhiteLattice<R>, values: &mut [R]);
}

/// Appends `q.powi(j)` for `j` in `−hw..=hw` to `ladder`.
///
/// Passive, each power is one multiplication, bit-identical to calling
/// `powi` per node. `f64::powi` is binary exponentiation (compiler-rt's
/// `__powidf2`): from `1` it multiplies in `q^(2^k)` for each set bit of
/// `|j|`, lowest first, and takes the reciprocal for a negative exponent.
/// The highest bit's square comes last, so `q^m` is exactly
/// `q^(m − 2^h) · q^(2^h)` for `m`'s highest bit `h`, with `q^(2^h)` the
/// routine's own repeated square — and `q^(−m)` is `1 / q^m`. Held by
/// `the_power_ladder_is_powi_bit_for_bit`. Any other mode calls `powi` per
/// node, so its derivatives and tape are as they were.
fn push_powers<R: Scalar>(ladder: &mut Vec<R>, q: R, hw: usize) {
    if let Some(passive) = (ladder as &mut dyn std::any::Any).downcast_mut::<Vec<f64>>() {
        let start = passive.len();
        passive.resize(start + 2 * hw + 1, 0.0);
        let (negative, positive) = passive[start..].split_at_mut(hw);
        positive[0] = 1.0;
        // `square` is q^(2^h) for the highest bit `h` of every `m` in
        // `[2^h, 2^(h+1))`, squared as the routine squares its base.
        let mut square = q.value();
        let mut high = 1;
        for m in 1..=hw {
            if m == 2 * high {
                square *= square;
                high = m;
            }
            let r = positive[m - high] * square;
            positive[m] = r;
            negative[hw - m] = 1.0 / r;
        }
        return;
    }
    let hw_i = i32::try_from(hw).expect("a lattice half-width fits an i32");
    ladder.extend((-hw_i..=hw_i).map(|j| q.raise_integer(j)));
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_STEPS_PER_YEAR, DiscretizedAsset, HullWhiteLattice, StepCredit, TimeGrid};
    use crate::core::scalar::Scalar;
    use crate::curves::discount::{CurveError, PiecewiseDiscount, YieldCurve};
    use crate::curves::family::Curve;
    use crate::qad::{Adjoint, FirstOrderForward, SecondOrderForward, Tape};

    #[test]
    fn the_power_ladder_is_powi_bit_for_bit() {
        let mut checked = 0;
        for q in [
            0.999_731_2,
            1.000_183_7,
            0.5,
            0.973_1,
            1.031_7,
            0.999_999_999_3,
            (-0.0123_f64 * 0.083_333).exp(),
            2.0_f64.sqrt(),
        ] {
            for hw in [0_usize, 1, 2, 3, 7, 8, 31, 64, 65, 200, 513] {
                let mut ladder: Vec<f64> = Vec::new();
                super::push_powers(&mut ladder, q, hw);
                let hw_i = i32::try_from(hw).expect("small");
                assert_eq!(ladder.len(), 2 * hw + 1);
                for (at, j) in (-hw_i..=hw_i).enumerate() {
                    // To the bit on macOS, where the pinned figures are
                    // recorded and the release gates run; another platform's
                    // `powi` rounds the last digits differently, and there
                    // the ladder is held to eleven significant digits.
                    let want = q.powi(j);
                    if cfg!(target_os = "macos") {
                        assert_eq!(ladder[at].to_bits(), want.to_bits(), "{q}^{j}");
                    } else {
                        assert!(
                            (ladder[at] - want).abs() <= 1e-11 * want.abs(),
                            "{q}^{j}: {} vs {want}",
                            ladder[at]
                        );
                    }
                    checked += 1;
                }
            }
        }
        assert!(checked > 7000);
        // Another mode keeps its own `powi` per node.
        let mut forward_values: Vec<FirstOrderForward<f64>> = Vec::new();
        super::push_powers(
            &mut forward_values,
            FirstOrderForward::with_derivative(0.97, 1.0),
            3,
        );
        for (at, j) in (-3..=3).enumerate() {
            let want =
                crate::qad::Real::raise_integer(&FirstOrderForward::with_derivative(0.97, 1.0), j);
            assert_eq!(forward_values[at].value().to_bits(), want.value().to_bits());
            assert_eq!(
                forward_values[at].first_derivative().to_bits(),
                want.first_derivative().to_bits()
            );
        }
    }
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }

    fn r() -> Date {
        d(2026, 1, 1)
    }

    /// A flat continuously-compounded curve, as discount-factor pillars dense
    /// enough that loglinear interpolation reproduces `e^{−z·t}` exactly on
    /// pillar-bounded queries (loglinear in DF ≡ linear in zero·t).
    fn flat(z: f64) -> Curve {
        let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2033, 1, 1)]
            .into_iter()
            .map(|date| {
                let t = crate::statics::daycounts::DayCountFraction::Act365Fixed
                    .year_fraction(r(), date);
                (date, (-z * t).exp())
            })
            .collect();
        Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(r(), &pillars).expect("well formed"),
        )
    }

    /// A pure discount bond: unit terminal value at `mat_step`, no coupons.
    struct DiscountBond {
        mat_step: usize,
    }
    impl<R: Scalar> DiscretizedAsset<R> for DiscountBond {
        fn last_step(&self) -> usize {
            self.mat_step
        }
        fn adjust_values(&self, step: usize, _l: &HullWhiteLattice<R>, values: &mut [R]) {
            if step == self.mat_step {
                for v in values.iter_mut() {
                    *v = R::from(1.0);
                }
            }
        }
    }

    /// A flat hazard from `r()`, on ACT/365F.
    struct FlatHazard(f64);
    impl crate::curves::survival::SurvivalProbability<f64> for FlatHazard {
        fn reference_date(&self) -> Date {
            r()
        }
        fn survival_probability(&self, date: Date) -> Result<f64, CurveError> {
            let t =
                crate::statics::daycounts::DayCountFraction::Act365Fixed.year_fraction(r(), date);
            Ok((-self.0 * t).exp())
        }
        fn hazard_rate(&self, _date: Date) -> Result<f64, CurveError> {
            Ok(self.0)
        }
    }

    fn fitted(grid: &TimeGrid) -> HullWhiteLattice<f64> {
        HullWhiteLattice::<f64>::build(
            crate::models::hull_white::HullWhiteParameters::flat(0.03, 0.012),
            grid.clone(),
            &flat(0.045).view::<f64>(),
        )
        .expect("fits")
    }

    /// A unit credit — sure survival, no recovery — is the riskless rollback
    /// bit for bit; a zero-recovery zero bond under a deterministic hazard is
    /// its discount factor times its survival.
    #[test]
    fn the_risky_rollback_reduces_to_the_riskless_one() {
        let horizon = d(2029, 1, 1);
        let grid = TimeGrid::build(r(), horizon, DEFAULT_STEPS_PER_YEAR).expect("forward");
        let mat_step = grid.n_steps();
        let lattice = fitted(&grid);
        let bond = DiscountBond { mat_step };
        let unit = StepCredit {
            survival: vec![1.0; mat_step],
            recovery: vec![0.0; mat_step],
        };
        assert_eq!(
            lattice.rollback_risky(&bond, 0.0, Some(&unit)),
            lattice.rollback(&bond, 0.0)
        );
        let hazard = FlatHazard(0.02);
        let credit = StepCredit::on_grid(&grid, &hazard, 0.0, |_| 1.0).expect("in range");
        let risky = lattice.rollback_risky(&bond, 0.0, Some(&credit));
        let expected = lattice.rollback(&bond, 0.0)
            * crate::curves::survival::SurvivalProbability::<f64>::survival_probability(
                &hazard, horizon,
            )
            .expect("in range");
        assert!((risky - expected).abs() < 1e-12, "{risky} vs {expected}");
        // Full recovery of a unit face: each step's default pays 1 at its end,
        // `Σ DF(tᵢ₊₁)·(S(tᵢ) − S(tᵢ₊₁))` on top of the survived face.
        let full = StepCredit::on_grid(&grid, &hazard, 1.0, |_| 1.0).expect("in range");
        let recovered = lattice.rollback_risky(&bond, 0.0, Some(&full));
        let curve = flat(0.045);
        let view = curve.view::<f64>();
        let sp = |t| {
            crate::curves::survival::SurvivalProbability::<f64>::survival_probability(&hazard, t)
                .expect("in range")
        };
        let mut closed = view.discount(horizon).expect("in range") * sp(horizon);
        for w in grid.dates.windows(2) {
            closed += view.discount(w[1]).expect("in range") * (sp(w[0]) - sp(w[1]));
        }
        assert!((recovered - closed).abs() < 1e-8, "{recovered} vs {closed}");
    }

    /// A call date between uniform steps lands on its own exact slice.
    #[test]
    fn a_mandatory_date_lands_on_its_own_slice() {
        let call = d(2028, 6, 15);
        let grid = TimeGrid::build_with_mandatory(r(), d(2031, 1, 1), 12, &[call])
            .expect("a forward horizon");
        let i = grid.step_of(call).expect("inside the grid");
        assert_eq!(grid.dates[i], call, "the call date was snapped");
        // And the uniform build does not contain it exactly (the point of
        // mandatory insertion).
        let uniform = TimeGrid::build(r(), d(2031, 1, 1), 12).expect("a forward horizon");
        assert!(uniform.dates.binary_search(&call).is_err());
    }

    /// Degenerate grids: inverted dates are a typed error, a single-step
    /// grid works.
    #[test]
    fn degenerate_grids_error_or_degenerate_cleanly() {
        assert!(matches!(
            TimeGrid::build(r(), r(), 50),
            Err(CurveError::InvertedDates { .. })
        ));
        assert!(matches!(
            TimeGrid::build(r(), d(2025, 1, 1), 50),
            Err(CurveError::InvertedDates { .. })
        ));
        let one = TimeGrid::build(r(), d(2026, 1, 8), 1).expect("a forward horizon");
        assert_eq!(one.n_steps(), 1);
    }

    /// A unit terminal payoff rolls back to the curve's discount factor,
    /// in the passive, forward and reverse modes, and the three agree bit for
    /// bit on the value.
    #[test]
    fn a_unit_payoff_recovers_the_discount_factor() {
        let curve = flat(0.045);
        let horizon = d(2029, 1, 1);
        let grid = TimeGrid::build(r(), horizon, DEFAULT_STEPS_PER_YEAR).expect("forward");
        let mat_step = grid.n_steps();

        let passive: f64 = {
            let lattice = HullWhiteLattice::<f64>::build(
                crate::models::hull_white::HullWhiteParameters::flat(0.03, 0.012),
                grid.clone(),
                &curve.view::<f64>(),
            )
            .expect("fits");
            lattice.rollback(&DiscountBond { mat_step }, 0.0)
        };
        let df: f64 = curve.view::<f64>().discount(horizon).expect("in range");
        assert!(
            (passive - df).abs() < 5e-9,
            "lattice {passive} vs curve {df}"
        );

        let forward: f64 = {
            let lattice = HullWhiteLattice::<FirstOrderForward<f64>>::build(
                crate::models::hull_white::HullWhiteParameters::flat(
                    FirstOrderForward::from(0.03),
                    FirstOrderForward::from(0.012),
                ),
                grid.clone(),
                &curve.view::<FirstOrderForward<f64>>(),
            )
            .expect("fits");
            lattice
                .rollback(&DiscountBond { mat_step }, FirstOrderForward::from(0.0))
                .value()
        };
        assert_eq!(passive, forward, "forward mode drifted from passive");

        let reverse: f64 = {
            let mut tape = Tape::<f64>::empty();
            let _rec = tape.record();
            let lattice = HullWhiteLattice::<Adjoint<f64>>::build(
                crate::models::hull_white::HullWhiteParameters::flat(
                    Adjoint::from(0.03),
                    Adjoint::from(0.012),
                ),
                grid,
                &curve.view::<Adjoint<f64>>(),
            )
            .expect("fits");
            lattice
                .rollback(&DiscountBond { mat_step }, Adjoint::from(0.0))
                .value()
        };
        assert_eq!(passive, reverse, "reverse mode drifted from passive");
    }

    /// The σ = 0 lattice is the deterministic tree: one node per slice, and a
    /// unit payoff IS the discount factor to fit tolerance.
    #[test]
    fn zero_volatility_degenerates_to_the_deterministic_tree() {
        let curve = flat(0.045);
        let horizon = d(2028, 1, 1);
        let grid = TimeGrid::build(r(), horizon, 12).expect("forward");
        let mat_step = grid.n_steps();
        let lattice = HullWhiteLattice::<f64>::build(
            crate::models::hull_white::HullWhiteParameters::flat(0.03, 0.0),
            grid,
            &curve.view::<f64>(),
        )
        .expect("fits");
        for i in 0..=mat_step {
            assert_eq!(lattice.levels(i).count(), 1, "slice {i} widened at σ=0");
        }
        let got = lattice.rollback(&DiscountBond { mat_step }, 0.0);
        let df: f64 = curve.view::<f64>().discount(horizon).expect("in range");
        assert!((got - df).abs() < 1e-12, "deterministic {got} vs {df}");
    }

    /// The degenerate tree still **differentiates**.
    ///
    /// The test above prices at `f64`, where `√0` is simply `0.0` and there are
    /// no derivative components to poison, so it cannot see a defect in the
    /// differentiated path. Seeding the OAS at `σ = 0` must not return `NaN`
    /// for either derivative from `1/(2√0) · 0` inside the node spacing.
    #[test]
    fn the_zero_volatility_tree_differentiates() {
        let curve = flat(0.045);
        let horizon = d(2028, 1, 1);

        let seeded = |sigma: f64| -> (f64, f64, f64) {
            let grid = TimeGrid::build(r(), horizon, 12).expect("forward");
            let mat_step = grid.n_steps();
            let lattice = HullWhiteLattice::<SecondOrderForward<f64>>::build(
                crate::models::hull_white::HullWhiteParameters::flat(
                    SecondOrderForward::from(0.03),
                    SecondOrderForward::from(sigma),
                ),
                grid,
                &curve.view::<SecondOrderForward<f64>>(),
            )
            .expect("fits");
            // Seed the spread, which has nothing to do with volatility.
            let out = lattice.rollback(
                &DiscountBond { mat_step },
                SecondOrderForward::with_derivatives(0.0, 1.0, 0.0),
            );
            (out.value(), out.first_derivative(), out.second_derivative())
        };

        let (v, d1, d2) = seeded(0.0);
        assert!(
            v.is_finite() && d1.is_finite() && d2.is_finite(),
            "σ = 0 gave value {v}, first {d1}, second {d2}"
        );

        // And it is the *limit*, not merely some finite number: the degenerate
        // point agrees with volatilities approaching it from above.
        for sigma in [1e-12, 1e-9, 1e-6, 1e-3] {
            let (vs, d1s, d2s) = seeded(sigma);
            assert!(
                (v - vs).abs() < 1e-12
                    && (d1 - d1s).abs() < 1e-9 * d1.abs().max(1.0)
                    && (d2 - d2s).abs() < 1e-9 * d2.abs().max(1.0),
                "σ = 0 ({v}, {d1}, {d2}) drifted from σ = {sigma} ({vs}, {d1s}, {d2s})"
            );
        }
    }
}
