//! Between-pillar interpolation, and which schemes can carry a derivative.
//!
//! Every scheme here acts on a discount curve's **log discount factor** pillars,
//! because that is what the piecewise families store. The anchor `(τ = 0,
//! ln DF = 0)` is implicit — it is not a free parameter, so it is not in the
//! ordinate vector — and each scheme treats it as the left end of the first
//! segment.
//!
//! # Schemes and derivatives
//!
//! A scheme that is **linear in its ordinates** records exact adjoints for free:
//! the weights are functions of the abscissae alone, which are passive schedule
//! quantities, so the mode's arithmetic differentiates the ordinates and nothing
//! else. The local schemes and the interpolating splines are of that kind.
//!
//! A scheme whose coefficients depend *non-linearly* on the ordinates — a
//! Hagan-West monotone-convex region boundary that moves as the pillars move, a
//! monotonicity filter that switches on a comparison between them — records
//! correct first-order adjoints only by differentiating through that
//! dependence. The monotone schemes here do: their shape is solved in the mode,
//! with each branch chosen on the passive values, so they are piecewise smooth
//! in the ordinates and their adjoints are exact within a branch.
//!
//! [`adjoint_refusal`](Interpolation::adjoint_refusal) is the deliberate
//! mechanism for a scheme that cannot do either: it declares a reason, and
//! every risk read-back through it fails with that reason rather than return
//! numbers that can carry the wrong sign — reporting a *wrong* sensitivity is
//! worse than reporting none. Value queries are unaffected. **No scheme
//! currently declares a refusal**; the mechanism is kept so that one arriving
//! later is refused by calibration and risk without either being changed.

use super::discount::{CurveError, locate_segment};
use crate::core::scalar::Scalar;
use std::sync::Arc;

/// How a discount curve reads between its pillars.
///
/// The set is closed for the same reason the curve families are: a scheme is a
/// stored property that the mode-generic evaluation has to dispatch on, and a
/// new one should be a variant the compiler makes every caller handle.
/// `Eq` and `Hash` are absent deliberately: [`ClampedCubic`] and
/// [`TensionSpline`] carry `f64` payloads, which admit neither. Nothing keys a
/// map or a set on a scheme.
///
/// [`ClampedCubic`]: Interpolation::ClampedCubic
/// [`TensionSpline`]: Interpolation::TensionSpline
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Interpolation {
    /// Straight line on the log discount factors — equivalently, a
    /// piecewise-constant instantaneous forward rate. The default, and what a
    /// step curve *is*.
    #[default]
    LogLinear,
    /// The right-hand pillar's **zero rate** `z = −ln DF / τ` held across each
    /// segment, so `ln DF(τ) = −z·τ`: the instantaneous forward is flat behind
    /// each pillar (equal to that pillar's zero rate) and jumps at it, the
    /// anchor is exact, and every pillar reproduces. What a step scheme cannot
    /// have is left-continuity at interior pillars — the price of holding a
    /// rate flat rather than averaging it, and inherent to any backward-flat
    /// reading that is not [`LogLinear`] in disguise.
    ///
    /// [`LogLinear`]: Interpolation::LogLinear
    BackwardFlat,
    /// The left-hand pillar's log discount factor across each segment.
    ///
    /// The discount factor is held *constant* across a segment, so a date
    /// strictly inside one reads the pillar to its **left** and the pillar to
    /// its right has no effect on it whatever. A calibrating calibration instrument therefore has
    /// to be noded at or before its own last accrual end: node it later — at
    /// its final payment date, which is what any payment lag produces, and the
    /// placement a curve replicating another system's bootstrap needs — and its accrual
    /// is governed entirely by the pillar to its left, leaving its par rate
    /// deaf to the pillar it is supposed to determine. `calibrate` refuses such
    /// a ladder by name rather than returning a curve that does not fit it; see
    /// [`CalibrationError::Insensitive`].
    ///
    /// [`CalibrationError::Insensitive`]: crate::CalibrationError::Insensitive
    ForwardFlat,
    /// Straight line on the continuously-compounded zero rate `z = −ln DF / τ`,
    /// converted back on the way out. Differs from [`LogLinear`] whenever the
    /// pillars are unevenly spaced, which they always are.
    ///
    /// [`LogLinear`]: Interpolation::LogLinear
    LinearZero,
    /// [`LinearZero`] with a stated zero rate at the anchor: the first segment
    /// runs from `anchor` to the first pillar's rate rather than holding the
    /// latter flat. What a zero curve with a node at its reference date reads
    /// as.
    ///
    /// [`LinearZero`]: Interpolation::LinearZero
    AnchoredLinearZero {
        /// The continuously compounded zero rate at the anchor, on the curve's
        /// year-fraction measure. Declared data, not a risk parameter.
        anchor: f64,
    },

    // --- the interpolating splines: global, and exact in their adjoints ------
    //
    // Each solves a tridiagonal system whose matrix depends on the knot
    // spacing alone, so the curve value stays a linear functional of the
    // ordinates and the recorded adjoints are exact.
    /// Cubic spline with zero second derivative at both ends.
    NaturalCubic,
    /// Cubic spline with the first derivative pinned at each end.
    ClampedCubic {
        /// `dy/dτ` at the anchor.
        left: f64,
        /// `dy/dτ` at the last pillar.
        right: f64,
    },
    /// Cubic spline whose third derivative is continuous across the second and
    /// second-to-last knots — the ends are "not a knot", so the first two
    /// segments share one cubic and the last two share another.
    ///
    /// Needs at least three segments to be determined. With fewer, the
    /// conditions are vacuous and the scheme reads as [`NaturalCubic`]; the
    /// fallback is documented and tested rather than silent.
    ///
    /// [`NaturalCubic`]: Interpolation::NaturalCubic
    NotAKnotCubic,
    /// Exponential-tension spline: `S'' − σ²S` is linear on each segment, so
    /// `σ → 0` recovers [`NaturalCubic`] and large `σ` pulls the curve towards
    /// the piecewise-linear reading. The knot-spacing-only matrix survives the
    /// generalisation, so this too records exact adjoints.
    ///
    /// [`NaturalCubic`]: Interpolation::NaturalCubic
    TensionSpline {
        /// The tension, strictly positive and finite.
        sigma: f64,
    },

    // --- the monotone splines: global, solved in the mode ---------------------
    //
    // Each estimates its shape from comparisons between ordinates: piecewise
    // smooth, so solved in the mode with branches chosen on passive values.
    /// Hagan-West monotone convex: a piecewise-quadratic instantaneous forward,
    /// repaired region by region so the curve cannot overshoot between pillars.
    MonotoneConvex,
    /// Fritsch-Carlson (PCHIP): cubic Hermite whose knot slopes are a weighted
    /// harmonic mean, zeroed at a turning point.
    MonotoneCubic,
    /// Akima: cubic Hermite whose knot slopes weight the neighbouring secants
    /// by the absolute changes across them, so an outlying pillar disturbs only
    /// its own neighbourhood.
    Akima,
    /// Kruger: cubic Hermite over harmonic-mean interior slopes with the end
    /// rule that keeps the last segment's shape.
    Kruger,
    /// A natural cubic spline whose knot slopes pass Hyman's monotonicity
    /// filter before the Hermite cubic is formed, both ends a zero second
    /// derivative. Where the spline is already monotone
    /// the filter leaves it, and the curve is the natural spline.
    MonotonicNaturalCubic,
    /// [`Kruger`] over the continuously compounded zero rate `z = −ln DF / τ`
    /// rather than the log discount factor, read back as `−τ·z`. The anchor's
    /// zero rate is the first pillar's.
    ///
    /// [`Kruger`]: Interpolation::Kruger
    KrugerZero,
}

impl Interpolation {
    /// Every scheme, **at representative parameters** — a payload-carrying
    /// variant has no canonical value, so the sweep fixes one and says so.
    pub const ALL: [Interpolation; 15] = [
        Interpolation::LogLinear,
        Interpolation::BackwardFlat,
        Interpolation::ForwardFlat,
        Interpolation::LinearZero,
        Interpolation::AnchoredLinearZero { anchor: 0.0 },
        Interpolation::NaturalCubic,
        Interpolation::ClampedCubic {
            left: -0.02,
            right: -0.01,
        },
        Interpolation::NotAKnotCubic,
        Interpolation::TensionSpline { sigma: 2.0 },
        Interpolation::MonotoneConvex,
        Interpolation::MonotoneCubic,
        Interpolation::Akima,
        Interpolation::Kruger,
        Interpolation::MonotonicNaturalCubic,
        Interpolation::KrugerZero,
    ];

