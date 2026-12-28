//! Portfolio credit loss models: the one-factor Gaussian and double-t
//! copulas ([`Copula`]) and the large-homogeneous-pool (LHP) expected tranche
//! loss. The formulas below are the Gaussian's; the double-t replaces `Φ` by
//! the unit-variance t CDFs of the factor and the names, and `Φ⁻¹` by the
//! inverse of the latent variable's CDF, a convolution computed by
//! quadrature.
//!
//! ```text
//! Xᵢ = √ρ·M + √(1−ρ)·εᵢ           default ⇔ Xᵢ < C = Φ⁻¹(PD(t))
//! p(t|m) = Φ((C − √ρ·m)/√(1−ρ))    conditional default probability
//! L(t|m) = LGD · p(t|m)            LHP pool loss fraction
//! ETL(t; A, D) = ∫ min(max(L(t|m) − A, 0), D − A) φ(m) dm
//! ```
//!
//! Quadrature over the factor or Gaussian correlation runs in the mode, so a
//! reverse pass yields the sensitivities of an expected tranche loss to
//! every survival pillar it read. The normal CDF is written in the mode
//! too — West's CDF is polynomial and exponential arithmetic — so every
//! order of its derivative is the function's own; its inverse is expanded
//! in the mode about the passive value, exact through the third derivative.

use std::cell::{OnceCell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::OnceLock;

use crate::core::scalar::Scalar;
use crate::models::student_t::{NuLift, UnitStudentT};

const SQRT_2PI: f64 = 2.506_628_274_631;

// --- the normal distribution ---------------------------------------------------

/// The standard-normal CDF in the mode, by the double-precision algorithm
/// of Graeme West (*Better approximations to cumulative normal functions*,
/// Wilmott Magazine, 2005), which follows Hart (*Computer Approximations*,
/// 1968).
#[must_use]
pub fn norm_cdf<R: Scalar>(x: R) -> R {
    let negative = x.value() <= 0.0;
    let z = if negative { -x } else { x };
    let c = if z.value() > 37.0 {
        R::additive_identity()
    } else {
        let e = (-(z * z) * 0.5).exponential();
        if z.value() < 7.071_067_811_865_475 {
            let b = z * 3.526_249_659_989_11e-2 + 0.700_383_064_443_688;
            let b = b * z + 6.373_962_203_531_65;
            let b = b * z + 33.912_866_078_383;
            let b = b * z + 112.079_291_497_871;
            let b = b * z + 221.213_596_169_931;
            let b = b * z + 220.206_867_912_376;
            let m = z * 8.838_834_764_831_84e-2 + 1.755_667_163_182_64;
            let m = m * z + 16.064_177_579_207;
            let m = m * z + 86.780_732_202_946_1;
            let m = m * z + 296.564_248_779_674;
            let m = m * z + 637.333_633_378_831;
            let m = m * z + 793.826_512_519_948;
            let m = m * z + 440.413_735_824_752;
            e * b / m
        } else {
            let b = z + 0.65;
            let b = R::from(4.0) / b + z;
            let b = R::from(3.0) / b + z;
            let b = R::from(2.0) / b + z;
            let b = R::from(1.0) / b + z;
            e / (b * SQRT_2PI)
        }
    };
    if negative { c } else { -c + 1.0 }
}

/// Peter J. Acklam's rational approximation of `Φ⁻¹` (*An algorithm for
/// computing the inverse normal cumulative distribution function*, 2003),
/// passive; polished by [`inv_norm_cdf`].
fn inv_norm_cdf_f64(p: f64) -> f64 {
    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_69e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239,
    ];
    const B: [f64; 5] = [
        -5.447_609_879_822_406e1,
        1.615_858_368_580_409e2,
        -1.556_989_798_598_866e2,
        6.680_131_188_771_972e1,
        -1.328_068_155_288_572e1,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838,
        -2.549_732_539_343_734,
        4.374_664_141_464_968,
        2.938_163_982_698_783,
    ];
    const D: [f64; 4] = [
        7.784_695_709_041_462e-3,
        3.224_671_290_700_398e-1,
        2.445_134_137_142_996,
        3.754_408_661_907_416,
    ];
    const P_LOW: f64 = 0.02425;
    debug_assert!(p > 0.0 && p < 1.0, "inv_norm_cdf domain: 0 < p < 1");
    if p < P_LOW {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= 1.0 - P_LOW {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    }
}

/// The inverse standard-normal CDF: Acklam's approximation at the passive
/// value, then the inverse's Taylor series about it written in the mode, to
/// third order in `u = (p − Φ(x₀))/φ(x₀)`:
///
/// ```text
/// Φ⁻¹(p) = x₀ + u + (x₀/2)·u² + ((2x₀² + 1)/6)·u³ + O(u⁴)
/// ```
///
/// The first term is the Newton polish, which makes `dx/dp = 1/φ(x)` exact
/// and the value the reference's; the higher terms add nothing to the value
/// (`u` is at rounding level) but carry the curvature, so `d²x/dp² = x/φ²`
/// and `d³x/dp³ = (2x² + 1)/φ³` are exact too. A Newton step alone is linear
/// in `p` and therefore omits the curvature of the default threshold.
#[must_use]
pub fn inv_norm_cdf<R: Scalar>(p: R) -> R {
    let x0 = inv_norm_cdf_f64(p.value());
    let pdf0 = (-(0.5 * x0 * x0)).exp() / SQRT_2PI;
    let cdf0: f64 = norm_cdf(x0);
    let u = (p - cdf0) / pdf0;
    let curvature = u * ((2.0 * x0 * x0 + 1.0) / 6.0) + 0.5 * x0;
    (u * curvature) * u + u + x0
}

// --- the factor grid -----------------------------------------------------------------

/// Quadrature order for the common-factor integral.
const FACTOR_NODES: usize = 128;
/// Integration bound: `|m| ≤ 8` captures the normal density to ~1e-15.
const FACTOR_BOUND: f64 = 8.0;

/// A small count as a float — exact for every grid size in play.
fn to_f64(n: usize) -> f64 {
    u32::try_from(n).map_or(f64::NAN, f64::from)
}

/// The Legendre polynomial `Pₙ(x)` and its derivative, `n ≥ 1`, `|x| < 1`:
/// the value by Bonnet's recurrence `k·Pₖ = (2k − 1)·x·Pₖ₋₁ − (k − 1)·Pₖ₋₂`,
/// the derivative from `(1 − x²)·Pₙ′ = n·(Pₙ₋₁ − x·Pₙ)` (NIST DLMF
/// §18.9(i) and §18.9(iii)).
fn legendre(n: usize, x: f64) -> (f64, f64) {
    let (mut below, mut value) = (1.0_f64, x);
    for k in 2..=n {
        let k = to_f64(k);
        (below, value) = (value, ((2.0 * k - 1.0) * x * value - (k - 1.0) * below) / k);
    }
    (value, to_f64(n) * (below - x * value) / (1.0 - x * x))
}

/// Gauss–Legendre nodes and weights on `[−1, 1]`, ascending.
///
/// The nodes are the zeros of `Pₙ`. Each positive one starts from Tricomi's
/// asymptotic (F. G. Tricomi, *Ann. Mat. Pura Appl.* 31, 1950),
///
/// ```text
/// xₖ ≈ (1 − (n − 1)/(8n³)) · cos(π(4k − 1)/(4n + 2)),   k = 1, …, n
/// ```
///
/// which is within `O(n⁻⁴)` of the zero, and is polished by Newton's method
/// until the iterate stops moving; the negative half is the mirror image.
/// The weight is `2/((1 − x²)·Pₙ′(x)²)` (NIST DLMF §3.5(v)).
pub(crate) fn gauss_legendre(n: usize) -> Vec<(f64, f64)> {
    let order = to_f64(n);
    let shrink = 1.0 - (order - 1.0) / (8.0 * order * order * order);
    let mut out = vec![(0.0, 0.0); n];
    // k counts from the largest zero; the middle one of an odd rule is zero.
    for k in 1..=n.div_ceil(2) {
        let angle = std::f64::consts::PI * (4.0 * to_f64(k) - 1.0) / (4.0 * order + 2.0);
        let mut x = if n % 2 == 1 && k == n.div_ceil(2) {
            0.0
        } else {
            shrink * angle.cos()
        };
        // Newton converges quadratically from here; the cap is never met.
        for _ in 0..50 {
            let (value, slope) = legendre(n, x);
            let next = x - value / slope;
            let moved = (next - x).abs();
            x = next;
            if moved <= f64::EPSILON * x.abs() {
                break;
            }
        }
        let (_, slope) = legendre(n, x);
        let weight = 2.0 / ((1.0 - x * x) * slope * slope);
        out[n - k] = (x, weight);
        out[k - 1] = (-x, weight);
    }
    out
}

/// The orthonormal Hermite polynomials of the standard normal density at
/// `x`, as `(heₙ₋₁, heₙ)`: `he₀ = 1` and
/// `√(k + 1)·heₖ₊₁ = x·heₖ − √k·heₖ₋₁`, the three-term recurrence of the
/// probabilists' polynomials (NIST DLMF §18.9(i)) divided
/// through by their norms `√(k!)`. The derivative is `heₙ′ = √n·heₙ₋₁`.
fn hermite_pair(n: usize, x: f64) -> (f64, f64) {
    let (mut below, mut value) = (0.0_f64, 1.0_f64);
    for k in 0..n {
        let k = to_f64(k);
        (below, value) = (value, (x * value - k.sqrt() * below) / (k + 1.0).sqrt());
    }
    (below, value)
}

/// Gauss–Hermite nodes and weights for a standard normal: `Σ wᵢ·f(xᵢ) ≈
/// E[f(Z)]`, the weights summing to one, ascending.
///
/// The nodes are the zeros of `heₙ`. They are found degree by degree: the
/// zeros of `heₖ` separate those of `heₖ₊₁` (Szegő, *Orthogonal
/// Polynomials*, §3.3) and all of them lie inside `±√(4k + 6)`, so
/// every zero of the next degree has a bracket with a sign change, which
/// bisection narrows and Newton's method finishes. The weight at a node is
/// the Christoffel number `1/(n·heₙ₋₁(x)²)` (Szegő, §3.4, for an orthonormal
/// family).
pub(crate) fn gauss_hermite(n: usize) -> Vec<(f64, f64)> {
    let mut zeros: Vec<f64> = Vec::with_capacity(n);
    for degree in 1..=n {
        let bound = (4.0 * to_f64(degree) + 6.0).sqrt();
        let mut edges = Vec::with_capacity(degree + 1);
        edges.push(-bound);
        edges.extend_from_slice(&zeros);
        edges.push(bound);
        zeros = edges
            .windows(2)
            .map(|bracket| hermite_zero(degree, bracket[0], bracket[1]))
            .collect();
    }
    let order = to_f64(n);
    zeros
        .into_iter()
        .map(|x| {
            let (below, _) = hermite_pair(n, x);
            (x, 1.0 / (order * below * below))
        })
        .collect()
}

/// The zero of `heₙ` inside `(low, high)`, across which it changes sign.
fn hermite_zero(n: usize, mut low: f64, mut high: f64) -> f64 {
    let value = |x: f64| hermite_pair(n, x).1;
    let rising = value(high) > 0.0;
    // Halve the bracket until Newton's method is safely inside its basin.
    for _ in 0..30 {
        let middle = f64::midpoint(low, high);
        if (value(middle) > 0.0) == rising {
            high = middle;
        } else {
            low = middle;
        }
    }
    let mut x = f64::midpoint(low, high);
    for _ in 0..20 {
        let (below, value) = hermite_pair(n, x);
        let next = x - value / (to_f64(n).sqrt() * below);
        let moved = (next - x).abs();
        x = next;
        if moved <= f64::EPSILON * x.abs() {
            break;
        }
    }
    // The middle zero of an odd degree is zero exactly.
    if x.abs() < 1e-14 { 0.0 } else { x }
}

/// The factor grid, `(m, w·φ(m))` pairs: `Σ wᵢ·f(mᵢ) ≈ ∫ f(m)·φ(m) dm`.
#[must_use]
pub(crate) fn factor_grid() -> &'static [(f64, f64)] {
    static GRID: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
    GRID.get_or_init(|| {
        gauss_legendre(FACTOR_NODES)
            .into_iter()
            .map(|(x, w)| {
                let m = FACTOR_BOUND * x;
                let density = (-(0.5 * m * m)).exp() / SQRT_2PI;
                (m, FACTOR_BOUND * w * density)
            })
            .collect()
    })
}

