//! Spread curves: a discount factor that *is* a spread.
//!
//! A spread is a curve in its own right — it is calibrated, quoted and risked as
//! one — so it is a leaf here rather than a wrapper around a base. Applying it
//! happens at resolution: a security spread composes onto the curve it is quoted
//! over when the market resolves the key (see
//! [`ResolvedCurve`](crate::market::context::ResolvedCurve)). A flat spread and a
//! piecewise spread are the same idea and are filed the same way.

use jiff::civil::Date;

use super::discount::{
    CurveError, Seedable, YieldCurve, lift_seeded, locate_segment, require_finite, take_params,
    take_seed, year_fraction, year_fraction_at_ordinal,
};

/// [`year_fraction_at_ordinal`] from `reference`, whose own ordinal is taken
/// here: a few integer operations against the date decode the trait's
/// default would spend on `ordinal`, and the same year fraction bit for bit.
fn tau_at_ordinal(reference: Date, ordinal: i32) -> Result<f64, CurveError> {
    year_fraction_at_ordinal(reference, crate::dates::ordinal(reference), ordinal)
}
use crate::core::scalar::Scalar;
use crate::statics::daycounts::DayCountFraction;

/// A constant continuously-compounded spread: `DF(t) = exp(−s·τ)`.
///
/// The spread is passive — a declared spread is contract-shaped data. A spread
/// with *free* pillars is [`PiecewiseSpread`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FlatSpread {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    spread: f64,
}

impl FlatSpread {
    /// A flat spread of `spread`, anchored at `reference_date`.
    ///
    /// # Errors
    /// [`CurveError::NonFinite`] if the spread is NaN or infinite.
    pub fn new(reference_date: Date, spread: f64) -> Result<Self, CurveError> {
        require_finite(spread, "spread", None)?;
        Ok(Self {
            reference_date,
            spread,
        })
    }

    /// The spread, in continuously-compounded zero-rate terms.
    #[must_use]
    pub fn spread(&self) -> f64 {
        self.spread
    }

    /// The date the spread is anchored at.
    #[must_use]
    pub fn reference_date(&self) -> Date {
        self.reference_date
    }

    /// A declared spread is not a free parameter, so the slice is empty.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &[]
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    ///
    /// A declared spread is not a free parameter, so this consumes none.
    pub(crate) fn view_with_slice<R: Scalar>(&self, _rest: &mut &[R]) -> FlatSpreadView<'_, R> {
        self.view::<R>()
    }

    /// One step of a seeded walk. A declared spread is not a free parameter,
    /// so this cannot carry the seed: it lifts plainly and leaves the seed for
    /// the next family in the walk.
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        _seed: &mut Option<usize>,
    ) -> FlatSpreadView<'_, R> {
        self.view::<R>()
    }

    /// This spread lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> FlatSpreadView<'_, R> {
        FlatSpreadView {
            data: self,
            spread: R::from(self.spread),
        }
    }
}

/// [`FlatSpread`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct FlatSpreadView<'a, R: Scalar> {
    data: &'a FlatSpread,
    spread: R,
}

impl<R: Scalar> YieldCurve<R> for FlatSpreadView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }
    fn discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.log_discount(date)?.exponential())
    }
    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction(self.data.reference_date, date)?;
        Ok(-self.spread * tau)
    }
    fn discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        Ok(self.log_discount_at_ordinal(ordinal)?.exponential())
    }
    fn log_discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        let tau = tau_at_ordinal(self.data.reference_date, ordinal)?;
        Ok(-self.spread * tau)
    }
}

/// A dated spread: `DF(t) = exp(−s(τ)·τ)`, with `s` linear between pillars and
/// flat beyond the last.
///
/// The pillars **are** free parameters, so a composed curve carrying one reports
/// spread risk on its own axis. No pillars is a zero spread — a multiplier of
/// one, so composing with any base reproduces the base exactly.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PiecewiseSpread {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    dates: Vec<Date>,
    taus: Vec<f64>,
    /// Continuously-compounded spread at each pillar.
    spreads: Vec<f64>,
}

impl PiecewiseSpread {
    /// Builds a dated spread curve.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if the pillar dates do not strictly increase
    /// from the reference date.
    pub fn new(reference_date: Date, pillars: &[(Date, f64)]) -> Result<Self, CurveError> {
        let mut prev = reference_date;
        for (d, s) in pillars {
            if *d <= prev {
                return Err(CurveError::Malformed(
                    "spread pillar dates must strictly increase from the reference date",
                ));
            }
            require_finite(*s, "spread", Some(*d))?;
            prev = *d;
        }
        Ok(Self {
            reference_date,
            dates: pillars.iter().map(|(d, _)| *d).collect(),
            taus: pillars
                .iter()
                .map(|(d, _)| year_fraction(reference_date, *d).unwrap_or(0.0))
                .collect(),
            spreads: pillars.iter().map(|(_, s)| *s).collect(),
        })
    }

