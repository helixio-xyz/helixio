//! Year-on-year inflation optionlet volatility: the vol a YoY caplet, floorlet
//! or a collared YoY coupon reads.
//!
//! One surface per price index, over **expiry × strike**: the expiry is the
//! optionlet's time in years, the strike an absolute year-on-year rate. The
//! grid is the rate-vol grid with its tenor axis collapsed to one column, so a
//! YoY surface reads, lifts and shocks exactly as a cap surface does — linear
//! in vol across strikes, linear in total variance across expiries, flat
//! beyond every edge.
//!
//! **The optionlet time starts at the vol's base date.** A YoY optionlet's variance accrues
//! from the vol's base date — the first of the month of `as_of − lag` — to the
//! coupon's fixing date `end − lag`, on ACT/365F, the coupon's own lag
//! standing for the vol's observation lag (for a non-interpolated vol, and a
//! coupon with no fixing days). The time is
//! computed by the coupon.
//!
//! A lognormal surface may be **displaced**: Black on `F + d` and `K + d`. A
//! displacement of one is the unit-displaced Black, the natural model
//! for a rate that is itself a ratio less one.
//!
//! **A zero-coupon CPI option vol** ([`CpiVolSurface`]) is the same grid over
//! expiry × the *annualised* zero-coupon strike `k` — the axis brokers quote
//! zero-coupon caps and floors on — with no displacement: its underlying is
//! the index ratio `I(T)/I(T0)`, always positive. Black-76 on that ratio at
//! strike `(1+k)^τ` for a lognormal surface, Bachelier on it for a normal
//! one, the normal vol in ratio units.
//! Both surfaces lift into one [`InflationVolView`].

use jiff::civil::Date;

use crate::core::scalar::Scalar;
use crate::marketdata::rate_vol::{RateVolError, RateVolSurface, RateVolView, VolConvention};

/// A year-on-year inflation optionlet vol surface over expiry × strike.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct YoyVolSurface {
    grid: RateVolSurface,
    displacement: f64,
}

/// The one tenor column the underlying grid carries: a year, the period a
/// year-on-year rate is measured over. It is never read as a coordinate.
const YOY_TENOR: f64 = 1.0;

impl YoyVolSurface {
    /// A surface over ascending `expiries` (years) × ascending absolute YoY
    /// rate `strikes`, one row of vols per expiry, one entry per strike.
    ///
    /// # Errors
    /// [`RateVolError::Malformed`] on an empty or non-ascending axis, a grid
    /// that does not match the axes, or a non-finite or non-positive vol.
    pub fn new(
        expiries: Vec<f64>,
        strikes: Vec<f64>,
        rows: &[Vec<f64>],
        convention: VolConvention,
    ) -> Result<Self, RateVolError> {
        Ok(Self {
            grid: RateVolSurface::smile(expiries, YOY_TENOR, strikes, rows, convention)?,
            displacement: 0.0,
        })
    }

    /// One vol at every expiry and strike. One node, one parameter.
    ///
    /// # Errors
    /// [`RateVolError::Malformed`] for a non-finite or non-positive vol.
    pub fn flat(vol: f64, convention: VolConvention) -> Result<Self, RateVolError> {
        Ok(Self {
            grid: RateVolSurface::new(vec![1.0], vec![YOY_TENOR], &[vec![vol]], convention)?,
            displacement: 0.0,
        })
    }

    /// This lognormal surface displaced by `displacement`: Black on `F + d`
    /// and `K + d`. One is the unit-displaced Black.
    ///
    /// # Errors
    /// [`RateVolError::Malformed`] on a normal surface, which has nothing to
    /// displace, or a displacement that is negative or not finite.
    pub fn with_displacement(mut self, displacement: f64) -> Result<Self, RateVolError> {
        if !displacement.is_finite() || displacement < 0.0 {
            return Err(RateVolError::Malformed(
                "a displacement must be finite and not negative",
            ));
        }
        if displacement != 0.0 && self.grid.convention() == VolConvention::Normal {
            return Err(RateVolError::Malformed(
                "only a lognormal surface is displaced",
            ));
        }
        self.displacement = displacement;
        Ok(self)
    }

