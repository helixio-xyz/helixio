//! The market's CMS spread correlation for a pair of swap indices: one flat
//! mark, a term structure by option expiry, or a 2-D surface by expiry and
//! strike.
//!
//! Desks calibrate the correlation between two swap rates to quoted CMS
//! spread options, one flat correlation per option expiry (Hagan, "CMS
//! spread options"). A coupon reads the mark at its fixing's expiry — the
//! same `Act/365F` years from the reference date its vols are read at —
//! linear between pillars and flat beyond both ends. Each pillar is one
//! lifted parameter, so a book's correlation risk buckets by expiry. A 2-D
//! surface adds a strike dimension with bilinear interpolation, so a collared
//! coupon composing several strikes reads each strike's own correlation.

use std::borrow::Cow;

use crate::core::scalar::Scalar;
use crate::curves::discount::CurveError;

/// The market's correlation between two swap indices' rates: a flat mark, a
/// term structure by option expiry, or a 2-D surface by expiry and strike.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CmsSpreadCorrelationCurve {
    /// One correlation at every expiry and strike — a mark with no pillar.
    Flat(f64),
    /// A term structure by option expiry: expiry pillars and their
    /// correlations, linear between pillars and flat beyond either end.
    Term {
        /// The pillar expiries in years, strictly increasing.
        expiries: Vec<f64>,
        /// One correlation per pillar.
        correlations: Vec<f64>,
    },
    /// A 2-D surface by expiry and strike: expiry pillars × strike pillars
    /// with bilinear interpolation — linear in expiry between pillars,
    /// linear in strike between pillars, flat beyond both ends.
    Surface {
        /// The pillar expiries in years, strictly increasing.
        expiries: Vec<f64>,
        /// The pillar strikes, strictly increasing.
        strikes: Vec<f64>,
        /// The correlation matrix, `correlations[expiry_idx][strike_idx]`.
        correlations: Vec<Vec<f64>>,
    },
}

/// The refusal a correlation outside `[-1, 1]` gets, wherever it is caught.
pub(crate) const OUT_OF_RANGE: &str = "a CMS spread correlation must lie in [-1, 1]";

impl CmsSpreadCorrelationCurve {
    /// One correlation at every expiry and strike — a mark with no pillar,
    /// its one parameter keyed by the pair alone.
    #[must_use]
    pub fn flat(correlation: f64) -> Self {
        Self::Flat(correlation)
    }

    /// A term structure from `(expiry_years, correlation)` pillars, in rising
    /// expiry order.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for no pillars, an expiry that is negative,
    /// not finite or not strictly increasing, or a correlation outside
    /// `[-1, 1]`.
    pub fn new(pillars: &[(f64, f64)]) -> Result<Self, CurveError> {
        if pillars.is_empty() {
            return Err(CurveError::Malformed(
                "a CMS spread correlation term structure needs a pillar",
            ));
        }
        let mut previous = f64::NEG_INFINITY;
        for &(expiry, correlation) in pillars {
            if !expiry.is_finite() || expiry < 0.0 || expiry <= previous {
                return Err(CurveError::Malformed(
                    "CMS spread correlation expiries must be finite, non-negative and strictly increasing",
                ));
            }
            if !(-1.0..=1.0).contains(&correlation) {
                return Err(CurveError::Malformed(OUT_OF_RANGE));
            }
            previous = expiry;
        }
        Ok(Self::Term {
            expiries: pillars.iter().map(|p| p.0).collect(),
            correlations: pillars.iter().map(|p| p.1).collect(),
        })
    }

