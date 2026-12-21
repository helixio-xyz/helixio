//! The repack gap by Monte Carlo: crises, the valuation trigger and its lag.
//!
//! The closed forms of [`repack_gap`](crate::models::repack_gap) stop where
//! a diffusion stops. A valuation trigger catches an issuer that deteriorates
//! slowly, so with a diffusive intensity alone the gap is priced close to zero.
//! The exposure is a **crisis**: a spread jump that gaps the collateral through
//! the trigger, or straight into default. This module simulates it, in `f64`
//! only. Risk is a central difference on common random numbers, never AD.
//!
//! - **Factors.** The Hull-White factor `x`, the intensity factor `y` and both
//!   their time integrals are stepped **exactly** from their joint Gaussian law
//!   over each step, under the piecewise volatility term.
//! - **Default.** Weighted by survival rather than drawn: each path carries
//!   `exp(−∫ψ − ∫y)`, `ψ` matching the issuer's risky discount factors in
//!   closed form including the covariance and the compound-Poisson jump term
//!   `Λ_J`.
//! - **Crises.** A path's first crisis is drawn exactly. At it, the share `p`
//!   of the weight defaults at once; the rest continues with the intensity
//!   raised by an exponential jump of mean `m`. Later crises enter through
//!   the exact factor `exp(−Λ_J(θ, t))`, which keeps the default mass
//!   unbiased (the process is independent of the diffusion and memoryless).
//!   With `repeat_crises` every crisis is simulated instead.
//! - **Trigger.** On each monitoring date, and right after a crisis, the
//!   collateral is priced in closed form on the path's state. Below
//!   `level·N` the note terminates and the collateral is sold
//!   `liquidation_lag_days` later.

use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};

use jiff::civil::Date;

use crate::curves::discount::{YieldCurve, year_fraction};
use crate::curves::survival::SurvivalProbability;
use crate::instruments::repack::RepackNote;
use crate::market::context::{
    CrisisParameters, CrossCurrencyDynamics, GaussianIntensity, HullWhiteParameters, PricingError,
    PricingView, RiskFactors,
};
use crate::models::repack_gap::{ClaimTerms, exp_integral};
use crate::models::short_rate::{in_period_variance, phi1};

/// How a simulation runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimulationSettings {
    /// The number of paths; even under antithetics.
    pub paths: usize,
    /// The seed every path's stream derives from.
    pub seed: u64,
    /// Whether paths come in antithetic pairs.
    pub antithetic: bool,
    /// The quantile the profile's PFE reads, in `(0, 1)`.
    pub pfe_quantile: f64,
    /// Simulate every crisis rather than the first, the rest in expectation.
    pub repeat_crises: bool,
    /// The standard deviation of the recovery a default pays: beta-distributed
    /// about the issuer's market recovery and integrated at each default.
    /// Zero is the market recovery fixed. A model setting, with no risk row.
    pub recovery_volatility: f64,
}

impl Default for SimulationSettings {
    fn default() -> Self {
        Self {
            paths: 20_000,
            seed: 0x5EED,
            antithetic: true,
            pfe_quantile: 0.95,
            repeat_crises: false,
            recovery_volatility: 0.0,
        }
    }
}

impl SimulationSettings {
    /// Refuses fewer than two paths, an odd path count under antithetics, and
    /// a PFE quantile outside `(0, 1)`.
    ///
    /// # Errors
    /// [`PricingError::MalformedDeclaration`] naming the refused setting.
    pub fn check(&self) -> Result<(), PricingError> {
        let refuse = |detail: &str| PricingError::MalformedDeclaration {
            product: "SimulationSettings",
            detail: detail.to_owned(),
        };
        if self.paths < 2 {
            return Err(refuse("a simulation needs at least two paths"));
        }
        if self.antithetic && self.paths % 2 == 1 {
            return Err(refuse(
                "antithetic paths come in pairs: the path count must be even",
            ));
        }
        if !(self.pfe_quantile > 0.0 && self.pfe_quantile < 1.0) {
            return Err(refuse("the PFE quantile must be in (0, 1)"));
        }
        if !(self.recovery_volatility >= 0.0 && self.recovery_volatility.is_finite()) {
            return Err(refuse(
                "the recovery volatility must be finite and not negative",
            ));
        }
        Ok(())
    }
}

/// The simulated charge split by what ended the note.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GapLegs {
    /// Default outside a crisis: on the intensity's own path.
    pub diffusive_default: f64,
    /// Default at a crisis, with probability `p`.
    pub crisis_default: f64,
    /// A crisis gapping the collateral through the trigger.
    pub trigger_gapped: f64,
    /// The collateral drifting through the trigger on a monitoring date.
    pub trigger_slow: f64,
}

impl GapLegs {
    /// The four legs summed: the charge.
    #[must_use]
    pub fn total(&self) -> f64 {
        self.diffusive_default + self.crisis_default + self.trigger_gapped + self.trigger_slow
    }

    fn add(&mut self, other: &GapLegs, scale: f64) {
        self.diffusive_default += other.diffusive_default * scale;
        self.crisis_default += other.crisis_default * scale;
        self.trigger_gapped += other.trigger_gapped * scale;
        self.trigger_slow += other.trigger_slow * scale;
    }
}

/// One default date's profile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GapProfileRow {
    /// The floating period end the interval's defaults are booked to.
    pub date: Date,
    /// The discounted default weight over the interval, averaged over paths.
    pub default_weight: f64,
    /// The expected gap given default in the interval.
    pub expected_gap: f64,
    /// The gap at the settings' quantile given default in the interval.
    pub pfe: f64,
}

/// The simulated repack gap.
#[derive(Clone, Debug, PartialEq)]
pub struct SimulatedGap {
    /// The charge: the mean of the paths' discounted gaps.
    pub charge: f64,
    /// The charge's standard error — over antithetic pair means when paired.
    pub standard_error: f64,
    /// The charge split by what ended the note.
    pub legs: GapLegs,
    /// One row per default date.
    pub profile: Vec<GapProfileRow>,
    /// The number of paths simulated.
    pub paths: usize,
}

// --- the generator -----------------------------------------------------------

/// A path's own stream: SplitMix64 seeded from `(seed, stream)`, normals by
/// Box–Muller. The second member of an antithetic pair negates the normals and
/// reflects the uniforms of the first.
pub(crate) struct Stream {
    state: u64,
    mirrored: bool,
    spare: Option<f64>,
}