    /// The quoting convention.
    #[must_use]
    pub fn convention(&self) -> VolConvention {
        self.grid.convention()
    }

    /// The lognormal displacement; zero on a normal or plain Black surface.
    #[must_use]
    pub fn displacement(&self) -> f64 {
        self.displacement
    }

    /// The expiry pillars, in years.
    #[must_use]
    pub fn expiries(&self) -> &[f64] {
        self.grid.expiries()
    }

    /// The strike pillars, where the surface carries a smile; `None` on a
    /// flat one.
    #[must_use]
    pub fn strikes(&self) -> Option<&[f64]> {
        self.grid.strikes()
    }

    /// The free parameters — every node vol, row-major by expiry.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        self.grid.parameters()
    }

    /// `(expiry_years, strike)` per parameter, in parameter order, with no
    /// strike on a flat surface.
    #[must_use]
    pub fn parameter_keys(&self) -> Vec<(f64, Option<f64>)> {
        self.grid
            .parameter_keys()
            .into_iter()
            .map(|(e, _, k)| (e, k))
            .collect()
    }

    /// How many parameters the surface holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.grid.len()
    }

    /// Whether the surface holds no parameters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.grid.is_empty()
    }

    /// Every node vol multiplied by `factor` — a relative vol shock.
    #[must_use]
    pub fn scaled(&self, factor: f64) -> Self {
        Self {
            grid: self.grid.scaled(factor),
            displacement: self.displacement,
        }
    }

    /// Each node vol replaced by `f(expiry_years, vol)`; `None` when a node
    /// leaves `(0, ∞)`.
    #[must_use]
    pub fn mapped(&self, f: impl Fn(f64, f64) -> f64) -> Option<Self> {
        Some(Self {
            grid: self.grid.mapped(f)?,
            displacement: self.displacement,
        })
    }

    /// The surface at mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> InflationVolView<'_, R> {
        InflationVolView {
            grid: self.grid.view(),
            displacement: self.displacement,
        }
    }

    /// The surface over a caller's parameter vector.
    ///
    /// # Errors
    /// [`RateVolError::ParameterCountMismatch`] on the wrong length.
    pub fn view_with<'a, R: Scalar>(
        &'a self,
        params: &'a [R],
    ) -> Result<InflationVolView<'a, R>, RateVolError> {
        Ok(InflationVolView {
            grid: self.grid.view_with(params)?,
            displacement: self.displacement,
        })
    }
}

/// A zero-coupon CPI option vol surface over expiry × annualised strike.
///
/// The YoY surface's grid — expiry in years, one tenor column, strikes
/// ascending — keyed by the annualised zero-coupon rate `k` a cap or floor on
/// `I(T)/I(T0)` against `(1+k)^τ` is quoted at. It reads, lifts and shocks as
/// the YoY grid does; it carries no displacement.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CpiVolSurface {
    grid: RateVolSurface,
}

impl CpiVolSurface {
    /// A surface over ascending `expiries` (years) × ascending annualised
    /// zero-coupon `strikes`, one row of vols per expiry.
    ///
    /// # Errors
    /// [`RateVolError::Malformed`] on an empty or non-ascending axis, a grid
    /// that does not match the axes, or a non-finite or non-positive vol.
    pub fn new(
        expiries: Vec<f64>,
        strikes: Vec<f64>,
        rows: &[Vec<f64>],
        convention: VolConvention,
    ) -> Result<Self, RateVolError> {
        Ok(Self {
            grid: RateVolSurface::smile(expiries, YOY_TENOR, strikes, rows, convention)?,
        })
    }

    /// One vol at every expiry and strike. One node, one parameter.
    ///
    /// # Errors
    /// [`RateVolError::Malformed`] for a non-finite or non-positive vol.
    pub fn flat(vol: f64, convention: VolConvention) -> Result<Self, RateVolError> {
        Ok(Self {
            grid: RateVolSurface::new(vec![1.0], vec![YOY_TENOR], &[vec![vol]], convention)?,
        })
    }

    /// The quoting convention: Black on the index ratio, or Bachelier on it.
    #[must_use]
    pub fn convention(&self) -> VolConvention {
        self.grid.convention()
    }