    /// The pillar dates.
    #[must_use]
    pub fn pillar_dates(&self) -> &[Date] {
        &self.dates
    }

    /// The free parameters — the spread at each pillar.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.spreads
    }

    /// The date the pillars are measured from.
    #[must_use]
    pub fn reference_date(&self) -> Date {
        self.reference_date
    }

    /// The spread read at `date`: linear between pillars, flat beyond the
    /// last and before the first — the same reading the discount factor
    /// `exp(−s(τ)·τ)` is built on, passively.
    ///
    /// # Errors
    /// [`CurveError`] if `date` precedes the reference date.
    pub fn spread_at(&self, date: Date) -> Result<f64, CurveError> {
        let tau = year_fraction(self.reference_date, date)?;
        Ok(self.view::<f64>().spread_at(tau))
    }

    /// This spread lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> PiecewiseSpreadView<'_, R> {
        PiecewiseSpreadView {
            data: self,
            params: R::lift(&self.spreads),
        }
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> PiecewiseSpreadView<'a, R> {
        PiecewiseSpreadView {
            data: self,
            params: std::borrow::Cow::Borrowed(take_params(rest, self.spreads.len())),
        }
    }

    /// One step of the seeded walk. See [`take_seed`].
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> PiecewiseSpreadView<'_, R> {
        let local = take_seed(seed, self.spreads.len());
        PiecewiseSpreadView {
            data: self,
            params: lift_seeded(&self.spreads, local),
        }
    }
}

/// [`PiecewiseSpread`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct PiecewiseSpreadView<'a, R: Scalar> {
    data: &'a PiecewiseSpread,
    params: std::borrow::Cow<'a, [R]>,
}

impl<R: Scalar> PiecewiseSpreadView<'_, R> {
    /// This mode's parameters.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The spread at `tau`: linear between pillars, flat beyond the last, and
    /// flat back to the anchor before the first.
    fn spread_at(&self, tau: f64) -> R {
        let taus = &self.data.taus;
        let p = self.params.as_ref();
        if p.is_empty() {
            return R::additive_identity();
        }
        if tau >= taus[taus.len() - 1] {
            return p[p.len() - 1];
        }
        let hi = locate_segment(taus, tau, 0);
        if hi == 0 {
            // Flat back to the anchor: a spread has no natural zero at t = 0.
            return p[0];
        }
        let (t0, t1) = (taus[hi - 1], taus[hi]);
        let (y0, y1) = (p[hi - 1], p[hi]);
        if (t1 - t0).abs() < f64::EPSILON {
            return y1;
        }
        let w = (tau - t0) / (t1 - t0);
        y0 + (y1 - y0) * w
    }
}

impl<R: Scalar> YieldCurve<R> for PiecewiseSpreadView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }
    fn discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.log_discount(date)?.exponential())
    }
    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction(self.data.reference_date, date)?;
        Ok(-self.spread_at(tau) * tau)
    }
    fn discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        Ok(self.log_discount_at_ordinal(ordinal)?.exponential())
    }
    fn log_discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        let tau = tau_at_ordinal(self.data.reference_date, ordinal)?;
        Ok(-self.spread_at(tau) * tau)
    }
}

/// A repo spread: simple spreads over a base, at dated pillars, whose free
/// parameters are the spreads a desk marks.
///
/// **It is additive in simple-rate space, not a factor.** Over a base it reads
/// `1/P_repo(t) = 1/P_base(t) + s(t)·τ(t)`, where `τ` is the year fraction in
/// the money-market `basis` the curve carries. That is what "GC = SOFR + 3" and
/// "special = GC − 220" mean on a desk: the term repo simple rate is the base's
/// simple rate plus the spread. Spreads in a chain therefore add, and a
/// floating repo paying the base's compounded rate plus `s` is at par exactly.
///
/// **It holds no base.** The base is the market's declaration, and the
/// composition happens when a repo key is resolved — the simple overlay on the
/// resolved curve, the one composition that is not a product of discount
/// factors. Alone, as the [`YieldCurve`] every [`Curve`](super::family::Curve)
/// arm must be, it is the spread over a unit base: `1/(1 + s(t)·τ(t))`.
///
/// Linear in the spread between pillars, flat before the first and beyond the
/// last.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RepoSpread {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    dates: Vec<Date>,
    /// Year fractions in `basis` — the interpolation abscissa and the accrual.
    taus: Vec<f64>,
    basis: DayCountFraction,
    /// The free parameters: simple spreads, as decimals.
    spreads: Vec<f64>,
}