impl Stream {
    pub(crate) fn new(seed: u64, stream: u64, mirrored: bool) -> Self {
        let mut s = Self {
            state: seed ^ stream.wrapping_mul(0xD1B5_4A32_D192_ED03),
            mirrored,
            spare: None,
        };
        s.next_u64();
        s
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A uniform on `(0, 1)`, reflected for the mirrored member.
    fn uniform(&mut self) -> f64 {
        // The top 53 bits as a fraction of 2^53: exact in a double.
        #[allow(clippy::cast_precision_loss)]
        let u = (self.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0);
        let u = u.max(f64::MIN_POSITIVE);
        if self.mirrored {
            (1.0 - u).max(f64::MIN_POSITIVE)
        } else {
            u
        }
    }

    /// A standard normal, negated for the mirrored member.
    pub(crate) fn normal(&mut self) -> f64 {
        if let Some(z) = self.spare.take() {
            return z;
        }
        // Raw uniforms: the mirroring is applied to the normals.
        #[allow(clippy::cast_precision_loss)]
        let raw = |s: &mut Stream| {
            ((s.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)).max(f64::MIN_POSITIVE)
        };
        let (u, v) = (raw(self), raw(self));
        let radius = (-2.0 * u.ln()).sqrt();
        let angle = 2.0 * std::f64::consts::PI * v;
        let sign = if self.mirrored { -1.0 } else { 1.0 };
        self.spare = Some(sign * radius * angle.sin());
        sign * radius * angle.cos()
    }
}

// --- the model ---------------------------------------------------------------

/// The 4×4 covariance of `(x_t, y_t, ∫_s^t x, ∫_s^t y)` given the state at `s`.
fn step_covariance(
    hw: &HullWhiteParameters<f64>,
    b: f64,
    eta: f64,
    rho: f64,
    s: f64,
    t: f64,
) -> [[f64; 4]; 4] {
    let a = hw.mean_reversion;
    let d = t - s;
    let (mut c_x_ix, mut c_x_y, mut c_x_iy, mut c_ix_y, mut c_ix_iy) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (lo, hi, sigma) in hw.sigma.overlapping(s, t) {
        let (v1, v2) = (t - hi, t - lo);
        let outer = phi1(a, v2);
        let inner = phi1(a, v1);
        c_x_ix += sigma * sigma * (outer * outer - inner * inner) * 0.5;
        let (ea, eb, eab) = (
            exp_integral(a, v1, v2),
            exp_integral(b, v1, v2),
            exp_integral(a + b, v1, v2),
        );
        c_x_y += sigma * eab;
        c_x_iy += sigma * (ea - eab) / b;
        c_ix_y += sigma * (eb - eab) / a;
        c_ix_iy += sigma * ((v2 - v1) - ea - eb + eab) / (a * b);
    }
    let scale = rho * eta;
    let v_x = hw.variance(s, t);
    let v_ix = hw.integrated_variance(s, t);
    let v_y = eta * eta * phi1(b + b, d);
    let v_iy = eta * eta * in_period_variance(d, b);
    let c_y_iy = eta * eta * phi1(b, d) * phi1(b, d) * 0.5;
    [
        [v_x, scale * c_x_y, c_x_ix, scale * c_x_iy],
        [scale * c_x_y, v_y, scale * c_ix_y, c_y_iy],
        [c_x_ix, scale * c_ix_y, v_ix, scale * c_ix_iy],
        [scale * c_x_iy, c_y_iy, scale * c_ix_iy, v_iy],
    ]
}

/// `(Var(∫_s^t y), Cov(∫_s^t x, ∫_s^t y))`: the two entries of
/// [`step_covariance`] a survival factor reads, each by the expression that
/// builds it there, so the pair is that matrix's `[3][3]` and `[2][3]` bit
/// for bit without the fourteen entries nobody asked for.
fn integral_covariances(
    hw: &HullWhiteParameters<f64>,
    b: f64,
    eta: f64,
    rho: f64,
    s: f64,
    t: f64,
) -> (f64, f64) {
    let a = hw.mean_reversion;
    let d = t - s;
    let mut c_ix_iy = 0.0;
    for (lo, hi, sigma) in hw.sigma.overlapping(s, t) {
        let (v1, v2) = (t - hi, t - lo);
        let (ea, eb, eab) = (
            exp_integral(a, v1, v2),
            exp_integral(b, v1, v2),
            exp_integral(a + b, v1, v2),
        );
        c_ix_iy += sigma * ((v2 - v1) - ea - eb + eab) / (a * b);
    }
    let scale = rho * eta;
    (eta * eta * in_period_variance(d, b), scale * c_ix_iy)
}

/// The lower Cholesky factor of an `N×N` covariance, a zero row where a
/// variance is exhausted (a zero volatility) rather than a `NaN`.
fn cholesky<const N: usize>(c: &[[f64; N]; N]) -> [[f64; N]; N] {
    let mut l = [[0.0; N]; N];
    for i in 0..N {
        for j in 0..=i {
            let sum: f64 = (0..j).map(|k| l[i][k] * l[j][k]).sum();
            if i == j {
                let d = c[i][i] - sum;
                l[i][i] = if d > 1e-300 { d.sqrt() } else { 0.0 };
            } else if l[j][j] > 0.0 {
                l[i][j] = (c[i][j] - sum) / l[j][j];
            }
        }
    }
    l
}

/// The covariance of `(x, y, ∫x, ∫y, x_f, ∫x_f, σ_S·W)` over `[s, t]` given
/// the state at `s`, with the means the collateral factor's quanto drift
/// `−ρ_fS·σ_f·σ_S` adds to `x_f` and `∫x_f`.
///
/// Every entry is one kernel over `v = t − r` on the pieces where both
/// volatilities are flat: with `E(k) = ∫e^{−kv}dv`, a level with a level
/// `E(k_i+k_j)`, a level with an integral `(E(k_i) − E(k_i+k_j))/k_j`, two
/// integrals `(Δ − E(k_i) − E(k_j) + E(k_i+k_j))/(k_i·k_j)`; the FX
/// innovation is a level of mean reversion zero.
fn cross_covariance(
    model: &Model<'_, '_>,
    x: &Xccy,
    s: f64,
    t: f64,
) -> ([[f64; 7]; 7], (f64, f64)) {
    // Each coordinate: (factor, is the integral).
    const COORD: [(usize, bool); 7] = [
        (0, false),
        (1, false),
        (0, true),
        (1, true),
        (2, false),
        (2, true),
        (3, false),
    ];
    // Factors: domestic rate, intensity, foreign rate, FX.
    let k = [model.hw.mean_reversion, model.b, x.hw.mean_reversion, 0.0];
    let d = &x.dynamics;
    let rho = [
        [1.0, model.rho, d.domestic_foreign_rate, d.fx_domestic_rate],
        [model.rho, 1.0, d.foreign_rate_credit, d.fx_credit],
        [
            d.domestic_foreign_rate,
            d.foreign_rate_credit,
            1.0,
            d.fx_foreign_rate,
        ],
        [d.fx_domestic_rate, d.fx_credit, d.fx_foreign_rate, 1.0],
    ];
    let mut cuts: Vec<f64> = vec![s, t];
    for (lo, hi, _) in model
        .hw
        .sigma
        .overlapping(s, t)
        .chain(x.hw.sigma.overlapping(s, t))
    {
        cuts.push(lo.clamp(s, t));
        cuts.push(hi.clamp(s, t));
    }
    cuts.sort_by(f64::total_cmp);
    cuts.dedup();
    let sigma_on = |hw: &HullWhiteParameters<f64>, lo: f64, hi: f64| {
        hw.sigma
            .overlapping(lo, hi)
            .next()
            .map_or(0.0, |(_, _, sigma)| sigma)
    };
    let mut c = [[0.0; 7]; 7];
    let (mut mean_x, mut mean_ix) = (0.0, 0.0);
    for w in cuts.windows(2) {
        let (lo, hi) = (w[0], w[1]);
        if hi <= lo {
            continue;
        }
        let vol = [
            sigma_on(&model.hw, lo, hi),
            model.eta,
            sigma_on(&x.hw, lo, hi),
            x.sigma,
        ];
        let (v1, v2) = (t - hi, t - lo);
        let e = |kk: f64| exp_integral(kk, v1, v2);
        let span = v2 - v1;
        for (p, &(fi, ii)) in COORD.iter().enumerate() {
            for (q, &(fj, ij)) in COORD.iter().enumerate().skip(p) {
                let (ki, kj) = (k[fi], k[fj]);
                let kernel = match (ii, ij) {
                    (false, false) => e(ki + kj),
                    (false, true) => (e(ki) - e(ki + kj)) / kj,
                    (true, false) => (e(kj) - e(ki + kj)) / ki,
                    (true, true) => (span - e(ki) - e(kj) + e(ki + kj)) / (ki * kj),
                };
                let value = rho[fi][fj] * vol[fi] * vol[fj] * kernel;
                c[p][q] += value;
                if p != q {
                    c[q][p] += value;
                }
            }
        }
        let quanto = -d.fx_foreign_rate * vol[2] * vol[3];
        let af = k[2];
        mean_x += quanto * e(af);
        mean_ix += quanto * (span - e(af)) / af;
    }
    (c, (mean_x, mean_ix))
}

/// Everything deterministic a simulation reads, resolved from one view.
struct Model<'v, 'a> {
    view: &'v PricingView<'a, f64>,
    as_of: Date,
    hw: HullWhiteParameters<f64>,
    b: f64,
    eta: f64,
    rho: f64,
    crisis: CrisisParameters<f64>,
    recovery: f64,
    face: f64,
    maturity: Date,
    terms: ClaimTerms<f64>,
    /// A cross-currency note's second rate factor, correlations and FX.
    xccy: Option<Xccy>,
    /// What a crisis reads at its date, kept by date: each is a function of
    /// the date alone, and crises on different paths land on the same days.
    ///
    /// Behind a lock because the paths are valued on several threads against
    /// one model. Each entry is a function of the date alone, so whichever
    /// thread computes one first, every thread reads the same bits.
    by_date: RwLock<ByDate>,
}

/// The date-only quantities a crisis reads, each computed once per date.
#[derive(Default)]
struct ByDate {
    phi: DateMap<f64>,
    psi: DateMap<f64>,
    fx_drift: DateMap<f64>,
    claim: DateMap<Arc<Claim>>,
    collateral: DateMap<Arc<(Affine, Affine)>>,
}

/// A map keyed by date, hashed by [`DayHasher`]: asked several times per
/// step and path, where the default hasher's per-key cost showed.
type DateMap<T> = HashMap<Date, T, std::hash::BuildHasherDefault<DayHasher>>;

/// A date's hash: it hashes as one day number, and one multiplication by the
/// golden-ratio constant spreads consecutive days over the table. Not for
/// keys an adversary picks — these are the simulation's own grid dates.
#[derive(Default)]
struct DayHasher(u64);

impl std::hash::Hasher for DayHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(8) ^ u64::from(b)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }
    fn write_i32(&mut self, n: i32) {
        self.0 = (self.0 ^ u64::from(n.cast_unsigned())).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

/// What a cross-currency note adds to the model: the collateral currency's
/// Hull-White factor, the correlations, and the FX rate's spot and
/// volatility (note units per collateral unit). Under the note currency's
/// measure the collateral currency's factor drifts by `−ρ_fS·σ_f·σ_S` and
/// `S_t = S_0·exp(∫r_d − ∫r_f − ½σ_S²t + σ_S·W_t)`, so `E[D_d(t)·S_t] = S_0·P_f(0,t)`.
struct Xccy {
    hw: HullWhiteParameters<f64>,
    dynamics: CrossCurrencyDynamics<f64>,
    spot: f64,
    sigma: f64,
}

/// What the zero bonds read at one date share; see
/// [`Model::zero_base`].
struct ZeroBase {
    t: f64,
    discount: f64,
    convexity: f64,
    variance: f64,
}

/// A default claim: its note-currency flows, affine in `x`, and its
/// collateral-currency flows, affine in `x_f` and worth `S` each.
struct Claim {
    home: Affine,
    foreign: Affine,
}

/// A claim or collateral bond at one date: `(amount, A, B_x, B_y)` per flow,
/// worth `Σ amount·A·e^{−B_x·x − B_y·y}`.
type Affine = Vec<(f64, f64, f64, f64)>;

impl<'v, 'a> Model<'v, 'a> {
    fn of(note: &RepackNote, view: &'v PricingView<'a, f64>) -> Result<Self, PricingError> {
        let missing = |entry_point: &'static str| PricingError::UnsupportedForProduct {
            entry_point,
            product: "RepackNote",
        };
        let hw = view
            .hull_white
            .clone()
            .ok_or_else(|| missing("a gap simulation without resolved Hull-White parameters"))?;
        let credit = view
            .credit
            .as_ref()
            .ok_or_else(|| missing("a gap simulation without the issuer's credit curve"))?;
        let recovery = credit
            .recovery()
            .ok_or_else(|| missing("a gap simulation without the issuer's market recovery"))?;
        let GaussianIntensity {
            mean_reversion: b,
            vol: eta,
            correlation: rho,
        } = view
            .credit_intensity
            .ok_or_else(|| missing("a gap simulation without the issuer's credit intensity"))?;
        let crisis = view
            .credit_crisis
            .ok_or_else(|| missing("a gap simulation without the issuer's crisis parameters"))?;
        let terms = ClaimTerms::of(note, view, recovery)?;
        let xccy = match &note.cross_currency {
            None => None,
            Some(cross) => {
                let pair = crate::marketdata::fx::CurrencyPair::new(
                    note.swap.bond.bond.currency,
                    cross.float_currency,
                );
                let surface = view.fx_vol.as_ref().ok_or_else(|| {
                    missing("a cross-currency simulation without the pair's vols")
                })?;
                let foreign = view.foreign.as_ref().ok_or_else(|| {
                    missing("a cross-currency simulation without the collateral's curve")
                })?;
                Some(Xccy {
                    hw: view.hull_white_foreign.clone().ok_or_else(|| {
                        missing("a cross-currency simulation without the collateral's Hull-White")
                    })?,
                    dynamics: view.cross_currency.ok_or_else(|| {
                        missing("a cross-currency simulation without its correlations")
                    })?,
                    spot: crate::market::pricers::today_rate_between(
                        view,
                        pair,
                        foreign,
                        &view.disc,
                        "RepackNote",
                    )?,
                    sigma: surface
                        .vol_at_quote(note.maturity(), crate::marketdata::fx_vol::DeltaQuote::Atm)
                        .map_err(|e| PricingError::MarketData(e.into()))?,
                })
            }
        };
        Ok(Self {
            view,
            as_of: view.as_of,
            hw,
            b,
            eta,
            rho,
            crisis,
            recovery,
            face: note.swap.bond.bond.face,
            maturity: note.maturity(),
            terms,
            xccy,
            by_date: RwLock::new(ByDate::default()),
        })
    }

    /// `compute(date)`, read from `slot` where this model has computed it for
    /// `date` before. An error is not kept.
    ///
    /// No lock is held while `compute` runs — it reads other kept dates — so
    /// two threads may both compute a date; they compute the same value, and
    /// the first one in is the one kept.
    fn kept<T: Clone>(
        &self,
        date: Date,
        slot: impl Fn(&ByDate) -> &DateMap<T>,
        slot_mut: impl Fn(&mut ByDate) -> &mut DateMap<T>,
        compute: impl FnOnce() -> Result<T, PricingError>,
    ) -> Result<T, PricingError> {
        // A panic on another thread poisons nothing that matters here: the
        // maps only ever gain whole entries.
        if let Some(found) =
            slot(&self.by_date.read().unwrap_or_else(PoisonError::into_inner)).get(&date)
        {
            return Ok(found.clone());
        }
        let value = compute()?;
        Ok(
            slot_mut(&mut self.by_date.write().unwrap_or_else(PoisonError::into_inner))
                .entry(date)
                .or_insert(value)
                .clone(),
        )
    }

    /// [`int_phi`](Self::int_phi), kept by date.
    fn phi_on(&self, date: Date) -> Result<f64, PricingError> {
        self.kept(date, |m| &m.phi, |m| &mut m.phi, || self.int_phi(date))
    }

    /// [`int_psi`](Self::int_psi), kept by date.
    fn psi_on(&self, date: Date) -> Result<f64, PricingError> {
        self.kept(date, |m| &m.psi, |m| &mut m.psi, || self.int_psi(date))
    }

    /// [`fx_drift`](Self::fx_drift), kept by date.
    fn fx_drift_on(&self, date: Date) -> Result<f64, PricingError> {
        self.kept(
            date,
            |m| &m.fx_drift,
            |m| &mut m.fx_drift,
            || self.fx_drift(date),
        )
    }

    /// [`claim`](Self::claim), kept by date.
    fn claim_on(&self, date: Date) -> Result<Arc<Claim>, PricingError> {
        self.kept(
            date,
            |m| &m.claim,
            |m| &mut m.claim,
            || self.claim(date).map(Arc::new),
        )
    }

    /// [`collateral`](Self::collateral), kept by date.
    fn collateral_on(&self, date: Date) -> Result<Arc<(Affine, Affine)>, PricingError> {
        self.kept(
            date,
            |m| &m.collateral,
            |m| &mut m.collateral,
            || self.collateral(date).map(Arc::new),
        )
    }

    fn t(&self, date: Date) -> Result<f64, PricingError> {
        Ok(year_fraction(self.as_of, date)?)
    }

    fn date_at(&self, t: f64) -> Date {
        // A time inside the note's life, rounded to the day it falls on.
        #[allow(clippy::cast_possible_truncation)]
        let days = (t * 365.0).round() as i64;
        self.as_of + jiff::Span::new().days(days)
    }

    /// `B_b(s, t)`.
    fn bb(&self, s: f64, t: f64) -> f64 {
        phi1(self.b, t - s)
    }

    /// `Λ_J(s, t) = κ ∫_s^t [1 − (1−p)/(1 + m·B_b(u,t))] du`, in closed form.
    ///
    /// With `D = t − s` and `B_b(u,t) = (1 − e^{−b(t−u)})/b`, the integrand's
    /// second term is `e^{bv} / ((1 + m/b)·e^{bv} − m/b)` in `v = t − u`, the
    /// derivative of a logarithm, so
    ///
    /// `∫₀ᴰ dv / (1 + m·B_b(v)) = (b·D + ln(1 + m·B_b(D))) / (b + m)`.
    ///
    /// The form divides by `b + m` and never by `b` alone, so it holds at
    /// `b = 0`, where `B_b(D) = D` and it reads `ln(1 + m·D)/m`. With no jump
    /// and no reversion the integrand is one.
    fn lambda_j(&self, s: f64, t: f64) -> f64 {
        let CrisisParameters {
            rate,
            jump_mean,
            default_probability,
        } = self.crisis;
        if rate == 0.0 || t <= s {
            return 0.0;
        }
        let d = t - s;
        let reach = self.b + jump_mean;
        let unjumped = if reach == 0.0 {
            d
        } else {
            (self.b * d + (jump_mean * self.bb(s, t)).ln_1p()) / reach
        };
        rate * (d - (1.0 - default_probability) * unjumped)
    }

    /// [`lambda_j`](Self::lambda_j) by 8-point Gauss–Legendre on quarter-year
    /// panels: the integral as it is written, which the closed form is held
    /// against.
    #[cfg(test)]
    fn lambda_j_by_quadrature(&self, s: f64, t: f64) -> f64 {
        const X: [f64; 4] = [
            0.183_434_642_495_650,
            0.525_532_409_916_329,
            0.796_666_477_413_627,
            0.960_289_856_497_536,
        ];
        const W: [f64; 4] = [
            0.362_683_783_378_362,
            0.313_706_645_877_887,
            0.222_381_034_453_374,
            0.101_228_536_290_376,
        ];
        let CrisisParameters {
            rate,
            jump_mean,
            default_probability,
        } = self.crisis;
        if rate == 0.0 || t <= s {
            return 0.0;
        }
        let f = |u: f64| 1.0 - (1.0 - default_probability) / (1.0 + jump_mean * self.bb(u, t));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let panels = ((t - s) / 0.25).ceil().max(1.0) as u32;
        let h = (t - s) / f64::from(panels);
        let mut total = 0.0;
        for k in 0..panels {
            let mid = s + h * (f64::from(k) + 0.5);
            for (x, w) in X.iter().zip(&W) {
                total += w * h * 0.5 * (f(mid + x * h * 0.5) + f(mid - x * h * 0.5));
            }
        }
        rate * total
    }

    /// `∫₀ᵗ φ = −ln P(0,t) + ½·Var(∫₀ᵗx)`.
    fn int_phi(&self, date: Date) -> Result<f64, PricingError> {
        let t = self.t(date)?;
        Ok(-self.view.disc.discount(date)?.ln() + 0.5 * self.hw.integrated_variance(0.0, t))
    }

    /// `∫₀ᵗ ψ = −ln S_mkt(t) + ½·Var(∫₀ᵗy) + Cov(∫₀ᵗx, ∫₀ᵗy) − Λ_J(0,t)`.
    fn int_psi(&self, date: Date) -> Result<f64, PricingError> {
        let t = self.t(date)?;
        let credit = self.view.credit.as_ref().expect("resolved in `of`");
        let c = step_covariance(&self.hw, self.b, self.eta, self.rho, 0.0, t);
        Ok(-credit.log_survival(date)? + 0.5 * c[3][3] + c[2][3] - self.lambda_j(0.0, t))
    }

    /// What every zero bond read at `t_date` shares: the date's time, its
    /// discount factor, and the factor's drift convexity and variance there.
    fn zero_base(&self, t_date: Date) -> Result<ZeroBase, PricingError> {
        let t = self.t(t_date)?;
        Ok(ZeroBase {
            t,
            discount: self.view.disc.discount(t_date)?,
            convexity: self.hw.drift_convexity(t),
            variance: self.hw.variance(0.0, t),
        })
    }

    /// The Hull-White zero bond `P(t,u|x) = A·e^{−B·x}` as `(A, B)`, read at
    /// the date `at` was taken on.
    fn zero_bond_from(&self, at: &ZeroBase, u: Date) -> Result<(f64, f64), PricingError> {
        let s = self.t(u)?;
        let b = self.hw.b(at.t, s);
        let a = self.view.disc.discount(u)? / at.discount
            * (-b * at.convexity - 0.5 * b * b * at.variance).exp();
        Ok((a, b))
    }

    /// The claim bond at `t_date`: affine in `x` alone, or for a
    /// cross-currency note its floating periods in `x` and the collateral's
    /// flows on the collateral currency's zero bonds in `x_f`.
    fn claim(&self, t_date: Date) -> Result<Claim, PricingError> {
        let on = |flows: Vec<(Date, f64)>, foreign: bool| -> Result<Affine, PricingError> {
            if flows.is_empty() {
                return Ok(Affine::new());
            }
            let at = if foreign {
                self.foreign_zero_base(t_date)?
            } else {
                self.zero_base(t_date)?
            };
            flows
                .into_iter()
                .map(|(u, c)| {
                    let (a, b) = if foreign {
                        self.foreign_zero_bond_from(&at, u)?
                    } else {
                        self.zero_bond_from(&at, u)?
                    };
                    Ok((c, a, b, 0.0))
                })
                .collect()
        };
        if self.xccy.is_none() {
            return Ok(Claim {
                home: on(self.terms.flows_after(t_date), false)?,
                foreign: Affine::new(),
            });
        }
        let bond: Vec<(Date, f64)> = self
            .terms
            .bond_flows
            .iter()
            .filter(|(date, _)| *date > t_date)
            .copied()
            .collect();
        let periods: Vec<(Date, f64)> = self
            .terms
            .periods
            .iter()
            .filter(|(start, ..)| *start >= t_date)
            .map(|(_, _, pay, amount)| (*pay, -*amount))
            .collect();
        Ok(Claim {
            home: on(periods, false)?,
            foreign: on(bond, true)?,
        })
    }

    /// `∫₀ᵗ φ_f = −ln P_f(0,t) + ½·Var(∫₀ᵗx_f)`, the collateral currency's.
    fn int_phi_foreign(&self, date: Date) -> Result<f64, PricingError> {
        let xccy = self.xccy.as_ref().expect("a cross-currency note");
        let foreign = self.view.foreign.as_ref().expect("resolved in `of`");
        let t = self.t(date)?;
        Ok(-foreign.discount(date)?.ln() + 0.5 * xccy.hw.integrated_variance(0.0, t))
    }

    /// [`zero_base`](Self::zero_base) for the collateral currency.
    fn foreign_zero_base(&self, t_date: Date) -> Result<ZeroBase, PricingError> {
        let xccy = self.xccy.as_ref().expect("a cross-currency note");
        let foreign = self.view.foreign.as_ref().expect("resolved in `of`");
        let t = self.t(t_date)?;
        Ok(ZeroBase {
            t,
            discount: foreign.discount(t_date)?,
            convexity: xccy.hw.drift_convexity(t),
            variance: xccy.hw.variance(0.0, t),
        })
    }

    /// The collateral currency's Hull-White zero bond, as `(A, B)`, read at
    /// the date `at` was taken on.
    fn foreign_zero_bond_from(&self, at: &ZeroBase, u: Date) -> Result<(f64, f64), PricingError> {
        let xccy = self.xccy.as_ref().expect("a cross-currency note");
        let foreign = self.view.foreign.as_ref().expect("resolved in `of`");
        let s = self.t(u)?;
        let b = xccy.hw.b(at.t, s);
        let a = foreign.discount(u)? / at.discount
            * (-b * at.convexity - 0.5 * b * b * at.variance).exp();
        Ok((a, b))
    }

    /// The collateral currency's Hull-White zero bond, as `(A, B)`.
    #[cfg(test)]
    fn foreign_zero_bond(&self, t_date: Date, u: Date) -> Result<(f64, f64), PricingError> {
        self.foreign_zero_bond_from(&self.foreign_zero_base(t_date)?, u)
    }

    /// `ln S_0 + ∫₀ᵗφ_d − ∫₀ᵗφ_f − ½σ_S²t`: the FX rate's log at `date` less
    /// its state part; zero, and the rate one, on a single-currency note.
    fn fx_drift(&self, date: Date) -> Result<f64, PricingError> {
        match &self.xccy {
            None => Ok(0.0),
            Some(x) => Ok(x.spot.ln() + self.int_phi(date)?
                - self.int_phi_foreign(date)?
                - 0.5 * x.sigma * x.sigma * self.t(date)?),
        }
    }

    /// The FX rate on `state` given its `drift`: one on a single-currency note.
    fn fx(&self, drift: f64, state: &State) -> f64 {
        if self.xccy.is_none() {
            return 1.0;
        }
        (drift + state.ix - state.ixf + state.w).exp()
    }

    /// A claim's value on `state` at the FX rate `fx`.
    fn claim_value(claim: &Claim, state: &State, fx: f64) -> f64 {
        let home = evaluate(&claim.home, state.x, 0.0);
        if claim.foreign.is_empty() {
            return home;
        }
        home + fx * evaluate(&claim.foreign, state.xf, 0.0)
    }

    /// The collateral's value on `state`, in the note's currency.
    fn collateral_price(&self, collateral: &Affine, state: &State, fx: f64) -> f64 {
        if self.xccy.is_none() {
            return evaluate(collateral, state.x, state.y);
        }
        fx * evaluate(collateral, state.xf, state.y)
    }

    /// The issuer's survival from `t` to `u` given the path's `y`, with the
    /// rate covariance folded in: `exp(−∫_t^uψ + ½Var(∫y) + Cov(∫x,∫y) −
    /// Λ_J(t,u))` and the factor `e^{−B_b(t,u)·y}`, as `(Q, B_y)`.
    fn survival_factor(&self, t_date: Date, u: Date) -> Result<(f64, f64), PricingError> {
        let (t, s) = (self.t(t_date)?, self.t(u)?);
        let (v_iy, c_ix_iy) = integral_covariances(&self.hw, self.b, self.eta, self.rho, t, s);
        let q = (-(self.psi_on(u)? - self.psi_on(t_date)?) + 0.5 * v_iy + c_ix_iy
            - self.lambda_j(t, s))
        .exp();
        Ok((q, self.bb(t, s)))
    }

    /// [`survival_factor`](Self::survival_factor) for a collateral in the
    /// other currency, valued under its own measure: the covariance with its
    /// own rate factor, and the intensity's quanto drift `ρ_yS·η·σ_S`, which
    /// lowers survival by `exp(−ρ_yS·η·σ_S·∫_t^u B_b)`.
    fn foreign_survival_factor(&self, t_date: Date, u: Date) -> Result<(f64, f64), PricingError> {
        let x = self.xccy.as_ref().expect("a cross-currency note");
        let (t, s) = (self.t(t_date)?, self.t(u)?);
        let (c, _) = cross_covariance(self, x, t, s);
        let d = s - t;
        let quanto = x.dynamics.fx_credit * self.eta * x.sigma * (d - phi1(self.b, d)) / self.b;
        let q = (-(self.psi_on(u)? - self.psi_on(t_date)?) + 0.5 * c[3][3] + c[5][3]
            - self.lambda_j(t, s)
            - quanto)
            .exp();
        Ok((q, self.bb(t, s)))
    }

    /// The collateral's risky price at `t_date` on the path's `(x, y)`: its
    /// flows survival-weighted, plus recovery of face over the 91-day grid
    /// [`risky_value`](crate::instruments::bonds::risky_value) uses, each
    /// interval's default discounted at its midpoint.
    fn collateral(&self, t_date: Date) -> Result<(Affine, Affine), PricingError> {
        let at = if self.xccy.is_some() {
            self.foreign_zero_base(t_date)?
        } else {
            self.zero_base(t_date)?
        };
        let zero = |u: Date| {
            if self.xccy.is_some() {
                self.foreign_zero_bond_from(&at, u)
            } else {
                self.zero_bond_from(&at, u)
            }
        };
        let survive = |u: Date| {
            if self.xccy.is_some() {
                self.foreign_survival_factor(t_date, u)
            } else {
                self.survival_factor(t_date, u)
            }
        };
        let mut coupons = Affine::new();
        for (u, c) in self.terms.bond_flows.iter().filter(|(u, _)| *u > t_date) {
            let (a, bx) = zero(*u)?;
            let (q, by) = survive(*u)?;
            coupons.push((*c, a * q, bx, by));
        }
        let mut recovery = Affine::new();
        let grid_days = crate::instruments::bonds::RECOVERY_GRID_DAYS;
        let mut prev = t_date;
        let mut q_prev = (1.0, 0.0);
        while prev < self.maturity {
            let next = (prev + jiff::Span::new().days(grid_days)).min(self.maturity);
            let mid = prev + jiff::Span::new().days((next - prev).get_days() / 2);
            let q_next = survive(next)?;
            let (a, bx) = zero(mid)?;
            let rf = self.recovery * self.face;
            recovery.push((rf, a * q_prev.0, bx, q_prev.1));
            recovery.push((-rf, a * q_next.0, bx, q_next.1));
            prev = next;
            q_prev = q_next;
        }
        Ok((coupons, recovery))
    }
}