    /// The expiry pillars, in years.
    #[must_use]
    pub fn expiries(&self) -> &[f64] {
        self.grid.expiries()
    }

    /// The annualised strike pillars, where the surface carries a smile;
    /// `None` on a flat one.
    #[must_use]
    pub fn strikes(&self) -> Option<&[f64]> {
        self.grid.strikes()
    }

    /// The free parameters — every node vol, row-major by expiry.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        self.grid.parameters()
    }

    /// `(expiry_years, strike)` per parameter, in parameter order, with no
    /// strike on a flat surface.
    #[must_use]
    pub fn parameter_keys(&self) -> Vec<(f64, Option<f64>)> {
        self.grid
            .parameter_keys()
            .into_iter()
            .map(|(e, _, k)| (e, k))
            .collect()
    }

    /// How many parameters the surface holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.grid.len()
    }

    /// Whether the surface holds no parameters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.grid.is_empty()
    }

    /// Every node vol multiplied by `factor` — a relative vol shock.
    #[must_use]
    pub fn scaled(&self, factor: f64) -> Self {
        Self {
            grid: self.grid.scaled(factor),
        }
    }

    /// Each node vol replaced by `f(expiry_years, vol)`; `None` when a node
    /// leaves `(0, ∞)`.
    #[must_use]
    pub fn mapped(&self, f: impl Fn(f64, f64) -> f64) -> Option<Self> {
        Some(Self {
            grid: self.grid.mapped(f)?,
        })
    }

    /// The surface at mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> InflationVolView<'_, R> {
        InflationVolView {
            grid: self.grid.view(),
            displacement: 0.0,
        }
    }

    /// The surface over a caller's parameter vector.
    ///
    /// # Errors
    /// [`RateVolError::ParameterCountMismatch`] on the wrong length.
    pub fn view_with<'a, R: Scalar>(
        &'a self,
        params: &'a [R],
    ) -> Result<InflationVolView<'a, R>, RateVolError> {
        Ok(InflationVolView {
            grid: self.grid.view_with(params)?,
            displacement: 0.0,
        })
    }
}

/// An inflation vol surface — year-on-year or zero-coupon CPI — lifted into
/// mode `R`.
#[derive(Clone, Debug)]
pub struct InflationVolView<'a, R: Scalar> {
    grid: RateVolView<'a, R>,
    displacement: f64,
}

impl<'a, R: Scalar> InflationVolView<'a, R> {
    /// The vol at `expiry_years` and `strike` — an absolute YoY rate on a YoY
    /// surface, an annualised zero-coupon rate on a CPI one.
    #[must_use]
    pub fn vol(&self, expiry_years: f64, strike: f64) -> R {
        // A YoY grid's strikes are absolute by construction, so the strike
        // read cannot meet a spread axis; the at-the-money read is the same
        // number on a flat surface and is never reached otherwise.
        self.grid
            .vol_at_strike(expiry_years, YOY_TENOR, strike)
            .unwrap_or_else(|_| self.grid.vol(expiry_years, YOY_TENOR))
    }

    /// The quoting convention.
    #[must_use]
    pub fn convention(&self) -> VolConvention {
        self.grid.convention()
    }

    /// The lognormal displacement; zero on a CPI surface.
    #[must_use]
    pub fn displacement(&self) -> f64 {
        self.displacement
    }

    /// The lifted node vols.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.grid.parameters()
    }

    /// The derivative-free projection.
    #[must_use]
    pub fn passive(&self) -> InflationVolView<'a, f64> {
        InflationVolView {
            grid: self.grid.passive(),
            displacement: self.displacement,
        }
    }
}

/// The time a YoY optionlet's variance accrues over, in years:
/// `ACT/365F(first of the month of (as_of − lag), end − lag)` — from the vol's
/// base date to the coupon's fixing date, for a non-interpolated YoY
/// optionlet vol whose observation lag is the coupon's.
#[must_use]
pub(crate) fn optionlet_time(as_of: Date, end: Date, lag_months: u32) -> f64 {
    use crate::curves::inflation::lagged_observation;
    let lagged = lagged_observation(as_of, lag_months);
    let base = lagged.first_of_month();
    let fixing = lagged_observation(end, lag_months);
    crate::statics::daycounts::DayCountFraction::Act365Fixed.year_fraction(base, fixing)
}