// --- the models ----------------------------------------------------------------------

/// The conditional default probability at factor `m`.
fn conditional<R: Scalar>(threshold: R, sqrt_rho: R, denom: R, m: f64) -> R {
    norm_cdf((threshold - sqrt_rho * m) / denom)
}

/// `(√ρ, √(1 − ρ))`, checked against `[0, 1)`.
///
/// `√ρ` has an infinite slope at zero, so a correlation of exactly zero
/// takes a passive zero rather than a NaN adjoint: the factor loading is
/// switched off there, and the sensitivity it would carry is the one-sided
/// limit a bump from zero reads, not a derivative. The guard is on the
/// argument's value, so every mode takes the same branch.
fn loadings<R: Scalar>(rho: R) -> (R, R) {
    let r = rho.value();
    assert!((0.0..1.0).contains(&r), "correlation {r} outside [0, 1)");
    let sqrt_rho = if r == 0.0 {
        R::additive_identity()
    } else {
        rho.sqrt()
    };
    (sqrt_rho, (-rho + 1.0).sqrt())
}

/// The LHP expected tranche loss `E[min(max(L − A, 0), D − A)]` as a pool-loss
/// fraction, for unconditional default probability `pd`, loss given default
/// `lgd` and asset correlation `rho`, under `copula`. Zero when `pd ≤ 0`.
///
/// # Panics
/// On tranche bounds outside `0 ≤ attach < detach ≤ 1`, a correlation
/// outside `[0, 1)` or a Student-t degree of freedom not in `(2, ∞)` —
/// validated by the instrument at construction.
#[must_use]
pub fn expected_tranche_loss<R: Scalar>(
    pd: R,
    lgd: R,
    attach: f64,
    detach: f64,
    rho: R,
    copula: Copula,
) -> R {
    expected_tranche_loss_marked(pd, lgd, attach, detach, rho, copula, None)
}

/// A double-t copula's degrees of freedom as market inputs: the moves
/// `(Δν_factor, Δν_idiosyncratic)` off the passive point the
/// [`Copula::StudentT`] states, each zero-valued and carrying the lifted
/// mark's derivatives.
pub(crate) type DofMarks<R> = Option<(R, R)>;

/// [`expected_tranche_loss`] with the double-t's degrees of freedom lifted
/// by `marks`: the value is the unmarked one, the ν-derivatives the model's.
/// `marks` is ignored under the Gaussian.
pub(crate) fn expected_tranche_loss_marked<R: Scalar>(
    pd: R,
    lgd: R,
    attach: f64,
    detach: f64,
    rho: R,
    copula: Copula,
    marks: DofMarks<R>,
) -> R {
    assert!(
        (0.0..=1.0).contains(&attach) && attach < detach && detach <= 1.0,
        "tranche bounds 0 ≤ {attach} < {detach} ≤ 1"
    );
    if pd.value() <= 0.0 {
        // Still refuse a correlation outside `[0, 1)`, as a live pool does.
        let _ = loadings(rho);
        return R::additive_identity();
    }
    match copula {
        Copula::Gaussian => capped_loss(pd, lgd, detach, rho) - capped_loss(pd, lgd, attach, rho),
        Copula::StudentT {
            factor_dof,
            idiosyncratic_dof,
        } => {
            let model = DoubleT::new(factor_dof, idiosyncratic_dof);
            model.capped_loss(pd, lgd, detach, rho, marks)
                - model.capped_loss(pd, lgd, attach, rho, marks)
        }
    }
}

/// The one-factor copula a portfolio credit product prices under: how the
/// names' latent variables `Xᵢ = √ρ·M + √(1−ρ)·Zᵢ` are distributed.
///
/// Either way each name defaults with its own probability `p` — the default
/// threshold is the latent variable's `p`-quantile — so the copula shapes
/// only the joint defaults: the pool's expected loss, the whole capital
/// structure's, is copula-free.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Copula {
    /// `M` and `Zᵢ` standard normal: `X` is normal and the threshold is
    /// `Φ⁻¹(p)`.
    #[default]
    Gaussian,
    /// Double-t: `M` and
    /// `Zᵢ` Student-t scaled to unit variance, `√((ν−2)/ν)·t_ν`, each with
    /// its own degrees of freedom. `X` is then a convolution with no closed
    /// form: its CDF `H(x) = E[F_Z((x − √ρ·M)/√(1−ρ))]` is integrated over
    /// the factor and inverted for the threshold `H⁻¹(p)`. Fewer degrees of
    /// freedom fatten the factor's tails: joint defaults are likelier, so
    /// loss moves from the equity tranche to the senior ones.
    StudentT {
        /// The common factor's degrees of freedom `ν`, above 2.
        factor_dof: f64,
        /// Each name's idiosyncratic degrees of freedom `ν̄`, above 2.
        idiosyncratic_dof: f64,
    },
}

// --- the double-t -------------------------------------------------------------------

/// Gauss–Legendre order on each panel of the double-t's factor integral.
const PANEL_NODES: usize = 32;
/// Where a window about a centre is cut, in its scale: the factor's bulk
/// about zero at scale one, a name's transition about `C/√ρ` at
/// `√(1−ρ)/√ρ`.
const CUTS: [f64; 4] = [1.0, 2.0, 4.0, 6.0];
/// The first calibration instrument of the geometric ladder past the bulk.
const BULK: f64 = 6.0;