    /// A 2-D surface from `((expiry, strike), correlation)` nodes.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for no nodes, an expiry or strike that is
    /// negative or not finite, a node marked twice, a grid with an
    /// (expiry, strike) left unmarked, or a correlation outside `[-1, 1]`.
    pub fn with_strikes(nodes: &[((f64, f64), f64)]) -> Result<Self, CurveError> {
        if nodes.is_empty() {
            return Err(CurveError::Malformed(
                "a CMS spread correlation surface needs a node",
            ));
        }
        let mut expiries: Vec<f64> = Vec::new();
        let mut strikes: Vec<f64> = Vec::new();
        for &((expiry, strike), correlation) in nodes {
            if !expiry.is_finite() || expiry < 0.0 {
                return Err(CurveError::Malformed(
                    "CMS spread correlation expiries must be finite and non-negative",
                ));
            }
            if !strike.is_finite() || strike < 0.0 {
                return Err(CurveError::Malformed(
                    "CMS spread correlation strikes must be finite and non-negative",
                ));
            }
            if !(-1.0..=1.0).contains(&correlation) {
                return Err(CurveError::Malformed(OUT_OF_RANGE));
            }
            if !expiries.contains(&expiry) {
                expiries.push(expiry);
            }
            if !strikes.contains(&strike) {
                strikes.push(strike);
            }
        }
        // Every axis value was checked finite, so `total_cmp` orders them.
        expiries.sort_by(f64::total_cmp);
        strikes.sort_by(f64::total_cmp);
        let mut correlations = vec![vec![0.0; strikes.len()]; expiries.len()];
        let mut marked = vec![vec![false; strikes.len()]; expiries.len()];
        for &((expiry, strike), correlation) in nodes {
            // Each value is on its sorted axis, so its insertion point is it.
            let i = expiries.partition_point(|&t| t < expiry);
            let j = strikes.partition_point(|&k| k < strike);
            if marked[i][j] {
                return Err(CurveError::Malformed(
                    "a CMS spread correlation surface marks a node twice",
                ));
            }
            marked[i][j] = true;
            correlations[i][j] = correlation;
        }
        if marked.iter().flatten().any(|&m| !m) {
            return Err(CurveError::Malformed(
                "a CMS spread correlation surface must mark every expiry at every strike",
            ));
        }
        Ok(Self::Surface {
            expiries,
            strikes,
            correlations,
        })
    }

    /// Whether this is the flat mark, with no pillar.
    #[must_use]
    pub fn is_flat(&self) -> bool {
        matches!(self, Self::Flat(_))
    }

    /// Whether this is a 2-D surface.
    #[must_use]
    pub fn is_surface(&self) -> bool {
        matches!(self, Self::Surface { .. })
    }

    /// The pillar expiries in years, in order; empty for a flat mark.
    #[must_use]
    pub fn expiries(&self) -> &[f64] {
        match self {
            Self::Flat(_) => &[],
            Self::Term { expiries, .. } | Self::Surface { expiries, .. } => expiries,
        }
    }

    /// The stored correlations, one per pillar (or the one flat mark): the
    /// curve's lifted parameters.
    #[must_use]
    pub fn parameters(&self) -> Vec<f64> {
        match self {
            Self::Flat(rho) => vec![*rho],
            Self::Term { correlations, .. } => correlations.clone(),
            Self::Surface { correlations, .. } => correlations.iter().flatten().copied().collect(),
        }
    }

    /// The correlation at `expiry` years and `strike` (if the curve is a
    /// surface). For a flat or term-structure curve, `strike` must be `None`.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] when a surface is read without a strike, or
    /// a non-surface is read with one.
    pub fn correlation(&self, expiry: f64, strike: Option<f64>) -> Result<f64, CurveError> {
        match self {
            Self::Flat(rho) => {
                if strike.is_some() {
                    return Err(CurveError::Malformed(
                        "a flat CMS spread correlation cannot be read at a strike",
                    ));
                }
                Ok(*rho)
            }
            Self::Term {
                expiries,
                correlations,
            } => {
                if strike.is_some() {
                    return Err(CurveError::Malformed(
                        "a term-structure CMS spread correlation cannot be read at a strike",
                    ));
                }
                Ok(read(expiries, correlations, expiry))
            }
            Self::Surface {
                expiries,
                strikes,
                correlations,
            } => {
                let strike = strike.ok_or(CurveError::Malformed(
                    "a surface CMS spread correlation must be read at a strike",
                ))?;
                Ok(read_surface(
                    expiries,
                    strikes,
                    correlations,
                    expiry,
                    strike,
                ))
            }
        }
    }

