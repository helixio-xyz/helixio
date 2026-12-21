//! Credit vol: the Black volatility of a forward CDS spread by option expiry,
//! quoted per credit name — a single name's entity or an index's code — and
//! stored beside its survival curve.
//!
//! Lifted like every other market input: each quoted vol is a parameter of
//! the risk vector, so a CDS option's vega is read off the same adjoint pass
//! as its CS01, bucketed by expiry.

use std::borrow::Cow;
use std::fmt;

use crate::core::scalar::Scalar;

/// A credit vol surface that cannot be built as specified.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum CreditVolError {
    /// No points.
    Empty,
    /// An expiry not strictly increasing and positive, in years.
    Expiry(f64),
    /// A vol that is not finite and strictly positive.
    Vol(f64),
    /// Lifted parameters whose count is not the surface's point count.
    ParameterCount {
        /// The surface's point count.
        expected: usize,
        /// The count given.
        given: usize,
    },
}

impl fmt::Display for CreditVolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CreditVolError::Empty => write!(f, "a credit vol surface needs a point"),
            CreditVolError::Expiry(t) => {
                write!(
                    f,
                    "expiry {t} must be positive and strictly increasing, in years"
                )
            }
            CreditVolError::Vol(v) => write!(f, "credit vol {v} must be finite and positive"),
            CreditVolError::ParameterCount { expected, given } => write!(
                f,
                "a credit vol surface of {expected} points was given {given} parameters"
            ),
        }
    }
}

impl std::error::Error for CreditVolError {}

/// Black vols of the forward spread by expiry: linear in total variance
/// between quoted expiries, flat in vol beyond either end — the expiry rule a
/// rate vol surface reads by.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CreditVolSurface {
    expiries: Vec<f64>,
    vols: Vec<f64>,
}

impl CreditVolSurface {
    /// A surface from `(expiry_years, vol)` points.
    ///
    /// # Errors
    /// [`CreditVolError`] for no points, expiries not positive and strictly
    /// increasing, or a vol that is not finite and positive.
    pub fn new(points: &[(f64, f64)]) -> Result<Self, CreditVolError> {
        if points.is_empty() {
            return Err(CreditVolError::Empty);
        }
        let mut prev = 0.0;
        for &(t, v) in points {
            if !(t.is_finite() && t > prev) {
                return Err(CreditVolError::Expiry(t));
            }
            if !(v.is_finite() && v > 0.0) {
                return Err(CreditVolError::Vol(v));
            }
            prev = t;
        }
        Ok(Self {
            expiries: points.iter().map(|p| p.0).collect(),
            vols: points.iter().map(|p| p.1).collect(),
        })
    }

    /// One vol at every expiry, quoted at one year.
    ///
    /// # Errors
    /// [`CreditVolError::Vol`] for a vol that is not finite and positive.
    pub fn flat(vol: f64) -> Result<Self, CreditVolError> {
        Self::new(&[(1.0, vol)])
    }

    /// The quoted `(expiry_years, vol)` points, in order.
    #[must_use]
    pub fn points(&self) -> Vec<(f64, f64)> {
        self.expiries
            .iter()
            .copied()
            .zip(self.vols.iter().copied())
            .collect()
    }

    /// This surface with every vol multiplied by `factor` — the relative
    /// shock a vol scenario applies.
    #[must_use]
    pub fn scaled(&self, factor: f64) -> Self {
        Self {
            expiries: self.expiries.clone(),
            vols: self.vols.iter().map(|v| v * factor).collect(),
        }
    }

    /// This surface with each vol replaced by `f(expiry_years, vol)` — a vol
    /// shock by expiry. `None` when a vol leaves `(0, ∞)`.
    #[must_use]
    pub fn mapped(&self, f: impl Fn(f64, f64) -> f64) -> Option<Self> {
        let vols: Vec<f64> = self
            .expiries
            .iter()
            .zip(&self.vols)
            .map(|(t, v)| f(*t, *v))
            .collect();
        vols.iter()
            .all(|v| v.is_finite() && *v > 0.0)
            .then(|| Self {
                expiries: self.expiries.clone(),
                vols,
            })
    }