/// Gauss–Legendre nodes and weights on `[−1, 1]` for one panel.
fn panel_rule() -> &'static [(f64, f64)] {
    static GRID: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
    GRID.get_or_init(|| gauss_legendre(PANEL_NODES))
}

/// A piece of the factor line the double-t integrates over.
#[derive(Clone, Copy)]
enum Panel<R> {
    /// `[a, b]`, directly.
    Finite(R, R),
    /// `[a, ∞)` through `m = a + s·t/(1 − t)`, `t ∈ [0, 1)`.
    Right(R, f64),
    /// `(−∞, a]` through `m = a − s·t/(1 − t)`.
    Left(R, f64),
}

impl<R: Scalar> Panel<R> {
    /// The panel's nodes `(m, dm)`: `Σ g(m)·dm ≈ ∫ g`. Under the tail map a t
    /// density times `dm/dt` decays as `(1 − t)^(ν−1)`, smooth enough for
    /// Gauss–Legendre at every `ν > 2`.
    fn nodes(self) -> impl Iterator<Item = (R, R)> {
        panel_rule().iter().map(move |&(x, w)| match self {
            Panel::Finite(a, b) => {
                let half = (b - a) * 0.5;
                (half * x + (a + b) * 0.5, half * w)
            }
            Panel::Right(a, scale) | Panel::Left(a, scale) => {
                let t = f64::midpoint(x, 1.0);
                let reach = scale * t / (1.0 - t);
                let slope = 0.5 * w * scale / ((1.0 - t) * (1.0 - t));
                let m = if matches!(self, Panel::Right(..)) {
                    a + reach
                } else {
                    a - reach
                };
                (m, R::from(slope))
            }
        })
    }
}

/// The tail map's scale from a start point `a`: the distance to the origin,
/// so the map's first nodes sit at the start's own scale.
fn tail_scale(a: f64) -> f64 {
    a.abs().max(1.0)
}

// Prices on the same worker often revisit the same dates and marginals.
// Keep only passive numbers. A tape or directional seed must never outlive
// its valuation. Exact keys include both degrees of freedom and loadings.
struct ThresholdSolve {
    seed: f64,
    grid: Vec<(f64, f64)>,
    polished: OnceCell<f64>,
}

type ThresholdCache = VecDeque<([u64; 5], Rc<ThresholdSolve>)>;
type BasketGrids = VecDeque<(Vec<u64>, Rc<[(f64, f64)]>)>;

thread_local! {
    static THRESHOLDS: RefCell<ThresholdCache> = const { RefCell::new(VecDeque::new()) };
    static BASKET_GRIDS: RefCell<BasketGrids> = const { RefCell::new(VecDeque::new()) };
}

/// The double-t copula's two unit-variance t distributions.
struct DoubleT {
    factor: UnitStudentT,
    idiosyncratic: UnitStudentT,
}

/// The two distributions' ν-lifts, built only when the degrees of freedom
/// are marked.
#[derive(Clone, Copy)]
struct NuLifts {
    factor: NuLift,
    idiosyncratic: NuLift,
}

impl DoubleT {
    fn new(factor_dof: f64, idiosyncratic_dof: f64) -> Self {
        for dof in [factor_dof, idiosyncratic_dof] {
            assert!(
                dof > 2.0 && dof.is_finite(),
                "Student-t degrees of freedom {dof} outside (2, ∞)"
            );
        }
        Self {
            factor: UnitStudentT::new(factor_dof),
            idiosyncratic: UnitStudentT::new(idiosyncratic_dof),
        }
    }

    /// The factor line's breakpoints, passive and sorted: the factor's bulk
    /// and each threshold's transition window, each cut at `centre ±
    /// {1, 2, 4, 6}·scale`, and a geometric ladder `±6·4ᵏ` out to `reach` and
    /// past every window.
    ///
    /// A t factor's tails are too heavy for the Gaussian's truncation at ±8,
    /// and a small correlation puts a name's transition far out in them
    /// (`C/√ρ` ≈ −40 for a 1bp default probability at 5%) — so the grid
    /// follows the thresholds. The cuts are set by where the integrand stops
    /// being analytic: the unit t density has poles at `±i·√(ν − 2)`, the
    /// conditional probability at `√(ν̄ − 2)·w` off the real axis about its
    /// centre `C/√ρ`, `w = √(1−ρ)/√ρ`. Gauss–Legendre on one panel across
    /// `[−6, 6]` converges only as fast as that pole's distance allows
    /// (it loses 2e-8 of a t₃'s mass); on panels no wider than the distance it
    /// is exact to rounding. Past the windows the integrand is a product of
    /// power-law tails, resolved on panels whose ends are within a factor of
    /// four.
    fn breakpoints(thresholds: &[f64], sqrt_rho: f64, denom: f64, reach: f64) -> Vec<f64> {
        let mut windows = vec![(0.0, 1.0)];
        if sqrt_rho > 0.0 {
            let width = denom / sqrt_rho;
            windows.extend(thresholds.iter().map(|&c| (c / sqrt_rho, width)));
        }
        let mut points = Vec::with_capacity(9 * windows.len() + 16);
        for (centre, scale) in windows {
            points.push(centre);
            for k in CUTS {
                points.extend([centre - k * scale, centre + k * scale]);
            }
        }
        points.retain(|p| p.is_finite());
        let furthest = points.iter().fold(reach, |far, p| far.max(p.abs()));
        let mut calibration_instrument = BULK * 4.0;
        while calibration_instrument < furthest {
            points.extend([-calibration_instrument, calibration_instrument]);
            calibration_instrument *= 4.0;
        }
        points.sort_by(f64::total_cmp);
        points.dedup_by(|b, a| (*b - *a).abs() <= 1e-9 * (1.0 + a.abs()));
        points
    }

    /// The factor grid over the panels the breakpoints cut, `(m, dm·f_M(m))`
    /// pairs: `Σ wᵢ·g(mᵢ) ≈ E[g(M)]`.
    fn grid(&self, points: &[f64]) -> Vec<(f64, f64)> {
        let (first, last) = (points[0], points[points.len() - 1]);
        let mut panels = vec![Panel::Left(first, tail_scale(first))];
        panels.extend(points.windows(2).map(|p| Panel::Finite(p[0], p[1])));
        panels.push(Panel::Right(last, tail_scale(last)));
        panels
            .into_iter()
            .flat_map(Panel::nodes)
            .map(|(m, dm)| (m, dm * self.factor.pdf_f64(m)))
            .collect()
    }

    /// The ν-lifts `marks` needs, if any.
    fn lifts<R: Scalar>(&self, marks: DofMarks<R>) -> Option<NuLifts> {
        marks.map(|_| NuLifts {
            factor: self.factor.nu_lift(),
            idiosyncratic: self.idiosyncratic.nu_lift(),
        })
    }

    /// The name's conditional default probability at factor `m`, the
    /// idiosyncratic ν lifted by `marks`.
    fn conditional_marked<R: Scalar>(
        &self,
        threshold: R,
        sqrt_rho: R,
        denom: R,
        m: R,
        marks: DofMarks<R>,
        lifts: Option<NuLifts>,
    ) -> R {
        let z = (threshold - sqrt_rho * m) / denom;
        match (marks, lifts) {
            (Some((_, di)), Some(l)) => self.idiosyncratic.cdf_marked(l.idiosyncratic, z, di),
            _ => self.idiosyncratic.cdf(z),
        }
    }

    /// The latent variable's CDF `H(x)` and density `h(x)` over a grid.
    fn latent<R: Scalar>(&self, grid: &[(f64, f64)], x: R, sqrt_rho: R, denom: R) -> (R, R) {
        let mut weights = Vec::with_capacity(grid.len());
        let mut cdfs = Vec::with_capacity(grid.len());
        let mut densities = Vec::with_capacity(grid.len());
        for &(m, w) in grid {
            let z = (x - sqrt_rho * m) / denom;
            weights.push(w);
            cdfs.push(self.idiosyncratic.cdf(z));
            densities.push(self.idiosyncratic.pdf(z));
        }
        (
            R::weighted_accumulate(&weights, &cdfs),
            R::weighted_accumulate(&weights, &densities) / denom,
        )
    }