    /// Every spelling a caller may name a scheme by, derived from
    /// [`ALL`](Self::ALL) at compile time rather than restated — so the list a
    /// rejection advertises cannot omit a scheme or name one that does not exist.
    pub const ACCEPTED: &'static [&'static str] = &{
        let mut out = [""; Interpolation::ALL.len()];
        let mut i = 0;
        while i < Interpolation::ALL.len() {
            out[i] = Interpolation::ALL[i].code();
            i += 1;
        }
        out
    };

    /// Every scheme, in declaration order, at the representative parameters
    /// [`ALL`](Self::ALL) carries: the list a caller reads where a refusal
    /// would have named it.
    pub fn members() -> &'static [Self] {
        &Self::ALL
    }

    /// The scheme a spelling names: [`from_code`](Self::from_code) under the
    /// name every vocabulary reads it by.
    ///
    /// # Errors
    /// A spelling outside the vocabulary, carrying the accepted list.
    pub fn parse(spelling: &str) -> Result<Self, crate::VocabularyParseError> {
        Self::from_code(spelling)
    }

    /// The scheme named by `code`, with the parameters
    /// [`ALL`](Self::ALL) carries for the two schemes that take them.
    ///
    /// A caller supplying its own parameters replaces them after resolving the
    /// name; this is the name half, and it is here rather than in the binding
    /// so that a Rust caller and a Python caller name a scheme identically.
    ///
    /// # Errors
    ///
    /// [`VocabularyParseError`](crate::VocabularyParseError) naming `code` and
    /// the accepted set when no scheme carries that spelling. The accepted set
    /// is derived from [`ALL`](Self::ALL), so it cannot advertise a spelling
    /// this function would then refuse.
    pub fn from_code(code: &str) -> Result<Self, crate::VocabularyParseError> {
        Interpolation::ALL
            .iter()
            .copied()
            .find(|scheme| crate::core::vocabulary::eq_normalized(code, scheme.code()))
            .ok_or_else(|| {
                crate::VocabularyParseError::new("interpolation scheme", code, Self::ACCEPTED)
            })
    }

    /// The canonical, separator-free lower-case name. A caller may write it
    /// with any case and with `_`, `-` or spaces between its words:
    /// `"log_linear"` and `"LogLinear"` name [`LogLinear`](Self::LogLinear).
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Interpolation::LogLinear => "loglinear",
            Interpolation::BackwardFlat => "backwardflat",
            Interpolation::ForwardFlat => "forwardflat",
            Interpolation::LinearZero => "linearzero",
            Interpolation::AnchoredLinearZero { .. } => "anchoredlinearzero",
            Interpolation::NaturalCubic => "naturalcubic",
            Interpolation::ClampedCubic { .. } => "clampedcubic",
            Interpolation::NotAKnotCubic => "notaknotcubic",
            Interpolation::TensionSpline { .. } => "tensionspline",
            Interpolation::MonotoneConvex => "monotoneconvex",
            Interpolation::MonotoneCubic => "monotonecubic",
            Interpolation::Akima => "akima",
            Interpolation::Kruger => "kruger",
            Interpolation::MonotonicNaturalCubic => "monotonicnaturalcubic",
            Interpolation::KrugerZero => "krugerzero",
        }
    }

    /// Whether this scheme reads pillars beyond the two bracketing a query.
    ///
    /// A **local** scheme blends the segment's own two ends and nothing else,
    /// so a query is a bracket and a little arithmetic. A **global** scheme —
    /// every spline is one — has coefficients that depend on all the
    /// ordinates at once, through a solve over the whole knot sequence.
    ///
    /// The distinction is not cosmetic: it decides *when* the work happens. A
    /// global scheme's coefficients are solved once when the curve is lifted
    /// into a view and carried there, so the per-query path stays a bracket
    /// over precomputed numbers and the O(log n), allocation-free discount
    /// query holds for every scheme. Solving per query would make a discount
    /// lookup O(n) in the pillar count.
    ///
    /// A local scheme solves nothing and allocates nothing when lifted.
    #[must_use]
    pub fn is_global(self) -> bool {
        match self {
            Interpolation::LogLinear
            | Interpolation::BackwardFlat
            | Interpolation::ForwardFlat
            | Interpolation::LinearZero
            | Interpolation::AnchoredLinearZero { .. } => false,
            Interpolation::NaturalCubic
            | Interpolation::ClampedCubic { .. }
            | Interpolation::NotAKnotCubic
            | Interpolation::TensionSpline { .. }
            | Interpolation::MonotoneConvex
            | Interpolation::MonotoneCubic
            | Interpolation::Akima
            | Interpolation::Kruger
            | Interpolation::MonotonicNaturalCubic
            | Interpolation::KrugerZero => true,
        }
    }

    /// Why this scheme cannot report correct pillar sensitivities, if it cannot.
    ///
    /// `None` means the scheme records exact adjoints: it is linear in its
    /// ordinates, or — the monotone family — piecewise smooth in them and
    /// solved in the mode with each branch chosen on the passive values.
    /// `Some(reason)` means a risk read-back through it must fail loud with
    /// that reason rather than return numbers.
    ///
    /// Every scheme currently implemented records, so this is `None`
    /// throughout and no caller's refusal path is reachable today. The
    /// mechanism is deliberate: calibration, the curve families and the
    /// market's risk read-back all ask it, so a scheme that cannot record
    /// exact adjoints is refused everywhere by returning `Some` here.
    #[must_use]
    pub fn adjoint_refusal(self) -> Option<&'static str> {
        match self {
            Interpolation::LogLinear
            | Interpolation::BackwardFlat
            | Interpolation::ForwardFlat
            | Interpolation::LinearZero
            | Interpolation::AnchoredLinearZero { .. }
            | Interpolation::NaturalCubic
            | Interpolation::ClampedCubic { .. }
            | Interpolation::NotAKnotCubic
            | Interpolation::TensionSpline { .. }
            | Interpolation::MonotoneConvex
            | Interpolation::MonotoneCubic
            | Interpolation::Akima
            | Interpolation::Kruger
            | Interpolation::MonotonicNaturalCubic
            | Interpolation::KrugerZero => None,
        }
    }

    /// A global scheme's coefficients over the knot sequence, solved once per
    /// lift.
    ///
    /// `taus` are the free pillars' year fractions and `ys` their ordinates in
    /// mode `R`; the implicit anchor `(0, 0)` is the leftmost knot and is
    /// supplied by each solver rather than appearing in either slice — it
    /// constrains the spline and is not a free parameter, so it contributes no
    /// adjoint.
    ///
    /// # Panics
    /// Called only for a scheme where [`is_global`](Interpolation::is_global)
    /// holds; a local scheme has nothing to solve and panics rather than
    /// return an empty vector that a query might silently read.
    #[must_use]
    pub fn coefficients<R: Scalar>(self, taus: &[f64], ys: &[R]) -> Vec<R> {
        match self {
            Interpolation::LogLinear
            | Interpolation::BackwardFlat
            | Interpolation::ForwardFlat
            | Interpolation::LinearZero
            | Interpolation::AnchoredLinearZero { .. } => {
                unreachable!("{self} is local and has no coefficients to solve")
            }
            Interpolation::NaturalCubic
            | Interpolation::ClampedCubic { .. }
            | Interpolation::NotAKnotCubic
            | Interpolation::TensionSpline { .. } => second_derivatives(self, taus, ys),
            Interpolation::MonotoneConvex => hagan_west_forwards(&knots(taus), &anchored(ys)),
            Interpolation::MonotoneCubic
            | Interpolation::Akima
            | Interpolation::Kruger
            | Interpolation::MonotonicNaturalCubic => {
                hermite_slopes(self, &knots(taus), &anchored(ys))
            }
            Interpolation::KrugerZero => {
                hermite_slopes(Interpolation::Kruger, &knots(taus), &zero_rates(taus, ys))
            }
        }
    }

    /// [`coefficients`](Self::coefficients) against the plan a curve keeps
    /// for its pillars, where it keeps one for this scheme over `taus`: the
    /// same solve, without rebuilding what the knot spacing alone decides.
    #[must_use]
    pub(crate) fn coefficients_on<R: Scalar>(
        self,
        plan: Option<&SplinePlan>,
        taus: &[f64],
        ys: &[R],
    ) -> Arc<[R]> {
        match plan {
            Some(plan) if plan.is_for(self, taus) => plan.solve_shared(ys),
            _ => Arc::from(self.coefficients(taus, ys)),
        }
    }

    /// Whether this scheme's own parameters are usable.
    ///
    /// A tension must be finite and strictly positive — at zero the scheme is
    /// `NaturalCubic` and should be spelled that way — and a clamped end slope
    /// must be finite. Checked where the scheme meets a curve, so a bad
    /// parameter fails at construction rather than as a `NaN` mid-valuation.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] naming what was wrong.
    pub fn validate(self) -> Result<(), CurveError> {
        match self {
            Interpolation::TensionSpline { sigma } if !(sigma.is_finite() && sigma > 0.0) => Err(
                CurveError::Malformed("a tension spline's sigma must be finite and positive"),
            ),
            Interpolation::ClampedCubic { left, right }
                if !(left.is_finite() && right.is_finite()) =>
            {
                Err(CurveError::Malformed(
                    "a clamped cubic's end slopes must be finite",
                ))
            }
            Interpolation::AnchoredLinearZero { anchor } if !anchor.is_finite() => {
                Err(CurveError::Malformed(
                    "an anchored linear-zero scheme's anchor rate must be finite",
                ))
            }
            _ => Ok(()),
        }
    }

    /// The log discount factor at `tau`, given a global scheme's precomputed
    /// `coefficients`.
    ///
    /// `coefficients` is `Some` exactly when [`is_global`] holds; a local
    /// scheme ignores it and reads the bracketing pillars alone.
    ///
    /// [`is_global`]: Interpolation::is_global
    pub fn log_df_with<R: Scalar>(
        self,
        taus: &[f64],
        ys: &[R],
        coefficients: Option<&[R]>,
        tau: f64,
    ) -> R {
        if !self.is_global() {
            return self.log_df(taus, ys, tau);
        }
        let n = taus.len();
        if tau >= taus[n - 1] {
            return extrapolate(taus, ys, tau);
        }
        let ordinate = |i: usize| {
            if i == 0 {
                R::additive_identity()
            } else {
                ys[i - 1]
            }
        };
        let hi = locate_segment(taus, tau, 0);
        if taus[hi] == tau {
            return ys[hi];
        }
        // `hi` indexes the free pillars; the knot sequence carries the anchor
        // in front of them, so the segment ending at pillar `hi` is knot
        // segment `hi`.
        // The convenience path: a caller outside a view has no solved
        // coefficients, so they are solved here. The valuation path never
        // reaches this — `PiecewiseView` solves once per lift.
        let solved;
        let z = if let Some(z) = coefficients {
            z
        } else {
            solved = self.coefficients(taus, ys);
            &solved
        };
        match self {
            Interpolation::MonotoneConvex
            | Interpolation::MonotoneCubic
            | Interpolation::Akima
            | Interpolation::Kruger
            | Interpolation::MonotonicNaturalCubic => {
                monotone_value(self, taus, ordinate, z, hi, tau)
            }
            Interpolation::KrugerZero => {
                // The knot's zero rate, read inline so a query allocates nothing:
                // the anchor takes the first pillar's, as `zero_rates` does.
                let zero = |i: usize| {
                    let k = i.max(1) - 1;
                    -ys[k] / taus[k]
                };
                -(monotone_value(Interpolation::Kruger, taus, zero, z, hi, tau) * tau)
            }
            _ => spline_value(self, taus, ordinate, z, hi, tau),
        }
    }

    /// The log discount factor at `tau` from knots a caller holds, checked:
    /// what [`log_df`](Self::log_df) reads, after refusing what it assumes.
    ///
    /// `taus` are the free pillars' year fractions and `ys` their log
    /// discount factors; the anchor `(0, 0)` is implicit and past the last
    /// pillar the forward is held flat — exactly what a discount curve under
    /// this scheme reads. `log_df` is the unchecked form valuations take.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for unusable scheme parameters, no knots,
    /// lists of unequal length, a non-finite value, abscissae not strictly
    /// increasing or not positive, or a query that is not finite or lies
    /// before the anchor.
    pub fn read_log_df(self, taus: &[f64], ys: &[f64], tau: f64) -> Result<f64, CurveError> {
        self.validate()?;
        let refuse = |why| Err(CurveError::Malformed(why));
        if taus.is_empty() {
            return refuse("a scheme reads between knots, and none were given");
        }
        if taus.len() != ys.len() {
            return refuse("the knots' abscissae and values differ in length");
        }
        if !taus.iter().chain(ys).all(|v| v.is_finite()) {
            return refuse("a knot is not finite");
        }
        if taus[0] <= 0.0 || taus.windows(2).any(|w| w[1] <= w[0]) {
            return refuse(
                "knot abscissae must be positive and strictly increasing; the anchor at zero is implicit",
            );
        }
        if !tau.is_finite() || tau < 0.0 {
            return refuse("a query must be finite and not before the anchor at zero");
        }
        Ok(self.log_df_with(taus, ys, None, tau))
    }

    /// The discount factor at `tau`: `exp` of [`log_df_with`](Self::log_df_with),
    /// value for value. Inside the pillars a log-linear read is the
    /// exponential of a straight line, taken through [`Real::exponential_interpolate`] so a
    /// recording mode records it as one statement.
    ///
    /// [`Real::exponential_interpolate`]: crate::qad::Real::exponential_interpolate
    #[inline]
    pub fn df_with<R: Scalar>(
        self,
        taus: &[f64],
        ys: &[R],
        coefficients: Option<&[R]>,
        tau: f64,
    ) -> R {
        if self != Interpolation::LogLinear || tau >= taus[taus.len() - 1] {
            return self.log_df_with(taus, ys, coefficients, tau).exponential();
        }
        // `log_df`'s in-range log-linear arm, with the exponential taken in
        // the same call: the same segment, the same pillar and degenerate
        // cases, the same line.
        let hi = locate_segment(taus, tau, 0);
        let (t1, y1) = (taus[hi], ys[hi]);
        if t1 == tau {
            return y1.exponential();
        }
        let (t0, y0) = if hi == 0 {
            (0.0, R::additive_identity())
        } else {
            (taus[hi - 1], ys[hi - 1])
        };
        if (t1 - t0).abs() < f64::EPSILON {
            return y1.exponential();
        }
        R::exponential_interpolate(y0, y1, (tau - t0) / (t1 - t0))
    }

    /// The log discount factor at `tau`.
    ///
    /// `taus` are the free pillars' year fractions, strictly increasing and all
    /// positive; `ys` are their log discount factors in mode `R`. The anchor
    /// `(0, 0)` is implicit. Past the last pillar every scheme holds the
    /// **forward rate** flat: the last segment's average forward, the same for
    /// every scheme.
    pub fn log_df<R: Scalar>(self, taus: &[f64], ys: &[R], tau: f64) -> R {
        let n = taus.len();
        if tau >= taus[n - 1] {
            return extrapolate(taus, ys, tau);
        }
        // A global scheme locates its own segment and answers a query on a
        // pillar itself, so it is routed before the bracket arithmetic below
        // rather than after computing a bracket it would only recompute.
        if self.is_global() {
            return self.log_df_with(taus, ys, None, tau);
        }
        // The segment `tau` falls in, and its two ends with the implicit anchor
        // standing in at the left of the first.
        let hi = locate_segment(taus, tau, 0);
        // A query *on* a pillar is that pillar, under every scheme. Handled
        // before the segment arithmetic because the flat schemes pick an end
        // rather than blend, and `ForwardFlat` would otherwise answer a pillar
        // with the ordinate below it.
        if taus[hi] == tau {
            return ys[hi];
        }
        let (t1, y1) = (taus[hi], ys[hi]);
        let (t0, y0) = if hi == 0 {
            (0.0, R::additive_identity())
        } else {
            (taus[hi - 1], ys[hi - 1])
        };
        if (t1 - t0).abs() < f64::EPSILON {
            return y1;
        }
        match self {
            Interpolation::BackwardFlat => {
                // The right pillar's zero rate holds across the segment. In
                // particular the anchor is exact — at `tau = 0` this is 0, so
                // the discount factor at the reference date is exactly 1 —
                // and the instantaneous forward inside the segment is `z1`,
                // flat and nonzero, rather than zero with a Dirac jump.
                let z1 = -y1 / t1;
                -(z1 * tau)
            }
            Interpolation::ForwardFlat => y0,
            Interpolation::LogLinear => {
                let w = (tau - t0) / (t1 - t0);
                y0 + (y1 - y0) * w
            }
            Interpolation::LinearZero => {
                // Straight line on `z = −y/τ`, so `y(τ) = −τ·z(τ)`. At the
                // anchor `z` is undefined (0/0), and the segment's own zero rate
                // is the only value the curve gives it — which makes the first
                // segment agree with `LogLinear`, as it must: with one pillar
                // and an anchor there is only one straight line.
                let z1 = -y1 / t1;
                if hi == 0 {
                    return -(z1 * tau);
                }
                let z0 = -y0 / t0;
                let w = (tau - t0) / (t1 - t0);
                let z = z0 + (z1 - z0) * w;
                -(z * tau)
            }
            Interpolation::AnchoredLinearZero { anchor } => {
                // `LinearZero`, but the anchor's rate is stated rather than
                // undefined, so the first segment is a line from it too.
                let z1 = -y1 / t1;
                let z0 = if hi == 0 { R::from(anchor) } else { -y0 / t0 };
                let w = (tau - t0) / (t1 - t0);
                let z = z0 + (z1 - z0) * w;
                -(z * tau)
            }
            // Exactly the global schemes remain, and those were routed above;
            // a new local scheme must take an arm here before it can price.
            _ => unreachable!("{self} is global and was routed above"),
        }
    }
}

