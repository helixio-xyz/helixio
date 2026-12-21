//! The flat-forward leaf: one rate, every maturity.

use jiff::civil::Date;

use super::discount::{
    CurveError, Seedable, YieldCurve, date_of_ordinal, require_finite, year_fraction_fast,
    year_fraction_under,
};
use crate::core::scalar::Scalar;
use crate::statics::conventions::RateConvention;
use crate::statics::daycounts::DayCountFraction;

/// A curve quoting one rate under one convention.
///
/// The rate is an **exogenous** input, not a calibration pillar: this family has
/// no free parameters, so it contributes no curve risk. That is a reported empty
/// ladder rather than a refusal — the sensitivity is genuinely zero, not unknown.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FlatForward {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    rate: f64,
    convention: RateConvention,
}

impl FlatForward {
    /// A flat curve quoting `rate` under `convention`, anchored at `reference_date`.
    ///
    /// # Errors
    /// [`CurveError::NonFinite`] if the rate is NaN or infinite.
    pub fn new(
        reference_date: Date,
        rate: f64,
        convention: RateConvention,
    ) -> Result<Self, CurveError> {
        crate::curves::discount::validate_time_axis(convention.day_count)?;
        require_finite(rate, "flat rate", None)?;
        Ok(Self {
            reference_date,
            rate,
            convention,
        })
    }

    pub(crate) fn shifted_quote(&self, shift: f64) -> Result<Self, CurveError> {
        Self::new(self.reference_date, self.rate + shift, self.convention)
    }

    /// The quoted rate.
    #[must_use]
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// This family has no free parameters, so the slice is empty.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &[]
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    ///
    /// This family owns no parameters, so it consumes none and lifts plainly.
    pub(crate) fn view_with_slice<R: Scalar>(&self, _rest: &mut &[R]) -> FlatView<'_, R> {
        self.view::<R>()
    }

    /// One step of a seeded walk. This family owns no parameters, so it
    /// cannot carry the seed: it lifts plainly and leaves the seed for the
    /// next family in the walk.
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        _seed: &mut Option<usize>,
    ) -> FlatView<'_, R> {
        self.view::<R>()
    }

    /// This curve lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> FlatView<'_, R> {
        FlatView {
            data: self,
            reference_ordinal: crate::dates::ordinal(self.reference_date),
            rate: R::from(self.rate),
        }
    }
}

/// [`FlatForward`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct FlatView<'a, R: Scalar> {
    data: &'a FlatForward,
    reference_ordinal: i32,
    rate: R,
}

impl<R: Scalar> YieldCurve<R> for FlatView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }

    fn rate_day_count(&self) -> DayCountFraction {
        self.data.convention.day_count
    }

    fn discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        // Preserve the default date decoder for invalid ordinals and conventions
        // that need calendar fields. Cache only on the view to keep stored curves unchanged.
        let convention = self.data.convention;
        if let Some(basis) = convention.day_count.actual_basis()
            && ordinal >= self.reference_ordinal
            && ordinal <= crate::dates::MAX_ORDINAL
        {
            let tau = year_fraction_fast(
                self.data.reference_date,
                self.reference_ordinal,
                ordinal,
                basis,
            )?;
            return Ok(convention.discount_from_rate(self.rate, tau));
        }
        self.discount(date_of_ordinal(ordinal))
    }

    fn log_discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        Ok(self.discount_at_ordinal(ordinal)?.ln())
    }

    fn discount(&self, date: Date) -> Result<R, CurveError> {
        // Measured under the convention the rate was quoted under, which is
        // the one thing this family is given: a curve quoting 4% on ACT/360
        // discounts on ACT/360, not as though the quote were ACT/365F.
        let tau = year_fraction_under(
            self.data.convention.day_count,
            self.data.reference_date,
            date,
        )?;
        // `discount_from_rate` is mode-generic: the factor comes back in `R`.
        Ok(self.data.convention.discount_from_rate(self.rate, tau))
    }
}

#[cfg(test)]
mod tests {
    use super::FlatForward;
    use crate::curves::discount::CurveError;
    use crate::statics::conventions::{Compounding, Frequency, RateConvention};
    use crate::statics::daycounts::DayCountFraction;
    use jiff::civil::Date;

    #[test]
    fn day_count_axes() {
        use crate::curves::discount::YieldCurve;
        let start = Date::new(2032, 2, 27).unwrap();
        let end = Date::new(2032, 3, 2).unwrap();
        let build = |dc| {
            FlatForward::new(
                start,
                0.04,
                RateConvention::new(dc, Compounding::Continuous, Frequency::Annual),
            )
        };
        for dc in [
            DayCountFraction::Act364,
            DayCountFraction::Act36525,
            DayCountFraction::Act366,
        ] {
            let curve = build(dc).unwrap();
            let view = curve.view::<f64>();
            assert_eq!(
                view.discount(end).unwrap(),
                view.discount_at_ordinal(crate::dates::ordinal(end))
                    .unwrap()
            );
        }
        for dc in [
            DayCountFraction::Act360Inclusive,
            DayCountFraction::Act36525Inclusive,
            DayCountFraction::Act366Inclusive,
            DayCountFraction::OneInclusive,
            DayCountFraction::OnePerPeriod,
        ] {
            assert!(build(dc).is_err());
        }
    }

    #[test]
    fn a_nan_flat_rate_is_rejected_at_construction() {
        let reference = Date::new(2026, 1, 1).expect("valid date");
        let convention = RateConvention::new(
            DayCountFraction::Act365Fixed,
            Compounding::Continuous,
            Frequency::Annual,
        );
        let err =
            FlatForward::new(reference, f64::NAN, convention).expect_err("NaN must not construct");
        assert!(matches!(err, CurveError::NonFinite { .. }));
    }
}