    /// This curve with each correlation replaced by `moved(expiry, strike, rho)` —
    /// the pillar's expiry and strike, or `None` for the flat mark.
    pub(crate) fn mapped(&self, moved: impl Fn(Option<f64>, Option<f64>, f64) -> f64) -> Self {
        match self {
            Self::Flat(rho) => Self::Flat(moved(None, None, *rho)),
            Self::Term {
                expiries,
                correlations,
            } => Self::Term {
                expiries: expiries.clone(),
                correlations: correlations
                    .iter()
                    .enumerate()
                    .map(|(i, &rho)| moved(Some(expiries[i]), None, rho))
                    .collect(),
            },
            Self::Surface {
                expiries,
                strikes,
                correlations,
            } => {
                let mut new_correlations = vec![vec![0.0; strikes.len()]; expiries.len()];
                for (i, &expiry) in expiries.iter().enumerate() {
                    for (j, &strike) in strikes.iter().enumerate() {
                        new_correlations[i][j] =
                            moved(Some(expiry), Some(strike), correlations[i][j]);
                    }
                }
                Self::Surface {
                    expiries: expiries.clone(),
                    strikes: strikes.clone(),
                    correlations: new_correlations,
                }
            }
        }
    }

    /// Whether every correlation lies in `[-1, 1]`.
    pub(crate) fn in_range(&self) -> bool {
        match self {
            Self::Flat(rho) => (-1.0..=1.0).contains(rho),
            Self::Term { correlations, .. } => {
                correlations.iter().all(|rho| (-1.0..=1.0).contains(rho))
            }
            Self::Surface { correlations, .. } => correlations
                .iter()
                .flatten()
                .all(|rho| (-1.0..=1.0).contains(rho)),
        }
    }

    /// This curve read at `params` in place of its stored correlations — the
    /// span the market lifted for it.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] when `params` is not one per parameter.
    pub fn view_with<'a, R: Scalar>(
        &'a self,
        params: &'a [R],
    ) -> Result<CmsSpreadCorrelationView<'a, R>, CurveError> {
        let expected = self.parameters().len();
        if params.len() != expected {
            return Err(CurveError::Malformed(
                "a CMS spread correlation read at the wrong parameter count",
            ));
        }
        Ok(CmsSpreadCorrelationView {
            data: self,
            params: Cow::Borrowed(params),
        })
    }

    /// This curve at its stored correlations, lifted into mode `R` as
    /// constants.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> CmsSpreadCorrelationView<'_, R> {
        let params: Vec<R> = self.parameters().into_iter().map(R::from).collect();
        CmsSpreadCorrelationView {
            data: self,
            params: Cow::Owned(params),
        }
    }
}

impl From<f64> for CmsSpreadCorrelationCurve {
    /// A number is the flat mark.
    fn from(correlation: f64) -> Self {
        Self::flat(correlation)
    }
}

/// Linear in expiry between pillars, flat beyond either end; the one
/// parameter of a flat mark at every expiry.
fn read<R: Scalar>(expiries: &[f64], correlations: &[R], expiry: f64) -> R {
    let n = expiries.len();
    if expiry <= expiries[0] {
        return correlations[0];
    }
    if expiry >= expiries[n - 1] {
        return correlations[n - 1];
    }
    let i = expiries.partition_point(|&t| t < expiry);
    let (t0, t1) = (expiries[i - 1], expiries[i]);
    let (r0, r1) = (correlations[i - 1], correlations[i]);
    r0 + (r1 - r0) * ((expiry - t0) / (t1 - t0))
}

/// Bilinear interpolation on a 2-D surface: linear in expiry between pillars,
/// linear in strike between pillars, flat beyond both ends.
fn read_surface<R: Scalar>(
    expiries: &[f64],
    strikes: &[f64],
    correlations: &[Vec<R>],
    expiry: f64,
    strike: f64,
) -> R {
    let (i0, i1, wt) = bracket(expiries, expiry);
    let (j0, j1, wk) = bracket(strikes, strike);
    let (r00, r01) = (correlations[i0][j0], correlations[i0][j1]);
    let (r10, r11) = (correlations[i1][j0], correlations[i1][j1]);
    let wt = R::from(wt);
    let wk = R::from(wk);
    let one = R::from(1.0);
    r00 * (one - wt) * (one - wk) + r01 * (one - wt) * wk + r10 * wt * (one - wk) + r11 * wt * wk
}