/// The log discount factor past the last pillar: the last segment's forward
/// rate, held flat.
///
/// Holding the final **log discount factor** instead stops discounting
/// altogether: the forward past the end is zero and the zero rate decays as
/// `1/τ`, so a bond maturing twenty years beyond a thirty-year curve would
/// price nearly twenty points rich. A flat forward
/// keeps the long end discounting at the rate the curve last showed.
///
/// The forward is the **segment's average**, `(y₀ − y₁)/(τ₁ − τ₀)`, rather
/// than any scheme's instantaneous forward at the pillar. It is the same for
/// every scheme, which the pillar's own derivative is not (`ForwardFlat` has
/// none there), and it is what `LogLinear` already carries across the last
/// segment, so the default scheme extends with no kink at all. With one pillar
/// the segment runs from the anchor, and the forward is that pillar's zero
/// rate.
///
/// Linear in the two ordinates with passive weights, so every mode
/// differentiates it exactly: a flow past the end loads on the last two
/// pillars, not the last alone.
fn extrapolate<R: Scalar>(taus: &[f64], ys: &[R], tau: f64) -> R {
    let n = taus.len();
    let (t1, y1) = (taus[n - 1], ys[n - 1]);
    let (t0, y0) = if n >= 2 {
        (taus[n - 2], ys[n - 2])
    } else {
        (0.0, R::additive_identity())
    };
    if tau <= t1 || (t1 - t0).abs() < f64::EPSILON {
        return y1;
    }
    y1 + (y1 - y0) * ((tau - t1) / (t1 - t0))
}

// --- the spline machinery -------------------------------------------------------

/// `sinh(z) − z`, accurate for small `z` where the subtraction cancels.
fn sinh_minus(z: f64) -> f64 {
    if z < 0.5 {
        let z3 = z * z * z;
        let z2 = z * z;
        z3 / 6.0 + z3 * z2 / 120.0 + z3 * z2 * z2 / 5040.0
    } else {
        z.sinh() - z
    }
}

/// `z·cosh(z) − sinh(z)`, accurate for small `z` for the same reason.
fn cosh_minus(z: f64) -> f64 {
    if z < 0.5 {
        let z2 = z * z;
        let z3 = z2 * z;
        z3 / 3.0 + z3 * z2 / 30.0 + z3 * z2 * z2 / 840.0
    } else {
        z * z.cosh() - z.sinh()
    }
}

/// `sinh(σx) / sinh(σh)` for `0 ≤ x ≤ h`, written so a large `σh` cannot
/// overflow: both exponentials are of non-positive argument.
fn sinh_ratio(sigma: f64, x: f64, h: f64) -> f64 {
    let (a, b) = (sigma * x, sigma * h);
    if b < 0.5 {
        return a.sinh() / b.sinh();
    }
    ((a - b).exp() - (-(a + b)).exp()) / (1.0 - (-2.0 * b).exp())
}

/// The two band coefficients of the continuity system on a segment of length
/// `h`: the off-diagonal `A` and the half-diagonal `B`.
///
/// For a cubic these are the familiar `h/6` and `h/3`. The tension spline
/// generalises them, and `σ → 0` recovers the cubic exactly — which is why one
/// system serves both families. Both depend on `h` and the tension alone, never
/// on an ordinate: that is what keeps the solve a linear map and the adjoints
/// exact.
fn band(scheme: Interpolation, h: f64) -> (f64, f64) {
    match scheme {
        Interpolation::TensionSpline { sigma } => {
            let z = sigma * h;
            if z < 0.5 {
                // Series forms: the direct expressions subtract two nearly
                // equal numbers here.
                let denom = sigma * z * z.sinh();
                (sinh_minus(z) / denom, cosh_minus(z) / denom)
            } else {
                // `sinh` and `cosh` overflow for a stiff tension over a long
                // segment, so both are written through `exp(−z)`, which cannot.
                let e = (-2.0 * z).exp();
                let csch = 2.0 * (-z).exp() / (1.0 - e);
                let coth = (1.0 + e) / (1.0 - e);
                ((1.0 / z - csch) / sigma, (coth - 1.0 / z) / sigma)
            }
        }
        _ => (h / 6.0, h / 3.0),
    }
}

/// Knot `i` of the sequence, without materialising it.
///
/// The evaluation path runs per query, so it indexes the anchor and the free
/// pillars in place; building the vector here would allocate on every discount
/// lookup, which is the cost the coefficient seam exists to avoid.
#[inline]
fn knot(taus: &[f64], i: usize) -> f64 {
    if i == 0 { 0.0 } else { taus[i - 1] }
}