/// The undiscounted zero-coupon inflation option on the index ratio: `ω` a
/// call or put on `forward = I(T)/I(T0)` at the ratio strike `ratio_strike =
/// (1+k)^τ`, the vol read at `time` and the annualised strike `rate_strike =
/// k` — Black-76 on the ratio on a lognormal surface, Bachelier on it on a
/// normal one — or the intrinsic value when `time` is not positive.
///
/// # Errors
/// [`crate::models::analytic::ModelError`] where a lognormal surface meets a
/// non-positive forward or ratio strike.
pub(crate) fn zero_coupon_optionlet<R: Scalar>(
    vols: &InflationVolView<'_, R>,
    forward: R,
    ratio_strike: f64,
    rate_strike: f64,
    time: f64,
    kind: crate::models::analytic::OptionKind,
) -> Result<R, crate::models::analytic::ModelError> {
    use crate::models::analytic::{bachelier, black76};
    if time <= 0.0 {
        return Ok(((forward - ratio_strike) * kind.sign()).max(&R::additive_identity()));
    }
    let vol = vols.vol(time, rate_strike);
    match vols.convention() {
        VolConvention::Normal => Ok(bachelier(forward, ratio_strike, vol, time, kind)),
        VolConvention::Lognormal => black76(forward, ratio_strike, vol, time, kind),
    }
}

#[cfg(test)]
mod tests {
    use super::{YoyVolSurface, optionlet_time};
    use crate::marketdata::rate_vol::VolConvention;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid")
    }

    #[test]
    fn a_flat_surface_is_one_node_read_everywhere() {
        let s = YoyVolSurface::flat(0.01, VolConvention::Normal).expect("builds");
        assert_eq!(s.len(), 1);
        assert_eq!(s.parameter_keys(), vec![(1.0, None)]);
        let v = s.view::<f64>();
        for (e, k) in [(0.1, -0.02), (3.0, 0.02), (30.0, 0.5)] {
            assert_eq!(v.vol(e, k), 0.01);
        }
    }

    #[test]
    fn a_smile_interpolates_in_strike() {
        let s = YoyVolSurface::new(
            vec![1.0, 2.0],
            vec![0.01, 0.03],
            &[vec![0.010, 0.014], vec![0.011, 0.015]],
            VolConvention::Normal,
        )
        .expect("builds");
        assert_eq!(s.len(), 4);
        let v = s.view::<f64>();
        assert!((v.vol(1.0, 0.02) - 0.012).abs() < 1e-15);
        assert_eq!(v.vol(1.0, 0.0), 0.010);
        assert_eq!(s.parameter_keys()[1], (1.0, Some(0.03)));
    }

    #[test]
    fn a_displacement_is_lognormal_only() {
        let normal = YoyVolSurface::flat(0.01, VolConvention::Normal).expect("builds");
        assert!(normal.clone().with_displacement(1.0).is_err());
        assert!(normal.with_displacement(0.0).is_ok());
        let black = YoyVolSurface::flat(0.2, VolConvention::Lognormal).expect("builds");
        assert!(black.clone().with_displacement(-1.0).is_err());
        assert!(black.clone().with_displacement(f64::NAN).is_err());
        let unit = black.with_displacement(1.0).expect("displaces");
        assert_eq!(unit.displacement(), 1.0);
        assert_eq!(unit.scaled(2.0).displacement(), 1.0);
    }

    #[test]
    fn the_optionlet_time_runs_from_the_base_month_to_the_fixing() {
        // as_of 2026-01-02, lag 3M: base 2025-10-01; a period ending
        // 2027-01-01 fixes on 2026-10-01 — exactly 365 days.
        assert_eq!(optionlet_time(d(2026, 1, 2), d(2027, 1, 1), 3), 1.0);
        // The day of the lagged as-of date is dropped, the end's is kept.
        let t = optionlet_time(d(2026, 1, 20), d(2027, 1, 15), 3);
        assert!((t - 379.0 / 365.0).abs() < 1e-15);
    }
}
