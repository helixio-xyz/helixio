//! Transforms: one base curve, read differently.
//!
//! Unlike a spread — which is a curve in its own right — a transform has no
//! meaning without something to transform, so it carries its base. It holds it
//! as a boxed member of the family enum, so a transform of a transform is an
//! ordinary value and lifting one lifts its base rather than copying it.

use jiff::civil::Date;

use super::discount::{CurveError, Seedable, YieldCurve};
use super::family::{Curve, CurveView};
use crate::core::scalar::Scalar;
use crate::statics::daycounts::DayCountFraction;

/// A base under a named scenario perturbation.
///
/// The shock is a spread curve, so the arithmetic is the same as composing one.
/// What a shock adds is **identity**: the name is what a scenario report keys its
/// row by. That identity lives here, on the storage, for the same reason a step
/// curve's knot kinds do — the evaluation trait says what a curve is, and how a
/// sensitivity is labelled is a property of the lift.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Shocked {
    base: Box<Curve>,
    shock: Box<Curve>,
    label: String,
}

impl Shocked {
    /// `base` perturbed by `shock`, reported under `label`.
    #[must_use]
    pub fn new(base: Curve, shock: Curve, label: impl Into<String>) -> Self {
        Self {
            base: Box::new(base),
            shock: Box::new(shock),
            label: label.into(),
        }
    }

    /// The unshocked curve.
    #[must_use]
    pub fn base(&self) -> &Curve {
        &self.base
    }

    /// The name a scenario report keys this perturbation by.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// This transform lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> ShockedView<'_, R> {
        ShockedView {
            base: Box::new(self.base.view::<R>()),
            shock: Box::new(self.shock.view::<R>()),
            label: &self.label,
        }
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    ///
    /// Like the seeded walk, this reaches the base only — the shock is stated
    /// data, so there is no parameter of its own to substitute.
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> ShockedView<'a, R> {
        ShockedView {
            base: Box::new(self.base.view_with_slice(rest)),
            shock: Box::new(self.shock.view::<R>()),
            label: &self.label,
        }
    }

    /// One step of the seeded walk. See
    /// [`take_seed`](super::discount::take_seed).
    ///
    /// The seed reaches the base only. A scenario shock is a *stated*
    /// perturbation, not a free parameter — it is what a report keys a row by,
    /// not something a solve moves — which is why
    /// [`Curve::parts`](super::family::Curve::parts) does not walk into it
    /// either. The two must agree, or a flat parameter index would mean one
    /// thing to the walk and another to the lift.
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> ShockedView<'_, R> {
        ShockedView {
            base: Box::new(self.base.view_seeding(seed)),
            shock: Box::new(self.shock.view::<R>()),
            label: &self.label,
        }
    }
}

/// [`Shocked`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct ShockedView<'a, R: Scalar> {
    base: Box<CurveView<'a, R>>,
    shock: Box<CurveView<'a, R>>,
    label: &'a str,
}

impl<R: Scalar> ShockedView<'_, R> {
    /// The name a scenario report keys this perturbation by.
    #[must_use]
    pub fn label(&self) -> &str {
        self.label
    }
}

impl<R: Scalar> YieldCurve<R> for ShockedView<'_, R> {
    /// The base's measure. A transform of a curve is the same curve read
    /// differently, so it reports rates in the measure the curve it wraps was
    /// given; inheriting the default instead would make a shocked curve
    /// disagree with the curve it shocks about what a rate means.
    fn rate_day_count(&self) -> DayCountFraction {
        self.base.rate_day_count()
    }

    fn reference_date(&self) -> Date {
        self.base.reference_date()
    }
    fn discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.log_discount(date)?.exponential())
    }
    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.base.log_discount(date)? + self.shock.log_discount(date)?)
    }
    fn discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        Ok(self.log_discount_at_ordinal(ordinal)?.exponential())
    }
    fn log_discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        Ok(self.base.log_discount_at_ordinal(ordinal)?
            + self.shock.log_discount_at_ordinal(ordinal)?)
    }
}

/// A base read forward from a later reference date: its discount factor over
/// its own at that date.
///
/// Owns no parameters. Its base's pillars are its risk, read through the same
/// walks [`Shocked`] uses.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Rebased {
    base: Box<Curve>,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference: Date,
}

impl Rebased {
    /// `base` re-anchored at `reference`.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for a `reference` before the base's own.
    pub fn new(base: Curve, reference: Date) -> Result<Self, CurveError> {
        if reference < YieldCurve::<f64>::reference_date(&base.view::<f64>()) {
            return Err(CurveError::Malformed(
                "a curve re-anchors forward, not before its own reference date",
            ));
        }
        Ok(Self {
            base: Box::new(base),
            reference,
        })
    }

