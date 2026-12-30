//! Dupire local volatility read off a listed volatility surface, and the
//! places where it cannot be read.
//!
//! The surface gives total variance `w(k, T)` at log-moneyness `k = ln(K/F(T))`.
//! Dupire's formula in that form (Gatheral) is
//!
//! `σ²_loc(k, T) = ∂_T w / D`, with
//! `D = 1 − (k/w)∂_k w + ¼(−¼ − 1/w + k²/w²)(∂_k w)² + ½∂²_k w`,
//!
//! where `∂_T` is taken at fixed `k` and `T` is in years of 365 days. `D` is
//! Gatheral's `g`, so a non-positive `D` is a butterfly failure, and a negative
//! `∂_T w` is a calendar failure. Neither is clamped: both are reported as
//! [`LocalVolRegion`]s, with the amount that fails.
//!
//! Derivatives are differences of the surface's own total variance. Between
//! two listed expiries total variance is linear in time at fixed `k`, so a
//! one-sided difference over a short step is exact there. At a listed expiry
//! the slope changes, and the reading takes the smaller of the two one-sided
//! slopes: a fall on either side is reported, never averaged away.
//! Log-moneyness derivatives are central differences, exact for a flat smile.

use std::fmt;

use jiff::{SignedDuration, Timestamp};

use crate::marketdata::listed_vol::{ListedVolError, ListedVolSurface};

/// Seconds in the 365-day year that option time is measured in.
const YEAR_SECONDS: f64 = 365.0 * 86_400.0;

/// The half-step of the log-moneyness differences.
const LOG_STEP: f64 = 1e-4;

/// The expiry step of the one-sided differences, at most this long.
const TIME_STEP_SECONDS: f64 = 60.0;

/// What stops Dupire's formula being read at a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalVolIssue {
    /// Total variance falls with expiry at this point: a calendar failure. The
    /// region's `amount` is the fall, `∂_T w`, which is negative.
    CalendarFall,
    /// The denominator `D` is not positive, so the local variance is negative
    /// or undefined: a butterfly failure. The region's `amount` is `D`.
    NonPositiveDenominator,
}

impl fmt::Display for LocalVolIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::CalendarFall => "calendar",
            Self::NonPositiveDenominator => "butterfly",
        })
    }
}

/// A point where local volatility cannot be read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalVolRegion {
    /// The expiry the point is on.
    pub expiry: Timestamp,
    /// The strike, at `expiry`'s forward.
    pub strike: f64,
    /// `ln(strike / forward)`.
    pub log_moneyness: f64,
    /// Which condition fails.
    pub issue: LocalVolIssue,
    /// The amount that fails: `∂_T w` for a calendar failure, `D` for a
    /// butterfly failure.
    pub amount: f64,
}

/// Local volatility that cannot be given at a strike.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum LocalVolError {
    /// The surface refuses the question: an expiry not after its time, or a
    /// strike that is not positive and finite.
    Surface(ListedVolError),
    /// The point is inside an invalid region.
    Invalid(LocalVolRegion),
}

impl fmt::Display for LocalVolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Surface(e) => write!(f, "{e}"),
            Self::Invalid(r) => write!(
                f,
                "local volatility is not defined at strike {} on {}: {} failure, amount {}",
                r.strike, r.expiry, r.issue, r.amount
            ),
        }
    }
}

impl std::error::Error for LocalVolError {}

impl From<ListedVolError> for LocalVolError {
    fn from(e: ListedVolError) -> Self {
        Self::Surface(e)
    }
}

/// The terms of Dupire's formula at one point.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DupireTerms {
    /// `∂_T w`, per year.
    time_slope: f64,
    /// `D`.
    denominator: f64,
}

