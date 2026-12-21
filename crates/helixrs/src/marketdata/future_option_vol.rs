//! A listed future's option vol surface: listed expiry dates × absolute
//! strikes, the market input an option on a bond future reads its vol from.
//!
//! Listed options expire on dates, not tenors, and are marked per strike, so
//! the axes are exactly those: the expiries the exchange lists, and strikes in
//! price per 100 face. A read is **sticky-strike** — the vol at a strike does
//! not move when the quoted futures price does — which is how listed options
//! are marked and what makes an option's delta the plain Black delta an
//! exchange and a vendor report.
//!
//! Within an expiry the vol is linear in strike; across expiries the **total
//! variance** `σ²τ` is linear in `τ`; beyond the first and last strike and
//! expiry the surface holds flat. `τ` is ACT/365F (or the surface's stated day
//! count) from the surface's reference
//! date, and a pricer reads its option's life through
//! [`FutureOptionVolView::year_fraction`] so the vol and the time it is quoted
//! per are measured alike.
//!
//! Every node vol is one lifted parameter, row-major by expiry.

use std::borrow::Cow;

use jiff::civil::Date;

use crate::core::scalar::Scalar;
use crate::marketdata::rate_vol::{RateVolError, VolConvention};
use crate::statics::daycounts::DayCountFraction;

/// The measure a listed option vol is quoted per unit of, unless the surface
/// states another.
const TIME_MEASURE: DayCountFraction = DayCountFraction::Act365Fixed;

/// A listed future's option vol surface.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FutureOptionVolSurface {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference: Date,
    /// Ascending listed expiries; empty on a flat surface.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    expiries: Vec<Date>,
    /// Ascending strikes, per 100 face; empty on a flat surface.
    strikes: Vec<f64>,
    /// Node vols, row-major by expiry — the free parameters.
    vols: Vec<f64>,
    convention: VolConvention,
    /// The day count the vols are quoted per year of.
    measure: DayCountFraction,
}

impl FutureOptionVolSurface {
    /// A surface marked on `reference` over ascending `expiries` × ascending
    /// `strikes` (per 100 face), one row of vols per expiry.
    ///
    /// # Errors
    /// [`RateVolError::Malformed`] on an empty or non-ascending axis, an
    /// expiry on or before `reference`, a grid that does not match the axes, a
    /// non-finite or non-positive vol, or a non-positive strike under the
    /// lognormal convention.
    pub fn new(
        reference: Date,
        expiries: Vec<Date>,
        strikes: Vec<f64>,
        rows: &[Vec<f64>],
        convention: VolConvention,
    ) -> Result<Self, RateVolError> {
        if expiries.is_empty() || strikes.is_empty() {
            return Err(RateVolError::Malformed(
                "a futures option vol surface needs at least one expiry and one strike",
            ));
        }
        if expiries.windows(2).any(|w| w[0] >= w[1]) {
            return Err(RateVolError::Malformed(
                "futures option vol expiries must be strictly ascending",
            ));
        }
        if expiries[0] <= reference {
            return Err(RateVolError::Malformed(
                "a futures option vol expiry must fall after the surface's reference date",
            ));
        }
        if strikes.iter().any(|k| !k.is_finite()) || strikes.windows(2).any(|w| w[0] >= w[1]) {
            return Err(RateVolError::Malformed(
                "futures option vol strikes must be finite and strictly ascending",
            ));
        }
        if convention == VolConvention::Lognormal && strikes[0] <= 0.0 {
            return Err(RateVolError::Malformed(
                "a lognormal futures option vol surface needs positive strikes",
            ));
        }
        if rows.len() != expiries.len() || rows.iter().any(|r| r.len() != strikes.len()) {
            return Err(RateVolError::Malformed(
                "the vol grid must hold one row per expiry and one vol per strike",
            ));
        }
        let vols: Vec<f64> = rows.iter().flatten().copied().collect();
        check_vols(&vols)?;
        Ok(Self {
            reference,
            expiries,
            strikes,
            vols,
            convention,
            measure: TIME_MEASURE,
        })
    }