/// The knot sequence: the implicit anchor followed by the free pillars.
///
/// The anchor is a knot — without it the first segment has no left end — and
/// is not a parameter: it enters the solve with ordinate zero and leaves no
/// adjoint behind.
fn knots(taus: &[f64]) -> Vec<f64> {
    let mut ks = Vec::with_capacity(taus.len() + 1);
    ks.push(0.0);
    ks.extend_from_slice(taus);
    ks
}

/// The second derivatives at every knot, solved from the continuity system.
///
/// Returns one value per knot — anchor first — so evaluation reads
/// `z[i]`, `z[i + 1]` for the segment it located and nothing else.
fn second_derivatives<R: Scalar>(scheme: Interpolation, taus: &[f64], ys: &[R]) -> Vec<R> {
    match SplinePlan::new(scheme, taus) {
        Some(plan) => plan.solve(ys),
        // One segment: every scheme here is a straight line through two knots,
        // and an end condition has no second segment to bend into.
        None => vec![R::additive_identity(); taus.len() + 1],
    }
}

/// Everything a spline's continuity system takes from the **knot spacing
/// alone**: the eliminated bands of its tridiagonal matrix, their divisors
/// and the end conditions' coefficients. The system is a linear map from the
/// ordinates to the second derivatives, and this is the map — so a curve
/// whose pillars do not move keeps one and solves each new set of ordinates
/// against it.
///
/// Every constant here is `f64`, which is the whole reason an interpolating
/// spline can record exact adjoints: the Thomas elimination's divisors are
/// passive, so the mode's arithmetic differentiates the ordinates and nothing
/// else. A scheme whose shape depends on the ordinates cannot be planned from
/// the pillars alone; the monotone schemes are such, and are solved in the
/// mode at each lift instead.
///
/// Built for the cubic and tension families over at least two segments.
#[derive(Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct SplinePlan {
    /// The scheme the bands were written for.
    scheme: Interpolation,
    /// The pillar year fractions the plan was built over.
    taus: Vec<f64>,
    /// `1 / h_i` per segment: the divided differences' divisors.
    inv_h: Vec<f64>,
    /// The interior system, end conditions folded in, eliminated.
    system: Thomas,
    /// How the end knots are closed.
    ends: SplineEnds,
}

impl std::fmt::Debug for SplinePlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SplinePlan")
            .field("scheme", &self.scheme)
            .field("pillars", &self.taus.len())
            .finish_non_exhaustive()
    }
}

/// A tridiagonal matrix after the passive half of the Thomas algorithm: what
/// is left to do for a right-hand side is one forward sweep over these
/// divisors and one back substitution.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Thomas {
    /// The subdiagonal; `sub[0]` is unused.
    sub: Vec<f64>,
    /// The superdiagonal, eliminated.
    sup_p: Vec<f64>,
    /// `1 / denom_i`, each row's divisor after elimination.
    inv_denom: Vec<f64>,
}

impl Thomas {
    /// Eliminates the matrix with bands `sub`, `diag` and `sup` — `sub[0]`
    /// and `sup[n − 1]` unused. Pivotless, so the diagonal must stay away
    /// from zero through the sweep.
    fn eliminate(sub: &[f64], diag: &[f64], sup: &[f64]) -> Self {
        let n = diag.len();
        debug_assert!(n > 0 && sub.len() == n && sup.len() == n);
        let mut sup_p = vec![0.0_f64; n];
        let mut inv_denom = vec![0.0_f64; n];
        let mut denom = diag[0];
        sup_p[0] = sup[0] / denom;
        inv_denom[0] = 1.0 / denom;
        for i in 1..n {
            denom = diag[i] - sub[i] * sup_p[i - 1];
            sup_p[i] = sup[i] / denom;
            inv_denom[i] = 1.0 / denom;
        }
        Self {
            sub: sub.to_vec(),
            sup_p,
            inv_denom,
        }
    }

    /// `x` with `A x = d`, in the mode: the active forward sweep over the
    /// passive divisors, then the back substitution.
    #[cfg(test)]
    fn solve<R: Scalar>(&self, d: &[R]) -> Vec<R> {
        let mut x = d.to_vec();
        self.solve_in_place(&mut x);
        x
    }

    /// The solve over `x`, which holds the right-hand side and is left
    /// holding the solution: each row overwrites its own right-hand side
    /// once the sweep has read it, in the same operations a separate output
    /// would take.
    fn solve_in_place<R: Scalar>(&self, x: &mut [R]) {
        let n = self.inv_denom.len();
        debug_assert_eq!(x.len(), n);
        x[0] = x[0] * self.inv_denom[0];
        for i in 1..n {
            let prev = x[i - 1];
            x[i] = (x[i] - prev * self.sub[i]) * self.inv_denom[i];
        }
        for i in (0..n - 1).rev() {
            let next = x[i + 1];
            x[i] = x[i] - next * self.sup_p[i];
        }
    }
}

/// A spline's end conditions, as the constants its solve reads.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
enum SplineEnds {
    /// Both end second derivatives are zero.
    Natural,
    /// Stated end slopes: `z0 = (d0 − left − A0·z1)/B0` and its mirror.
    Clamped {
        left: f64,
        right: f64,
        /// `A0/B0` and `A_last/B_last`, the right-hand side's corrections.
        fold: (f64, f64),
        /// `−A0` and `−A_last`.
        neg_a: (f64, f64),
        /// `1/B0` and `1/B_last`.
        inv_b: (f64, f64),
    },
    /// The third derivative continuous across the first and last interior
    /// knots: each end value from its two neighbours.
    NotAKnot {
        /// `(h0+h1)/h1` and `h0/h1`.
        first: (f64, f64),
        /// `(h_{s−2}+h_{s−1})/h_{s−2}` and `h_{s−1}/h_{s−2}`.
        last: (f64, f64),
    },
}

impl SplinePlan {
    /// The plan of `scheme` over `taus`, or `None` for fewer than two
    /// segments, where there is no system to solve.
    pub(crate) fn new(scheme: Interpolation, taus: &[f64]) -> Option<Self> {
        let ks = knots(taus);
        let n = ks.len(); // knot count
        let seg = n - 1; // segment count
        if seg < 2 {
            return None;
        }
        let h: Vec<f64> = (0..seg).map(|i| ks[i + 1] - ks[i]).collect();
        let inv_h: Vec<f64> = (0..seg).map(|i| 1.0 / (ks[i + 1] - ks[i])).collect();

        // Not-a-knot needs three segments to be determined; with fewer, its
        // conditions are vacuous and it reads as natural. Documented on the
        // variant and covered by a test.
        let not_a_knot = matches!(scheme, Interpolation::NotAKnotCubic) && seg >= 3;

        // The unknowns are the interior second derivatives. An end condition is
        // an expression for the end knot's own value in terms of its neighbours,
        // which folds into the first or last interior row and is then substituted
        // back. Solving the interior alone keeps one banded system for every end
        // condition, and — unlike carrying the end rows in the matrix — keeps the
        // diagonal away from zero, which the pivotless Thomas sweep needs.
        let m = n - 2;
        let mut sub = vec![0.0; m];
        let mut diag = vec![0.0; m];
        let mut sup = vec![0.0; m];
        for k in 0..m {
            let i = k + 1; // knot index
            let (a_l, b_l) = band(scheme, h[i - 1]);
            let (a_r, b_r) = band(scheme, h[i]);
            sub[k] = if k == 0 { 0.0 } else { a_l };
            diag[k] = b_l + b_r;
            sup[k] = if k + 1 == m { 0.0 } else { a_r };
        }

        let (a0, b0) = band(scheme, h[0]);
        let (a_last, b_last) = band(scheme, h[seg - 1]);
        let ends = match scheme {
            Interpolation::ClampedCubic { left, right } => {
                // z0 = (d0 − left − A0·z1)/B0, and symmetrically at the far end.
                diag[0] -= a0 * a0 / b0;
                diag[m - 1] -= a_last * a_last / b_last;
                SplineEnds::Clamped {
                    left,
                    right,
                    fold: (a0 / b0, a_last / b_last),
                    neg_a: (-a0, -a_last),
                    inv_b: (1.0 / b0, 1.0 / b_last),
                }
            }
            _ if not_a_knot => {
                // z0 = ((h0+h1)·z1 − h0·z2)/h1, and symmetrically at the far end.
                diag[0] += a0 * (h[0] + h[1]) / h[1];
                sup[0] -= a0 * h[0] / h[1];
                diag[m - 1] += a_last * (h[seg - 2] + h[seg - 1]) / h[seg - 2];
                sub[m - 1] -= a_last * h[seg - 1] / h[seg - 2];
                SplineEnds::NotAKnot {
                    first: ((h[0] + h[1]) / h[1], h[0] / h[1]),
                    last: (
                        (h[seg - 2] + h[seg - 1]) / h[seg - 2],
                        h[seg - 1] / h[seg - 2],
                    ),
                }
            }
            // Natural ends: z0 and z_{n−1} are zero and drop out.
            _ => SplineEnds::Natural,
        };

        Some(Self {
            scheme,
            taus: taus.to_vec(),
            inv_h,
            system: Thomas::eliminate(&sub, &diag, &sup),
            ends,
        })
    }

    /// The plan a curve under `scheme` over `taus` keeps: one for the cubic
    /// and tension families over at least two segments, `None` for a scheme
    /// that solves no banded system.
    pub(crate) fn kept_for(scheme: Interpolation, taus: &[f64]) -> Option<Self> {
        match scheme {
            Interpolation::NaturalCubic
            | Interpolation::ClampedCubic { .. }
            | Interpolation::NotAKnotCubic
            | Interpolation::TensionSpline { .. } => Self::new(scheme, taus),
            _ => None,
        }
    }

    /// Whether this is the plan of `scheme` over `taus`.
    fn is_for(&self, scheme: Interpolation, taus: &[f64]) -> bool {
        self.scheme == scheme && self.taus == taus
    }

    /// The second derivatives at every knot for the ordinates `ys`, anchor
    /// first: the active half of the solve, over this plan's constants.
    pub(crate) fn solve<R: Scalar>(&self, ys: &[R]) -> Vec<R> {
        let mut z = vec![R::additive_identity(); self.inv_h.len() + 1];
        self.solve_into(ys, &mut z);
        z
    }

