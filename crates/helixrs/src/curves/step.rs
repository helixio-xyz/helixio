//! The step-forward leaf: pillars that carry meeting and turn identity.

use jiff::civil::Date;

use super::discount::{CurveError, PiecewiseDiscount, PiecewiseView, Seedable, YieldCurve};
use super::interp::Interpolation;
use crate::core::scalar::Scalar;
use crate::statics::meetings::KnotKind;

/// A piecewise curve whose pillars are dated by central-bank meetings and
/// turn-of-period jumps rather than by tenor.
///
/// Evaluation is identical to [`PiecewiseDiscount`] — log-linear between
/// pillars, which is a piecewise-constant forward, which is what makes a step
/// curve a step curve. What differs is **identity**: each pillar knows whether
/// it is a meeting, a turn, or an ordinary node, so risk read-back can key its
/// adjoint by the event rather than by a date.
///
/// That identity lives here, on the storage, and not on the evaluation trait:
/// the evaluation trait says only what a curve *is*, and how risk is labelled
/// is a property of the lift.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StepForward {
    inner: PiecewiseDiscount,
    /// One entry per free pillar, index-aligned with the inner curve's.
    knots: Vec<KnotKind>,
}

impl StepForward {
    /// Builds a step curve from knotted pillar dates and their discount factors.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if the inputs disagree in length, or if the
    /// inner curve rejects the pillars.
    pub fn from_discount_factors(
        reference_date: Date,
        knots: &[(Date, KnotKind)],
        discount_factors: &[f64],
    ) -> Result<Self, CurveError> {
        if knots.len() != discount_factors.len() {
            return Err(CurveError::Malformed(
                "a step curve needs one discount factor per knot",
            ));
        }
        let pillars: Vec<(Date, f64)> = knots
            .iter()
            .zip(discount_factors)
            .map(|((d, _), df)| (*d, *df))
            .collect();
        Ok(Self {
            inner: PiecewiseDiscount::from_discount_factors(reference_date, &pillars)?,
            knots: knots.iter().map(|(_, k)| k.clone()).collect(),
        })
    }

    /// What each free pillar is: a meeting, a turn, or an ordinary node.
    #[must_use]
    pub fn knot_kinds(&self) -> &[KnotKind] {
        &self.knots
    }

    /// The knot dates, index-aligned with [`knot_kinds`](Self::knot_kinds).
    ///
    /// A risk read-back needs both: the kind decides which key a pillar reports
    /// under, and an anonymous knot still reports its date.
    #[must_use]
    pub fn pillar_dates(&self) -> &[Date] {
        self.inner.pillar_dates()
    }

    /// The scheme the inner curve interpolates under.
    #[must_use]
    pub fn interpolation(&self) -> Interpolation {
        self.inner.interpolation()
    }

    /// The stored parameters — log discount factors at the knots.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        self.inner.parameters()
    }

    /// This curve lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> StepView<'_, R> {
        StepView {
            inner: self.inner.view::<R>(),
            knots: &self.knots,
        }
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    pub(crate) fn view_with_slice<'a, R: Scalar>(&'a self, rest: &mut &'a [R]) -> StepView<'a, R> {
        StepView {
            inner: self.inner.view_with_slice(rest),
            knots: &self.knots,
        }
    }

    /// One step of the seeded walk. See
    /// [`take_seed`](super::discount::take_seed).
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> StepView<'_, R> {
        StepView {
            inner: self.inner.view_seeding(seed),
            knots: &self.knots,
        }
    }
}

/// [`StepForward`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct StepView<'a, R: Scalar> {
    inner: PiecewiseView<'a, R>,
    knots: &'a [KnotKind],
}

impl<R: Scalar> StepView<'_, R> {
    /// What each parameter of this view is, for risk labelling.
    #[must_use]
    pub fn knot_kinds(&self) -> &[KnotKind] {
        self.knots
    }

    /// This mode's parameters.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.inner.parameters()
    }
}

impl<R: Scalar> YieldCurve<R> for StepView<'_, R> {
    fn reference_date(&self) -> Date {
        self.inner.reference_date()
    }
    fn discount(&self, date: Date) -> Result<R, CurveError> {
        self.inner.discount(date)
    }
    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        self.inner.log_discount(date)
    }
    // Forwarded so a calibrated meeting-date curve keeps the piecewise
    // leaf's integer path rather than decoding each ordinal back to a date.
    fn discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        self.inner.discount_at_ordinal(ordinal)
    }
    fn log_discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        self.inner.log_discount_at_ordinal(ordinal)
    }
    fn zero_rate(&self, date: Date) -> Result<R, CurveError> {
        self.inner.zero_rate(date)
    }
    fn forward_rate(&self, start: Date, end: Date) -> Result<R, CurveError> {
        self.inner.forward_rate(start, end)
    }
}