    /// [`latent`](Self::latent) with both degrees of freedom lifted: the
    /// idiosyncratic CDF and density in ν, and each factor weight `w`
    /// corrected by `w·(g_ν·Δν + ½(g_νν + g_ν²)·Δν²)`. The corrections are
    /// summed apart and are zero-valued, so the value is the unmarked sum's.
    fn latent_marked<R: Scalar>(
        &self,
        grid: &[(f64, f64)],
        x: R,
        sqrt_rho: R,
        denom: R,
        (df, di): (R, R),
        lifts: NuLifts,
    ) -> (R, R) {
        let n = grid.len();
        let (mut weights, mut cdfs, mut densities) = (
            Vec::with_capacity(n),
            Vec::with_capacity(n),
            Vec::with_capacity(n),
        );
        let (mut ones, mut cdf_moves, mut density_moves) = (
            Vec::with_capacity(n),
            Vec::with_capacity(n),
            Vec::with_capacity(n),
        );
        for &(m, w) in grid {
            let z = (x - sqrt_rho * m) / denom;
            let cdf = self.idiosyncratic.cdf_marked(lifts.idiosyncratic, z, di);
            let density = self.idiosyncratic.pdf_marked(lifts.idiosyncratic, z, di);
            let moved = self.factor.pdf_nu_correction(lifts.factor, m, df) * w;
            weights.push(w);
            cdfs.push(cdf);
            densities.push(density);
            ones.push(1.0);
            cdf_moves.push(moved * cdf);
            density_moves.push(moved * density);
        }
        (
            R::weighted_accumulate(&weights, &cdfs) + R::weighted_accumulate(&ones, &cdf_moves),
            (R::weighted_accumulate(&weights, &densities)
                + R::weighted_accumulate(&ones, &density_moves))
                / denom,
        )
    }

    /// Passive Newton solve from the normal quantile. The quadrature
    /// window follows the transition until the threshold settles.
    fn invert(&self, p: f64, sr: f64, dn: f64) -> ThresholdSolve {
        let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
        let mut c = inv_norm_cdf_f64(p);
        let mut grid = self.grid(&Self::breakpoints(&[c], sr, dn, 0.0));
        for _ in 0..100 {
            let (cdf, density) = self.latent::<f64>(&grid, c, sr, dn);
            let residual = cdf - p;
            if residual < 0.0 {
                lo = c;
            } else {
                hi = c;
            }
            let mut next = c - residual / density;
            // An exact or rounded fixed point is already on the bracket
            // boundary. Falling back here would discard the solution.
            if next == c {
                break;
            }
            if next <= lo || next >= hi || !next.is_finite() {
                next = if lo.is_finite() && hi.is_finite() {
                    f64::midpoint(lo, hi)
                } else if lo.is_finite() {
                    lo + 1.0 + lo.abs()
                } else {
                    hi - 1.0 - hi.abs()
                };
            }
            let step = next - c;
            c = next;
            grid = self.grid(&Self::breakpoints(&[c], sr, dn, 0.0));
            if step.abs() <= 1e-15 * (1.0 + c.abs()) {
                break;
            }
        }
        ThresholdSolve {
            seed: c,
            grid,
            polished: OnceCell::new(),
        }
    }

    fn inversion(&self, p: f64, sr: f64, dn: f64) -> Rc<ThresholdSolve> {
        let key = [
            self.factor.degrees_of_freedom(),
            self.idiosyncratic.degrees_of_freedom(),
            p,
            sr,
            dn,
        ]
        .map(f64::to_bits);
        if let Some(hit) = THRESHOLDS.with_borrow(|cache| {
            cache
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| Rc::clone(v))
        }) {
            return hit;
        }
        let result = Rc::new(self.invert(p, sr, dn));
        // Bound retained storage even for extreme transition windows.
        if result.grid.len() <= 1024 && result.seed.is_finite() {
            THRESHOLDS.with_borrow_mut(|cache| {
                if cache.len() == 128 {
                    cache.pop_front();
                }
                cache.push_back((key, Rc::clone(&result)));
            });
        }
        result
    }

    /// Two Newton corrections on the final grid recover implicit
    /// derivatives through third order. Repeat them for every active call.
    fn threshold<R: Scalar>(&self, pd: R, sqrt_rho: R, denom: R, marks: DofMarks<R>) -> R {
        let solved = self.inversion(pd.value(), sqrt_rho.value(), denom.value());
        let passive =
            std::any::TypeId::of::<R>() == std::any::TypeId::of::<f64>() && marks.is_none();
        if passive && let Some(&value) = solved.polished.get() {
            return R::from(value);
        }
        let mut threshold = R::from(solved.seed);
        let lifts = self.lifts(marks);
        for _ in 0..2 {
            let (cdf, density) = match (marks, lifts) {
                (Some(marks), Some(lifts)) => {
                    self.latent_marked(&solved.grid, threshold, sqrt_rho, denom, marks, lifts)
                }
                _ => self.latent(&solved.grid, threshold, sqrt_rho, denom),
            };
            threshold = threshold - (cdf - pd) / density;
        }
        if passive {
            let _ = solved.polished.set(threshold.value());
        }
        threshold
    }

    /// The passive basket grid depends on the factor law and transition
    /// windows. Large or unusual grids are used once without retention.
    fn basket_grid(&self, thresholds: &[f64], sr: f64, dn: f64) -> Rc<[(f64, f64)]> {
        let build = || Rc::from(self.grid(&Self::breakpoints(thresholds, sr, dn, 0.0)));
        if thresholds.len() > 8 {
            return build();
        }
        let mut key = vec![
            self.factor.degrees_of_freedom().to_bits(),
            sr.to_bits(),
            dn.to_bits(),
        ];
        key.extend(thresholds.iter().map(|x| x.to_bits()));
        if let Some(hit) = BASKET_GRIDS.with_borrow(|cache| {
            cache
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| Rc::clone(v))
        }) {
            return hit;
        }
        let grid = build();
        if grid.len() <= 2048 {
            BASKET_GRIDS.with_borrow_mut(|cache| {
                if cache.len() == 32 {
                    cache.pop_front();
                }
                cache.push_back((key, Rc::clone(&grid)));
            });
        }
        grid
    }

    /// The double-t LHP expected capped loss `E[min(L, K)]`, as the
    /// Gaussian's [`capped_loss`]: `K` below the kink
    /// `m* = (C − √(1−ρ)·F_Z⁻¹(K/lgd))/√ρ`, in closed form `K·F_M(m*)`, and
    /// the smooth piece above it on the panels past the kink, the first
    /// starting at the kink so its nodes move with it in the mode. A cap at
    /// or above `lgd` is never reached: the loss is `lgd·pd`, exactly the
    /// marginal the threshold was solved to.
    fn capped_loss<R: Scalar>(&self, pd: R, lgd: R, cap: f64, rho: R, marks: DofMarks<R>) -> R {
        let (sqrt_rho, denom) = loadings(rho);
        if cap <= 0.0 {
            return R::additive_identity();
        }
        let reach = R::from(cap) / lgd;
        if rho.value() == 0.0 || reach.value() >= 1.0 {
            let loss = lgd * pd;
            return if loss.value() >= cap {
                R::from(cap)
            } else {
                loss
            };
        }
        let threshold = self.threshold(pd, sqrt_rho, denom, marks);
        let lifts = self.lifts(marks);
        let marked = marks.zip(lifts);
        let reach_quantile = match marked {
            Some(((_, di), l)) => self
                .idiosyncratic
                .quantile_marked(l.idiosyncratic, reach, di),
            None => self.idiosyncratic.quantile(reach),
        };
        let kink = (threshold - denom * reach_quantile) / sqrt_rho;
        let below = match marked {
            Some(((df, _), l)) => self.factor.cdf_marked(l.factor, kink, df),
            None => self.factor.cdf(kink),
        } * cap;
        let points = Self::breakpoints(
            &[threshold.value()],
            sqrt_rho.value(),
            denom.value(),
            kink.value().abs(),
        );
        let above: Vec<f64> = points
            .into_iter()
            .filter(|&p| p > kink.value() + 1e-9 * (1.0 + kink.value().abs()))
            .collect();
        let mut panels = Vec::with_capacity(above.len() + 1);
        match above.first() {
            None => panels.push(Panel::Right(kink, tail_scale(kink.value()))),
            Some(&first) => {
                panels.push(Panel::Finite(kink, R::from(first)));
                panels.extend(
                    above
                        .windows(2)
                        .map(|p| Panel::Finite(R::from(p[0]), R::from(p[1]))),
                );
                let last = above[above.len() - 1];
                panels.push(Panel::Right(R::from(last), tail_scale(last)));
            }
        }
        let mut total = R::additive_identity();
        for panel in panels {
            let mut weights = Vec::with_capacity(PANEL_NODES);
            let mut terms = Vec::with_capacity(PANEL_NODES);
            for (m, dm) in panel.nodes() {
                let loss =
                    lgd * self.conditional_marked(threshold, sqrt_rho, denom, m, marks, lifts);
                let density = match marked {
                    Some(((df, _), l)) => self.factor.pdf_marked(l.factor, m, df),
                    None => self.factor.pdf(m),
                };
                weights.push(1.0);
                terms.push(loss * density * dm);
            }
            total = total + R::weighted_accumulate(&weights, &terms);
        }
        below + total
    }
}