    /// [`solve`](Self::solve) into a shared list, written where it is
    /// allocated: what a curve view keeps, so a copy of the view shares it.
    pub(crate) fn solve_shared<R: Scalar>(&self, ys: &[R]) -> Arc<[R]> {
        let mut z: Arc<[R]> = (0..=self.inv_h.len())
            .map(|_| R::additive_identity())
            .collect();
        self.solve_into(ys, Arc::get_mut(&mut z).expect("just built, so unique"));
        z
    }

    /// [`solve`](Self::solve) into `z`, one zero per knot on entry.
    fn solve_into<R: Scalar>(&self, ys: &[R], z: &mut [R]) {
        let seg = self.inv_h.len();
        let n = seg + 1;
        let m = n - 2;
        // The divided differences `d_i = (y_{i+1} − y_i)/h_i`, written into
        // the output's first `seg` slots: the one list this solve allocates.
        let ordinate = |i: usize| {
            if i == 0 {
                R::additive_identity()
            } else {
                ys[i - 1]
            }
        };
        debug_assert_eq!(z.len(), n);
        for (i, slot) in z[..seg].iter_mut().enumerate() {
            *slot = (ordinate(i + 1) - ordinate(i)) * self.inv_h[i];
        }
        // The two the end conditions read again, kept before they are
        // overwritten.
        let (d_first, d_last) = (z[0], z[seg - 1]);

        // The right-hand side, then the end conditions' corrections to its
        // first and last rows — in that order, so an active mode records the
        // statements in the order the solve has always recorded them. Row
        // `k` is `d_{k+1} − d_k`, written over `d_{k+1}` with `d_k` carried,
        // so the interior of the output holds it and the tridiagonal solve
        // then runs there in place.
        let mut prev = d_first;
        for slot in &mut z[1..=m] {
            let next = *slot;
            *slot = next - prev;
            prev = next;
        }
        z[0] = R::additive_identity();
        let rhs = &mut z[1..=m];
        if let SplineEnds::Clamped {
            left, right, fold, ..
        } = &self.ends
        {
            rhs[0] = rhs[0] - (d_first - *left) * fold.0;
            rhs[m - 1] = rhs[m - 1] + (d_last - *right) * fold.1;
        }
        self.system.solve_in_place(rhs);
        match &self.ends {
            SplineEnds::Clamped {
                left,
                right,
                neg_a,
                inv_b,
                ..
            } => {
                z[0] = (z[1] * neg_a.0 + (d_first - *left)) * inv_b.0;
                z[n - 1] = (z[m] * neg_a.1 - (d_last - *right)) * inv_b.1;
            }
            SplineEnds::NotAKnot { first, last } => {
                z[0] = (z[1] * first.0) - (z[2] * first.1);
                z[n - 1] = (z[m] * last.0) - (z[m - 1] * last.1);
            }
            SplineEnds::Natural => {}
        }
    }
}

/// The spline's value on the segment `hi` ends, given the solved second
/// derivatives.
fn spline_value<R: Scalar>(
    scheme: Interpolation,
    taus: &[f64],
    ordinate: impl Fn(usize) -> R,
    z: &[R],
    hi: usize,
    tau: f64,
) -> R {
    let (t0, t1) = (knot(taus, hi), knot(taus, hi + 1));
    let (y0, y1) = (ordinate(hi), ordinate(hi + 1));
    let (z0, z1) = (z[hi], z[hi + 1]);
    let h = t1 - t0;
    let u = tau - t0;
    if let Interpolation::TensionSpline { sigma } = scheme {
        let inv = 1.0 / (sigma * sigma);
        let (r_left, r_right) = (sinh_ratio(sigma, h - u, h), sinh_ratio(sigma, u, h));
        return (z0 * (r_left * inv))
            + (z1 * (r_right * inv))
            + ((y0 - z0 * inv) * ((h - u) / h))
            + ((y1 - z1 * inv) * (u / h));
    }
    // Every cubic family shares one segment form; only the solved second
    // derivatives differ.
    let d = (y1 - y0) * (1.0 / h);
    let linear = d - (z0 * (2.0 * h / 6.0) + z1 * (h / 6.0));
    y0 + linear * u + z0 * (u * u / 2.0) + (z1 - z0) * (u * u * u / (6.0 * h))
}

// --- the monotone schemes -------------------------------------------------------
//
// Every one of these estimates its shape parameters from *comparisons between
// ordinates* — a sign test, an absolute difference, a harmonic mean that
// collapses at a turning point. Each is piecewise smooth in the ordinates, so
// each is solved in the mode with its branch chosen on the passive values: the
// value is the one the comparison always gave, and the recorded adjoint is the
// derivative of the branch in force — exact everywhere except on the
// measure-zero set where a branch switches, where it is the one-sided
// derivative of the branch the passive value selects.

/// The knot ordinates in the mode: the anchor's zero, then the pillars'.
fn anchored<R: Scalar>(ys: &[R]) -> Vec<R> {
    let mut v = Vec::with_capacity(ys.len() + 1);
    v.push(R::additive_identity());
    v.extend_from_slice(ys);
    v
}

/// The knot ordinates in zero-rate space: each pillar's `−y/τ`, and the
/// anchor's taken as the first pillar's, where `0/0` leaves it undefined.
fn zero_rates<R: Scalar>(taus: &[f64], ys: &[R]) -> Vec<R> {
    let mut zs = Vec::with_capacity(ys.len() + 1);
    zs.push(-ys[0] / taus[0]);
    zs.extend(ys.iter().zip(taus).map(|(y, t)| -*y / *t));
    zs
}

/// `|x|`, the sign read on the passive value.
fn magnitude<R: Scalar>(x: R) -> R {
    if x.value() < 0.0 { -x } else { x }
}

/// Secant slopes over the knot sequence.
fn secants<R: Scalar>(ks: &[f64], y: &[R]) -> Vec<R> {
    (0..ks.len() - 1)
        .map(|i| (y[i + 1] - y[i]) / (ks[i + 1] - ks[i]))
        .collect()
}

/// Knot slopes for the Hermite-based monotone schemes.
fn hermite_slopes<R: Scalar>(scheme: Interpolation, ks: &[f64], y: &[R]) -> Vec<R> {
    let n = ks.len();
    let seg = n - 1;
    let h: Vec<f64> = (0..seg).map(|i| ks[i + 1] - ks[i]).collect();
    let d = secants(ks, y);
    let mut m = vec![R::additive_identity(); n];
    if seg == 1 {
        return vec![d[0]; n];
    }
    // A turning point: neighbouring secants of opposite sign, or one flat.
    let turns = |a: R, b: R| a.value() * b.value() <= 0.0;
    match scheme {
        Interpolation::Akima => {
            // Akima reads two secants either side, so the ends are extended by
            // linear extrapolation of the secants — the standard construction.
            let mut e = vec![R::additive_identity(); seg + 4];
            e[2..seg + 2].copy_from_slice(&d);
            e[1] = e[2] * 2.0 - e[3];
            e[0] = e[1] * 2.0 - e[2];
            e[seg + 2] = e[seg + 1] * 2.0 - e[seg];
            e[seg + 3] = e[seg + 2] * 2.0 - e[seg + 1];
            for (i, slope) in m.iter_mut().enumerate() {
                let (a, b) = (magnitude(e[i + 3] - e[i + 2]), magnitude(e[i + 1] - e[i]));
                *slope = if a.value() + b.value() < 1e-14 {
                    (e[i + 1] + e[i + 2]) * 0.5
                } else {
                    (a * e[i + 1] + b * e[i + 2]) / (a + b)
                };
            }
        }
        Interpolation::Kruger => {
            for i in 1..n - 1 {
                m[i] = if turns(d[i - 1], d[i]) {
                    R::additive_identity()
                } else {
                    R::from(2.0) / (R::from(1.0) / d[i - 1] + R::from(1.0) / d[i])
                };
            }
            // Kruger's end rule, chosen so the end segment keeps the shape the
            // interior slope implies.
            m[0] = d[0] * 1.5 - m[1] * 0.5;
            m[n - 1] = d[seg - 1] * 1.5 - m[n - 2] * 0.5;
        }
        Interpolation::MonotonicNaturalCubic => {
            // The natural spline's slope at each knot, from its second
            // derivatives, then Hyman's monotonicity filter on those slopes.
            let c = second_derivatives(Interpolation::NaturalCubic, &ks[1..], &y[1..]);
            for i in 0..seg {
                m[i] = d[i] - (c[i] * 2.0 + c[i + 1]) * (h[i] / 6.0);
            }
            m[seg] = d[seg - 1] + (c[seg - 1] + c[seg] * 2.0) * (h[seg - 1] / 6.0);
            hyman_filter(&mut m, &d, &h);
        }
        // Fritsch-Carlson, the PCHIP construction.
        _ => {
            for i in 1..n - 1 {
                m[i] = if turns(d[i - 1], d[i]) {
                    R::additive_identity()
                } else {
                    let w1 = 2.0 * h[i] + h[i - 1];
                    let w2 = h[i] + 2.0 * h[i - 1];
                    R::from(w1 + w2) / (R::from(w1) / d[i - 1] + R::from(w2) / d[i])
                };
            }
            let end = |dd0: R, dd1: R, h0: f64, h1: f64| -> R {
                let raw = (dd0 * (2.0 * h0 + h1) - dd1 * h0) / (h0 + h1);
                if raw.value() * dd0.value() <= 0.0 {
                    R::additive_identity()
                } else if dd0.value() * dd1.value() <= 0.0
                    && raw.value().abs() > 3.0 * dd0.value().abs()
                {
                    dd0 * 3.0
                } else {
                    raw
                }
            };
            m[0] = end(d[0], d[1], h[0], h[1]);
            m[n - 1] = end(d[seg - 1], d[seg - 2], h[seg - 1], h[seg - 2]);
        }
    }
    m
}

/// `t` with its magnitude capped at `bound`'s, its sign kept.
fn capped<R: Scalar>(t: R, bound: R) -> R {
    let b = bound.value().abs();
    if t.value().abs() <= b {
        t
    } else if t.value() > 0.0 {
        magnitude(bound)
    } else {
        -magnitude(bound)
    }
}