    /// One vol at every expiry and strike, marked on `reference`. One node,
    /// one parameter.
    ///
    /// # Errors
    /// [`RateVolError::Malformed`] for a non-finite or non-positive vol.
    pub fn flat(
        reference: Date,
        vol: f64,
        convention: VolConvention,
    ) -> Result<Self, RateVolError> {
        check_vols(&[vol])?;
        Ok(Self {
            reference,
            expiries: Vec::new(),
            strikes: Vec::new(),
            vols: vec![vol],
            convention,
            measure: TIME_MEASURE,
        })
    }

    /// This surface with its vols quoted per year of `day_count` rather than
    /// ACT/365F — Act/360, say. The node vols are unchanged; only
    /// the time an option reads them over is.
    #[must_use]
    pub fn with_day_count(mut self, day_count: DayCountFraction) -> Self {
        self.measure = day_count;
        self
    }

    /// The day count the vols are quoted per year of.
    #[must_use]
    pub fn day_count(&self) -> DayCountFraction {
        self.measure
    }

    /// The date the surface was marked on — where its time is measured from.
    #[must_use]
    pub fn reference(&self) -> Date {
        self.reference
    }

    /// The quoting convention: a Black-76 price vol, or a Bachelier price vol
    /// in points per year.
    #[must_use]
    pub fn convention(&self) -> VolConvention {
        self.convention
    }

    /// The listed expiries; empty on a flat surface.
    #[must_use]
    pub fn expiries(&self) -> &[Date] {
        &self.expiries
    }

    /// The strikes, per 100 face; empty on a flat surface.
    #[must_use]
    pub fn strikes(&self) -> &[f64] {
        &self.strikes
    }

    /// Whether the surface is one flat vol.
    #[must_use]
    pub fn is_flat(&self) -> bool {
        self.expiries.is_empty()
    }

    /// The free parameters — every node vol, row-major by expiry.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.vols
    }

    /// `(expiry, strike)` per parameter, in parameter order; both `None` on a
    /// flat surface.
    #[must_use]
    pub fn parameter_keys(&self) -> Vec<(Option<Date>, Option<f64>)> {
        if self.is_flat() {
            return vec![(None, None)];
        }
        self.expiries
            .iter()
            .flat_map(|e| self.strikes.iter().map(move |k| (Some(*e), Some(*k))))
            .collect()
    }

    /// How many parameters the surface holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.vols.len()
    }

    /// Whether the surface holds no parameters. Never true of a built one.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.vols.is_empty()
    }

    /// Every node vol multiplied by `factor` — a relative vol shock.
    #[must_use]
    pub fn scaled(&self, factor: f64) -> Self {
        Self {
            vols: self.vols.iter().map(|v| v * factor).collect(),
            ..self.clone()
        }
    }

    /// Each node vol replaced by `f(expiry_years, vol)`, the years measured
    /// from the reference date (a flat surface's node reads at one year, as
    /// the other flat vol surfaces do); `None` when a node leaves `(0, ∞)`.
    #[must_use]
    pub fn mapped(&self, f: impl Fn(f64, f64) -> f64) -> Option<Self> {
        let years: Vec<f64> = if self.is_flat() {
            vec![1.0]
        } else {
            self.expiries
                .iter()
                .flat_map(|e| {
                    let t = self.measure.year_fraction(self.reference, *e);
                    std::iter::repeat_n(t, self.strikes.len())
                })
                .collect()
        };
        let vols: Vec<f64> = years
            .iter()
            .zip(&self.vols)
            .map(|(t, v)| f(*t, *v))
            .collect();
        vols.iter()
            .all(|v| v.is_finite() && *v > 0.0)
            .then(|| Self {
                vols,
                ..self.clone()
            })
    }

    /// The surface at mode `R`: the passive lift borrows, every active mode
    /// converts.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> FutureOptionVolView<'_, R> {
        FutureOptionVolView {
            data: self,
            params: R::lift(&self.vols),
        }
    }

    /// The surface over a caller's parameter vector.
    ///
    /// # Errors
    /// [`RateVolError::ParameterCountMismatch`] on the wrong length.
    pub fn view_with<'a, R: Scalar>(
        &'a self,
        params: &'a [R],
    ) -> Result<FutureOptionVolView<'a, R>, RateVolError> {
        if params.len() != self.vols.len() {
            return Err(RateVolError::ParameterCountMismatch {
                expected: self.vols.len(),
                given: params.len(),
            });
        }
        Ok(FutureOptionVolView {
            data: self,
            params: Cow::Borrowed(params),
        })
    }
}