fn evaluate(terms: &Affine, x: f64, y: f64) -> f64 {
    terms
        .iter()
        .map(|(c, a, bx, by)| c * a * (-bx * x - by * y).exp())
        .sum()
}

/// A path's state: the factors, their integrals, and its time.
#[derive(Clone, Copy)]
struct State {
    t: f64,
    x: f64,
    y: f64,
    ix: f64,
    iy: f64,
    /// A cross-currency note's collateral-currency factor, its integral and
    /// the FX innovation `σ_S·W`; zero otherwise.
    xf: f64,
    ixf: f64,
    w: f64,
}

/// One step's exact law: the Cholesky factor of its innovation covariance and
/// the carries of the state it starts from.
#[derive(Clone, Copy)]
struct StepLaw {
    l: [[f64; 4]; 4],
    ea: f64,
    eb: f64,
    pa: f64,
    pb: f64,
    /// A cross-currency note's seven-factor law, in place of `l`.
    cross: Option<CrossStep>,
}

/// One step of a cross-currency note: the Cholesky factor of the innovation
/// covariance of `(x, y, ∫x, ∫y, x_f, ∫x_f, σ_S·W)`, the collateral factor's
/// carries, and the quanto drift's means.
#[derive(Clone, Copy)]
struct CrossStep {
    l: [[f64; 7]; 7],
    ea: f64,
    pa: f64,
    mean_x: f64,
    mean_ix: f64,
}

impl StepLaw {
    fn between(model: &Model<'_, '_>, s: f64, t: f64) -> Self {
        let (a, d) = (model.hw.mean_reversion, t - s);
        let cross = model.xccy.as_ref().map(|x| {
            let (c, (mean_x, mean_ix)) = cross_covariance(model, x, s, t);
            let af = x.hw.mean_reversion;
            CrossStep {
                l: cholesky(&c),
                ea: (-af * d).exp(),
                pa: phi1(af, d),
                mean_x,
                mean_ix,
            }
        });
        StepLaw {
            l: cholesky(&step_covariance(
                &model.hw, model.b, model.eta, model.rho, s, t,
            )),
            ea: (-a * d).exp(),
            eb: (-model.b * d).exp(),
            pa: phi1(a, d),
            pb: phi1(model.b, d),
            cross,
        }
    }
}

impl State {
    const ORIGIN: State = State {
        t: 0.0,
        x: 0.0,
        y: 0.0,
        ix: 0.0,
        iy: 0.0,
        xf: 0.0,
        ixf: 0.0,
        w: 0.0,
    };

    /// This state carried to `to` under `law`, four normals drawn.
    fn advance(self, to: f64, law: &StepLaw, rng: &mut Stream) -> State {
        if let Some(c) = &law.cross {
            let z: [f64; 7] = std::array::from_fn(|_| rng.normal());
            let e = |i: usize| (0..=i).map(|k| c.l[i][k] * z[k]).sum::<f64>();
            return State {
                t: to,
                x: law.ea * self.x + e(0),
                y: law.eb * self.y + e(1),
                ix: self.ix + law.pa * self.x + e(2),
                iy: self.iy + law.pb * self.y + e(3),
                xf: c.ea * self.xf + c.mean_x + e(4),
                ixf: self.ixf + c.pa * self.xf + c.mean_ix + e(5),
                w: self.w + e(6),
            };
        }
        let z = [rng.normal(), rng.normal(), rng.normal(), rng.normal()];
        let l = &law.l;
        let e = |i: usize| (0..=i).map(|k| l[i][k] * z[k]).sum::<f64>();
        State {
            t: to,
            x: law.ea * self.x + e(0),
            y: law.eb * self.y + e(1),
            ix: self.ix + law.pa * self.x + e(2),
            iy: self.iy + law.pb * self.y + e(3),
            ..self
        }
    }

    /// This state carried to `to`, its law computed for the step; no draw for
    /// a step of no length.
    fn step(self, model: &Model<'_, '_>, to: f64, rng: &mut Stream) -> State {
        if to <= self.t {
            return self;
        }
        self.advance(to, &StepLaw::between(model, self.t, to), rng)
    }