/// Hyman's monotonicity filter over knot slopes `m`, given the secants `s`
/// and spacings `h`, the branches chosen on passive values so every mode differentiates the slopes it keeps.
fn hyman_filter<R: Scalar>(m: &mut [R], s: &[R], h: &[f64]) {
    let n = m.len();
    for i in 0..n {
        let correction = if i == 0 || i == n - 1 {
            let sec = if i == 0 { s[0] } else { s[n - 2] };
            if m[i].value() * sec.value() > 0.0 {
                capped(m[i], sec * 3.0)
            } else {
                R::additive_identity()
            }
        } else {
            let pm = (s[i - 1] * h[i] + s[i] * h[i - 1]) / (h[i - 1] + h[i]);
            let mut bound = [s[i - 1], s[i], pm]
                .iter()
                .map(|v| magnitude(*v))
                .fold(None::<R>, |acc, v| match acc {
                    Some(a) if a.value() <= v.value() => Some(a),
                    _ => Some(v),
                })
                .expect("three candidates")
                * 3.0;
            let raise = |bound: R, p: R| {
                let floor = if magnitude(pm).value() <= magnitude(p).value() {
                    magnitude(pm)
                } else {
                    magnitude(p)
                } * 1.5;
                if floor.value() > bound.value() {
                    floor
                } else {
                    bound
                }
            };
            if i > 1 && (s[i - 1] - s[i - 2]).value() * (s[i] - s[i - 1]).value() > 0.0 {
                let pd = (s[i - 1] * (2.0 * h[i - 1] + h[i - 2]) - s[i - 2] * h[i - 1])
                    / (h[i - 2] + h[i - 1]);
                if pm.value() * pd.value() > 0.0 && pm.value() * (s[i - 1] - s[i - 2]).value() > 0.0
                {
                    bound = raise(bound, pd);
                }
            }
            if i < n - 2 && (s[i] - s[i - 1]).value() * (s[i + 1] - s[i]).value() > 0.0 {
                let pu = (s[i] * (2.0 * h[i] + h[i + 1]) - s[i + 1] * h[i]) / (h[i] + h[i + 1]);
                if pm.value() * pu.value() > 0.0 && -pm.value() * (s[i] - s[i - 1]).value() > 0.0 {
                    bound = raise(bound, pu);
                }
            }
            if m[i].value() * pm.value() > 0.0 {
                capped(m[i], bound)
            } else {
                R::additive_identity()
            }
        };
        m[i] = correction;
    }
}

/// Hagan-West knot forwards, collared for monotonicity.
///
/// The curve stores `ln DF`, so the discrete forward over a segment is the
/// negated secant slope: `−(y_{i+1} − y_i)/h`. The positivity collar of the
/// original paper is **not** applied — it assumes positive rates, and a
/// log-discount curve admits negative forwards — so what is enforced here is
/// the monotonicity half of monotone-convex.
fn hagan_west_forwards<R: Scalar>(ks: &[f64], y: &[R]) -> Vec<R> {
    let n = ks.len();
    let seg = n - 1;
    let h: Vec<f64> = (0..seg).map(|i| ks[i + 1] - ks[i]).collect();
    let fd: Vec<R> = secants(ks, y).into_iter().map(|d| -d).collect();
    let mut f = vec![R::additive_identity(); n];
    if seg == 1 {
        return vec![fd[0]; n];
    }
    for i in 1..n - 1 {
        f[i] = (fd[i - 1] * h[i] + fd[i] * h[i - 1]) / (h[i - 1] + h[i]);
    }
    f[0] = fd[0] - (f[1] - fd[0]) * 0.5;
    f[n - 1] = fd[seg - 1] - (f[n - 2] - fd[seg - 1]) * 0.5;
    f
}

/// `∫₀ˣ G`, where `G` is Hagan-West's shape function on one segment with
/// `G(0) = g0`, `G(1) = g1` and `∫₀¹ G = 0`.
///
/// The four branches are the paper's regions: the plain quadratic where it is
/// already monotone, and three repairs that flatten part of the segment and
/// bend the rest, meeting at an interior break `η`. The region is chosen on
/// the passive `g0`, `g1`; the chosen region, its break included, is
/// evaluated in the mode.
fn hagan_west_integral<R: Scalar>(g0: R, g1: R, x: f64) -> R {
    let one = R::from(1.0);
    let cube = |z: R| z * z * z;
    // The repairs meet at an interior break `eta`, and a break can land on
    // either end of the segment — a flat part of zero width. Both helpers
    // return zero for that case rather than dividing by it.
    let head = |a: R, b: R, eta: R, t: f64| -> R {
        if eta.value() <= 1e-12 {
            return R::additive_identity();
        }
        let t = if t < eta.value() { R::from(t) } else { eta };
        b * t + (a - b) * (eta / 3.0) * (one - cube((eta - t) / eta))
    };
    let tail = |b: R, c: R, eta: R, t: f64| -> R {
        let w = one - eta;
        if t <= eta.value() || w.value() <= 1e-12 {
            return R::additive_identity();
        }
        let run = R::from(t) - eta;
        b * run + (c - b) * (w / 3.0) * cube(run / w)
    };
    let (p0, p1) = (g0.value(), g1.value());

    // Region (i): the unrepaired quadratic is already monotone.
    let region_one = (p0 >= 0.0 && -0.5 * p0 >= p1 && p1 >= -2.0 * p0)
        || (p0 <= 0.0 && -0.5 * p0 <= p1 && p1 <= -2.0 * p0);
    if region_one {
        return g0 * (x - 2.0 * x * x + x * x * x) + g1 * (x * x * x - x * x);
    }
    // Region (ii): flat at g0, then bending to g1.
    if (p0 < 0.0 && p1 > -2.0 * p0) || (p0 > 0.0 && p1 < -2.0 * p0) {
        let eta = (g1 + g0 * 2.0) / (g1 - g0);
        return head(g0, g0, eta, x) + tail(g0, g1, eta, x);
    }
    // Region (iii): bending from g0, then flat at g1.
    let region_three = (p0 > 0.0 && p1 <= 0.0 && p1 > -0.5 * p0)
        || (p0 < 0.0 && p1 >= 0.0 && p1 < -0.5 * p0)
        || (p0 > 0.0 && p1 > 0.0 && p1 < -0.5 * p0)
        || (p0 < 0.0 && p1 < 0.0 && p1 > -0.5 * p0);
    if region_three {
        let eta = g1 * 3.0 / (g1 - g0);
        let flat = if x > eta.value() {
            g1 * (R::from(x) - eta)
        } else {
            R::additive_identity()
        };
        return head(g0, g1, eta, x) + flat;
    }
    // Region (iv): both halves bend towards a common interior level.
    if (p0 + p1).abs() < 1e-14 {
        return R::additive_identity();
    }
    let eta = g1 / (g1 + g0);
    let a = -(g0 * g1) / (g0 + g1);
    // `tail` already carries the level `a` across its own span, so the flat
    // term is not added again here.
    head(g0, a, eta, x) + tail(a, g1, eta, x)
}

/// A monotone scheme's value on the located segment, its shape parameters
/// live in the mode.
fn monotone_value<R: Scalar>(
    scheme: Interpolation,
    taus: &[f64],
    ordinate: impl Fn(usize) -> R,
    coeffs: &[R],
    hi: usize,
    tau: f64,
) -> R {
    let (t0, t1) = (knot(taus, hi), knot(taus, hi + 1));
    let h = t1 - t0;
    let x = (tau - t0) / h;
    if matches!(scheme, Interpolation::MonotoneConvex) {
        // ln DF(τ) = ln DF(τ_i) − ∫ f.
        let (f0, f1) = (coeffs[hi], coeffs[hi + 1]);
        let fd = -((ordinate(hi + 1) - ordinate(hi)) / h);
        let integral = fd * x + hagan_west_integral(f0 - fd, f1 - fd, x);
        return ordinate(hi) - integral * h;
    }
    // Cubic Hermite over the knot slopes.
    let (y0, y1) = (ordinate(hi), ordinate(hi + 1));
    let (m0, m1) = (coeffs[hi], coeffs[hi + 1]);
    let (x2, x3) = (x * x, x * x * x);
    let h00 = 2.0 * x3 - 3.0 * x2 + 1.0;
    let h10 = x3 - 2.0 * x2 + x;
    let h01 = -2.0 * x3 + 3.0 * x2;
    let h11 = x3 - x2;
    y0 * h00 + y1 * h01 + (m0 * h10 + m1 * h11) * h
}

impl std::fmt::Display for Interpolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::str::FromStr for Interpolation {
    type Err = crate::VocabularyParseError;

    /// [`Interpolation::from_code`] under the standard trait, so a scheme
    /// parses as every other vocabulary does.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_code(s)
    }
}

#[cfg(test)]
mod tests {

    /// Kruger's cubic on the zero rate, the rate at the reference set to the
    /// first node's, on Act/365F nodes whose zero rate turns. The expected
    /// values were computed outside this library from the scheme's definition
    /// and recorded here; their generator is not part of the repository.
    #[test]
    fn kruger_zero_matches_an_independent_cubic_zero_curve() {
        use super::Interpolation;
        let taus = [
            0.249_315_068_493_150_7,
            0.498_630_136_986_301_4,
            1.0,
            2.0,
            3.0,
            5.0,
            7.0,
            10.0,
        ];
        let zs = [0.030, 0.031, 0.0325, 0.034, 0.0345, 0.036, 0.0355, 0.037];
        let ys: Vec<f64> = taus.iter().zip(zs).map(|(t, z)| -t * z).collect();
        let reference = [
            (0.1, -0.002_999_999_999_999_975_3),
            (0.4, -0.012_212_335_291_976_241),
            (0.75, -0.023_881_278_542_741_7),
            (1.5, -0.050_109_032_846_715_335),
            (2.5, -0.085_671_875_000_000_02),
            (4.0, -0.141_600_000_000_000_03),
            (6.0, -0.214_500_000_000_000_02),
            (8.5, -0.305_734_374_999_999_9),
        ];
        for (at, expected) in reference {
            let got = Interpolation::KrugerZero
                .read_log_df(&taus, &ys, at)
                .expect("reads");
            assert!(
                (got - expected).abs() < 1e-15,
                "{at}: {got} against {expected}"
            );
        }
    }