/// A strike in ten-thousandths of a price point — the exactly comparable form
/// a risk key carries. Strikes are positive prices near par (a normal surface
/// may hold zero), so the product is a modest non-negative integer and the
/// cast can neither truncate nor lose a sign.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn price_ten_thousandths(price: f64) -> u32 {
    (price.max(0.0) * 10_000.0).round() as u32
}

fn check_vols(vols: &[f64]) -> Result<(), RateVolError> {
    if vols.iter().all(|v| v.is_finite() && *v > 0.0) {
        Ok(())
    } else {
        Err(RateVolError::Malformed(
            "a futures option vol must be finite and positive",
        ))
    }
}

/// A futures option vol surface lifted into mode `R`.
#[derive(Clone, Debug)]
pub struct FutureOptionVolView<'a, R: Scalar> {
    data: &'a FutureOptionVolSurface,
    params: Cow<'a, [R]>,
}

impl<'a, R: Scalar> FutureOptionVolView<'a, R> {
    /// The lifted node vols, in parameter order.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The quoting convention.
    #[must_use]
    pub fn convention(&self) -> VolConvention {
        self.data.convention
    }

    /// The year fraction from the surface's reference date to `date`, in the
    /// measure the vols are quoted per unit of. A pricer reads its option's
    /// life here rather than counting it for itself.
    #[must_use]
    pub fn year_fraction(&self, date: Date) -> f64 {
        self.data.measure.year_fraction(self.data.reference, date)
    }

    /// The vol at `expiry` and `strike`: linear in strike within an expiry,
    /// linear in total variance across expiries, flat beyond every end.
    #[must_use]
    pub fn vol(&self, expiry: Date, strike: f64) -> R {
        let d = self.data;
        if d.is_flat() {
            return self.params[0];
        }
        let row = |i: usize| self.row_vol(i, strike);
        let last = d.expiries.len() - 1;
        if expiry <= d.expiries[0] {
            return row(0);
        }
        if expiry >= d.expiries[last] {
            return row(last);
        }
        let i = d.expiries.partition_point(|e| *e <= expiry) - 1;
        let t = self.year_fraction(expiry);
        let (t0, t1) = (
            self.year_fraction(d.expiries[i]),
            self.year_fraction(d.expiries[i + 1]),
        );
        let (s0, s1) = (row(i), row(i + 1));
        let w0 = s0 * s0 * t0;
        let w1 = s1 * s1 * t1;
        let w = w0 + (w1 - w0) * ((t - t0) / (t1 - t0));
        (w / t).sqrt()
    }

    /// Expiry row `i`'s vol at `strike`, linear between strikes, flat beyond.
    fn row_vol(&self, i: usize, strike: f64) -> R {
        let strikes = &self.data.strikes;
        let n = strikes.len();
        let vols = &self.params.as_ref()[i * n..(i + 1) * n];
        if strike <= strikes[0] {
            return vols[0];
        }
        if strike >= strikes[n - 1] {
            return vols[n - 1];
        }
        let j = strikes.partition_point(|k| *k <= strike) - 1;
        let weight = (strike - strikes[j]) / (strikes[j + 1] - strikes[j]);
        vols[j] + (vols[j + 1] - vols[j]) * weight
    }