/// The two pillars of a non-empty ascending `axis` that bracket `x`, and the
/// weight on the upper one — flat beyond both ends, and on an axis of one
/// pillar (which has nothing to interpolate between).
fn bracket(axis: &[f64], x: f64) -> (usize, usize, f64) {
    let n = axis.len();
    if n == 1 || x <= axis[0] {
        return (0, 0, 0.0);
    }
    if x >= axis[n - 1] {
        return (n - 1, n - 1, 0.0);
    }
    let i = axis.partition_point(|&t| t < x);
    (i - 1, i, (x - axis[i - 1]) / (axis[i] - axis[i - 1]))
}

/// A CMS spread correlation read in mode `R`: its pillars, and its
/// correlations as lifted parameters.
#[derive(Clone, Debug)]
pub struct CmsSpreadCorrelationView<'a, R: Scalar> {
    data: &'a CmsSpreadCorrelationCurve,
    params: Cow<'a, [R]>,
}

impl<'a, R: Scalar> CmsSpreadCorrelationView<'a, R> {
    /// The correlation at `expiry` years and `strike` (if the curve is a
    /// surface), carrying the adjoints of the (at most four) pillars it
    /// interpolates between.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] when a surface is read without a strike, or
    /// a non-surface is read with one.
    pub fn correlation(&self, expiry: f64, strike: Option<f64>) -> Result<R, CurveError> {
        match self.data {
            CmsSpreadCorrelationCurve::Flat(_) => {
                if strike.is_some() {
                    return Err(CurveError::Malformed(
                        "a flat CMS spread correlation cannot be read at a strike",
                    ));
                }
                // The one lifted parameter.
                Ok(self.params[0])
            }
            CmsSpreadCorrelationCurve::Term {
                expiries,
                correlations: _,
            } => {
                if strike.is_some() {
                    return Err(CurveError::Malformed(
                        "a term-structure CMS spread correlation cannot be read at a strike",
                    ));
                }
                let correlations: Vec<R> = self.params.iter().copied().collect();
                Ok(read(expiries, &correlations, expiry))
            }
            CmsSpreadCorrelationCurve::Surface {
                expiries,
                strikes,
                correlations: _,
            } => {
                let strike = strike.ok_or(CurveError::Malformed(
                    "a surface CMS spread correlation must be read at a strike",
                ))?;
                // Reconstruct the lifted correlation matrix from the flat params
                let m = strikes.len();
                let correlations: Vec<Vec<R>> = (0..expiries.len())
                    .map(|i| (0..m).map(|j| self.params[i * m + j]).collect())
                    .collect();
                Ok(read_surface(
                    expiries,
                    strikes,
                    &correlations,
                    expiry,
                    strike,
                ))
            }
        }
    }

    /// The lifted correlations, in pillar order.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// Whether the curve this view reads is a 2-D surface by expiry and
    /// strike.
    #[must_use]
    pub fn is_surface(&self) -> bool {
        self.data.is_surface()
    }

    /// This view at the passive mode, on the stored correlations.
    #[must_use]
    pub fn passive(&self) -> CmsSpreadCorrelationView<'a, f64> {
        self.data.view::<f64>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_term_structure_is_linear_between_pillars_and_flat_beyond() {
        let c = CmsSpreadCorrelationCurve::new(&[(1.0, 0.8), (5.0, 0.4)]).unwrap();
        assert_eq!(c.correlation(0.2, None).unwrap(), 0.8);
        assert_eq!(c.correlation(9.0, None).unwrap(), 0.4);
        assert!((c.correlation(2.0, None).unwrap() - 0.7).abs() < 1e-15);
        assert_eq!(
            CmsSpreadCorrelationCurve::flat(0.3)
                .correlation(7.0, None)
                .unwrap(),
            0.3
        );
    }