    /// This diffusive state with the crisis jumps `(θ, J)` before it added —
    /// at `θ` itself too when `inclusive`. The intensity factor is linear, so
    /// a jump `J` at `θ` lifts `y` by `J·e^{−b(t−θ)}` and `∫y` by
    /// `J·B_b(θ, t)` whatever the path did since.
    fn jumped(self, b: f64, jumps: &[(f64, f64)], inclusive: bool) -> State {
        let mut s = self;
        for &(theta, jump) in jumps {
            if theta < self.t || (inclusive && theta == self.t) {
                let d = self.t - theta;
                s.y += jump * (-b * d).exp();
                s.iy += jump * phi1(b, d);
            }
        }
        s
    }
}

/// What one path contributes.
struct PathOutcome {
    legs: GapLegs,
    /// Per default-date row: `(discounted weight, gap)` samples.
    defaults: Vec<(usize, f64, f64)>,
}

/// A monitoring date and the sale its breach would lead to, with every bond
/// and drift read on them.
struct Monitor {
    date: Date,
    t: f64,
    point: usize,
    claim: Claim,
    collateral: Affine,
    psi: f64,
    phi: f64,
    fx_drift: f64,
    sale_point: usize,
    sale_claim: Claim,
    sale_collateral: Affine,
    sale_phi: f64,
    sale_fx_drift: f64,
}

/// The order a path's events are taken in: by time, and at one time a
/// default date (kind 0) first, then a crisis (1), then a monitoring date (2).
fn event_order(a: &(f64, u8, usize), b: &(f64, u8, usize)) -> std::cmp::Ordering {
    a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))
}

/// The simulation's prepared dates and the bonds read on them. The grid —
/// every date a path is read on but a crisis — depends on the note alone.
struct Prepared {
    /// The default dates (kind 0) and monitoring dates (kind 2) as events,
    /// in [`event_order`].
    fixed_events: Vec<(f64, u8, usize)>,
    default_dates: Vec<Date>,
    default_times: Vec<f64>,
    default_claims: Vec<Claim>,
    /// The FX rate's log less its state part at each default date.
    fx_drift: Vec<f64>,
    default_points: Vec<usize>,
    monitors: Vec<Monitor>,
    grid: Vec<f64>,
    horizon: f64,
    level: f64,
    lag_days: i64,
    phi: Vec<f64>,
    psi: Vec<f64>,
    /// The recovery a default pays, as `(recovery, weight)` nodes: the market
    /// recovery alone, or its beta distribution's quadrature.
    recovery_nodes: Vec<(f64, f64)>,
}

/// A path's draws read on the grid: the diffusive states, and its crises —
/// each with the state at it and, under a trigger, at its sale.
struct Trajectory {
    states: Vec<State>,
    crises: Vec<CrisisDraw>,
}

struct CrisisDraw {
    theta: f64,
    date: Date,
    jump_uniform: f64,
    at: State,
    sale: Option<(Date, State)>,
}

/// A point a path is read on off the grid: crisis `k`, or its sale.
enum Off {
    Crisis(usize),
    Sale(usize),
}

/// The salt that keeps a path's crisis uniforms off its normals' stream, so
/// the normals never move with the crisis rate.
const CRISIS_SALT: u64 = 0xC0FF_EE15_C815_15C5;

impl Model<'_, '_> {
    fn prepare(&self, note: &RepackNote) -> Result<Prepared, PricingError> {
        let default_dates = self.terms.default_dates();
        let mut default_times = Vec::new();
        let mut default_claims = Vec::new();
        let mut fx_drift = Vec::new();
        let (mut phi, mut psi) = (Vec::new(), Vec::new());
        for date in &default_dates {
            default_times.push(self.t(*date)?);
            default_claims.push(self.claim(*date)?);
            fx_drift.push(self.fx_drift(*date)?);
            phi.push(self.int_phi(*date)?);
            psi.push(self.int_psi(*date)?);
        }
        let horizon = default_times.last().copied().unwrap_or(0.0);
        let bond = |date: Date| -> Result<Affine, PricingError> {
            let (mut coupons, recovery) = self.collateral(date)?;
            coupons.extend(recovery);
            Ok(coupons)
        };
        let (mut monitors, mut level, mut lag_days) = (Vec::new(), 0.0, 0);
        if let Some(trigger) = &note.trigger {
            // In the notes' currency, at the contract rate.
            level = trigger.level
                * note.notional
                * note.cross_currency.as_ref().map_or(1.0, |c| c.fx_rate);
            lag_days = i64::from(trigger.liquidation_lag_days);
            for date in trigger
                .monitoring
                .iter()
                .filter(|d| **d > self.as_of && **d < self.maturity)
            {
                let t = self.t(*date)?;
                // A monitoring date after the last default date ends no note.
                if t >= horizon {
                    continue;
                }
                let sale = (*date + jiff::Span::new().days(lag_days)).min(self.maturity);
                monitors.push(Monitor {
                    date: *date,
                    t,
                    point: 0,
                    claim: self.claim(*date)?,
                    collateral: bond(*date)?,
                    psi: self.int_psi(*date)?,
                    phi: self.int_phi(*date)?,
                    fx_drift: self.fx_drift(*date)?,
                    sale_point: 0,
                    sale_claim: self.claim(sale)?,
                    sale_collateral: bond(sale)?,
                    sale_phi: self.int_phi(sale)?,
                    sale_fx_drift: self.fx_drift(sale)?,
                });
            }
        }
        let mut grid: Vec<f64> = default_times.clone();
        for m in &monitors {
            grid.push(m.t);
        }
        let sale_times = monitors
            .iter()
            .map(|m| self.t((m.date + jiff::Span::new().days(lag_days)).min(self.maturity)))
            .collect::<Result<Vec<_>, _>>()?;
        grid.extend(&sale_times);
        grid.sort_by(f64::total_cmp);
        grid.dedup();
        let point = |t: f64| grid.partition_point(|g| *g < t);
        let default_points = default_times.iter().map(|t| point(*t)).collect();
        for (m, sale_t) in monitors.iter_mut().zip(&sale_times) {
            m.point = point(m.t);
            m.sale_point = point(*sale_t);
        }
        // The default and monitoring dates in event order, once: every path
        // merges its own crises into this.
        let mut fixed_events: Vec<(f64, u8, usize)> = default_times
            .iter()
            .enumerate()
            .map(|(i, t)| (*t, 0, i))
            .chain(monitors.iter().enumerate().map(|(j, m)| (m.t, 2, j)))
            .collect();
        fixed_events.sort_by(event_order);
        Ok(Prepared {
            fixed_events,
            default_dates,
            default_times,
            default_claims,
            fx_drift,
            default_points,
            monitors,
            grid,
            horizon,
            level,
            lag_days,
            recovery_nodes: vec![(self.recovery, 1.0)],
            phi,
            psi,
        })
    }

    /// The laws of the grid's steps under this model's dynamics.
    fn laws(&self, prep: &Prepared) -> Vec<StepLaw> {
        let mut from = 0.0;
        prep.grid
            .iter()
            .map(|&t| {
                let law = StepLaw::between(self, from, t);
                from = t;
                law
            })
            .collect()
    }

    /// A path's draws: its crises from their own stream, then the factors
    /// stepped exactly through the grid and the crisis dates in time order.
    /// They depend on the dynamics `(a, σ, b, η, ρ, κ)` and the seed alone.
    fn trajectory(
        &self,
        prep: &Prepared,
        laws: &[StepLaw],
        settings: &SimulationSettings,
        crisis_rng: &mut Stream,
        rng: &mut Stream,
    ) -> Result<Trajectory, PricingError> {
        let rate = self.crisis.rate;
        // Both uniforms drawn whatever the rate and the mean, so a bump of
        // either leaves every other draw where it was.
        let mut crises: Vec<(f64, f64)> = Vec::new();
        let mut from = 0.0;
        loop {
            let (u, jump_uniform) = (crisis_rng.uniform(), crisis_rng.uniform());
            let theta = if rate > 0.0 {
                from - u.ln() / rate
            } else {
                f64::INFINITY
            };
            if theta >= prep.horizon {
                break;
            }
            crises.push((theta, jump_uniform));
            if !settings.repeat_crises {
                break;
            }
            from = theta;
        }
        // The points off the grid: each crisis, and its sale under a trigger.
        let mut off: Vec<(f64, Off)> = Vec::new();
        let mut draws: Vec<CrisisDraw> = Vec::with_capacity(crises.len());
        for (k, &(theta, jump_uniform)) in crises.iter().enumerate() {
            let date = self.date_at(theta);
            off.push((theta, Off::Crisis(k)));
            let sale = if prep.level > 0.0 {
                let sale_date = (date + jiff::Span::new().days(prep.lag_days)).min(self.maturity);
                off.push((self.t(sale_date)?.max(theta), Off::Sale(k)));
                Some((sale_date, State::ORIGIN))
            } else {
                None
            };
            draws.push(CrisisDraw {
                theta,
                date,
                jump_uniform,
                at: State::ORIGIN,
                sale,
            });
        }
        off.sort_by(|a, b| a.0.total_cmp(&b.0));

        let mut states = Vec::with_capacity(prep.grid.len());
        let mut state = State::ORIGIN;
        // Whether the chain stands on the grid point before the next, so the
        // next step's law is the stored one.
        let mut on_grid = true;
        let mut off = off.into_iter().peekable();
        for (i, &t) in prep.grid.iter().enumerate() {
            while let Some((at, _)) = off.peek() {
                if *at >= t {
                    break;
                }
                let (at, point) = off.next().expect("peeked");
                state = state.step(self, at, rng);
                on_grid = false;
                match point {
                    Off::Crisis(k) => draws[k].at = state,
                    Off::Sale(k) => {
                        if let Some(sale) = draws[k].sale.as_mut() {
                            sale.1 = state;
                        }
                    }
                }
            }
            state = if on_grid {
                state.advance(t, &laws[i], rng)
            } else {
                state.step(self, t, rng)
            };
            on_grid = true;
            states.push(state);
        }
        for (at, point) in off {
            state = state.step(self, at, rng);
            match point {
                Off::Crisis(k) => draws[k].at = state,
                Off::Sale(k) => {
                    if let Some(sale) = draws[k].sale.as_mut() {
                        sale.1 = state;
                    }
                }
            }
        }
        Ok(Trajectory {
            states,
            crises: draws,
        })
    }

    /// The gap of the claim at `date` on the state: `(claim − N_f − R·N)⁺`,
    /// over the recovery's nodes.
    fn default_gap(&self, claim: &Claim, state: &State, fx: f64, nodes: &[(f64, f64)]) -> f64 {
        let value = Self::claim_value(claim, state, fx);
        nodes
            .iter()
            .map(|&(r, w)| w * (value - self.terms.floating_notional - r * self.face * fx).max(0.0))
            .sum()
    }

    /// The recovery's nodes under `volatility`: the market recovery alone at
    /// zero; otherwise a beta with its mean and that standard deviation,
    /// integrated by Gauss–Legendre over eight deviations either side of the
    /// mean inside `[0, 1]`, the weights normalised.
    ///
    /// # Errors
    /// [`PricingError::MalformedDeclaration`] for a volatility whose beta
    /// would pile its mass at 0 or 1: either shape parameter below one.
    fn recovery_nodes(&self, volatility: f64) -> Result<Vec<(f64, f64)>, PricingError> {
        let mean = self.recovery;
        if volatility == 0.0 {
            return Ok(vec![(mean, 1.0)]);
        }
        let nu = mean * (1.0 - mean) / (volatility * volatility) - 1.0;
        let (alpha, beta) = (mean * nu, (1.0 - mean) * nu);
        if !(alpha >= 1.0 && beta >= 1.0) {
            return Err(PricingError::MalformedDeclaration {
                product: "SimulationSettings",
                detail: format!(
                    "a recovery volatility of {volatility} is too wide for a beta about {mean}: \
                     it piles at 0 or 1"
                ),
            });
        }
        let (lo, hi) = (
            (mean - 8.0 * volatility).max(0.0),
            (mean + 8.0 * volatility).min(1.0),
        );
        let half = 0.5 * (hi - lo);
        let points: Vec<(f64, f64, f64)> = crate::models::credit::gauss_legendre(96)
            .into_iter()
            .map(|(x, w)| {
                let r = lo + half * (x + 1.0);
                (r, w, (alpha - 1.0) * r.ln() + (beta - 1.0) * (1.0 - r).ln())
            })
            .collect();
        // Relative to the peak, so a narrow beta's densities do not underflow.
        let peak = points.iter().map(|p| p.2).fold(f64::NEG_INFINITY, f64::max);
        let mut nodes: Vec<(f64, f64)> = points
            .into_iter()
            .map(|(r, w, log_density)| (r, w * (log_density - peak).exp()))
            .collect();
        let total: f64 = nodes.iter().map(|n| n.1).sum();
        for node in &mut nodes {
            node.1 /= total;
        }
        Ok(nodes)
    }

    /// The survival weight at time `t` on `iy`, given `∫₀ᵗψ`, with later
    /// crises after the first in expectation.
    fn survival_weight(
        &self,
        iy: f64,
        psi: f64,
        t: f64,
        after: Option<f64>,
        multiplier: f64,
    ) -> f64 {
        let later = match after {
            Some(theta) => (-self.lambda_j(theta, t)).exp(),
            None => 1.0,
        };
        multiplier * (-psi - iy).exp() * later
    }

    /// The gap at a sale — `(claim − N_f − B)⁺` — and its discount factor.
    fn sale_gap(
        &self,
        claim: &Claim,
        collateral: &Affine,
        (phi, fx_drift): (f64, f64),
        at: &State,
    ) -> (f64, f64) {
        let fx = self.fx(fx_drift, at);
        let owed = Self::claim_value(claim, at, fx) - self.terms.floating_notional;
        let price = self.collateral_price(collateral, at, fx);
        ((owed - price).max(0.0), (-phi - at.ix).exp())
    }