    /// The derivative-free projection.
    #[must_use]
    pub fn passive(&self) -> FutureOptionVolView<'a, f64> {
        FutureOptionVolView {
            data: self.data,
            params: Cow::Owned(self.params.iter().map(crate::qad::Real::value).collect()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    fn surface() -> FutureOptionVolSurface {
        FutureOptionVolSurface::new(
            d(2026, 10, 7),
            vec![d(2026, 11, 20), d(2027, 2, 19)],
            vec![110.0, 112.0],
            &[vec![0.050, 0.052], vec![0.054, 0.056]],
            VolConvention::Lognormal,
        )
        .unwrap()
    }

    #[test]
    fn a_node_read_returns_the_node() {
        let s = surface();
        let v = s.view::<f64>();
        assert_eq!(v.vol(d(2027, 2, 19), 112.0), 0.056);
        assert_eq!(v.vol(d(2026, 11, 20), 110.0), 0.050);
        assert!((v.vol(d(2026, 11, 20), 111.0) - 0.051).abs() < 1e-15);
    }

    #[test]
    fn between_expiries_the_variance_is_linear() {
        let s = surface();
        let v = s.view::<f64>();
        let (e0, e1, mid) = (d(2026, 11, 20), d(2027, 2, 19), d(2027, 1, 4));
        let (t0, t1, t) = (
            v.year_fraction(e0),
            v.year_fraction(e1),
            v.year_fraction(mid),
        );
        let line = 0.050_f64.powi(2) * t0
            + (0.054_f64.powi(2) * t1 - 0.050_f64.powi(2) * t0) * (t - t0) / (t1 - t0);
        assert!((v.vol(mid, 110.0).powi(2) * t - line).abs() < 1e-15);
    }

    #[test]
    fn beyond_the_ends_it_is_flat() {
        let s = surface();
        let v = s.view::<f64>();
        assert_eq!(v.vol(d(2026, 10, 30), 100.0), 0.050);
        assert_eq!(v.vol(d(2027, 6, 18), 130.0), 0.056);
    }

    #[test]
    fn a_flat_surface_is_one_node() {
        let s =
            FutureOptionVolSurface::flat(d(2026, 10, 7), 0.06, VolConvention::Lognormal).unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!(s.parameter_keys(), vec![(None, None)]);
        assert_eq!(s.view::<f64>().vol(d(2027, 3, 1), 99.0), 0.06);
    }

    #[test]
    fn malformed_grids_are_refused() {
        let r = d(2026, 10, 7);
        let lognormal = VolConvention::Lognormal;
        let bad = [
            FutureOptionVolSurface::new(r, vec![], vec![110.0], &[], lognormal),
            FutureOptionVolSurface::new(
                r,
                vec![d(2027, 1, 1), d(2026, 12, 1)],
                vec![110.0],
                &[vec![0.05], vec![0.05]],
                lognormal,
            ),
            FutureOptionVolSurface::new(r, vec![r], vec![110.0], &[vec![0.05]], lognormal),
            FutureOptionVolSurface::new(
                r,
                vec![d(2027, 1, 1)],
                vec![112.0, 110.0],
                &[vec![0.05, 0.05]],
                lognormal,
            ),
            FutureOptionVolSurface::new(
                r,
                vec![d(2027, 1, 1)],
                vec![0.0],
                &[vec![0.05]],
                lognormal,
            ),
            FutureOptionVolSurface::new(
                r,
                vec![d(2027, 1, 1)],
                vec![110.0],
                &[vec![-0.05]],
                lognormal,
            ),
            FutureOptionVolSurface::new(r, vec![d(2027, 1, 1)], vec![110.0], &[vec![]], lognormal),
            FutureOptionVolSurface::flat(r, 0.0, lognormal),
        ];
        for result in bad {
            assert!(
                matches!(result, Err(RateVolError::Malformed(_))),
                "{result:?}"
            );
        }
        // A normal surface may be struck at zero.
        assert!(
            FutureOptionVolSurface::new(
                r,
                vec![d(2027, 1, 1)],
                vec![0.0],
                &[vec![6.0]],
                VolConvention::Normal
            )
            .is_ok()
        );
    }

    #[test]
    fn a_relative_shock_scales_every_node() {
        let s = surface().scaled(1.1);
        assert!((s.parameters()[3] - 0.0616).abs() < 1e-15);
        let shifted = surface().mapped(|_, v| v + 0.01).unwrap();
        assert!((shifted.parameters()[0] - 0.06).abs() < 1e-15);
        assert!(surface().mapped(|_, v| v - 1.0).is_none());
    }
}