    /// The curve read forward.
    #[must_use]
    pub fn base(&self) -> &Curve {
        &self.base
    }

    /// This transform lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> RebasedView<'_, R> {
        RebasedView {
            base: Box::new(self.base.view::<R>()),
            reference: self.reference,
        }
    }

    /// One step of a substituted walk: the base takes the parameters.
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> RebasedView<'a, R> {
        RebasedView {
            base: Box::new(self.base.view_with_slice(rest)),
            reference: self.reference,
        }
    }

    /// One step of the seeded walk: the seed reaches the base.
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> RebasedView<'_, R> {
        RebasedView {
            base: Box::new(self.base.view_seeding(seed)),
            reference: self.reference,
        }
    }
}

/// [`Rebased`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct RebasedView<'a, R: Scalar> {
    base: Box<CurveView<'a, R>>,
    reference: Date,
}

impl<R: Scalar> YieldCurve<R> for RebasedView<'_, R> {
    /// The base's measure, as for [`ShockedView`].
    fn rate_day_count(&self) -> DayCountFraction {
        self.base.rate_day_count()
    }

    fn reference_date(&self) -> Date {
        self.reference
    }
    fn discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.log_discount(date)?.exponential())
    }
    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.base.log_discount(date)? - self.base.log_discount(self.reference)?)
    }
    fn discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        Ok(self.log_discount_at_ordinal(ordinal)?.exponential())
    }
    fn log_discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        Ok(self.base.log_discount_at_ordinal(ordinal)? - self.base.log_discount(self.reference)?)
    }
}

/// An exponential transition between two continuously compounded forwards.
/// The three active parameters are L, U and alpha, followed by the base's
/// original parameter vector. The anchor discount is derived from the base.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct UltimateForward {
    pub(super) base: Box<Curve>,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub(super) cutoff: Date,
    pub(super) assumptions: [f64; 3],
}

/// The terminal assumptions and base lifted in the same scalar mode.
#[derive(Clone, Debug)]
pub struct UltimateForwardView<'a, R: Scalar> {
    base: Box<CurveView<'a, R>>,
    cutoff: Date,
    assumptions: [R; 3],
}

impl UltimateForward {
    fn lift<'a, R: Scalar>(
        &self,
        assumptions: [R; 3],
        base: CurveView<'a, R>,
    ) -> UltimateForwardView<'a, R> {
        UltimateForwardView {
            base: Box::new(base),
            cutoff: self.cutoff,
            assumptions,
        }
    }

    pub(crate) fn view<R: Scalar>(&self) -> UltimateForwardView<'_, R> {
        self.lift(self.assumptions.map(R::from), self.base.view())
    }

    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> UltimateForwardView<'a, R> {
        let p = super::discount::take_params(rest, 3);
        self.lift([p[0], p[1], p[2]], self.base.view_with_slice(rest))
    }

    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> UltimateForwardView<'_, R> {
        let mut p = self.assumptions.map(R::from);
        if let Some(i) = super::discount::take_seed(seed, 3) {
            p[i] = R::seed(self.assumptions[i]);
        }
        self.lift(p, self.base.view_seeding(seed))
    }
}

impl<R: Scalar> YieldCurve<R> for UltimateForwardView<'_, R> {
    fn reference_date(&self) -> Date {
        self.base.reference_date()
    }
    fn rate_day_count(&self) -> DayCountFraction {
        self.base.rate_day_count()
    }
    fn discount(&self, date: Date) -> Result<R, CurveError> {
        if date <= self.cutoff {
            return self.base.discount(date);
        }
        Ok(self.log_discount(date)?.exponential())
    }
    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        if date <= self.cutoff {
            return self.base.log_discount(date);
        }
        let x = super::discount::year_fraction(self.cutoff, date)?;
        let [last, ultimate, alpha] = self.assumptions;
        let z = alpha * x;
        // Integrate exp(-alpha*t). The series preserves the alpha derivative
        // at zero, including when the scalar carries a second derivative.
        let weight = if z.value().abs() < 1e-3 {
            (R::multiplicative_identity()
                + z * (R::from(-0.5)
                    + z * (R::from(1.0 / 6.0) + z * (R::from(-1.0 / 24.0) + z / 120.0))))
                * x
        } else {
            -(-z).exp_m1() / alpha
        };
        Ok(self.base.log_discount(self.cutoff)? - last * weight - ultimate * (R::from(x) - weight))
    }
}