impl RepoSpread {
    /// A repo spread from `(date, spread)` pillars, accruing on `basis`.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if there are no pillars or the dates do not
    /// strictly increase from the reference date; [`CurveError::NonFinite`] if
    /// a spread is NaN or infinite.
    pub fn new(
        reference_date: Date,
        pillars: &[(Date, f64)],
        basis: DayCountFraction,
    ) -> Result<Self, CurveError> {
        if pillars.is_empty() {
            return Err(CurveError::Malformed(
                "a repo spread needs at least one pillar",
            ));
        }
        let mut prev = reference_date;
        for (d, s) in pillars {
            if *d <= prev {
                return Err(CurveError::Malformed(
                    "repo spread pillar dates must strictly increase from the reference date",
                ));
            }
            require_finite(*s, "repo spread", Some(*d))?;
            prev = *d;
        }
        Ok(Self {
            reference_date,
            dates: pillars.iter().map(|(d, _)| *d).collect(),
            taus: pillars
                .iter()
                .map(|(d, _)| basis.year_fraction(reference_date, *d))
                .collect(),
            basis,
            spreads: pillars.iter().map(|(_, s)| *s).collect(),
        })
    }

    /// The spread over `base` that reprices term repos quoted from its
    /// reference date: a quote `(T, r)` at the simple rate `r` on `basis` is
    /// the pillar `s = r − (1/P_base(T) − 1)/τ`, so that
    /// `1/P_repo(T) = 1 + r·τ`. Exact, each pillar resting on its own quote. A
    /// special over GC is the same call over the GC curve, or the difference
    /// of the two rates at each term.
    ///
    /// # Errors
    /// As [`new`](Self::new), and whatever `base` reports for a quote's date.
    pub fn from_term_rates<C: YieldCurve<f64> + ?Sized>(
        base: &C,
        quotes: &[(Date, f64)],
        basis: DayCountFraction,
    ) -> Result<Self, CurveError> {
        let reference_date = base.reference_date();
        let pillars = quotes
            .iter()
            .map(|&(date, rate)| {
                let tau = basis.year_fraction(reference_date, date);
                let base_rate = (1.0 / base.discount(date)? - 1.0) / tau;
                Ok((date, rate - base_rate))
            })
            .collect::<Result<Vec<_>, CurveError>>()?;
        Self::new(reference_date, &pillars, basis)
    }

    /// The reference date.
    #[must_use]
    pub fn reference_date(&self) -> Date {
        self.reference_date
    }

    /// The pillar dates.
    #[must_use]
    pub fn pillar_dates(&self) -> &[Date] {
        &self.dates
    }

    /// The free parameters — the spread at each pillar.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.spreads
    }

    /// The money-market day count the spread accrues on.
    #[must_use]
    pub fn day_count(&self) -> DayCountFraction {
        self.basis
    }

    /// The pillars as `(date, spread)`.
    #[must_use]
    pub fn pillars(&self) -> Vec<(Date, f64)> {
        self.dates
            .iter()
            .copied()
            .zip(self.spreads.iter().copied())
            .collect()
    }

    /// The spread at `at`: linear between pillars, flat outside them.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] for a date before the reference date.
    pub fn spread(&self, at: Date) -> Result<f64, CurveError> {
        self.view::<f64>().spread_at(at)
    }

    /// This spread with each pillar's spread replaced by `to(date, spread)` —
    /// how a scenario moves a desk's marks. The pillars and basis are kept.
    ///
    /// # Errors
    /// [`CurveError::NonFinite`] if a moved spread is NaN or infinite.
    pub fn moved(&self, to: impl Fn(Date, f64) -> f64) -> Result<Self, CurveError> {
        let pillars: Vec<(Date, f64)> = self
            .dates
            .iter()
            .zip(&self.spreads)
            .map(|(d, s)| (*d, to(*d, *s)))
            .collect();
        Self::new(self.reference_date, &pillars, self.basis)
    }

    /// This spread lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> RepoSpreadView<'_, R> {
        RepoSpreadView {
            data: self,
            params: R::lift(&self.spreads),
        }
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> RepoSpreadView<'a, R> {
        RepoSpreadView {
            data: self,
            params: std::borrow::Cow::Borrowed(take_params(rest, self.spreads.len())),
        }
    }

    /// One step of the seeded walk. See [`take_seed`].
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> RepoSpreadView<'_, R> {
        let local = take_seed(seed, self.spreads.len());
        RepoSpreadView {
            data: self,
            params: lift_seeded(&self.spreads, local),
        }
    }
}