    /// The monotonic natural cubic on the log discount factor, on knots whose
    /// log discount factor turns, so the Hyman filter bites: the unfiltered
    /// natural spline misses these by up to 4.5e-3. The expected values were
    /// computed outside this library from the scheme's definition and
    /// recorded here; their generator is not part of the repository.
    #[test]
    fn monotonic_natural_cubic_matches_independent_values() {
        let taus = [0.25, 0.5, 1.0, 2.0, 3.0, 5.0, 7.0, 10.0];
        let ys = [-0.01, -0.012, -0.011, -0.06, -0.061, -0.15, -0.16, -0.30];
        let reference = [
            (0.1, -0.004_648_434_117_797_729),
            (0.3, -0.010_976_000_000_000_034),
            (0.7, -0.011_360_000_000_000_044),
            (1.5, -0.035_875_000_000_000_04),
            (2.5, -0.060_499_999_999_999_97),
            (4.0, -0.102_500_000_000_000_09),
            (6.0, -0.156_349_184_569_825_88),
        ];
        for (tau, want) in reference {
            let got: f64 = Interpolation::MonotonicNaturalCubic.log_df(&taus, &ys, tau);
            assert!((got - want).abs() < 1e-14, "{tau}: {got} against {want}");
        }
    }

    use super::{Interpolation, Thomas};

    fn taus() -> Vec<f64> {
        vec![1.0, 2.0, 5.0]
    }
    fn ys() -> Vec<f64> {
        vec![-0.03, -0.065, -0.18]
    }

    // Every scheme reproduces the pillars it was built from. A scheme that does
    // not is not an interpolation.
    #[test]
    fn every_scheme_reproduces_its_pillars() {
        for s in Interpolation::ALL {
            for (i, t) in taus().iter().enumerate() {
                let got: f64 = s.log_df(&taus(), &ys(), *t);
                assert!(
                    (got - ys()[i]).abs() < 1e-12,
                    "{s} at pillar {i}: {got} vs {}",
                    ys()[i]
                );
            }
        }
    }

    // And every scheme holds the last segment's forward past the last pillar:
    // the curve keeps discounting, at the rate it last showed.
    #[test]
    fn every_scheme_holds_the_forward_flat_past_the_last_pillar() {
        // The last segment runs 2y → 5y, from −0.065 to −0.18.
        let forward = (0.18 - 0.065) / 3.0;
        for s in Interpolation::ALL {
            let at_end: f64 = s.log_df(&taus(), &ys(), 5.0);
            assert!(
                (at_end - (-0.18)).abs() < 1e-15,
                "{s} at the pillar: {at_end}"
            );
            for tau in [6.0, 40.0] {
                let got: f64 = s.log_df(&taus(), &ys(), tau);
                let want = -0.18 - forward * (tau - 5.0);
                assert!((got - want).abs() < 1e-14, "{s} at {tau}: {got} vs {want}");
            }
        }
    }

    // One pillar: the segment starts at the anchor, so the forward held past
    // it is the pillar's own zero rate, and the curve is flat in zero rate.
    #[test]
    fn a_single_pillar_extends_at_its_zero_rate() {
        for s in Interpolation::ALL {
            if s.is_global() {
                continue;
            }
            let got: f64 = s.log_df(&[2.0], &[-0.08], 10.0);
            assert!((got - (-0.40)).abs() < 1e-15, "{s} gave {got}");
        }
    }

    // The schemes are genuinely different between pillars — otherwise the choice
    // is decoration and the harness's scheme axis is measuring nothing.
    #[test]
    fn the_schemes_differ_between_pillars() {
        let at = 3.5;
        let mut seen: Vec<(Interpolation, f64)> = Vec::new();
        for s in Interpolation::ALL {
            seen.push((s, s.log_df(&taus(), &ys(), at)));
        }
        // Backward-flat holds the right pillar's zero rate, forward-flat the
        // left pillar's log-DF, and neither coincides with the smooth schemes.
        let by = |k: Interpolation| seen.iter().find(|(s, _)| *s == k).expect("present").1;
        assert!((by(Interpolation::BackwardFlat) - (-(0.18 / 5.0) * at)).abs() < 1e-15);
        assert!((by(Interpolation::ForwardFlat) - (-0.065)).abs() < 1e-15);
        let ll = by(Interpolation::LogLinear);
        let lz = by(Interpolation::LinearZero);
        let bf = by(Interpolation::BackwardFlat);
        assert!(ll != lz, "log-linear and linear-zero collapsed at {at}");
        assert!(bf != ll && bf != lz, "backward-flat collapsed at {at}");
        for v in [ll, lz] {
            assert!(v < -0.065 && v > -0.18, "{v} is outside its own segment");
        }
    }

    // Backward-flat is exact at the anchor: log-DF 0 at τ = 0, so a curve read
    // under it discounts to exactly 1 at its reference date.
    #[test]
    fn backward_flat_is_exact_at_the_anchor() {
        let got: f64 = Interpolation::BackwardFlat.log_df(&taus(), &ys(), 0.0);
        assert_eq!(got, 0.0, "the anchor must be exact, got {got}");
    }

    // Inside a segment the backward-flat instantaneous forward is the right
    // pillar's zero rate — flat and nonzero, not zero with Dirac jumps.
    #[test]
    fn backward_flat_forwards_are_flat_and_nonzero_inside_a_segment() {
        let z_right = 0.18 / 5.0;
        let (a, b) = (2.5, 4.5); // both inside the (2, 5] segment
        let ya: f64 = Interpolation::BackwardFlat.log_df(&taus(), &ys(), a);
        let yb: f64 = Interpolation::BackwardFlat.log_df(&taus(), &ys(), b);
        let fwd = (ya - yb) / (b - a);
        assert!(
            (fwd - z_right).abs() < 1e-12,
            "segment forward {fwd} vs the right pillar's zero rate {z_right}"
        );
    }

    // On the first segment there is one pillar and the anchor, so linear-zero
    // and log-linear are the same straight line.
    #[test]
    fn linear_zero_agrees_with_log_linear_on_the_first_segment() {
        for at in [0.1, 0.5, 0.9] {
            let a: f64 = Interpolation::LogLinear.log_df(&taus(), &ys(), at);
            let b: f64 = Interpolation::LinearZero.log_df(&taus(), &ys(), at);
            assert!((a - b).abs() < 1e-14, "at {at}: {a} vs {b}");
        }
    }

    // Every scheme in this module records exact adjoints — the monotone family
    // by solving its shape in the mode — so none refuses. The assertion is on
    // the *set*, so adding a refusing scheme is a decision someone has to make
    // here rather than a default they can drift into.
    #[test]
    fn no_scheme_refuses() {
        let refusing: Vec<&str> = Interpolation::ALL
            .iter()
            .filter(|s| s.adjoint_refusal().is_some())
            .map(|s| s.code())
            .collect();
        assert!(
            refusing.is_empty(),
            "the refusing set changed: {refusing:?}"
        );
    }

    #[test]
    fn codes_are_unique() {
        let mut codes: Vec<&str> = Interpolation::ALL.iter().map(|s| s.code()).collect();
        codes.sort_unstable();
        let n = codes.len();
        codes.dedup();
        assert_eq!(codes.len(), n, "two schemes share a code");
    }

    /// A hand-solved 4x4 system: the solver reproduces the arithmetic, not
    /// only its own properties.
    #[test]
    fn the_tridiagonal_solve_matches_a_hand_solution() {
        // [ 2 1 0 0 ] [x0]   [ 5]
        // [ 1 3 1 0 ] [x1] = [10]
        // [ 0 1 4 1 ] [x2]   [18]
        // [ 0 0 1 5 ] [x3]   [21]
        // Solution x = (1, 3, 4, 3.4) — verified by substitution below.
        let sub = [0.0, 1.0, 1.0, 1.0];
        let diag = [2.0, 3.0, 4.0, 5.0];
        let sup = [1.0, 1.0, 1.0, 0.0];
        let d = [5.0_f64, 10.0, 18.0, 21.0];
        let x = Thomas::eliminate(&sub, &diag, &sup).solve(&d);
        // Substitute back: A x must reproduce d.
        for i in 0..4 {
            let mut got = diag[i] * x[i];
            if i > 0 {
                got += sub[i] * x[i - 1];
            }
            if i + 1 < 4 {
                got += sup[i] * x[i + 1];
            }
            assert!((got - d[i]).abs() < 1e-12, "row {i}: {got} vs {}", d[i]);
        }
    }