    /// One path's outcome under this model's market, read off `trajectory`.
    #[allow(clippy::too_many_lines)]
    fn evaluate(
        &self,
        prep: &Prepared,
        settings: &SimulationSettings,
        trajectory: &Trajectory,
        mut observe_survival: impl FnMut(usize, f64),
    ) -> Result<PathOutcome, PricingError> {
        let CrisisParameters {
            jump_mean,
            default_probability: p,
            ..
        } = self.crisis;
        let jumps: Vec<(f64, f64)> = trajectory
            .crises
            .iter()
            .map(|c| (c.theta, -jump_mean * c.jump_uniform.ln()))
            .collect();
        // Events in time order; at one time a default date first, then a
        // crisis, then a monitoring date. The fixed dates come sorted; the
        // path's crises are sorted and merged in. No two events share a
        // (time, kind) across the two lists, so the merge is the one order a
        // stable sort of all of them gives.
        let mut crises: Vec<(f64, u8, usize)> = trajectory
            .crises
            .iter()
            .enumerate()
            .map(|(k, c)| (c.theta, 1, k))
            .collect();
        crises.sort_by(event_order);
        let mut events: Vec<(f64, u8, usize)> =
            Vec::with_capacity(prep.fixed_events.len() + crises.len());
        let (mut fixed, mut drawn) = (
            prep.fixed_events.iter().peekable(),
            crises.iter().peekable(),
        );
        loop {
            let next = match (fixed.peek(), drawn.peek()) {
                (Some(f), Some(c)) if event_order(f, c).is_le() => fixed.next(),
                (_, Some(_)) => drawn.next(),
                (Some(_), None) => fixed.next(),
                (None, None) => break,
            };
            events.extend(next.copied());
        }

        let mut legs = GapLegs::default();
        let mut defaults = Vec::new();
        let mut s_prev = 1.0;
        let mut multiplier = 1.0;
        let mut first_crisis: Option<f64> = None;
        let after = |first: Option<f64>| if settings.repeat_crises { None } else { first };
        let row_of = |t: f64| prep.default_times.partition_point(|d| *d <= t);
        let b = self.b;
        for (t, kind, index) in events {
            match kind {
                0 => {
                    let state =
                        trajectory.states[prep.default_points[index]].jumped(b, &jumps, false);
                    let s_i = self.survival_weight(
                        state.iy,
                        prep.psi[index],
                        t,
                        after(first_crisis),
                        multiplier,
                    );
                    let d_i = (-prep.phi[index] - state.ix).exp();
                    let mass = s_prev - s_i;
                    let fx = self.fx(prep.fx_drift[index], &state);
                    let gap = self.default_gap(
                        &prep.default_claims[index],
                        &state,
                        fx,
                        &prep.recovery_nodes,
                    );
                    legs.diffusive_default += d_i * mass * gap;
                    defaults.push((index, d_i * mass, gap));
                    observe_survival(index, d_i * s_i);
                    s_prev = s_i;
                }
                1 => {
                    // The crisis: a share p defaults now, the rest jumps.
                    let crisis = &trajectory.crises[index];
                    let row = row_of(t);
                    let state = crisis.at.jumped(b, &jumps, false);
                    let psi = self.psi_on(crisis.date)?;
                    let s_minus =
                        self.survival_weight(state.iy, psi, t, after(first_crisis), multiplier);
                    let d = (-self.phi_on(crisis.date)? - state.ix).exp();
                    let crisis_drift = self.fx_drift_on(crisis.date)?;
                    let gap = self.default_gap(
                        &*self.claim_on(crisis.date)?,
                        &state,
                        self.fx(crisis_drift, &state),
                        &prep.recovery_nodes,
                    );
                    legs.crisis_default += d * p * s_minus * gap;
                    defaults.push((row, d * p * s_minus, gap));
                    s_prev -= p * s_minus;
                    multiplier *= 1.0 - p;
                    if first_crisis.is_none() {
                        first_crisis = Some(t);
                    }
                    // The trigger, tested at once on the jumped state.
                    if prep.level > 0.0 {
                        let jumped = crisis.at.jumped(b, &jumps, true);
                        let held = self.collateral_on(crisis.date)?;
                        let (coupons, recovery) = (&held.0, &held.1);
                        let fx = self.fx(crisis_drift, &jumped);
                        let price = self.collateral_price(coupons, &jumped, fx)
                            + self.collateral_price(recovery, &jumped, fx);
                        if price < prep.level {
                            let s_now = self.survival_weight(
                                jumped.iy,
                                psi,
                                t,
                                after(first_crisis),
                                multiplier,
                            );
                            let pending = s_prev - s_now;
                            if pending != 0.0 {
                                legs.diffusive_default += d * pending * gap;
                                defaults.push((row, d * pending, gap));
                            }
                            let (sale_date, sale_state) =
                                crisis.sale.expect("a sale under a trigger");
                            let at = sale_state.jumped(b, &jumps, true);
                            let sold = self.collateral_on(sale_date)?;
                            let mut collateral = sold.0.clone();
                            collateral.extend(sold.1.iter().copied());
                            let (loss, d_sale) = self.sale_gap(
                                &*self.claim_on(sale_date)?,
                                &collateral,
                                (self.phi_on(sale_date)?, self.fx_drift_on(sale_date)?),
                                &at,
                            );
                            legs.trigger_gapped += d_sale * s_now * loss;
                            return Ok(PathOutcome { legs, defaults });
                        }
                    }
                }
                _ => {
                    // A monitoring date.
                    let m = &prep.monitors[index];
                    let state = trajectory.states[m.point].jumped(b, &jumps, false);
                    let fx = self.fx(m.fx_drift, &state);
                    let price = self.collateral_price(&m.collateral, &state, fx);
                    if price < prep.level {
                        let s_now = self.survival_weight(
                            state.iy,
                            m.psi,
                            t,
                            after(first_crisis),
                            multiplier,
                        );
                        let d = (-m.phi - state.ix).exp();
                        let pending = s_prev - s_now;
                        if pending != 0.0 {
                            let gap = self.default_gap(&m.claim, &state, fx, &prep.recovery_nodes);
                            legs.diffusive_default += d * pending * gap;
                            defaults.push((row_of(t), d * pending, gap));
                        }
                        let at = trajectory.states[m.sale_point].jumped(b, &jumps, false);
                        let (loss, d_sale) = self.sale_gap(
                            &m.sale_claim,
                            &m.sale_collateral,
                            (m.sale_phi, m.sale_fx_drift),
                            &at,
                        );
                        legs.trigger_slow += d_sale * s_now * loss;
                        return Ok(PathOutcome { legs, defaults });
                    }
                }
            }
        }
        Ok(PathOutcome { legs, defaults })
    }

    /// The dynamics a trajectory depends on, as bits: two models with the
    /// same key draw the same paths from one seed.
    fn dynamics_key(&self) -> Vec<u64> {
        let mut key = vec![
            self.hw.mean_reversion,
            self.b,
            self.eta,
            self.rho,
            self.crisis.rate,
        ];
        let sigma_terms = |key: &mut Vec<f64>, hw: &HullWhiteParameters<f64>| match &hw.sigma {
            crate::market::context::SigmaTerm::Flat(s) => key.push(*s),
            crate::market::context::SigmaTerm::Pieces { ends, values } => {
                key.extend(ends);
                key.extend(values);
            }
        };
        sigma_terms(&mut key, &self.hw);
        if let Some(x) = &self.xccy {
            let d = &x.dynamics;
            key.extend([
                x.hw.mean_reversion,
                x.sigma,
                d.fx_domestic_rate,
                d.fx_foreign_rate,
                d.fx_credit,
                d.domestic_foreign_rate,
                d.foreign_rate_credit,
            ]);
            sigma_terms(&mut key, &x.hw);
        }
        key.into_iter().map(f64::to_bits).collect()
    }

    /// Everything a run reads from the market, as bits: an input that moves
    /// none of it is not read.
    fn fingerprint(&self, prep: &Prepared) -> Vec<u64> {
        let mut out = vec![
            self.crisis.jump_mean,
            self.crisis.default_probability,
            self.recovery,
            self.terms.strike,
        ];
        out.extend(&prep.phi);
        out.extend(&prep.psi);
        let flows = |a: &Affine| {
            a.iter()
                .flat_map(|(c, a, _, _)| [*c, *a])
                .collect::<Vec<_>>()
        };
        for claim in &prep.default_claims {
            out.extend(flows(&claim.home));
            out.extend(flows(&claim.foreign));
        }
        out.extend(&prep.fx_drift);
        for m in &prep.monitors {
            out.extend([m.psi, m.phi, m.sale_phi, m.fx_drift, m.sale_fx_drift]);
            out.extend(flows(&m.claim.home));
            out.extend(flows(&m.claim.foreign));
            out.extend(flows(&m.collateral));
            out.extend(flows(&m.sale_claim.home));
            out.extend(flows(&m.sale_claim.foreign));
            out.extend(flows(&m.sale_collateral));
        }
        let mut bits: Vec<u64> = out.into_iter().map(f64::to_bits).collect();
        bits.extend(self.dynamics_key());
        bits
    }
}

/// What one path hands a scenario's tally: the whole outcome where the tally
/// keeps the profile, its total alone where it keeps only the charge.
enum PathShare {
    Whole(PathOutcome),
    Total(f64),
}

/// One scenario's running sums over the paths.
struct Tally {
    sum: f64,
    legs: GapLegs,
    values: Vec<f64>,
    weights: Vec<f64>,
    weighted_gap: Vec<f64>,
    samples: Vec<Vec<(f64, f64)>>,
}

impl Tally {
    fn new(rows: usize, full: bool) -> Self {
        Tally {
            sum: 0.0,
            legs: GapLegs::default(),
            values: Vec::new(),
            weights: vec![0.0; rows],
            weighted_gap: vec![0.0; rows],
            samples: vec![Vec::new(); if full { rows } else { 0 }],
        }
    }

    fn add(&mut self, share: PathShare) {
        match share {
            PathShare::Total(total) => self.sum += total,
            PathShare::Whole(outcome) => {
                let total = outcome.legs.total();
                self.sum += total;
                self.values.push(total);
                self.legs.add(&outcome.legs, 1.0);
                for (i, w, g) in outcome.defaults {
                    self.weights[i] += w;
                    self.weighted_gap[i] += w * g;
                    self.samples[i].push((w, g));
                }
            }
        }
    }

    fn finish(mut self, prep: &Prepared, settings: &SimulationSettings) -> SimulatedGap {
        #[allow(clippy::cast_precision_loss)]
        let n = settings.paths as f64;
        let mut legs = GapLegs::default();
        legs.add(&self.legs, 1.0 / n);
        let units: Vec<f64> = if settings.antithetic {
            self.values
                .chunks(2)
                .map(|pair| f64::midpoint(pair[0], pair[1]))
                .collect()
        } else {
            self.values.clone()
        };
        #[allow(clippy::cast_precision_loss)]
        let m = units.len() as f64;
        let mean = units.iter().sum::<f64>() / m;
        let var = units.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / (m - 1.0).max(1.0);
        let profile = (0..prep.default_dates.len())
            .map(|i| GapProfileRow {
                date: prep.default_dates[i],
                default_weight: self.weights[i] / n,
                expected_gap: if self.weights[i] > 0.0 {
                    self.weighted_gap[i] / self.weights[i]
                } else {
                    0.0
                },
                pfe: weighted_quantile(&mut self.samples[i], settings.pfe_quantile),
            })
            .collect();
        SimulatedGap {
            charge: self.sum / n,
            standard_error: (var / m).sqrt(),
            legs,
            profile,
            paths: settings.paths,
        }
    }
}