/// [`RepoSpread`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct RepoSpreadView<'a, R: Scalar> {
    data: &'a RepoSpread,
    params: std::borrow::Cow<'a, [R]>,
}

impl<R: Scalar> RepoSpreadView<'_, R> {
    /// This mode's parameters — the spreads.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The money-market basis the spread accrues on.
    #[must_use]
    pub fn basis(&self) -> DayCountFraction {
        self.data.basis
    }

    /// The year fraction from the reference date to `date`, in the basis.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] for a date before the reference date.
    pub fn accrual(&self, date: Date) -> Result<f64, CurveError> {
        year_fraction(self.data.reference_date, date)?;
        Ok(self
            .data
            .basis
            .year_fraction(self.data.reference_date, date))
    }

    /// The spread at `date`: linear between pillars, flat outside them.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] for a date before the reference date.
    pub fn spread_at(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.spread_at_tau(self.accrual(date)?))
    }

    fn spread_at_tau(&self, tau: f64) -> R {
        let taus = &self.data.taus;
        let p = self.params.as_ref();
        if tau >= taus[taus.len() - 1] {
            return p[taus.len() - 1];
        }
        let hi = locate_segment(taus, tau, 0);
        if hi == 0 {
            return p[0];
        }
        let (t0, t1) = (taus[hi - 1], taus[hi]);
        if (t1 - t0).abs() < f64::EPSILON {
            return p[hi];
        }
        let w = (tau - t0) / (t1 - t0);
        p[hi - 1] + (p[hi] - p[hi - 1]) * w
    }

    /// `1 + s(t)·τ(t)`, refused where it is not positive.
    fn accrual_factor(&self, date: Date) -> Result<R, CurveError> {
        let tau = self.accrual(date)?;
        let factor = self.spread_at_tau(tau) * tau + 1.0;
        if factor.value() <= 0.0 {
            return Err(CurveError::NonPositiveRepoFactor { at: date });
        }
        Ok(factor)
    }
}

impl<R: Scalar> YieldCurve<R> for RepoSpreadView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }
    /// The spread over a unit base: `1/(1 + s·τ)`.
    fn discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(R::multiplicative_identity() / self.accrual_factor(date)?)
    }
    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(-self.accrual_factor(date)?.ln())
    }
}

#[cfg(test)]
mod tests {
    use super::{FlatSpread, PiecewiseSpread, RepoSpread};
    use crate::curves::discount::CurveError;
    use crate::statics::daycounts::DayCountFraction;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }
    fn r() -> Date {
        d(2026, 1, 1)
    }

    #[test]
    fn a_nan_flat_spread_is_rejected_at_construction() {
        let err = FlatSpread::new(r(), f64::NAN).expect_err("NaN must not construct");
        assert!(matches!(err, CurveError::NonFinite { .. }));
    }

    #[test]
    fn a_nan_spread_pillar_is_rejected_at_construction() {
        let err = PiecewiseSpread::new(r(), &[(d(2028, 1, 1), f64::NAN)])
            .expect_err("NaN must not construct");
        assert!(matches!(err, CurveError::NonFinite { at: Some(_), .. }));
    }

    #[test]
    fn a_spread_from_term_rates_composes_back_to_each_simple_rate() {
        use crate::curves::discount::{PiecewiseDiscount, YieldCurve};
        let base = PiecewiseDiscount::from_discount_factors(r(), &[(d(2027, 1, 1), 0.96)])
            .expect("a curve");
        let view = base.view::<f64>();
        let quotes = [(d(2026, 2, 1), 0.0412), (d(2026, 7, 1), 0.0425)];
        let gc = RepoSpread::from_term_rates(&view, &quotes, DayCountFraction::Act360)
            .expect("a spread");
        for (date, rate) in quotes {
            let tau = DayCountFraction::Act360.year_fraction(r(), date);
            let composed = 1.0 / view.discount(date).unwrap() + gc.spread(date).unwrap() * tau;
            assert!((composed - (1.0 + rate * tau)).abs() < 1e-15, "{date}");
        }
    }

    #[test]
    fn a_nan_repo_spread_is_rejected_at_construction() {
        let err = RepoSpread::new(r(), &[(d(2026, 4, 1), f64::NAN)], DayCountFraction::Act360)
            .expect_err("NaN must not construct");
        assert!(matches!(err, CurveError::NonFinite { at: Some(_), .. }));
    }
}