/// Dupire's terms at `expiry` and log-moneyness `k`, read off `surface`.
fn terms(
    surface: &ListedVolSurface,
    expiry: Timestamp,
    k: f64,
) -> Result<DupireTerms, ListedVolError> {
    let w = surface.variance_in(expiry, k)?;
    // The step stays inside the surface's time, so `expiry ± step` is read
    // as the surface reads it.
    let remaining = expiry.duration_since(surface.time()).as_secs_f64();
    let step = TIME_STEP_SECONDS.min(0.5 * remaining);
    let shift = |secs: f64| SignedDuration::from_secs_f64(secs);
    let before = surface.variance_in(expiry + shift(-step), k)?;
    let after = surface.variance_in(expiry + shift(step), k)?;
    let slope_before = (w - before) * YEAR_SECONDS / step;
    let slope_after = (after - w) * YEAR_SECONDS / step;
    let time_slope = slope_before.min(slope_after);

    let up = surface.variance_in(expiry, k + LOG_STEP)?;
    let down = surface.variance_in(expiry, k - LOG_STEP)?;
    let w_k = (up - down) / (2.0 * LOG_STEP);
    let w_kk = (up - 2.0 * w + down) / (LOG_STEP * LOG_STEP);
    let denominator =
        1.0 - (k / w) * w_k + 0.25 * (-0.25 - 1.0 / w + k * k / (w * w)) * w_k * w_k + 0.5 * w_kk;
    Ok(DupireTerms {
        time_slope,
        denominator,
    })
}

/// Local volatility at log-moneyness `k` on `expiry`, or the failure there.
fn local_vol_at_log_moneyness(
    surface: &ListedVolSurface,
    expiry: Timestamp,
    k: f64,
) -> Result<f64, LocalVolError> {
    let DupireTerms {
        time_slope,
        denominator,
    } = terms(surface, expiry, k)?;
    let strike = surface.forward(expiry)? * k.exp();
    let region = |issue, amount| LocalVolRegion {
        expiry,
        strike,
        log_moneyness: k,
        issue,
        amount,
    };
    if time_slope < 0.0 {
        return Err(LocalVolError::Invalid(region(
            LocalVolIssue::CalendarFall,
            time_slope,
        )));
    }
    if denominator <= 0.0 {
        return Err(LocalVolError::Invalid(region(
            LocalVolIssue::NonPositiveDenominator,
            denominator,
        )));
    }
    Ok((time_slope / denominator).sqrt())
}

/// The Dupire local volatility at `strike` on `expiry`, a decimal per year.
///
/// Between listed expiries the reading is exact. At a listed expiry the time
/// slope is the smaller of the two one-sided slopes, so a fall on either side
/// is refused, and the reading is not a repricer's value.
///
/// # Errors
///
/// [`LocalVolError::Surface`] for a strike that is not positive and finite, or
/// an expiry not after the surface's time. [`LocalVolError::Invalid`] where the
/// surface admits no local volatility at this point; the region says why.
pub fn local_vol(
    surface: &ListedVolSurface,
    expiry: Timestamp,
    strike: f64,
) -> Result<f64, LocalVolError> {
    if !(strike.is_finite() && strike > 0.0) {
        return Err(ListedVolError::InvalidNumber {
            input: "strike",
            value: strike,
        }
        .into());
    }
    let forward = surface.forward(expiry)?;
    local_vol_at_log_moneyness(surface, expiry, (strike / forward).ln())
}

/// Every point of `log_moneyness` on each listed expiry where local volatility
/// cannot be read.
///
/// An empty result means the grid is clear. A region between grid points, or
/// beyond the grid, is not found.
///
/// # Errors
///
/// [`ListedVolError`] if a derivative cannot be read on the surface.
pub fn local_vol_regions(
    surface: &ListedVolSurface,
    log_moneyness: &[f64],
) -> Result<Vec<LocalVolRegion>, ListedVolError> {
    let mut regions = Vec::new();
    for slice in surface.slices() {
        let forward = surface.forward(slice.expiry)?;
        for &k in log_moneyness {
            match local_vol_at_log_moneyness(surface, slice.expiry, k) {
                Ok(_) => {}
                Err(LocalVolError::Invalid(mut region)) => {
                    region.strike = forward * k.exp();
                    regions.push(region);
                }
                Err(LocalVolError::Surface(e)) => return Err(e),
            }
        }
    }
    Ok(regions)
}