/// Runs every scenario on the same paths. Scenarios that share their
/// dynamics share each path's trajectory: it is stepped once per path per
/// dynamics, and read under each scenario's market. Returns the tallies and,
/// per scenario, whether its trajectory was its own rather than the first
/// scenario's.
fn run_scenarios(
    scenarios: &[(&Model<'_, '_>, &Prepared)],
    settings: &SimulationSettings,
    full: bool,
) -> Result<(Vec<Tally>, Vec<bool>), PricingError> {
    settings.check()?;
    let mut groups: Vec<(Vec<u64>, Vec<usize>)> = Vec::new();
    for (s, (model, _)) in scenarios.iter().enumerate() {
        let key = model.dynamics_key();
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, members)) => members.push(s),
            None => groups.push((key, vec![s])),
        }
    }
    let mut own = vec![false; scenarios.len()];
    for (_, members) in groups.iter().skip(1) {
        for &s in members {
            own[s] = true;
        }
    }
    let laws: Vec<Vec<StepLaw>> = groups
        .iter()
        .map(|(_, members)| {
            let (model, prep) = scenarios[members[0]];
            model.laws(prep)
        })
        .collect();
    let mut tallies: Vec<Tally> = scenarios
        .iter()
        .map(|(_, prep)| Tally::new(prep.default_dates.len(), full))
        .collect();
    // The shares of paths `from..to`, in the order the tallies take them: by
    // path, then by dynamics group, then by scenario within it.
    let shares = |from: usize, to: usize| -> Result<Vec<(usize, PathShare)>, PricingError> {
        let mut out = Vec::with_capacity((to - from) * scenarios.len());
        for k in from..to {
            let (stream, mirrored) = if settings.antithetic {
                (k / 2, k % 2 == 1)
            } else {
                (k, false)
            };
            for ((_, members), laws) in groups.iter().zip(&laws) {
                let (model, prep) = scenarios[members[0]];
                let mut rng = Stream::new(settings.seed, stream as u64, mirrored);
                let mut crisis_rng =
                    Stream::new(settings.seed ^ CRISIS_SALT, stream as u64, mirrored);
                let trajectory =
                    model.trajectory(prep, laws, settings, &mut crisis_rng, &mut rng)?;
                for &s in members {
                    let (model, prep) = scenarios[s];
                    let outcome = model.evaluate(prep, settings, &trajectory, |_, _| {})?;
                    out.push((
                        s,
                        if full {
                            PathShare::Whole(outcome)
                        } else {
                            PathShare::Total(outcome.legs.total())
                        },
                    ));
                }
            }
        }
        Ok(out)
    };
    // Each path is its own stream, so the paths are valued in blocks on as
    // many threads as the machine and the path count admit, and folded into
    // the tallies in path order whatever the thread count: the sums are the
    // serial run's, bit for bit. An error is the earliest path's.
    let workers = workers_for(settings.paths);
    let per_worker = settings.paths.div_ceil(workers);
    let blocks: Vec<Result<Vec<(usize, PathShare)>, PricingError>> = if workers == 1 {
        vec![shares(0, settings.paths)]
    } else {
        std::thread::scope(|scope| {
            let shares = &shares;
            let handles: Vec<_> = (0..workers)
                .map(|w| {
                    let from = (w * per_worker).min(settings.paths);
                    let to = ((w + 1) * per_worker).min(settings.paths);
                    scope.spawn(move || shares(from, to))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .collect()
        })
    };
    for block in blocks {
        for (s, share) in block? {
            tallies[s].add(share);
        }
    }
    Ok((tallies, own))
}

/// The fewest paths worth a thread of their own: below this a block's work
/// is no longer large against the cost of starting the thread that runs it.
const PATHS_PER_WORKER: usize = 256;

/// How many threads value `paths` paths: what the machine offers, and no more
/// than one per [`PATHS_PER_WORKER`] paths, so a small run stays on the
/// calling thread.
fn workers_for(paths: usize) -> usize {
    let offered = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    offered.min(paths / PATHS_PER_WORKER).max(1)
}

/// The weighted `q`-quantile of `(weight, value)` samples.
fn weighted_quantile(samples: &mut [(f64, f64)], q: f64) -> f64 {
    let total: f64 = samples.iter().map(|(w, _)| w.max(0.0)).sum();
    if total <= 0.0 {
        return 0.0;
    }
    samples.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut running = 0.0;
    for (w, v) in samples.iter() {
        running += w.max(0.0);
        if running >= q * total {
            return *v;
        }
    }
    samples.last().map_or(0.0, |s| s.1)
}

impl RepackNote {
    /// The market data a gap simulation reads: the note's own factors, the
    /// issuer's credit intensity, and its crisis parameters.
    ///
    /// # Errors
    /// As [`risk_factors`](crate::market::context::PricingRiskFactors::risk_factors).
    pub fn simulation_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        use crate::market::context::PricingRiskFactors;
        let base = self.risk_factors()?;
        Ok(match &self.cross_currency {
            None => base
                .under_credit_intensity(self.swap.bond.bond.currency)
                .under_credit_crisis(),
            Some(cross) => base
                .under_credit_intensity(cross.float_currency)
                .under_credit_crisis()
                .under_cross_currency(
                    crate::marketdata::fx::CurrencyPair::new(
                        self.swap.bond.bond.currency,
                        cross.float_currency,
                    ),
                    self.swap.bond.bond.currency,
                ),
        })
    }
}

/// The repack gap of `note` by Monte Carlo against `view` — resolved for
/// [`RepackNote::simulation_factors`] — under `settings`, valuation trigger
/// and crises included.
///
/// # Errors
/// [`PricingError::MalformedDeclaration`] for refused settings;
/// [`PricingError::UnsupportedForProduct`] for a view without the Hull-White
/// parameters, the issuer's credit, recovery, intensity or crises; curve
/// errors otherwise.
pub fn simulate_repack_gap(
    note: &RepackNote,
    view: &PricingView<'_, f64>,
    settings: &SimulationSettings,
) -> Result<SimulatedGap, PricingError> {
    settings.check()?;
    let model = Model::of(note, view)?;
    let mut prep = model.prepare(note)?;
    prep.recovery_nodes = model.recovery_nodes(settings.recovery_volatility)?;
    let (mut tallies, _) = run_scenarios(&[(&model, &prep)], settings, true)?;
    Ok(tallies.remove(0).finish(&prep, settings))
}

/// The simulated gap's sensitivity to every lifted market input of `market`,
/// by a central difference of ±1e-6 through the lift, every leg on the same
/// paths. An input the simulation does not read is reported as zero without a
/// run; one pinned at the edge of its admissible range is differenced
/// one-sided.
///
/// Each path is stepped once per distinct dynamics — the Hull-White and
/// intensity parameters and the crisis rate — and read under every bump that
/// shares them: a curve, survival, recovery, jump-mean or crisis-probability
/// bump re-steps nothing.
///
/// # Errors
/// As [`simulate_repack_gap`], and the market's resolution errors.
pub fn simulate_repack_gap_risk(
    note: &RepackNote,
    market: &crate::market::store::MarketContext,
    settings: &SimulationSettings,
) -> Result<Sensitivities, PricingError> {
    Ok(repack_gap_risk_sweep(note, market, settings)?.0)
}

/// Each lifted input with the simulated gap's sensitivity to it.
type Sensitivities = Vec<(crate::market::risk::MarketInputId, f64)>;