/// How a tranche's pool recovers from a default under the one-factor
/// copula; the formulas below are written for the Gaussian.
///
/// The model shapes only the pool's conditional loss: every name's expected
/// loss stays its CDS's, `p·(1 − R̄)`, under either.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RecoveryModel {
    /// One recovery `R̄` in every state of the factor: the pool loses
    /// `(1 − R̄)·p(m)`, never more than `1 − R̄`.
    #[default]
    Constant,
    /// Amraoui–Hitier stochastic recovery: recovery falls with the
    /// common factor towards `floor`, the conditional loss at factor `m`
    /// being `(1 − R̃)·Φ((Φ⁻¹(p·(1 − R̄)/(1 − R̃)) − √ρ·m)/√(1 − ρ))` with
    /// `R̃ = floor`. It integrates to `p·(1 − R̄)` at every correlation, and
    /// the pool can lose up to `1 − R̃`, so a senior tranche above
    /// `1 − R̄` carries loss. A floor equal to `R̄` is the constant model.
    AmraouiHitier {
        /// The recovery floor `R̃`, in `[0, R̄]`.
        floor: f64,
    },
}

impl RecoveryModel {
    /// The `(pd, lgd)` pair the LHP kernel reads for unconditional default
    /// probability `pd` and mean recovery `recovery`: the pair itself under
    /// [`Constant`](Self::Constant), the Amraoui–Hitier substitution
    /// otherwise.
    pub(crate) fn lhp_marginal<R: Scalar>(&self, pd: R, recovery: R) -> (R, R) {
        match *self {
            RecoveryModel::Constant => (pd, -recovery + 1.0),
            RecoveryModel::AmraouiHitier { floor } => {
                amraoui_hitier_marginal(pd, recovery, R::from(floor))
            }
        }
    }
}

/// The Amraoui–Hitier conditional loss as the constant-recovery LHP's:
/// `(1 − R̃)·Φ((Φ⁻¹(pd') − √ρ·m)/√(1 − ρ))` is the loss of a pool with
/// default probability `pd' = pd·(1 − R̄)/(1 − R̃)` and loss given default
/// `1 − R̃`. Generic in the floor so its sensitivities read in the mode.
pub(crate) fn amraoui_hitier_marginal<R: Scalar>(pd: R, recovery: R, floor: R) -> (R, R) {
    let lgd_floor = -floor + 1.0;
    (pd * (-recovery + 1.0) / lgd_floor, lgd_floor)
}

/// Gaussian LHP terms shared by all dates at one base-correlation point.
/// Each node holds the coefficients of (x−y)² and (x+y)² and its weight.
pub(crate) struct GaussianCap<R> {
    cap: f64,
    lgd: R,
    loading: R,
    offset: R,
    nodes: Vec<(R, R, R)>,
}

impl<R: Scalar> GaussianCap<R> {
    pub(crate) fn new(lgd: R, cap: f64, rho: R) -> Self {
        let (loading, denom) = loadings(rho);
        let mut result = Self {
            cap,
            lgd,
            loading,
            offset: R::additive_identity(),
            nodes: Vec::new(),
        };
        if cap > 0.0 && cap < lgd.value() && rho.value() > 0.0 {
            result.offset = denom * inv_norm_cdf(R::from(cap) / lgd);
            // √(1−√ρ), rationalized to preserve precision near ρ = 1.
            result.nodes = covariance_nodes(denom / (loading + 1.0).sqrt());
        }
        result
    }

    /// For kink m where conditional loss equals K, the capped expectation
    /// is K Φ(m) + LGD [PD − Φ₂(Φ⁻¹(PD), m; √ρ)]. Only the covariance
    /// needs quadrature. The full pool has mean LGD · PD exactly.
    pub(crate) fn loss(&self, pd: R) -> R {
        let cap = self.cap;
        if cap <= 0.0 || pd.value() <= 0.0 {
            return R::additive_identity();
        }
        let mean = self.lgd * pd;
        if cap >= self.lgd.value() {
            return mean;
        }
        if self.loading.value() == 0.0 || pd.value() >= 1.0 {
            return if mean.value() >= cap {
                R::from(cap)
            } else {
                mean
            };
        }
        let x = inv_norm_cdf(pd);
        let y = (x - self.offset) / self.loading;
        let diff = (x - y) * (x - y);
        let sum = (x + y) * (x + y);
        let mut covariance = R::additive_identity();
        for &(a, b, weight) in &self.nodes {
            covariance = covariance + (diff * a + sum * b).exponential() * weight;
        }
        mean + norm_cdf(y) * (-mean + cap) - self.lgd * covariance
    }
}

/// Plackett's identity gives Φ₂(x,y;r) − Φ(x)Φ(y) as the integral of
/// the bivariate normal density over correlation from zero to r.
/// With u = √(1−r), the singularity cancels. Halve the panel toward
/// zero for nearly perfect correlation to resolve the (x−y)/u term.
pub(crate) fn covariance_nodes<R: Scalar>(end: R) -> Vec<(R, R, R)> {
    static GRID: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
    let grid = GRID.get_or_init(|| gauss_legendre(12));
    let mut nodes = Vec::with_capacity(grid.len());
    let mut upper = 1.0;
    loop {
        let last = end.value() >= 0.5 * upper;
        let lower = if last { end } else { R::from(0.5 * upper) };
        let half = (-lower + upper) * 0.5;
        for &(node, weight) in grid {
            let u = lower + half * (node + 1.0);
            let a = u * u;
            let b = -a + 2.0;
            nodes.push((
                R::from(-0.25) / a,
                R::from(-0.25) / b,
                half * (weight / std::f64::consts::PI) / b.sqrt(),
            ));
        }
        if last {
            return nodes;
        }
        upper *= 0.5;
    }
}

fn capped_loss<R: Scalar>(pd: R, lgd: R, cap: f64, rho: R) -> R {
    GaussianCap::new(lgd, cap, rho).loss(pd)
}

/// The expected tranche loss `E[min(max(L − A, 0), D − A)]` of a **finite
/// homogeneous pool** of `names` identical names under the Gaussian copula,
/// as a pool-loss fraction: at each factor node the number of defaults is
/// binomial on the conditional default probability, the tranche loss is its
/// expectation over that distribution — each name losing `lgd / names` —
/// and the factor integrates on the fixed factor grid. This is
/// exact for a homogeneous pool, and the large pool is its limit.
///
/// The `[0, 1]` tranche is the pool's expected loss `pd · lgd` whatever
/// `names`. Zero when `pd ≤ 0`.
///
/// # Panics
/// On tranche bounds outside `0 ≤ attach < detach ≤ 1`, a correlation
/// outside `[0, 1)` or zero names — validated by the instrument.
#[must_use]
pub fn finite_pool_tranche_loss<R: Scalar>(
    pd: R,
    lgd: R,
    attach: f64,
    detach: f64,
    rho: R,
    names: u32,
) -> R {
    assert!(
        (0.0..=1.0).contains(&attach) && attach < detach && detach <= 1.0,
        "tranche bounds 0 ≤ {attach} < {detach} ≤ 1"
    );
    assert!(names > 0, "a pool of no names");
    let (sqrt_rho, denom) = loadings(rho);
    if pd.value() <= 0.0 {
        return R::additive_identity();
    }
    let n = names as usize;
    // `ln C(n, k)`, passive.
    let mut ln_choose = Vec::with_capacity(n + 1);
    ln_choose.push(0.0);
    for k in 1..=n {
        ln_choose.push(ln_choose[k - 1] + (to_f64(n - k + 1) / to_f64(k)).ln());
    }
    // Each name's loss as a pool fraction, and each count's tranche loss.
    let per_name = lgd / to_f64(n);
    let threshold = inv_norm_cdf(pd);
    let grid = factor_grid();
    let mut weights = Vec::with_capacity(grid.len());
    let mut terms = Vec::with_capacity(grid.len());
    for &(m, w) in grid {
        // The conditional probability, kept off 0 and 1 so its logarithms
        // are finite: the clamp bites only where the node's weight is nil.
        let p = conditional(threshold, sqrt_rho, denom, m);
        let p = if p.value() < 1e-300 {
            R::from(1e-300)
        } else if p.value() > 1.0 - 1e-16 {
            R::from(1.0 - 1e-16)
        } else {
            p
        };
        let (ln_p, ln_q) = (p.ln(), (-p + 1.0).ln());
        let mut expected = R::additive_identity();
        for (k, &lnc) in ln_choose.iter().enumerate() {
            let loss = per_name * to_f64(k);
            if loss.value() <= attach {
                continue;
            }
            let tranche = if loss.value() >= detach {
                R::from(detach - attach)
            } else {
                loss - attach
            };
            let pmf = (ln_p * to_f64(k) + ln_q * to_f64(n - k) + lnc).exponential();
            expected = expected + pmf * tranche;
        }
        weights.push(w);
        terms.push(expected);
    }
    R::weighted_accumulate(&weights, &terms)
}