    #[test]
    fn a_malformed_term_structure_is_refused() {
        for bad in [
            &[][..],
            &[(1.0, 0.5), (1.0, 0.5)][..],
            &[(-0.5, 0.5)][..],
            &[(1.0, 1.2)][..],
            &[(f64::NAN, 0.5)][..],
        ] {
            assert!(CmsSpreadCorrelationCurve::new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_surface_read_at_one_strike_equals_a_term_structure() {
        // A surface whose every strike column carries the same correlation
        // at a given expiry equals the term-structure read at that expiry.
        let surface = CmsSpreadCorrelationCurve::with_strikes(&[
            ((1.0, 0.02), 0.8),
            ((1.0, 0.04), 0.8),
            ((5.0, 0.02), 0.4),
            ((5.0, 0.04), 0.4),
        ])
        .unwrap();
        let term = CmsSpreadCorrelationCurve::new(&[(1.0, 0.8), (5.0, 0.4)]).unwrap();
        for strike in [0.01, 0.02, 0.03, 0.04, 0.05] {
            assert!(
                (surface.correlation(2.0, Some(strike)).unwrap()
                    - term.correlation(2.0, None).unwrap())
                .abs()
                    < 1e-15
            );
        }
    }

    #[test]
    fn a_surface_is_bilinear_in_strike() {
        let surface = CmsSpreadCorrelationCurve::with_strikes(&[
            ((1.0, 0.02), 0.8),
            ((1.0, 0.04), 0.4),
            ((5.0, 0.02), 0.6),
            ((5.0, 0.04), 0.2),
        ])
        .unwrap();
        // At expiry 1.0, strike 0.03 is halfway between 0.02 and 0.04
        let rho = surface.correlation(1.0, Some(0.03)).unwrap();
        assert!((rho - 0.6).abs() < 1e-15);
        // At expiry 3.0, strike 0.03 is halfway between both expiries and strikes
        let rho = surface.correlation(3.0, Some(0.03)).unwrap();
        assert!((rho - 0.5).abs() < 1e-15);
    }

    #[test]
    fn a_surface_read_without_a_strike_is_refused() {
        let surface =
            CmsSpreadCorrelationCurve::with_strikes(&[((1.0, 0.02), 0.8), ((1.0, 0.04), 0.4)])
                .unwrap();
        assert!(surface.correlation(1.0, None).is_err());
    }

    #[test]
    fn a_surface_of_one_expiry_or_one_strike_reads() {
        let one_expiry =
            CmsSpreadCorrelationCurve::with_strikes(&[((1.0, 0.02), 0.8), ((1.0, 0.04), 0.4)])
                .unwrap();
        for expiry in [0.5, 1.0, 3.0] {
            let rho = one_expiry.correlation(expiry, Some(0.03)).unwrap();
            assert!((rho - 0.6).abs() < 1e-15);
        }
        let one_strike =
            CmsSpreadCorrelationCurve::with_strikes(&[((1.0, 0.02), 0.8), ((5.0, 0.02), 0.4)])
                .unwrap();
        for strike in [0.0, 0.02, 0.05] {
            let rho = one_strike.correlation(3.0, Some(strike)).unwrap();
            assert!((rho - 0.6).abs() < 1e-15);
        }
        let one_node = CmsSpreadCorrelationCurve::with_strikes(&[((1.0, 0.02), 0.7)]).unwrap();
        assert_eq!(one_node.correlation(9.0, Some(0.1)).unwrap(), 0.7);
    }

    #[test]
    fn a_surface_with_a_hole_or_a_repeated_node_is_refused() {
        assert!(
            CmsSpreadCorrelationCurve::with_strikes(&[
                ((1.0, 0.02), 0.8),
                ((1.0, 0.04), 0.6),
                ((5.0, 0.02), 0.4),
            ])
            .is_err()
        );
        assert!(
            CmsSpreadCorrelationCurve::with_strikes(&[((1.0, 0.02), 0.8), ((1.0, 0.02), 0.6)])
                .is_err()
        );
    }

    #[test]
    fn a_term_structure_read_with_a_strike_is_refused() {
        let term = CmsSpreadCorrelationCurve::new(&[(1.0, 0.8)]).unwrap();
        assert!(term.correlation(1.0, Some(0.03)).is_err());
    }

    #[test]
    fn a_flat_mark_read_with_a_strike_is_refused() {
        let flat = CmsSpreadCorrelationCurve::flat(0.5);
        assert!(flat.correlation(1.0, Some(0.03)).is_err());
    }
}