/// [`simulate_repack_gap_risk`], with the inputs whose bumps stepped paths of
/// their own.
// One pass from the bumped lifts to the differences: the views, resolutions
// and models borrow one another, so they are built and read in one scope.
#[allow(clippy::too_many_lines)]
pub(crate) fn repack_gap_risk_sweep(
    note: &RepackNote,
    market: &crate::market::store::MarketContext,
    settings: &SimulationSettings,
) -> Result<(Sensitivities, Vec<crate::market::risk::MarketInputId>), PricingError> {
    const H: f64 = 1e-6;
    settings.check()?;
    let factors = note.simulation_factors()?;
    let base_lift = market.lift::<f64>();
    let ids = market.view(&base_lift)?.input_ids();
    // Every bumped lift first, so the views, the resolutions and the models
    // borrowing them are built once and live together.
    let mut lifts = vec![base_lift];
    let mut sides: Vec<(usize, usize)> = Vec::with_capacity(ids.len());
    for i in 0..ids.len() {
        for h in [H, -H] {
            let mut lifted = market.lift::<f64>();
            lifted.parameters_mut()[i] += h;
            lifts.push(lifted);
        }
        sides.push((lifts.len() - 2, lifts.len() - 1));
    }
    let views = lifts
        .iter()
        .map(|l| market.view(l))
        .collect::<Result<Vec<_>, _>>()?;
    // An input pinned at the edge of its admissible range — a crisis
    // probability at zero — refuses one side of the bump.
    let out_of_range = |e: &PricingError| matches!(e, PricingError::MalformedDeclaration { .. });
    let resolved: Vec<Option<PricingView<'_, f64>>> = views
        .iter()
        .map(|v| match v.resolve(&factors) {
            Ok(r) => Ok(Some(r)),
            Err(e) if out_of_range(&e) => Ok(None),
            Err(e) => Err(e),
        })
        .collect::<Result<_, _>>()?;
    if resolved[0].is_none() {
        return Err(PricingError::MalformedDeclaration {
            product: "RepackNote",
            detail: "the unbumped market does not resolve".to_owned(),
        });
    }
    let models: Vec<Option<Model<'_, '_>>> = resolved
        .iter()
        .map(|r| r.as_ref().map(|v| Model::of(note, v)).transpose())
        .collect::<Result<_, _>>()?;
    let preps: Vec<Option<Prepared>> = models
        .iter()
        .map(|m| {
            m.as_ref()
                .map(|m| {
                    let mut prep = m.prepare(note)?;
                    prep.recovery_nodes = m.recovery_nodes(settings.recovery_volatility)?;
                    Ok(prep)
                })
                .transpose()
        })
        .collect::<Result<_, PricingError>>()?;
    let base_print = models[0]
        .as_ref()
        .expect("resolved")
        .fingerprint(preps[0].as_ref().expect("prepared"));
    // The scenarios run: the base, and both sides of every input read.
    let mut run: Vec<usize> = vec![0];
    let mut read = vec![false; ids.len()];
    for (i, &(up, down)) in sides.iter().enumerate() {
        let moved = |s: usize| match (&models[s], &preps[s]) {
            (Some(m), Some(p)) => m.fingerprint(p) != base_print,
            _ => true,
        };
        if moved(up) || moved(down) {
            read[i] = true;
            for s in [up, down] {
                if models[s].is_some() {
                    run.push(s);
                }
            }
        }
    }
    let scenarios: Vec<(&Model<'_, '_>, &Prepared)> = run
        .iter()
        .map(|&s| {
            (
                models[s].as_ref().expect("run"),
                preps[s].as_ref().expect("run"),
            )
        })
        .collect();
    let (tallies, own) = run_scenarios(&scenarios, settings, false)?;
    #[allow(clippy::cast_precision_loss)]
    let n = settings.paths as f64;
    let charge_of = |s: usize| {
        run.iter()
            .position(|r| *r == s)
            .map(|at| tallies[at].sum / n)
    };
    let base = charge_of(0).expect("the base runs");
    let mut out = Vec::with_capacity(ids.len());
    let mut stepped = Vec::new();
    for (i, id) in ids.into_iter().enumerate() {
        if !read[i] {
            out.push((id, 0.0));
            continue;
        }
        let (up, down) = sides[i];
        let sensitivity = match (charge_of(up), charge_of(down)) {
            (Some(u), Some(d)) => (u - d) / (2.0 * H),
            (Some(u), None) => (u - base) / H,
            (None, Some(d)) => (base - d) / H,
            (None, None) => {
                return Err(PricingError::MalformedDeclaration {
                    product: "RepackNote",
                    detail: format!("{id} refuses a bump either way"),
                });
            }
        };
        if [up, down]
            .iter()
            .any(|s| run.iter().position(|r| r == s).is_some_and(|at| own[at]))
        {
            stepped.push(id.clone());
        }
        out.push((id, sensitivity));
    }
    Ok((out, stepped))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use jiff::civil::Date;

    use super::{
        CRISIS_SALT, Model, SimulationSettings, State, Stream, integral_covariances,
        step_covariance,
    };
    use crate::curves::discount::YieldCurve;
    use crate::curves::survival::{PiecewiseSurvival, SurvivalProbability};
    use crate::instruments::repack::RepackNote;
    use crate::market::context::PricingView;
    use crate::{
        AssetSwap, CallableBond, CollateralSpec, Curve, DayCountFraction, FixedRateBond, Frequency,
        MarketContext, Period, PeriodUnit, PiecewiseDiscount, Survival,
    };

    const FACE: f64 = 1_000_000.0;
    const INDEX: &str = "USD-SOFR-TERM-3M";

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }

    fn usd() -> crate::Currency {
        "USD".parse().expect("a currency")
    }

    fn issuer() -> crate::CreditCurveId {
        "ACME/SeniorUnSec/XR14/USD"
            .parse()
            .expect("a credit identity")
    }

    fn valuation() -> Date {
        d(2026, 1, 1)
    }

    fn curve() -> Curve {
        let pillars: Vec<(Date, f64)> = [
            (d(2027, 1, 1), 0.030),
            (d(2031, 1, 1), 0.033),
            (d(2036, 1, 1), 0.036),
        ]
        .into_iter()
        .map(|(date, z)| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
        Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("curve"),
        )
    }

    fn survival() -> Survival {
        let pillars: Vec<(Date, f64)> = (1..=10)
            .map(|i| (d(2026 + i, 1, 1), (-0.03 * f64::from(i)).exp()))
            .collect();
        Survival::Piecewise(
            PiecewiseSurvival::new(valuation(), &pillars, DayCountFraction::Act365Fixed)
                .expect("survival"),
        )
    }

    /// A 5-year 6% bullet repacked par/par a month forward: its quarterly
    /// reset dates are a 5-year CDS's premium dates.
    fn note() -> RepackNote {
        let bond = FixedRateBond::bullet(
            usd(),
            d(2026, 2, 2),
            d(2031, 2, 2),
            0.06,
            Frequency::Annual,
            DayCountFraction::Thirty360,
            FACE,
        )
        .expect("well formed");
        let swap = AssetSwap::new(
            CallableBond::new(bond, Vec::new()),
            d(2026, 2, 2),
            INDEX,
            Period::new(3, PeriodUnit::Month),
            FACE,
            100.0,
            0.0080,
        )
        .expect("well formed");
        RepackNote::new(swap, issuer(), FACE).expect("well formed")
    }

    /// σ steps from 1% to 1.5% at two years, so a grid to five crosses it.
    fn market(rho: f64, crisis: (f64, f64, f64)) -> MarketContext {
        market_at(rho, crisis, 0.4)
    }

    /// At a low recovery the note's gap is not remote.
    fn market_at(rho: f64, crisis: (f64, f64, f64), recovery: f64) -> MarketContext {
        let c = Arc::new(curve());
        MarketContext::new(valuation())
            .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&c))
            .with_projection(INDEX, c)
            .with_credit_curve(issuer(), Arc::new(survival()), Some(recovery))
            .with_hull_white(
                usd(),
                0.03,
                vec![(d(2028, 1, 1), 0.010), (d(2036, 1, 1), 0.015)],
            )
            .with_credit_intensity(&issuer(), usd(), 0.20, 0.010, rho)
            .with_credit_crisis(&issuer(), crisis.0, crisis.1, crisis.2)
    }

    /// Runs `f` on the note's resolved simulation view.
    fn with_view<T>(m: &MarketContext, f: impl FnOnce(&PricingView<'_, f64>) -> T) -> T {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let n = note();
        let resolved = view
            .resolve(&n.simulation_factors().expect("declares"))
            .expect("resolves");
        f(&resolved)
    }

    // --- the generator --------------------------------------------------------------

    #[test]
    fn a_stream_is_its_seed_and_index_alone() {
        let draw = |seed, k| {
            let mut s = Stream::new(seed, k, false);
            (0..8).map(|_| s.normal()).collect::<Vec<_>>()
        };
        // In any order, each stream draws the same numbers.
        let forward: Vec<_> = (0..4).map(|k| draw(7, k)).collect();
        let backward: Vec<_> = (0..4).rev().map(|k| draw(7, k)).collect();
        for k in 0..4 {
            assert_eq!(forward[k], backward[3 - k]);
        }
        assert_ne!(draw(7, 0), draw(7, 1));
        assert_ne!(draw(7, 0), draw(8, 0));
        // The mirrored member negates the normals and reflects the uniforms.
        let (mut a, mut b) = (Stream::new(7, 3, false), Stream::new(7, 3, true));
        for _ in 0..5 {
            assert_eq!(a.normal(), -b.normal());
        }
        let (mut a, mut b) = (Stream::new(7, 3, false), Stream::new(7, 3, true));
        for _ in 0..5 {
            assert!((a.uniform() + b.uniform() - 1.0).abs() < 1e-15);
        }
    }

    #[test]
    fn the_normals_are_standard() {
        let mut s = Stream::new(0x5EED, 0, false);
        let n = 200_000;
        let draws: Vec<f64> = (0..n).map(|_| s.normal()).collect();
        let count = f64::from(n);
        let mean = draws.iter().sum::<f64>() / count;
        let var = draws.iter().map(|z| (z - mean).powi(2)).sum::<f64>() / count;
        let kurt = draws.iter().map(|z| z.powi(4)).sum::<f64>() / count;
        assert!(mean.abs() < 4.0 / count.sqrt(), "mean {mean}");
        assert!(
            (var - 1.0).abs() < 4.0 * (2.0 / count).sqrt(),
            "variance {var}"
        );
        assert!(
            (kurt - 3.0).abs() < 4.0 * (96.0 / count).sqrt(),
            "kurtosis {kurt}"
        );
    }

    /// The pair a survival factor reads is the step covariance's own two
    /// entries, bit for bit, across a volatility step.
    #[test]
    fn the_integral_covariances_are_the_matrix_entries() {
        let m = market(-0.5, (0.0, 0.0, 0.0));
        with_view(&m, |view| {
            let model = Model::of(&note(), view).expect("model");
            for (s, t) in [(0.0, 0.25), (0.5, 1.75), (1.0, 4.0), (2.5, 9.0)] {
                let c = step_covariance(&model.hw, model.b, model.eta, model.rho, s, t);
                let (v_iy, c_ix_iy) =
                    integral_covariances(&model.hw, model.b, model.eta, model.rho, s, t);
                assert_eq!(v_iy.to_bits(), c[3][3].to_bits(), "Var(∫y) over ({s}, {t})");
                assert_eq!(
                    c_ix_iy.to_bits(),
                    c[2][3].to_bits(),
                    "Cov(∫x, ∫y) over ({s}, {t})"
                );
            }
        });
    }

    // --- the crisis intensity -----------------------------------------------------

    /// The closed form of `Λ_J` is the integral it was derived from, across
    /// the reversion — zero included, where the form's own limit applies —
    /// the jump mean, the default share and spans short and long.
    #[test]
    fn the_crisis_compensator_is_its_integral() {
        let m = market(-0.5, (0.0, 0.0, 0.0));
        with_view(&m, |view| {
            let mut model = Model::of(&note(), view).expect("model");
            for b in [0.0, 1e-6, 0.03, 0.4, 2.5] {
                for jump_mean in [0.0, 0.002, 0.05, 1.5] {
                    for default_probability in [0.0, 0.3, 1.0] {
                        model.b = b;
                        model.crisis = crate::market::context::CrisisParameters {
                            rate: 0.7,
                            jump_mean,
                            default_probability,
                        };
                        for (s, t) in [(0.0, 0.01), (0.0, 0.25), (0.4, 3.1), (1.0, 10.0)] {
                            let closed = model.lambda_j(s, t);
                            let integral = model.lambda_j_by_quadrature(s, t);
                            assert!(
                                (closed - integral).abs() <= 1e-12 * (1.0 + integral.abs()),
                                "b {b} m {jump_mean} p {default_probability} over ({s}, {t}): \
                                 closed {closed}, integral {integral}"
                            );
                        }
                    }
                }
            }
            model.crisis.rate = 0.0;
            assert_eq!(model.lambda_j(0.0, 5.0), 0.0);
        });
    }

    // --- the stepping -------------------------------------------------------------

    /// Stepped quarterly to five years across the σ step at two, the sample
    /// moments of `(x, y, ∫x, ∫y)` are the closed form's from today.
    #[test]
    fn the_stepped_moments_are_the_closed_forms() {
        let m = market(-0.5, (0.0, 0.0, 0.0));
        with_view(&m, |view| {
            let model = Model::of(&note(), view).expect("model");
            let horizon = 5.0;
            let want = step_covariance(&model.hw, model.b, model.eta, model.rho, 0.0, horizon);
            let n = 40_000_usize;
            let mut sum = [0.0; 4];
            let mut cross = [[0.0; 4]; 4];
            for k in 0..n {
                let mut rng = Stream::new(11, k as u64, false);
                let mut state = State::ORIGIN;
                for q in 1..=20 {
                    state = state.step(&model, f64::from(q) * 0.25, &mut rng);
                }
                let v = [state.x, state.y, state.ix, state.iy];
                for i in 0..4 {
                    sum[i] += v[i];
                    for j in 0..4 {
                        cross[i][j] += v[i] * v[j];
                    }
                }
            }
            #[allow(clippy::cast_precision_loss)]
            let count = n as f64;
            for i in 0..4 {
                let sd = want[i][i].sqrt();
                assert!(
                    (sum[i] / count).abs() < 4.0 * sd / count.sqrt(),
                    "mean {i}: {}",
                    sum[i] / count
                );
                for j in 0..4 {
                    let got = cross[i][j] / count;
                    // The sampling error of a second moment of normals.
                    let error = ((want[i][i] * want[j][j] + want[i][j].powi(2)) / count).sqrt();
                    assert!(
                        (got - want[i][j]).abs() < 4.0 * error,
                        "({i},{j}): sampled {got:e} vs closed form {:e}",
                        want[i][j]
                    );
                }
            }
        });
    }

    // --- the collateral -------------------------------------------------------------

    #[test]
    fn the_conditional_collateral_price_ties_out() {
        let m = market(0.0, (0.0, 0.0, 0.0));
        with_view(&m, |view| {
            let n = note();
            let model = Model::of(&n, view).expect("model");
            let (coupons, recovery) = model.collateral(view.as_of).expect("collateral");
            let simulated =
                super::evaluate(&coupons, 0.0, 0.0) + super::evaluate(&recovery, 0.0, 0.0);
            let priced: f64 = n.collateral_value(view).expect("collateral value");
            assert!(
                (simulated - priced).abs() <= 1e-8 * priced.abs(),
                "conditional {simulated} vs collateral value {priced}"
            );
        });
    }

    // --- stochastic recovery --------------------------------------------------------

    /// The beta's nodes hold its mean and variance, and a zero volatility is
    /// the market recovery alone.
    #[test]
    fn the_recovery_nodes_are_the_beta_moments() {
        let m = market(0.0, (0.0, 0.0, 0.0));
        with_view(&m, |view| {
            let model = Model::of(&note(), view).expect("model");
            assert_eq!(model.recovery_nodes(0.0).expect("fixed"), vec![(0.4, 1.0)]);
            for sigma in [1e-6, 0.02, 0.1, 0.2] {
                let nodes = model.recovery_nodes(sigma).expect("a beta");
                let mean: f64 = nodes.iter().map(|(r, w)| r * w).sum();
                let var: f64 = nodes.iter().map(|(r, w)| w * (r - mean).powi(2)).sum();
                assert!((mean - 0.4).abs() < 1e-9, "{sigma}: mean {mean}");
                assert!(
                    (var.sqrt() - sigma).abs() < 1e-6 * sigma.max(1.0),
                    "{sigma}: sd {}",
                    var.sqrt()
                );
            }
            assert!(model.recovery_nodes(0.5).is_err());
        });
    }

    /// The default gap is convex in the recovery, so a spread recovery raises
    /// the charge on the same paths, and a vanishing one returns it.
    #[test]
    fn a_stochastic_recovery_raises_the_gap() {
        let m = market_at(0.3, (0.3, 0.02, 0.05), 0.2);
        let charge = |sigma: f64| {
            with_view(&m, |view| {
                super::simulate_repack_gap(
                    &note(),
                    view,
                    &SimulationSettings {
                        paths: 400,
                        recovery_volatility: sigma,
                        ..SimulationSettings::default()
                    },
                )
                .expect("simulates")
                .charge
            })
        };
        let (fixed, spread, tight) = (charge(0.0), charge(0.15), charge(1e-6));
        assert!(spread > fixed, "{spread} vs {fixed}");
        assert!(
            (tight - fixed).abs() <= 1e-6 * fixed.abs().max(1.0),
            "{tight} vs {fixed}"
        );
    }

    // --- default mass and the issuer's CDS ------------------------------------------

    /// Means over paths of a note's default-date survival and default
    /// weights, with their standard errors over antithetic pairs.
    struct PathMeans {
        survival: Vec<f64>,
        survival_error: Vec<f64>,
        default_mass: Vec<f64>,
        /// The standard error of the default mass summed over the dates.
        total_mass_error: f64,
    }

    fn path_means(m: &MarketContext, paths: usize) -> PathMeans {
        with_view(m, |view| {
            let n = note();
            let model = Model::of(&n, view).expect("model");
            let prep = model.prepare(&n).expect("prepared");
            let laws = model.laws(&prep);
            let settings = SimulationSettings {
                paths,
                ..SimulationSettings::default()
            };
            let rows = prep.default_dates.len();
            let (mut s_sum, mut s_sq) = (vec![0.0; rows], vec![0.0; rows]);
            let (mut d_sum, mut d_sq) = (vec![0.0; rows], vec![0.0; rows]);
            let (mut total_sum, mut total_sq) = (0.0, 0.0);
            for pair in 0..paths / 2 {
                let (mut s_pair, mut d_pair) = (vec![0.0; rows], vec![0.0; rows]);
                for mirrored in [false, true] {
                    let mut rng = Stream::new(settings.seed, pair as u64, mirrored);
                    let mut crisis_rng =
                        Stream::new(settings.seed ^ CRISIS_SALT, pair as u64, mirrored);
                    let trajectory = model
                        .trajectory(&prep, &laws, &settings, &mut crisis_rng, &mut rng)
                        .expect("trajectory");
                    let out = model
                        .evaluate(&prep, &settings, &trajectory, |i, weight| {
                            s_pair[i] += 0.5 * weight;
                        })
                        .expect("path");
                    for (i, w, _) in out.defaults {
                        d_pair[i] += 0.5 * w;
                    }
                }
                let total: f64 = d_pair.iter().sum();
                total_sum += total;
                total_sq += total * total;
                for i in 0..rows {
                    s_sum[i] += s_pair[i];
                    s_sq[i] += s_pair[i] * s_pair[i];
                    d_sum[i] += d_pair[i];
                    d_sq[i] += d_pair[i] * d_pair[i];
                }
            }
            #[allow(clippy::cast_precision_loss)]
            let units = (paths / 2) as f64;
            let finish = |sum: &[f64], sq: &[f64]| {
                let mean: Vec<f64> = sum.iter().map(|v| v / units).collect();
                let error = sq
                    .iter()
                    .zip(&mean)
                    .map(|(q, m)| ((q / units - m * m) / (units - 1.0)).max(0.0).sqrt())
                    .collect();
                (mean, error)
            };
            let (survival, survival_error) = finish(&s_sum, &s_sq);
            let (default_mass, _) = finish(&d_sum, &d_sq);
            let total_mean = total_sum / units;
            PathMeans {
                survival,
                survival_error,
                default_mass,
                total_mass_error: ((total_sq / units - total_mean * total_mean) / (units - 1.0))
                    .max(0.0)
                    .sqrt(),
            }
        })
    }

    #[test]
    fn the_risky_discount_factors_reprice_within_sampling_error() {
        let m = market(-0.5, (0.05, 0.02, 0.3));
        let means = path_means(&m, 20_000);
        let (s, s_err) = (&means.survival, &means.survival_error);
        with_view(&m, |view| {
            let credit = view.credit.as_ref().expect("credit");
            for (i, date) in note_dates().iter().enumerate() {
                let want = view.disc.discount(*date).expect("df")
                    * credit.survival_probability(*date).expect("survival");
                assert!(
                    (s[i] - want).abs() <= 3.0 * s_err[i],
                    "{date}: paths {} ± {} vs market {want}",
                    s[i],
                    s_err[i]
                );
            }
        });
    }

    fn note_dates() -> Vec<Date> {
        let m = market(0.0, (0.0, 0.0, 0.0));
        with_view(&m, |view| {
            let n = note();
            Model::of(&n, view).expect("model").terms.default_dates()
        })
    }

    /// The issuer's 5-year CDS on the note's quarterly dates, off the paths with
    /// crises: the premium leg reprices within sampling error, and the par
    /// spread's residual against the market's — each leg discounted at its
    /// period's end on both sides — is within the bound asserted
    /// below.
    #[test]
    fn the_issuers_cds_reprices_with_crises() {
        for rho in [-0.5, 0.5] {
            let m = market(rho, (0.05, 0.02, 0.3));
            let means = path_means(&m, 20_000);
            let (s, s_err, dm) = (&means.survival, &means.survival_error, &means.default_mass);
            with_view(&m, |view| {
                let credit = view.credit.as_ref().expect("credit");
                let dates = note_dates();
                let (mut annuity, mut annuity_mkt) = (0.0, 0.0);
                let (mut protection, mut protection_mkt) = (0.0, 0.0);
                let mut prev = (view.as_of, 1.0);
                for (i, date) in dates.iter().enumerate() {
                    let tau = DayCountFraction::Act360.year_fraction(prev.0, *date);
                    let df = view.disc.discount(*date).expect("df");
                    let surv: f64 = credit.survival_probability(*date).expect("survival");
                    annuity += tau * s[i];
                    annuity_mkt += tau * df * surv;
                    protection += 0.6 * dm[i];
                    protection_mkt += 0.6 * df * (prev.1 - surv);
                    prev = (*date, surv);
                }
                // Each date's error is bounded by its own; summed as if
                // perfectly correlated, the bound is conservative.
                let annuity_error: f64 = dates
                    .iter()
                    .enumerate()
                    .map(|(i, date)| {
                        let start = if i == 0 { view.as_of } else { dates[i - 1] };
                        DayCountFraction::Act360.year_fraction(start, *date) * s_err[i]
                    })
                    .sum();
                assert!(
                    (annuity - annuity_mkt).abs() <= 3.0 * annuity_error,
                    "rho {rho}: premium annuity {annuity} vs market {annuity_mkt}"
                );
                // The residual is the covariance term the closed form also
                // carries, and a crisis default discounted at the crisis rather
                // than at its period's end: over six seeds at 20,000 paths it
                // averaged −0.7bp at ρ = −0.5 and +1.1bp at +0.5 on 178.12bp,
                // with about 0.9bp of sampling noise per run.
                let spread = protection / annuity * 1e4;
                let spread_mkt = protection_mkt / annuity_mkt * 1e4;
                let spread_error = 0.6 * means.total_mass_error / annuity * 1e4;
                assert!(
                    (spread - spread_mkt).abs() <= 1.5 + 3.0 * spread_error,
                    "rho {rho}: par spread {spread}bp vs market {spread_mkt}bp"
                );
            });
        }
    }

    // --- risk on shared trajectories --------------------------------------------

    /// Only a bump of the dynamics — the Hull-White and intensity parameters
    /// and the crisis rate — steps paths of its own; every curve, survival,
    /// recovery, jump-mean and crisis-probability bump reads the base's.
    #[test]
    fn only_the_dynamics_re_step() {
        let m = market_at(-0.4, (0.05, 0.02, 0.3), 0.05);
        let settings = SimulationSettings {
            paths: 200,
            ..SimulationSettings::default()
        };
        let (rows, stepped) = super::repack_gap_risk_sweep(&note(), &m, &settings).expect("risks");
        let dynamics = |id: &str| {
            id.contains("HW-USD-")
                || id.contains("-INTENSITY-")
                || id.contains("CORR-IR:")
                || id.contains("-CRISIS-RATE")
        };
        for id in &stepped {
            assert!(dynamics(&id.to_string()), "{id} stepped paths of its own");
        }
        let read: Vec<String> = rows
            .iter()
            .filter(|(_, v)| *v != 0.0)
            .map(|(id, _)| id.to_string())
            .collect();
        for needle in [
            "discount(USD)",
            "credit(",
            "recovery",
            "CRISIS-JUMP-MEAN",
            "CRISIS-DEFAULT",
        ] {
            assert!(
                read.iter().any(|id| id.contains(needle)),
                "{needle} not read: {read:?}"
            );
        }
        assert!(read.iter().any(|id| dynamics(id)));
        assert!(stepped.iter().any(|id| id.to_string().contains("HW-USD-")));
    }

    /// A market read off another's trajectories is the market simulated on
    /// its own, bit for bit.
    #[test]
    fn a_shared_trajectory_is_the_own_run() {
        let m = market_at(-0.4, (0.05, 0.02, 0.3), 0.05);
        let n = note()
            .with_trigger(crate::ValuationTrigger {
                level: 0.9,
                monitoring: (1..20)
                    .map(|k| d(2026, 1, 1) + jiff::Span::new().days(91 * k))
                    .collect(),
                liquidation_lag_days: 10,
            })
            .expect("well formed");
        let settings = SimulationSettings {
            paths: 400,
            ..SimulationSettings::default()
        };
        let base_lift = m.lift::<f64>();
        let mut bumped_lift = m.lift::<f64>();
        bumped_lift.parameters_mut()[0] += 1e-4;
        let (base_view, bumped_view) = (
            m.view(&base_lift).expect("layout"),
            m.view(&bumped_lift).expect("layout"),
        );
        let factors = n.simulation_factors().expect("declares");
        let (base, bumped) = (
            base_view.resolve(&factors).expect("resolves"),
            bumped_view.resolve(&factors).expect("resolves"),
        );
        let (base_model, bumped_model) = (
            Model::of(&n, &base).expect("model"),
            Model::of(&n, &bumped).expect("model"),
        );
        let (base_prep, bumped_prep) = (
            base_model.prepare(&n).expect("prepared"),
            bumped_model.prepare(&n).expect("prepared"),
        );
        let (tallies, own) = super::run_scenarios(
            &[(&base_model, &base_prep), (&bumped_model, &bumped_prep)],
            &settings,
            false,
        )
        .expect("runs");
        assert_eq!(
            own,
            vec![false, false],
            "a curve bump shares the base's paths"
        );
        let alone = super::simulate_repack_gap(&n, &bumped, &settings).expect("simulates");
        #[allow(clippy::cast_precision_loss)]
        let shared = tallies[1].sum / settings.paths as f64;
        assert_eq!(shared.to_bits(), alone.charge.to_bits());
        assert_ne!(tallies[0].sum, tallies[1].sum);
    }
    // --- the cross-currency note -----------------------------------------------------

    fn eur() -> crate::Currency {
        "EUR".parse().expect("a currency")
    }

    /// A EUR five-year 4% bullet repacked into USD notes floating on Term SOFR,
    /// at a contract 1.10.
    fn cross_note() -> RepackNote {
        let bond = FixedRateBond::bullet(
            eur(),
            d(2026, 2, 2),
            d(2031, 2, 2),
            0.04,
            Frequency::Annual,
            DayCountFraction::Thirty360,
            FACE,
        )
        .expect("well formed");
        let package = AssetSwap::new(
            CallableBond::new(bond, Vec::new()),
            d(2026, 2, 2),
            INDEX,
            Period::new(3, PeriodUnit::Month),
            FACE,
            100.0,
            0.0080,
        )
        .expect("well formed");
        let swap =
            crate::CrossCurrencyAssetSwap::new(package, usd(), 1.10).expect("two currencies");
        RepackNote::cross_currency(swap, issuer(), FACE).expect("well formed")
    }

    /// The single-currency market, with EUR under the USD CSA a point lower,
    /// EUR rates, EURUSD at 1.08 with `fx_vol`, and the five correlations.
    fn cross_market(fx_vol: f64, fx_credit: f64) -> MarketContext {
        use crate::marketdata::fx::CurrencyPair;
        use crate::marketdata::fx_vol::{DeltaConvention, FxVolSmile, FxVolSurface};
        let pair = CurrencyPair::new(eur(), usd());
        let pillars: Vec<(Date, f64)> = [(d(2027, 1, 1), 0.020), (d(2036, 1, 1), 0.026)]
            .into_iter()
            .map(|(date, z)| {
                let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
                (date, (-z * t).exp())
            })
            .collect();
        let euro = Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("curve"),
        );
        let vols = FxVolSurface::new(
            pair,
            DeltaConvention::Fwd,
            valuation(),
            vec![(
                d(2032, 1, 1),
                FxVolSmile::from_quotes(fx_vol, 0.0, 0.0).expect("a smile"),
            )],
        )
        .expect("a surface");
        market(0.2, (0.2, 0.05, 0.1))
            .with_discount(CollateralSpec::under_csa(eur(), usd()), Arc::new(euro))
            .with_hull_white(eur(), 0.02, vec![(d(2036, 1, 1), 0.008)])
            .with_fx_rates(crate::FxRates::from_quotes(&[(pair, 1.08)]).expect("a quote"))
            .with_fx_vols(vols)
            .with_fx_rate_correlation(pair, usd(), 0.2)
            .with_fx_rate_correlation(pair, eur(), -0.1)
            .with_fx_credit_correlation(pair, &issuer(), fx_credit)
            .with_rate_correlation(eur(), usd(), 0.6)
            .with_pinned_input(
                crate::market::context::credit_rate_correlation_label(eur(), &issuer()),
                0.05,
            )
    }

    fn with_cross_view<T>(m: &MarketContext, f: impl FnOnce(&PricingView<'_, f64>) -> T) -> T {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let n = cross_note();
        let resolved = view
            .resolve(&n.simulation_factors().expect("declares"))
            .expect("resolves");
        f(&resolved)
    }

    /// The seven-factor law's first four coordinates are the one-currency
    /// law, entry by entry.
    #[test]
    fn the_cross_law_holds_the_one_currency_law() {
        with_cross_view(&cross_market(0.10, -0.3), |view| {
            let model = Model::of(&cross_note(), view).expect("model");
            let x = model.xccy.as_ref().expect("cross-currency");
            for (s, t) in [(0.0, 1.5), (1.5, 3.25)] {
                let (cross, _) = super::cross_covariance(&model, x, s, t);
                let one = step_covariance(&model.hw, model.b, model.eta, model.rho, s, t);
                for i in 0..4 {
                    for j in 0..4 {
                        let scale = one[i][i].abs().max(1e-12);
                        assert!(
                            (cross[i][j] - one[i][j]).abs() < 1e-12 * scale,
                            "[{i}][{j}] {} vs {}",
                            cross[i][j],
                            one[i][j]
                        );
                    }
                }
            }
        });
    }

    /// In the note currency, discounted, the FX rate is worth spot times the
    /// collateral currency's discount factor, and an FX-converted collateral
    /// zero bond its forward-dated discount factor: no drift is left over.
    #[test]
    fn the_fx_rate_and_a_converted_zero_bond_carry_no_drift() {
        with_cross_view(&cross_market(0.12, -0.3), |view| {
            let model = Model::of(&cross_note(), view).expect("model");
            let foreign = view.foreign.as_ref().expect("the EUR curve");
            let (t_date, u) = (d(2029, 1, 1), d(2031, 1, 1));
            let t = model.t(t_date).expect("a time");
            let (fx_drift, phi) = (
                model.fx_drift(t_date).expect("a drift"),
                model.int_phi(t_date).expect("phi"),
            );
            let (a, b) = model.foreign_zero_bond(t_date, u).expect("a bond");
            let spot = 1.08;
            let n = 40_000;
            let (mut fx_sum, mut fx_sq, mut zb_sum, mut zb_sq) = (0.0, 0.0, 0.0, 0.0);
            for k in 0..n {
                let mut rng = Stream::new(11, k, false);
                let mid = State::ORIGIN.step(&model, 0.5 * t, &mut rng);
                let at = mid.step(&model, t, &mut rng);
                let discounted = (-phi - at.ix).exp() * model.fx(fx_drift, &at);
                let fx = discounted / (spot * foreign.discount(t_date).expect("df"));
                let zb =
                    discounted * a * (-b * at.xf).exp() / (spot * foreign.discount(u).expect("df"));
                fx_sum += fx;
                fx_sq += fx * fx;
                zb_sum += zb;
                zb_sq += zb * zb;
            }
            let nf = f64::from(u32::try_from(n).expect("small"));
            for (label, sum, sq) in [("fx", fx_sum, fx_sq), ("zero bond", zb_sum, zb_sq)] {
                let mean = sum / nf;
                let se = ((sq / nf - mean * mean) / nf).sqrt();
                assert!((mean - 1.0).abs() < 4.0 * se, "{label}: {mean} ± {se}");
            }
        });
    }

    /// The gap is convex in the FX rate the recovery converts at, so more FX
    /// volatility charges more; the closed forms refuse the note.
    #[test]
    fn a_cross_currency_note_is_simulated_and_the_closed_forms_refuse_it() {
        let charge = |fx_vol: f64| {
            with_cross_view(&cross_market(fx_vol, -0.3), |view| {
                super::simulate_repack_gap(
                    &cross_note(),
                    view,
                    &SimulationSettings {
                        paths: 2000,
                        ..SimulationSettings::default()
                    },
                )
                .expect("simulates")
                .charge
            })
        };
        let (calm, wild) = (charge(0.05), charge(0.20));
        // At 5% the gap barely opens (zero within its noise); at 20% it does.
        assert!(wild > calm.max(0.0) + 100.0, "{wild} vs {calm}");
        with_cross_view(&cross_market(0.10, -0.3), |view| {
            assert!(crate::models::repack_gap::repack_gap(&cross_note(), view).is_err());
        });
        // Under a trigger the foreign collateral is priced on each path in
        // dollars; the run takes it, and every leg is a charge.
        let triggered = cross_note()
            .with_trigger(crate::instruments::repack::ValuationTrigger {
                level: 0.85,
                monitoring: (1..=19_u32)
                    .map(|q| {
                        let year = 2026 + i32::try_from((q * 3 + 1) / 12).expect("small");
                        d(year, (q * 3) % 12 + 1, 15)
                    })
                    .collect(),
                liquidation_lag_days: 10,
            })
            .expect("a trigger");
        with_cross_view(&cross_market(0.12, -0.3), |view| {
            let g = super::simulate_repack_gap(
                &triggered,
                view,
                &SimulationSettings {
                    paths: 2000,
                    ..SimulationSettings::default()
                },
            )
            .expect("simulates");
            let legs = g.legs;
            assert!(
                legs.trigger_gapped >= 0.0 && legs.trigger_slow >= 0.0,
                "{legs:?}"
            );
            // The legs are the charge, split: they sum back to it.
            assert!(
                g.charge > 0.0 && (legs.total() - g.charge).abs() <= 1e-9 * g.charge,
                "{legs:?} against a charge of {}",
                g.charge
            );
        });
    }
}