/// `P(fewer than n defaults by t)` for a finite basket under a one-factor
/// copula: at each factor node the constituents' conditional default
/// probabilities feed a Poisson-binomial recursion truncated at `n`, and the
/// lower tail integrates over the factor. Heterogeneous marginals are the
/// point — each `pd` is typically read off its own survival curve.
///
/// # Panics
/// On a rank outside `1..=k`, a correlation outside `[0, 1)` or a Student-t
/// degree of freedom not in `(2, ∞)` — validated by the instrument at
/// construction.
#[must_use]
pub fn basket_survival_probability<R: Scalar>(pds: &[R], rho: R, n: usize, copula: Copula) -> R {
    basket_survival_marked(pds, rho, n, copula, None)
}

/// [`basket_survival_probability`] with the double-t's degrees of freedom
/// lifted by `marks`: the thresholds, the names' conditional probabilities
/// and the factor's weights carry their ν-derivatives, the value unmarked.
/// `marks` is ignored under the Gaussian.
pub(crate) fn basket_survival_marked<R: Scalar>(
    pds: &[R],
    rho: R,
    n: usize,
    copula: Copula,
    marks: DofMarks<R>,
) -> R {
    assert!(
        n >= 1 && n <= pds.len(),
        "trigger rank {n} outside 1..={}",
        pds.len()
    );
    let (sqrt_rho, denom) = loadings(rho);
    match copula {
        Copula::Gaussian => {
            let thresholds: Vec<Option<R>> = pds
                .iter()
                .map(|p| {
                    if p.value() <= 0.0 {
                        None
                    } else {
                        Some(inv_norm_cdf(*p))
                    }
                })
                .collect();
            basket_tail(
                factor_grid(),
                &thresholds,
                n,
                |threshold, m| conditional(threshold, sqrt_rho, denom, m),
                None,
            )
        }
        Copula::StudentT {
            factor_dof,
            idiosyncratic_dof,
        } => {
            let model = DoubleT::new(factor_dof, idiosyncratic_dof);
            let thresholds: Vec<Option<R>> = pds
                .iter()
                .map(|p| {
                    if p.value() <= 0.0 {
                        None
                    } else {
                        Some(model.threshold(*p, sqrt_rho, denom, marks))
                    }
                })
                .collect();
            // One grid through every constituent's transition window.
            let passive: Vec<f64> = thresholds
                .iter()
                .flatten()
                .map(crate::qad::Real::value)
                .collect();
            let grid = model.basket_grid(&passive, sqrt_rho.value(), denom.value());
            let lifts = model.lifts(marks);
            // A marked factor ν moves the grid's weights: each node's density
            // relative to the passive one the grid was weighted by.
            let reweight = marks.zip(lifts).map(|((df, _), l)| {
                move |m: f64| {
                    model.factor.pdf_marked(l.factor, R::from(m), df) / model.factor.pdf_f64(m)
                }
            });
            basket_tail(
                &grid,
                &thresholds,
                n,
                |threshold, m| {
                    model.conditional_marked(threshold, sqrt_rho, denom, R::from(m), marks, lifts)
                },
                reweight.as_ref().map(|f| f as &dyn Fn(f64) -> R),
            )
        }
    }
}

/// `Σ wᵢ·P(N < n | mᵢ)` over a factor grid, the conditional count
/// distribution by the Poisson-binomial recursion truncated at `n`.
fn basket_tail<R: Scalar>(
    grid: &[(f64, f64)],
    thresholds: &[Option<R>],
    n: usize,
    conditional: impl Fn(R, f64) -> R,
    reweight: Option<&dyn Fn(f64) -> R>,
) -> R {
    let mut weights = Vec::with_capacity(grid.len());
    let mut terms = Vec::with_capacity(grid.len());
    for &(m, w) in grid {
        // q[j] = P(exactly j defaults | m), truncated at j < n.
        let mut q = vec![R::additive_identity(); n];
        q[0] = R::from(1.0);
        for threshold in thresholds.iter().flatten() {
            let p_m = conditional(*threshold, m);
            let one_minus = -p_m + 1.0;
            for j in (0..n).rev() {
                let carried = if j > 0 {
                    q[j - 1] * p_m
                } else {
                    R::additive_identity()
                };
                q[j] = q[j] * one_minus + carried;
            }
        }
        weights.push(w);
        let mut tail = R::additive_identity();
        for value in q {
            tail = tail + value;
        }
        terms.push(reweight.map_or(tail, |scale| tail * scale(m)));
    }
    R::weighted_accumulate(&weights, &terms)
}

#[cfg(test)]
mod tests {

    /// Sixteen Gauss–Hermite points integrate the normal's moments exactly
    /// up to the thirty-first.
    #[test]
    fn gauss_hermite_integrates_normal_moments() {
        let rule = super::gauss_hermite(16);
        assert_eq!(rule.len(), 16);
        let moment = |k: i32| rule.iter().map(|(x, w)| w * x.powi(k)).sum::<f64>();
        assert!((moment(0) - 1.0).abs() < 1e-14);
        assert!(moment(1).abs() < 1e-14);
        assert!((moment(2) - 1.0).abs() < 1e-13);
        assert!((moment(4) - 3.0).abs() < 1e-12);
        assert!((moment(8) - 105.0).abs() < 1e-9);
    }

    use super::{
        basket_survival_probability, expected_tranche_loss, factor_grid, inv_norm_cdf, norm_cdf,
    };

    #[test]
    fn half_default_probability_and_half_lgd_cap_use_the_normal_quadrant_law() {
        for rho in [
            0.0_f64,
            1e-12,
            0.25,
            0.5625,
            0.9,
            0.999_999,
            1.0 - f64::EPSILON,
        ] {
            let loss = super::capped_loss(0.5, 0.6, 0.3, rho);
            let angle = rho.sqrt().atan2((1.0 - rho).sqrt());
            let expected = 0.6 * (0.5 - angle / std::f64::consts::TAU);
            assert!(
                (loss - expected).abs() < 1e-13,
                "{rho}: {loss} vs {expected}"
            );
        }
    }

    #[test]
    fn threshold_cache_respects_marginals_loadings_and_both_t_laws() {
        let t = super::DoubleT::new(6.0, 6.0);
        let (sr, dn) = super::loadings(0.3);
        let seed = t.inversion(0.02, sr, dn);
        let same = t.inversion(0.02, sr, dn);
        assert!(std::rc::Rc::ptr_eq(&seed, &same));
        for other in [
            t.inversion(0.021, sr, dn),
            t.inversion(0.02, dn, sr),
            super::DoubleT::new(5.0, 6.0).inversion(0.02, sr, dn),
            super::DoubleT::new(6.0, 5.0).inversion(0.02, sr, dn),
        ] {
            assert!(!std::rc::Rc::ptr_eq(&seed, &other));
        }
        let grid = t.basket_grid(&[seed.seed], sr, dn);
        assert!(std::rc::Rc::ptr_eq(
            &grid,
            &t.basket_grid(&[seed.seed], sr, dn)
        ));
        assert!(!std::rc::Rc::ptr_eq(
            &grid,
            &t.basket_grid(&[seed.seed + 0.01], sr, dn)
        ));
    }

    #[test]
    fn the_inverse_round_trips() {
        for i in -60..=60 {
            let x = f64::from(i) / 10.0;
            let p: f64 = norm_cdf(x);
            if p <= 0.0 || p >= 1.0 {
                continue;
            }
            let back: f64 = inv_norm_cdf(p);
            assert!((back - x).abs() < 1e-7, "Φ⁻¹(Φ({x})) = {back}");
        }
    }

    #[test]
    fn the_grid_integrates_the_density() {
        let (mut mass, mut var) = (0.0, 0.0);
        for &(m, w) in factor_grid() {
            mass += w;
            var += w * m * m;
        }
        assert!((mass - 1.0).abs() < 1e-12, "mass {mass}");
        assert!((var - 1.0).abs() < 1e-10, "variance {var}");
    }

    #[test]
    fn zero_correlation_degenerates_to_the_unconditional_loss() {
        let etl: f64 = expected_tranche_loss(0.07, 0.6, 0.0, 1.0, 0.0, super::Copula::Gaussian);
        assert!((etl - 0.6 * 0.07).abs() < 1e-12, "{etl}");
    }

    #[test]
    fn the_capital_structure_partitions_the_pool_loss() {
        let total: f64 = expected_tranche_loss(0.09, 0.55, 0.0, 1.0, 0.4, super::Copula::Gaussian);
        let sum: f64 = expected_tranche_loss(0.09, 0.55, 0.0, 0.03, 0.4, super::Copula::Gaussian)
            + expected_tranche_loss(0.09, 0.55, 0.03, 0.07, 0.4, super::Copula::Gaussian)
            + expected_tranche_loss(0.09, 0.55, 0.07, 1.0, 0.4, super::Copula::Gaussian);
        assert!((sum - total).abs() < 1e-9, "{sum} vs {total}");
        assert!(
            (total - 0.55 * 0.09).abs() < 1e-9,
            "the mean is correlation-free"
        );
    }