    /// A larger diagonally-dominant system, against a dense Gaussian
    /// elimination written independently.
    #[test]
    #[allow(
        clippy::cast_precision_loss,
        reason = "loop indices of a nine-element fixture, built to give the two \
                  solves the same coefficients"
    )]
    fn the_tridiagonal_solve_matches_a_dense_reference() {
        let n = 9;
        let sub: Vec<f64> = (0..n)
            .map(|i| if i == 0 { 0.0 } else { -1.0 - 0.1 * i as f64 })
            .collect();
        let diag: Vec<f64> = (0..n).map(|i| 6.0 + 0.3 * i as f64).collect();
        let sup: Vec<f64> = (0..n)
            .map(|i| {
                if i + 1 == n {
                    0.0
                } else {
                    -2.0 + 0.05 * i as f64
                }
            })
            .collect();
        let d: Vec<f64> = (0..n)
            .map(|i| 1.0 + 0.7 * i as f64 - 0.03 * (i * i) as f64)
            .collect();

        // Dense Gaussian elimination with partial pivoting, written out.
        let mut a = vec![vec![0.0_f64; n]; n];
        for i in 0..n {
            a[i][i] = diag[i];
            if i > 0 {
                a[i][i - 1] = sub[i];
            }
            if i + 1 < n {
                a[i][i + 1] = sup[i];
            }
        }
        let mut b = d.clone();
        for col in 0..n {
            let piv = (col..n)
                .max_by(|p, q| a[*p][col].abs().total_cmp(&a[*q][col].abs()))
                .expect("nonempty");
            a.swap(col, piv);
            b.swap(col, piv);
            for row in col + 1..n {
                let f = a[row][col] / a[col][col];
                if f == 0.0 {
                    continue;
                }
                #[allow(
                    clippy::needless_range_loop,
                    reason = "row reduction over a column range; the index is the \
                              notation the elimination is written in"
                )]
                for k in col..n {
                    a[row][k] -= f * a[col][k];
                }
                b[row] -= f * b[col];
            }
        }
        let mut want = vec![0.0_f64; n];
        for i in (0..n).rev() {
            let mut acc = b[i];
            for k in i + 1..n {
                acc -= a[i][k] * want[k];
            }
            want[i] = acc / a[i][i];
        }

        let got = Thomas::eliminate(&sub, &diag, &sup).solve(&d);
        for i in 0..n {
            assert!(
                (got[i] - want[i]).abs() < 1e-10,
                "row {i}: {} vs {}",
                got[i],
                want[i]
            );
        }
    }

    /// A spline reproduces a straight line exactly: with ordinates on a line
    /// through the anchor, every scheme returns that line between pillars.
    #[test]
    fn a_spline_reproduces_a_straight_line() {
        let ts = [1.0_f64, 2.0, 3.0, 5.0, 8.0];
        let slope = -0.03;
        let ys: Vec<f64> = ts.iter().map(|t| slope * t).collect();
        for scheme in Interpolation::ALL {
            if !scheme.is_global() {
                continue;
            }
            // A clamped spline reproduces the line only when it is clamped to
            // the line's own slope; `ALL` carries representative ends.
            let scheme = match scheme {
                Interpolation::ClampedCubic { .. } => Interpolation::ClampedCubic {
                    left: slope,
                    right: slope,
                },
                other => other,
            };
            for at in [0.4_f64, 1.5, 2.7, 4.0, 6.5, 7.9] {
                let got: f64 = scheme.log_df(&ts, &ys, at);
                assert!(
                    (got - slope * at).abs() < 1e-9,
                    "{scheme} at {at}: {got} vs {}",
                    slope * at
                );
            }
        }
    }

    /// A natural cubic against a hand-computed value, so the solve is pinned
    /// to arithmetic and not only to its own properties.
    ///
    /// Knots (with the implicit anchor) are equally spaced at h = 1 with
    /// ordinates 0, 1, 0, so the system is one interior equation:
    /// `(h/3 + h/3)·z1 = d1 − d0 = (−1) − (1) = −2`, giving `z1 = −3` and
    /// `z0 = z2 = 0`. On the first segment
    /// `S(u) = 0 + (1 − 1·(0 + −3)/6)·u + 0 + (−3 − 0)/6·u³ = 1.5u − 0.5u³`.
    #[test]
    fn the_natural_cubic_matches_a_hand_solution() {
        let ts = [1.0_f64, 2.0];
        let ys = [1.0_f64, 0.0];
        for (u, want) in [
            (0.25_f64, 1.5 * 0.25 - 0.5 * 0.015_625),
            (0.5, 0.75 - 0.0625),
        ] {
            let got: f64 = Interpolation::NaturalCubic.log_df(&ts, &ys, u);
            assert!((got - want).abs() < 1e-12, "u={u}: {got} vs {want}");
        }
        // The second derivative solved at the middle knot is −3: read it back.
        let z: Vec<f64> = Interpolation::NaturalCubic.coefficients(&ts, &ys);
        assert_eq!(z.len(), 3);
        assert!((z[0]).abs() < 1e-12);
        assert!((z[1] + 3.0).abs() < 1e-12, "{}", z[1]);
        assert!((z[2]).abs() < 1e-12);
    }

    /// The tension spline is a strict generalisation: as sigma goes to zero it
    /// becomes the natural cubic, which is what one shared band system claims.
    #[test]
    fn a_vanishing_tension_is_the_natural_cubic() {
        let ts = [1.0_f64, 2.5, 4.0, 7.0];
        let ys = [-0.02_f64, -0.06, -0.10, -0.21];
        for at in [0.5_f64, 1.7, 3.0, 5.5, 6.9] {
            let cubic: f64 = Interpolation::NaturalCubic.log_df(&ts, &ys, at);
            let tension: f64 = Interpolation::TensionSpline { sigma: 1e-4 }.log_df(&ts, &ys, at);
            assert!(
                (cubic - tension).abs() < 1e-9,
                "at {at}: cubic {cubic} vs tension {tension}"
            );
        }
        // A large tension pulls towards the piecewise-linear reading. The
        // approach is asymptotic in sigma, not exact at any finite one, so the
        // test asserts both a bound and that raising sigma tightens it.
        for at in [1.7_f64, 3.0, 5.5] {
            let linear: f64 = Interpolation::LogLinear.log_df(&ts, &ys, at);
            let stiff: f64 = Interpolation::TensionSpline { sigma: 400.0 }.log_df(&ts, &ys, at);
            let stiffer: f64 = Interpolation::TensionSpline { sigma: 4000.0 }.log_df(&ts, &ys, at);
            assert!(
                (linear - stiff).abs() < 1e-4,
                "at {at}: linear {linear} vs stiff {stiff}"
            );
            assert!(
                (linear - stiffer).abs() < (linear - stiff).abs(),
                "at {at}: raising sigma must tighten the approach"
            );
        }
    }

    /// Not-a-knot needs three segments; with fewer it reads as natural, and
    /// the fallback is tested rather than merely documented.
    #[test]
    fn not_a_knot_falls_back_to_natural_below_three_segments() {
        // Two knots past the anchor is two segments.
        let ts = [1.0_f64, 2.0];
        let ys = [-0.02_f64, -0.05];
        for at in [0.3_f64, 1.4] {
            let nak: f64 = Interpolation::NotAKnotCubic.log_df(&ts, &ys, at);
            let nat: f64 = Interpolation::NaturalCubic.log_df(&ts, &ys, at);
            assert!((nak - nat).abs() < 1e-14, "at {at}: {nak} vs {nat}");
        }
        // With three segments it is its own scheme again.
        let ts3 = [1.0_f64, 2.0, 3.5];
        let ys3 = [-0.02_f64, -0.05, -0.11];
        let nak: f64 = Interpolation::NotAKnotCubic.log_df(&ts3, &ys3, 1.5);
        let nat: f64 = Interpolation::NaturalCubic.log_df(&ts3, &ys3, 1.5);
        assert!(
            (nak - nat).abs() > 1e-9,
            "not-a-knot should differ: {nak} vs {nat}"
        );
    }

    /// A clamped cubic honours the end slope it was given.
    #[test]
    fn a_clamped_cubic_meets_its_end_slopes() {
        let ts = [1.0_f64, 2.5, 4.0, 6.0];
        let ys = [-0.02_f64, -0.06, -0.10, -0.16];
        let (left, right) = (-0.05_f64, -0.01);
        let scheme = Interpolation::ClampedCubic { left, right };
        let eps = 1e-6;
        // Slope at the anchor, one-sided.
        let a: f64 = scheme.log_df(&ts, &ys, eps);
        assert!(
            ((a - 0.0) / eps - left).abs() < 1e-4,
            "left slope {}",
            a / eps
        );
        // Slope at the last pillar, one-sided from inside.
        let b1: f64 = scheme.log_df(&ts, &ys, 6.0 - 2.0 * eps);
        let b2: f64 = scheme.log_df(&ts, &ys, 6.0 - eps);
        assert!(
            ((b2 - b1) / eps - right).abs() < 1e-4,
            "right slope {}",
            (b2 - b1) / eps
        );
    }

    /// A scheme parameter that cannot work is refused, not clamped.
    #[test]
    fn degenerate_scheme_parameters_are_refused() {
        assert!(
            Interpolation::TensionSpline { sigma: 0.0 }
                .validate()
                .is_err()
        );
        assert!(
            Interpolation::TensionSpline { sigma: -1.0 }
                .validate()
                .is_err()
        );
        assert!(
            Interpolation::TensionSpline { sigma: f64::NAN }
                .validate()
                .is_err()
        );
        assert!(
            Interpolation::ClampedCubic {
                left: f64::INFINITY,
                right: 0.0
            }
            .validate()
            .is_err()
        );
        assert!(
            Interpolation::TensionSpline { sigma: 2.0 }
                .validate()
                .is_ok()
        );
        assert!(Interpolation::NaturalCubic.validate().is_ok());
    }

    /// The property each monotone scheme is chosen for: on ordinates that only
    /// decrease, the interpolant only decreases — including on the shape where
    /// a natural cubic overshoots.
    #[test]
    fn the_monotone_schemes_do_not_overshoot() {
        // A step-like set: flat, then a sharp drop, then flat. A cubic through
        // this rings; a monotone scheme must not.
        let ts = [1.0_f64, 2.0, 3.0, 4.0, 5.0, 6.0];
        let ys = [-0.01_f64, -0.011, -0.012, -0.30, -0.301, -0.302];
        let monotone = [
            Interpolation::MonotoneConvex,
            Interpolation::MonotoneCubic,
            Interpolation::Akima,
            Interpolation::Kruger,
        ];
        let sample: Vec<f64> = (1..=120).map(|k| f64::from(k) * 6.0 / 121.0).collect();
        for scheme in monotone {
            let mut prev = f64::INFINITY;
            for at in &sample {
                let got: f64 = scheme.log_df(&ts, &ys, *at);
                assert!(
                    got <= prev + 1e-12,
                    "{scheme} rose at {at}: {got} after {prev}"
                );
                prev = got;
            }
        }
        // The natural cubic is the contrast: it overshoots on this very shape,
        // which is what makes the monotone family worth having.
        let mut rose = false;
        let mut prev = f64::INFINITY;
        for at in &sample {
            let got: f64 = Interpolation::NaturalCubic.log_df(&ts, &ys, *at);
            if got > prev + 1e-9 {
                rose = true;
            }
            prev = got;
        }
        assert!(rose, "the natural cubic was expected to overshoot here");
    }

    /// The invariant that makes Hagan-West reproduce its pillars: the shape
    /// function integrates to zero over every segment, in every region.
    #[test]
    fn the_hagan_west_shape_integrates_to_zero() {
        let grid = [
            -3.0_f64, -2.0, -1.5, -1.0, -0.5, -0.25, 0.0, 0.25, 0.5, 1.0, 1.5, 2.0, 3.0,
        ];
        for g0 in grid {
            for g1 in grid {
                let total = super::hagan_west_integral(g0, g1, 1.0);
                assert!(
                    total.abs() < 1e-12,
                    "g0={g0} g1={g1}: integral {total}, not zero"
                );
            }
        }
    }
}