    /// The quoted expiries, in years: where each parameter sits.
    #[must_use]
    pub fn expiries(&self) -> &[f64] {
        &self.expiries
    }

    /// The stored vols, in expiry order: the surface's parameters.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.vols
    }

    /// The vol at `expiry_years`.
    #[must_use]
    pub fn vol(&self, expiry_years: f64) -> f64 {
        self.view::<f64>().vol(expiry_years)
    }

    /// The surface at mode `R`: the passive lift borrows, every active mode
    /// converts.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> CreditVolView<'_, R> {
        CreditVolView {
            data: self,
            params: R::lift(&self.vols),
        }
    }

    /// The surface over a caller's parameter vector.
    ///
    /// # Errors
    /// [`CreditVolError::ParameterCount`] on the wrong length.
    pub fn view_with<'a, R: Scalar>(
        &'a self,
        params: &'a [R],
    ) -> Result<CreditVolView<'a, R>, CreditVolError> {
        if params.len() != self.vols.len() {
            return Err(CreditVolError::ParameterCount {
                expected: self.vols.len(),
                given: params.len(),
            });
        }
        Ok(CreditVolView {
            data: self,
            params: Cow::Borrowed(params),
        })
    }
}

/// A credit vol surface lifted into mode `R`.
#[derive(Clone, Debug)]
pub struct CreditVolView<'a, R: Scalar> {
    data: &'a CreditVolSurface,
    params: Cow<'a, [R]>,
}

impl<'a, R: Scalar> CreditVolView<'a, R> {
    /// The vol at `expiry_years`, a passive coordinate: flat in vol beyond
    /// the quoted expiries, linear in total variance between them.
    #[must_use]
    pub fn vol(&self, expiry_years: f64) -> R {
        let (exp, col) = (&self.data.expiries, self.params.as_ref());
        let n = exp.len();
        if expiry_years <= exp[0] {
            return col[0];
        }
        if expiry_years >= exp[n - 1] {
            return col[n - 1];
        }
        let hi = exp.partition_point(|&e| e <= expiry_years);
        let lo = hi - 1;
        let (t_lo, t_hi) = (exp[lo], exp[hi]);
        let w = (expiry_years - t_lo) / (t_hi - t_lo);
        let variance = (col[lo] * col[lo] * t_lo) * (1.0 - w) + (col[hi] * col[hi] * t_hi) * w;
        (variance / expiry_years).sqrt()
    }

    /// The lifted vols, in parameter order.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The derivative-free projection.
    #[must_use]
    pub fn passive(&self) -> CreditVolView<'a, f64> {
        self.data.view::<f64>()
    }
}

#[cfg(test)]
mod tests {
    use super::{CreditVolError, CreditVolSurface};

    #[test]
    fn flat_beyond_the_ends_and_variance_linear_between() {
        let s = CreditVolSurface::new(&[(0.5, 0.4), (2.0, 0.6)]).expect("a surface");
        assert_eq!(s.vol(0.1), 0.4);
        assert_eq!(s.vol(5.0), 0.6);
        let t: f64 = 1.25;
        let w = (t - 0.5) / 1.5;
        let want = ((0.4 * 0.4 * 0.5 * (1.0 - w) + 0.6 * 0.6 * 2.0 * w) / t).sqrt();
        assert!((s.vol(t) - want).abs() < 1e-15);
    }

    #[test]
    fn a_malformed_surface_is_refused() {
        assert_eq!(CreditVolSurface::new(&[]), Err(CreditVolError::Empty));
        assert_eq!(
            CreditVolSurface::new(&[(1.0, 0.4), (1.0, 0.5)]),
            Err(CreditVolError::Expiry(1.0))
        );
        assert_eq!(CreditVolSurface::flat(0.0), Err(CreditVolError::Vol(0.0)));
    }
}