    /// The largest relative gap, over a sweep of `x`, between the AD
    /// derivative of `f` and its central difference.
    fn worst_gap(
        f: impl Fn(crate::qad::FirstOrderForward<f64>) -> crate::qad::FirstOrderForward<f64>,
        from: f64,
        to: f64,
    ) -> f64 {
        let h = 1e-4;
        (0..2000)
            .map(|i| {
                let x = from + (to - from) * f64::from(i) / 2000.0;
                let ad =
                    f(crate::qad::FirstOrderForward::with_derivative(x, 1.0)).first_derivative();
                let up = f(crate::qad::FirstOrderForward::from(x + h)).value();
                let down = f(crate::qad::FirstOrderForward::from(x - h)).value();
                let fd = (up - down) / (2.0 * h);
                (ad - fd).abs() / ad.abs().max(1e-12)
            })
            .fold(0.0, f64::max)
    }

    /// The capped loss is smooth in every input: AD and a central difference
    /// agree to the difference's own truncation error across a sweep, where
    /// a fixed grid over the kinked payoff let a node crossing between the
    /// two bumps read another slope.
    #[test]
    fn the_capped_loss_is_smooth_in_its_inputs() {
        let (pd, lgd, rho, detach) = (0.06, 0.6, 0.35, 0.07);
        let in_pd = worst_gap(
            |x| {
                expected_tranche_loss(
                    x,
                    crate::qad::FirstOrderForward::from(lgd),
                    0.0,
                    detach,
                    crate::qad::FirstOrderForward::from(rho),
                    super::Copula::Gaussian,
                )
            },
            0.02,
            0.15,
        );
        let in_lgd = worst_gap(
            |x| {
                expected_tranche_loss(
                    crate::qad::FirstOrderForward::from(pd),
                    x,
                    0.0,
                    detach,
                    crate::qad::FirstOrderForward::from(rho),
                    super::Copula::Gaussian,
                )
            },
            0.3,
            0.9,
        );
        let in_rho = worst_gap(
            |x| {
                expected_tranche_loss(
                    crate::qad::FirstOrderForward::from(pd),
                    crate::qad::FirstOrderForward::from(lgd),
                    0.0,
                    detach,
                    x,
                    super::Copula::Gaussian,
                )
            },
            0.1,
            0.8,
        );
        for (name, gap) in [("pd", in_pd), ("lgd", in_lgd), ("rho", in_rho)] {
            assert!(gap < 1e-6, "{name}: AD vs central difference {gap:e}");
        }
    }

    #[test]
    fn a_one_name_basket_is_its_survival_and_independence_holds_at_zero() {
        for rho in [0.0, 0.3, 0.7] {
            let q: f64 = basket_survival_probability(&[0.12], rho, 1, super::Copula::Gaussian);
            assert!((q - 0.88).abs() < 1e-9, "rho {rho}: {q}");
        }
        let q: f64 =
            basket_survival_probability(&[0.05, 0.1, 0.2], 0.0, 1, super::Copula::Gaussian);
        assert!((q - 0.95 * 0.9 * 0.8).abs() < 1e-9, "{q}");
    }

    // --- Amraoui–Hitier stochastic recovery ----------------------------------------

    /// The equity-differenced tranche loss under a recovery model, as the
    /// pricer composes it.
    fn tranche_loss<R: crate::core::scalar::Scalar>(
        model: super::RecoveryModel,
        pd: R,
        recovery: R,
        attach: f64,
        detach: f64,
        rho: R,
    ) -> R {
        let (pd, lgd) = model.lhp_marginal(pd, recovery);
        expected_tranche_loss(pd, lgd, attach, detach, rho, super::Copula::Gaussian)
    }

    /// A floor at the mean recovery is the constant model, to rounding.
    #[test]
    fn a_floor_at_the_mean_is_constant_recovery() {
        use super::RecoveryModel;
        for (a, dt) in [
            (0.0, 0.03),
            (0.03, 0.07),
            (0.07, 0.15),
            (0.15, 0.3),
            (0.3, 1.0),
        ] {
            for rho in [0.0, 0.2, 0.5, 0.8] {
                let constant = tranche_loss(RecoveryModel::Constant, 0.06, 0.4, a, dt, rho);
                let floored = tranche_loss(
                    RecoveryModel::AmraouiHitier { floor: 0.4 },
                    0.06,
                    0.4,
                    a,
                    dt,
                    rho,
                );
                assert!(
                    (floored - constant).abs() <= 1e-12 * constant.abs().max(1e-3),
                    "[{a}, {dt}] ρ {rho}: {floored} vs {constant}"
                );
            }
        }
    }

    /// The whole structure loses the index's expected loss at every
    /// correlation, and the floor moves loss from the equity to the seniors.
    #[test]
    fn the_floor_moves_loss_up_and_keeps_the_total() {
        use super::RecoveryModel;
        let model = RecoveryModel::AmraouiHitier { floor: 0.1 };
        let (pd, recovery) = (0.08, 0.4);
        for rho in [0.0, 0.1, 0.3, 0.6, 0.9] {
            let total = tranche_loss(model, pd, recovery, 0.0, 1.0, rho);
            assert!((total - pd * 0.6).abs() < 1e-13, "ρ {rho}: {total}");
        }
        let rho = 0.4;
        let equity = |m| tranche_loss(m, pd, recovery, 0.0, 0.03, rho);
        let senior = |m| tranche_loss(m, pd, recovery, 0.15, 0.3, rho);
        let super_senior = |m| tranche_loss(m, pd, recovery, 0.6, 1.0, rho);
        assert!(equity(model) < equity(RecoveryModel::Constant));
        assert!(senior(model) > senior(RecoveryModel::Constant));
        assert_eq!(super_senior(RecoveryModel::Constant), 0.0);
        assert!(super_senior(model) > 1e-6, "{}", super_senior(model));
    }

    /// The floor's first and second derivatives, seeded in `SecondOrderForward`, are the
    /// central bumps', as are the mean recovery's.
    #[test]
    fn the_floor_differentiates_as_it_bumps() {
        use crate::qad::SecondOrderForward;
        let (pd, recovery, rho, floor) = (0.08, 0.4, 0.35, 0.15);
        let value = |r: f64, f: f64| {
            let (p, l) = super::amraoui_hitier_marginal(pd, r, f);
            expected_tranche_loss(p, l, 0.07, 0.15, rho, super::Copula::Gaussian)
                - expected_tranche_loss(p, l, 0.03, 0.07, rho, super::Copula::Gaussian) * 0.5
        };
        let forward_value = |r: SecondOrderForward<f64>, f: SecondOrderForward<f64>| {
            let (p, l) = super::amraoui_hitier_marginal(SecondOrderForward::from(pd), r, f);
            let rho = SecondOrderForward::from(rho);
            expected_tranche_loss(p, l, 0.07, 0.15, rho, super::Copula::Gaussian)
                - expected_tranche_loss(p, l, 0.03, 0.07, rho, super::Copula::Gaussian) * 0.5
        };
        let v = value(recovery, floor);
        let h = 1e-4;
        for (label, j, up, down) in [
            (
                "floor",
                forward_value(
                    SecondOrderForward::from(recovery),
                    SecondOrderForward::with_derivatives(floor, 1.0, 0.0),
                ),
                value(recovery, floor + h),
                value(recovery, floor - h),
            ),
            (
                "recovery",
                forward_value(
                    SecondOrderForward::with_derivatives(recovery, 1.0, 0.0),
                    SecondOrderForward::from(floor),
                ),
                value(recovery + h, floor),
                value(recovery - h, floor),
            ),
        ] {
            assert!((j.value() - v).abs() < 1e-15, "{label}");
            let first = (up - down) / (2.0 * h);
            let second = (up - 2.0 * v + down) / (h * h);
            assert!(
                (j.first_derivative() - first).abs() < 1e-7 * first.abs().max(1e-3),
                "{label}: {} vs {first}",
                j.first_derivative()
            );
            assert!(
                (j.second_derivative() - second).abs() < 1e-4 * second.abs().max(1e-2),
                "{label}: {} vs {second}",
                j.second_derivative()
            );
        }
    }

    /// The inverse's curvature is its own: `d²x/dp² = x/φ(x)²`. A Newton
    /// polish alone is linear in `p` and read zero here.
    #[test]
    fn the_inverse_carries_its_curvature() {
        use crate::qad::SecondOrderForward;
        for p in [1e-4, 0.01, 0.2, 0.5, 0.7, 0.99] {
            let x: SecondOrderForward<f64> =
                inv_norm_cdf(SecondOrderForward::with_derivatives(p, 1.0, 0.0));
            let pdf = (-(0.5 * x.value() * x.value())).exp() / super::SQRT_2PI;
            let first = 1.0 / pdf;
            let second = x.value() / (pdf * pdf);
            assert!((x.first_derivative() - first).abs() < 1e-9 * first, "{p}");
            assert!(
                (x.second_derivative() - second).abs() < 1e-9 * second.abs().max(1.0),
                "{p}: {} vs {second}",
                x.second_derivative()
            );
            assert_eq!(
                x.value(),
                inv_norm_cdf(p),
                "{p}: the value is the passive's"
            );
        }
    }

