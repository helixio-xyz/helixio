//! Base correlation: asset correlation as a function of the tranche
//! attachment point — the market-standard parameterisation for index
//! tranches, quoted per index and stored beside its survival curve.
//!
//! Lifted like every other market input: each quoted correlation is a
//! parameter of the risk vector, so a tranche's correlation risk is read off
//! the same adjoint pass as its CS01, bucketed by detachment.

use std::borrow::Cow;
use std::fmt;

use crate::core::scalar::Scalar;

/// A base-correlation curve that cannot be built as specified.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum BaseCorrelationError {
    /// No points.
    Empty,
    /// An attachment not strictly increasing in `(0, 1]`.
    Attachment(f64),
    /// A correlation outside `[0, 1)`.
    Correlation(f64),
    /// Lifted parameters whose count is not the curve's point count.
    ParameterCount {
        /// The curve's point count.
        expected: usize,
        /// The count given.
        given: usize,
    },
}

impl fmt::Display for BaseCorrelationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BaseCorrelationError::Empty => write!(f, "a base-correlation curve needs a point"),
            BaseCorrelationError::Attachment(a) => {
                write!(f, "attachment {a} must be strictly increasing in (0, 1]")
            }
            BaseCorrelationError::Correlation(r) => write!(f, "correlation {r} outside [0, 1)"),
            BaseCorrelationError::ParameterCount { expected, given } => write!(
                f,
                "a base-correlation curve of {expected} points was given {given} parameters"
            ),
        }
    }
}

impl std::error::Error for BaseCorrelationError {}

/// Asset correlation by attachment point: linear between quoted points, flat
/// beyond either end.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BaseCorrelation {
    attachments: Vec<f64>,
    correlations: Vec<f64>,
}

impl BaseCorrelation {
    /// A curve from `(attachment, correlation)` points.
    ///
    /// # Errors
    /// [`BaseCorrelationError`] for no points, attachments not strictly
    /// increasing in `(0, 1]`, or a correlation outside `[0, 1)`.
    pub fn new(points: &[(f64, f64)]) -> Result<Self, BaseCorrelationError> {
        if points.is_empty() {
            return Err(BaseCorrelationError::Empty);
        }
        let mut prev = 0.0;
        for &(a, r) in points {
            if a <= prev || a > 1.0 {
                return Err(BaseCorrelationError::Attachment(a));
            }
            if !(0.0..1.0).contains(&r) {
                return Err(BaseCorrelationError::Correlation(r));
            }
            prev = a;
        }
        Ok(Self {
            attachments: points.iter().map(|p| p.0).collect(),
            correlations: points.iter().map(|p| p.1).collect(),
        })
    }

    /// A flat curve at `rho`.
    ///
    /// # Errors
    /// [`BaseCorrelationError::Correlation`] outside `[0, 1)`.
    pub fn flat(rho: f64) -> Result<Self, BaseCorrelationError> {
        Self::new(&[(1.0, rho)])
    }

    /// The quoted `(attachment, correlation)` points, in order.
    #[must_use]
    pub fn points(&self) -> Vec<(f64, f64)> {
        self.attachments
            .iter()
            .copied()
            .zip(self.correlations.iter().copied())
            .collect()
    }

    /// This curve with every correlation moved by `shift` — a parallel shift
    /// of the skew, the bump a correlation sensitivity is taken under.
    ///
    /// # Errors
    /// [`BaseCorrelationError::Correlation`] naming the first point the shift
    /// takes outside `[0, 1)`; nothing is clamped.
    pub fn shifted(&self, shift: f64) -> Result<Self, BaseCorrelationError> {
        let points: Vec<(f64, f64)> = self
            .points()
            .into_iter()
            .map(|(a, r)| (a, r + shift))
            .collect();
        Self::new(&points)
    }

    /// The quoted attachment points, in order: where each parameter sits.
    #[must_use]
    pub fn attachments(&self) -> &[f64] {
        &self.attachments
    }

    /// The stored correlations, in point order: the curve's parameters.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.correlations
    }

    /// The correlation at `attachment`.
    #[must_use]
    pub fn correlation(&self, attachment: f64) -> f64 {
        read(&self.attachments, &self.correlations, attachment)
    }

    /// This curve at its stored correlations, lifted into mode `R` as
    /// constants.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> BaseCorrelationView<'_, R> {
        BaseCorrelationView {
            data: self,
            params: Cow::Owned(self.correlations.iter().copied().map(R::from).collect()),
        }
    }

    /// This curve read at `params` in place of its stored correlations — the
    /// span the market lifted for it.
    ///
    /// # Errors
    /// [`BaseCorrelationError::ParameterCount`] when `params` is not one per
    /// point.
    pub fn view_with<'a, R: Scalar>(
        &'a self,
        params: &'a [R],
    ) -> Result<BaseCorrelationView<'a, R>, BaseCorrelationError> {
        if params.len() != self.correlations.len() {
            return Err(BaseCorrelationError::ParameterCount {
                expected: self.correlations.len(),
                given: params.len(),
            });
        }
        Ok(BaseCorrelationView {
            data: self,
            params: Cow::Borrowed(params),
        })
    }
}

/// Linear in attachment between points, flat beyond either end.
fn read<R: Scalar>(attachments: &[f64], correlations: &[R], attachment: f64) -> R {
    let n = attachments.len();
    if attachment <= attachments[0] {
        return correlations[0];
    }
    if attachment >= attachments[n - 1] {
        return correlations[n - 1];
    }
    let i = attachments.partition_point(|&a| a < attachment);
    let (a0, a1) = (attachments[i - 1], attachments[i]);
    let (r0, r1) = (correlations[i - 1], correlations[i]);
    r0 + (r1 - r0) * (attachment - a0) / (a1 - a0)
}

/// A base-correlation curve read in mode `R`: its attachment points, and its
/// correlations as lifted parameters.
#[derive(Clone, Debug)]
pub struct BaseCorrelationView<'a, R: Scalar> {
    data: &'a BaseCorrelation,
    params: Cow<'a, [R]>,
}

impl<'a, R: Scalar> BaseCorrelationView<'a, R> {
    /// The correlation at `attachment`, carrying the adjoints of the two
    /// points it interpolates between (one beyond either end).
    #[must_use]
    pub fn correlation(&self, attachment: f64) -> R {
        read(&self.data.attachments, &self.params, attachment)
    }

    /// The lifted correlations, in point order.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// This view at the passive mode, on the stored correlations.
    #[must_use]
    pub fn passive(&self) -> BaseCorrelationView<'a, f64> {
        self.data.view::<f64>()
    }
}

impl BaseCorrelationView<'_, crate::qad::SecondOrderForward<f64>> {
    /// Move every node together, leaving other market parameters passive.
    pub(crate) fn seed_parallel(&mut self) {
        for node in self.params.to_mut() {
            *node = crate::qad::SecondOrderForward::with_derivatives(node.value(), 1.0, 0.0);
        }
    }
}