    // --- the double-t ---------------------------------------------------------------

    const T4: super::Copula = super::Copula::StudentT {
        factor_dof: 4.0,
        idiosyncratic_dof: 4.0,
    };

    /// With a million degrees of freedom on both sides the double-t is the
    /// Gaussian to O(1/ν): tranche losses and basket survivals to 3e-8. The
    /// gap is the model's, not the numerics': at ρ = 30% the 0-3% loss is
    /// 1.15e-8 above the Gaussian's.
    #[test]
    fn many_degrees_of_freedom_are_the_gaussian() {
        const TOLERANCE: f64 = 3e-8;
        let normal = super::Copula::StudentT {
            factor_dof: 1e6,
            idiosyncratic_dof: 1e6,
        };
        for rho in [0.05, 0.3, 0.7] {
            for (a, d) in [
                (0.0, 0.03),
                (0.03, 0.07),
                (0.07, 0.15),
                (0.15, 0.3),
                (0.3, 1.0),
            ] {
                let g: f64 = expected_tranche_loss(0.05, 0.6, a, d, rho, super::Copula::Gaussian);
                let t: f64 = expected_tranche_loss(0.05, 0.6, a, d, rho, normal);
                assert!((g - t).abs() < TOLERANCE, "ρ={rho} [{a},{d}]: {g} vs {t}");
            }
            let pds = [0.02, 0.05, 0.11, 0.004];
            for n in 1..=4 {
                let g = basket_survival_probability(&pds, rho, n, super::Copula::Gaussian);
                let t = basket_survival_probability(&pds, rho, n, normal);
                assert!((g - t).abs() < TOLERANCE, "ρ={rho} n={n}: {g} vs {t}");
            }
        }
    }

    /// The whole structure is copula-free: a cap just short of the loss given
    /// default, which takes the kinked quadrature, still reads `pd·lgd` —
    /// with and without the Amraoui–Hitier substitution.
    #[test]
    fn the_whole_structure_is_copula_free() {
        let (pd, recovery) = (0.07, 0.4);
        for copula in [
            T4,
            super::Copula::StudentT {
                factor_dof: 3.0,
                idiosyncratic_dof: 12.0,
            },
        ] {
            for rho in [0.1, 0.45, 0.8] {
                for model in [
                    super::RecoveryModel::Constant,
                    super::RecoveryModel::AmraouiHitier { floor: 0.1 },
                ] {
                    let (p, lgd) = model.lhp_marginal(pd, recovery);
                    let whole: f64 = expected_tranche_loss(p, lgd, 0.0, 1.0, rho, copula);
                    let near: f64 =
                        expected_tranche_loss(p, lgd, 0.0, lgd * (1.0 - 1e-13), rho, copula);
                    let target = pd * (1.0 - recovery);
                    assert!((whole - target).abs() < 1e-12, "{copula:?} ρ={rho}");
                    assert!((near - target).abs() < 1e-12, "{copula:?} ρ={rho}: {near}");
                }
            }
        }
    }

    /// Each name keeps its own default probability: the conditional
    /// probability at the solved threshold, integrated over the factor by an
    /// independent rule — `θ = atan m` cut into 512 equal panels of 16-point
    /// Gauss–Legendre — returns the unconditional one to 1e-12 relative,
    /// down to a 1bp default probability at 5% correlation, whose transition
    /// sits at `m ≈ −40`.
    #[test]
    fn the_marginals_are_the_names() {
        let rule = super::gauss_legendre(16);
        let panels = 512;
        let width = std::f64::consts::PI / f64::from(panels);
        for (nu, nubar) in [(4.0, 4.0), (3.0, 12.0), (12.0, 3.0)] {
            let model = super::DoubleT::new(nu, nubar);
            for rho in [0.05f64, 0.3, 0.8] {
                let (sr, dn) = (rho.sqrt(), (1.0 - rho).sqrt());
                for pd in [1e-4, 0.02, 0.3] {
                    let c: f64 = model.threshold(pd, sr, dn, None);
                    let mut total = 0.0;
                    for k in 0..panels {
                        let start = -std::f64::consts::FRAC_PI_2 + width * f64::from(k);
                        for &(x, w) in &rule {
                            let theta = start + 0.5 * width * (x + 1.0);
                            let m = theta.tan();
                            let jacobian = 1.0 / (theta.cos() * theta.cos());
                            let p_m: f64 = model.conditional_marked(c, sr, dn, m, None, None);
                            total += 0.5 * width * w * p_m * model.factor.pdf_f64(m) * jacobian;
                        }
                    }
                    assert!(
                        ((total - pd) / pd).abs() < 1e-12,
                        "ν={nu}/{nubar} ρ={rho} pd={pd}: {total}"
                    );
                }
            }
        }
    }

    /// Fat tails push the pool loss to its extremes: at one correlation the
    /// t puts more loss in the senior tranches and less in the mezzanine
    /// than the Gaussian (at 5% default probability and 30% correlation the
    /// equity's rises too — the idiosyncratic tails decorrelate the first
    /// defaults).
    #[test]
    fn the_t_moves_loss_to_the_senior_tranches() {
        let (pd, lgd, rho) = (0.05, 0.6, 0.3);
        let etl = |a, d, copula| -> f64 { expected_tranche_loss(pd, lgd, a, d, rho, copula) };
        let gauss = super::Copula::Gaussian;
        assert!(etl(0.03, 0.07, T4) < etl(0.03, 0.07, gauss));
        assert!(etl(0.15, 0.3, T4) > etl(0.15, 0.3, gauss));
        assert!(etl(0.3, 0.6, T4) > etl(0.3, 0.6, gauss));
        // A first-to-default is less likely, a last-to-default likelier.
        let pds = [0.05; 5];
        assert!(
            basket_survival_probability(&pds, rho, 1, T4)
                > basket_survival_probability(&pds, rho, 1, gauss)
        );
        assert!(
            basket_survival_probability(&pds, rho, 5, T4)
                < basket_survival_probability(&pds, rho, 5, gauss)
        );
    }

    /// The double-t kernels in `SecondOrderForward` against central bumps, first and second
    /// order, in the default probability, the loss given default and the
    /// correlation — through the solved threshold, the moving kink and the
    /// lifted t functions.
    #[test]
    fn the_double_t_differentiates_as_it_bumps() {
        use crate::core::scalar::Scalar;
        use crate::qad::SecondOrderForward;
        type Case<'a> = (&'a str, SecondOrderForward<f64>, &'a dyn Fn(f64) -> f64);
        const COPULA: super::Copula = super::Copula::StudentT {
            factor_dof: 5.0,
            idiosyncratic_dof: 3.5,
        };
        fn tranche<R: Scalar>(p: R, l: R, r: R) -> R {
            expected_tranche_loss(p, l, 0.03, 0.07, r, COPULA)
        }
        fn basket<R: Scalar>(p: R, r: R) -> R {
            basket_survival_probability(&[p, R::from(0.03), R::from(0.08)], r, 2, COPULA)
        }
        let (pd, lgd, rho) = (0.06, 0.6, 0.35);
        let seed = |x: f64| SecondOrderForward::with_derivatives(x, 1.0, 0.0);
        let cases: [Case<'_>; 5] = [
            (
                "tranche pd",
                tranche(seed(pd), lgd.into(), rho.into()),
                &|h| tranche(pd + h, lgd, rho),
            ),
            (
                "tranche lgd",
                tranche(pd.into(), seed(lgd), rho.into()),
                &|h| tranche(pd, lgd + h, rho),
            ),
            (
                "tranche rho",
                tranche(pd.into(), lgd.into(), seed(rho)),
                &|h| tranche(pd, lgd, rho + h),
            ),
            ("basket pd", basket(seed(pd), rho.into()), &|h| {
                basket(pd + h, rho)
            }),
            ("basket rho", basket(pd.into(), seed(rho)), &|h| {
                basket(pd, rho + h)
            }),
        ];
        for (label, j, bumped) in cases {
            let v = bumped(0.0);
            assert!((j.value() - v).abs() < 1e-15, "{label}");
            // The t tranche's third derivative is large: a first-order bump
            // needs a smaller step than the second-order one.
            let first = (bumped(1e-6) - bumped(-1e-6)) / 2e-6;
            let h = 1e-4;
            let second = (bumped(h) - 2.0 * v + bumped(-h)) / (h * h);
            assert!(
                (j.first_derivative() - first).abs() < 1e-7 * first.abs().max(1e-3),
                "{label}: {} vs {first}",
                j.first_derivative()
            );
            assert!(
                (j.second_derivative() - second).abs() < 1e-4 * second.abs().max(1e-2),
                "{label}: {} vs {second}",
                j.second_derivative()
            );
        }
    }
}
