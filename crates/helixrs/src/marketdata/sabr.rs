//! A SABR rate smile surface, parameterised by the at-the-money vol a desk
//! quotes.
//!
//! One node per (expiry, tenor) holds **σ_ATM**, **ρ** and **ν** — the lifted
//! parameters, so a risk pass reports ATM vega, rho-vega and nu-vega directly.
//! β, the shift and the formula are surface data. By default a read interpolates the
//! three node parameters bilinearly in (expiry, tenor), flat outside the
//! grid, implies α from σ_ATM at the read's forward through the ATM cubic
//! ([`alpha_from_atm`]), and returns the formula's vol at the strike — so the
//! at-the-money vol reprices exactly at every node and every point between,
//! and the forward's adjoints flow through the vol (SABR's sticky-model delta).
//!
//! In alpha mode each node's alpha is implied at its fixed reference forward
//! and expiry. Alpha, rho and nu interpolate bilinearly and clamp at the edges.
//! The query forward enters the final smile evaluation. Node risk remains
//! expressed in ATM volatility, rho and nu in either mode.
//!
//! A caplet surface is the same shape with one tenor column, the index tenor.

use std::borrow::Cow;
use std::sync::Arc;

use crate::core::scalar::Scalar;
use crate::core::vocabulary::impl_vocabulary;
use crate::marketdata::rate_vol::{RateVolError, VolConvention};
use crate::models::sabr::{RHO_BOUND, SabrFormula, SabrParams, alpha_from_atm, sabr_implied_vol};

/// Which of a node's three parameters a risk row or a scenario names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum SabrParameter {
    /// The at-the-money vol, in the formula's convention.
    AtmVol,
    /// The correlation of the forward and its vol.
    Rho,
    /// The vol of vol.
    Nu,
}

impl_vocabulary! {
    SabrParameter, "SABR parameter";
    AtmVol => "atm_vol";
    Rho    => "rho";
    Nu     => "nu";
}

impl SabrParameter {
    /// The three, in parameter-block order.
    pub const ALL: [SabrParameter; 3] =
        [SabrParameter::AtmVol, SabrParameter::Rho, SabrParameter::Nu];
}

/// Which rate registry a SABR surface is pinned in — what its risk keys name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum SabrRegistry {
    /// The swaption smile.
    Swaption,
    /// The caplet smile.
    Cap,
}

impl_vocabulary! {
    SabrRegistry, "SABR registry";
    Swaption => "swaption";
    Cap      => "cap";
}

/// A SABR rate smile surface over expiry × tenor, in years.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SabrVolSurface {
    expiries: Vec<f64>,
    tenors: Vec<f64>,
    formula: SabrFormula,
    beta: f64,
    shift: f64,
    /// `[σ_ATM…, ρ…, ν…]`, each block expiry-major — the free parameters.
    params: Vec<f64>,
    /// Fixed expiry-major reference forwards for alpha interpolation.
    alpha_forwards: Option<Vec<f64>>,
    /// How the surface was fitted, where it was: what the par vega reading
    /// maps its rows through. `None` on a surface built from parameters.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    fit: Option<Arc<crate::calibration::sabr::SabrFitRecord>>,
}

fn ascending(xs: &[f64], what: &'static str) -> Result<(), RateVolError> {
    if xs.is_empty() || xs.iter().any(|x| !x.is_finite() || *x < 0.0) {
        return Err(RateVolError::Malformed(what));
    }
    if xs.windows(2).any(|w| w[0] >= w[1]) {
        return Err(RateVolError::Malformed(what));
    }
    Ok(())
}

/// The inputs of a [`SabrVolSurface`], by name.
///
/// Every field is required; conventions beyond these are set on the built
/// value.
#[derive(Clone, Debug)]
pub struct SabrVolSurfaceTerms<'a> {
    /// Option expiries in years, ascending.
    pub expiries: Vec<f64>,
    /// Underlying tenors in years, ascending.
    pub tenors: Vec<f64>,
    /// The formula the smile is read under.
    pub formula: SabrFormula,
    /// The CEV exponent.
    pub beta: f64,
    /// The displacement added to forward and strike.
    pub shift: f64,
    /// ATM vols, one row per expiry.
    pub atm_vols: &'a [Vec<f64>],
    /// Correlations, one row per expiry.
    pub rhos: &'a [Vec<f64>],
    /// Vol-of-vols, one row per expiry.
    pub nus: &'a [Vec<f64>],
}

impl SabrVolSurface {
    /// A surface over ascending `expiries` × ascending `tenors` (years), one
    /// row per expiry in each of `atm_vols`, `rhos` and `nus`, read under
    /// `formula` with CEV exponent `beta` and displacement `shift`.
    ///
    /// # Errors
    /// [`RateVolError::Malformed`] on an empty or non-ascending axis, a ragged
    /// block, a non-positive or non-finite ATM vol, `|ρ|` at or beyond the
    /// model's bound, a negative ν, a β outside [0, 1] (β and the shift are
    /// not read under [`SabrFormula::NormalBetaZero`]), or a non-finite shift.
    pub fn new(terms: SabrVolSurfaceTerms<'_>) -> Result<Self, RateVolError> {
        let SabrVolSurfaceTerms {
            expiries,
            tenors,
            formula,
            beta,
            shift,
            atm_vols,
            rhos,
            nus,
        } = terms;
        ascending(
            &expiries,
            "SABR expiries must be finite, non-negative and strictly ascending",
        )?;
        ascending(
            &tenors,
            "SABR tenors must be finite, non-negative and strictly ascending",
        )?;
        let shape_ok = |block: &[Vec<f64>]| {
            block.len() == expiries.len() && block.iter().all(|r| r.len() == tenors.len())
        };
        if !(shape_ok(atm_vols) && shape_ok(rhos) && shape_ok(nus)) {
            return Err(RateVolError::Malformed(
                "each SABR block needs one row per expiry and one value per tenor",
            ));
        }
        if formula != SabrFormula::NormalBetaZero {
            if !(0.0..=1.0).contains(&beta) {
                return Err(RateVolError::Malformed("SABR beta must lie in [0, 1]"));
            }
            if !shift.is_finite() {
                return Err(RateVolError::Malformed("a SABR shift must be finite"));
            }
        }
        let flat = |block: &[Vec<f64>]| block.iter().flatten().copied().collect::<Vec<f64>>();
        let (atm, rho, nu) = (flat(atm_vols), flat(rhos), flat(nus));
        if atm.iter().any(|v| !(v.is_finite() && *v > 0.0)) {
            return Err(RateVolError::Malformed(
                "a SABR ATM vol must be finite and positive",
            ));
        }
        if rho.iter().any(|r| !(r.is_finite() && r.abs() < RHO_BOUND)) {
            return Err(RateVolError::Malformed(
                "a SABR rho must lie strictly inside (-0.9999, 0.9999)",
            ));
        }
        if nu.iter().any(|n| !(n.is_finite() && *n >= 0.0)) {
            return Err(RateVolError::Malformed(
                "a SABR nu must be finite and non-negative",
            ));
        }
        let mut params = atm;
        params.extend(rho);
        params.extend(nu);
        Ok(Self {
            expiries,
            tenors,
            formula,
            beta,
            shift,
            params,
            alpha_forwards: None,
            fit: None,
        })
    }

    /// Interpolate node alphas implied at the supplied fixed expiry-by-tenor forwards.
    /// Each read solves with the current node parameters so shocks and quote risk propagate.
    ///
    /// # Errors
    /// A mismatched grid, non-finite forward or invalid node alpha.
    pub fn with_alpha_interpolation(mut self, forwards: &[Vec<f64>]) -> Result<Self, RateVolError> {
        if forwards.len() != self.expiries.len()
            || forwards.iter().any(|row| row.len() != self.tenors.len())
        {
            return Err(RateVolError::Malformed(
                "SABR forwards must match the expiry and tenor grid",
            ));
        }
        let view = self.view::<f64>();
        for (i, &forward) in forwards.iter().flatten().enumerate() {
            if !forward.is_finite() {
                return Err(RateVolError::Malformed("SABR node forwards must be finite"));
            }
            view.node_alpha(i, forward)?;
        }
        self.alpha_forwards = Some(forwards.iter().flatten().copied().collect());
        Ok(self)
    }

    /// Whether reads interpolate alpha at fixed node forwards.
    pub fn interpolates_alpha(&self) -> bool {
        self.alpha_forwards.is_some()
    }

    /// This surface carrying the record of the fit that built it.
    #[must_use]
    pub(crate) fn with_fit(mut self, fit: Arc<crate::calibration::sabr::SabrFitRecord>) -> Self {
        self.fit = Some(fit);
        self
    }

    /// The record of the fit that built the surface, where one did.
    #[must_use]
    pub fn fit(&self) -> Option<&Arc<crate::calibration::sabr::SabrFitRecord>> {
        self.fit.as_ref()
    }

    /// Whether the surface was fitted, carrying the quote Jacobian a par
    /// vega reads; one stated by its parameters was not.
    #[must_use]
    pub fn is_fitted(&self) -> bool {
        self.fit.is_some()
    }

    /// The expiry pillars, in years.
    #[must_use]
    pub fn expiries(&self) -> &[f64] {
        &self.expiries
    }

    /// The tenor pillars, in years.
    #[must_use]
    pub fn tenors(&self) -> &[f64] {
        &self.tenors
    }

    /// The formula the smile is read under.
    #[must_use]
    pub fn formula(&self) -> SabrFormula {
        self.formula
    }

    /// The CEV exponent.
    #[must_use]
    pub fn beta(&self) -> f64 {
        self.beta
    }

    /// The displacement.
    #[must_use]
    pub fn shift(&self) -> f64 {
        self.shift
    }

    /// Whether the smile's vols are Bachelier or Black vols.
    #[must_use]
    pub fn convention(&self) -> VolConvention {
        if self.formula.is_normal() {
            VolConvention::Normal
        } else {
            VolConvention::Lognormal
        }
    }

    fn nodes(&self) -> usize {
        self.expiries.len() * self.tenors.len()
    }

    /// The free parameters: `[σ_ATM…, ρ…, ν…]`, each block expiry-major.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.params
    }

    /// `(expiry_years, tenor_years, parameter)` per free parameter, in order.
    #[must_use]
    pub fn parameter_keys(&self) -> Vec<(f64, f64, SabrParameter)> {
        SabrParameter::ALL
            .iter()
            .flat_map(|&p| {
                self.expiries
                    .iter()
                    .flat_map(move |&e| self.tenors.iter().map(move |&t| (e, t, p)))
            })
            .collect()
    }

    /// How many parameters the surface holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.params.len()
    }

    /// Whether the surface holds no parameters. Never true of a built one.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.params.is_empty()
    }

    /// Each node's ATM vol replaced by `f(expiry_years, atm_vol)`, ρ and ν
    /// held — a vol scenario; `None` when an ATM vol leaves `(0, ∞)`. The fit
    /// record does not survive: the moved surface is not the one the quotes
    /// built.
    #[must_use]
    pub fn mapped(&self, f: impl Fn(f64, f64) -> f64) -> Option<Self> {
        let n = self.nodes();
        let tenors = self.tenors.len();
        let mut params = self.params.clone();
        for (i, v) in params[..n].iter_mut().enumerate() {
            *v = f(self.expiries[i / tenors], *v);
            if !(v.is_finite() && *v > 0.0) {
                return None;
            }
        }
        Some(Self {
            params,
            fit: None,
            ..self.clone()
        })
    }

    /// Every ATM vol multiplied by `factor`.
    #[must_use]
    pub fn scaled(&self, factor: f64) -> Self {
        self.mapped(|_, v| v * factor)
            .unwrap_or_else(|| self.clone())
    }

    /// The surface at mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> SabrVolView<'_, R> {
        SabrVolView {
            data: self,
            params: R::lift(&self.params),
        }
    }

    /// The surface over a caller's parameter vector.
    ///
    /// # Errors
    /// [`RateVolError::ParameterCountMismatch`] on the wrong length.
    pub fn view_with<'a, R: Scalar>(
        &'a self,
        params: &'a [R],
    ) -> Result<SabrVolView<'a, R>, RateVolError> {
        if params.len() != self.params.len() {
            return Err(RateVolError::ParameterCountMismatch {
                expected: self.params.len(),
                given: params.len(),
            });
        }
        Ok(SabrVolView {
            data: self,
            params: Cow::Borrowed(params),
        })
    }
}

/// Linear weights of `x` over `nodes`, flat outside: `(lo, hi, w)` with the
/// value `v[lo]·(1 − w) + v[hi]·w`.
pub(crate) fn bracket(nodes: &[f64], x: f64) -> (usize, usize, f64) {
    let n = nodes.len();
    if n == 1 || x <= nodes[0] {
        return (0, 0, 0.0);
    }
    if x >= nodes[n - 1] {
        return (n - 1, n - 1, 0.0);
    }
    let hi = nodes.partition_point(|&node| node <= x);
    let lo = hi - 1;
    (lo, hi, (x - nodes[lo]) / (nodes[hi] - nodes[lo]))
}

/// A SABR surface lifted into mode `R`.
#[derive(Clone, Debug)]
pub struct SabrVolView<'a, R: Scalar> {
    data: &'a SabrVolSurface,
    params: Cow<'a, [R]>,
}

impl<'a, R: Scalar> SabrVolView<'a, R> {
    /// The lifted parameters.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The surface the view reads.
    #[must_use]
    pub fn surface(&self) -> &'a SabrVolSurface {
        self.data
    }

    /// The smile's convention.
    #[must_use]
    pub fn convention(&self) -> VolConvention {
        self.data.convention()
    }

    /// `(σ_ATM, ρ, ν)` at `(expiry_years, tenor_years)`: bilinear between
    /// nodes, flat outside.
    #[must_use]
    pub fn node_parameters(&self, expiry_years: f64, tenor_years: f64) -> (R, R, R) {
        let d = self.data;
        if d.expiries.len() == 1 && d.tenors.len() == 1 {
            return (self.params[0], self.params[1], self.params[2]);
        }
        let (el, eh, ew) = bracket(&d.expiries, expiry_years);
        let (tl, th, tw) = bracket(&d.tenors, tenor_years);
        let n = d.nodes();
        let t = d.tenors.len();
        let at = |block: usize, e: usize, k: usize| self.params[block * n + e * t + k];
        let read = |block: usize| {
            let row = |e: usize| at(block, e, tl) * (1.0 - tw) + at(block, e, th) * tw;
            row(el) * (1.0 - ew) + row(eh) * ew
        };
        (read(0), read(1), read(2))
    }

    fn node_alpha(&self, i: usize, forward: f64) -> Result<R, RateVolError> {
        let d = self.data;
        let n = d.nodes();
        alpha_from_atm(
            d.formula,
            R::from(forward),
            self.params[i],
            d.expiries[i / d.tenors.len()],
            d.beta,
            self.params[n + i],
            self.params[2 * n + i],
            d.shift,
        )
        .map_err(RateVolError::Sabr)
    }

    fn interpolate_alpha(
        &self,
        expiry: f64,
        tenor: f64,
        forwards: &[f64],
    ) -> Result<R, RateVolError> {
        let d = self.data;
        let (lo, hi, w) = bracket(&d.expiries, expiry);
        let (left, right, u) = bracket(&d.tenors, tenor);
        let row = |e: usize| -> Result<R, RateVolError> {
            let at = |j: usize| {
                let i = e * d.tenors.len() + j;
                self.node_alpha(i, forwards[i])
            };
            let low = at(left)?;
            if u == 0. {
                return Ok(low);
            }
            Ok(low * (1. - u) + at(right)? * u)
        };
        let first = row(lo)?;
        if w == 0. {
            return Ok(first);
        }
        Ok(first * (1. - w) + row(hi)? * w)
    }

    /// The SABR vol at the requested expiry, tenor, forward and strike.
    /// The default implies alpha from the interpolated ATM vol at the query forward.
    ///
    /// # Errors
    /// [`RateVolError::Sabr`] where the formula or the ATM solve refuses.
    pub fn vol_at(
        &self,
        expiry_years: f64,
        tenor_years: f64,
        forward: R,
        strike: f64,
    ) -> Result<R, RateVolError> {
        let d = self.data;
        let (atm, rho, nu) = self.node_parameters(expiry_years, tenor_years);
        let alpha = if let Some(forwards) = &d.alpha_forwards {
            self.interpolate_alpha(expiry_years, tenor_years, forwards)?
        } else {
            alpha_from_atm(
                d.formula,
                forward,
                atm,
                expiry_years,
                d.beta,
                rho,
                nu,
                d.shift,
            )
            .map_err(RateVolError::Sabr)?
        };
        let params = SabrParams {
            alpha,
            beta: d.beta,
            rho,
            nu,
            shift: d.shift,
        };
        sabr_implied_vol(d.formula, forward, R::from(strike), expiry_years, &params)
            .map_err(RateVolError::Sabr)
    }

    /// The derivative-free projection.
    #[must_use]
    pub fn passive(&self) -> SabrVolView<'a, f64> {
        SabrVolView {
            data: self.data,
            params: Cow::Owned(self.params.iter().map(crate::qad::Real::value).collect()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qad::FirstOrderForward;

    fn surface() -> SabrVolSurface {
        SabrVolSurface::new(crate::SabrVolSurfaceTerms {
            expiries: vec![1.0, 5.0],
            tenors: vec![2.0, 10.0],
            formula: SabrFormula::HaganLognormal,
            beta: 0.5,
            shift: 0.01,
            atm_vols: &[vec![0.30, 0.28], vec![0.24, 0.22]],
            rhos: &[vec![-0.2, -0.3], vec![-0.25, -0.35]],
            nus: &[vec![0.5, 0.45], vec![0.35, 0.3]],
        })
        .unwrap()
    }

    #[test]
    fn the_atm_vol_reprices_at_every_node_and_between() {
        let s = surface();
        let v = s.view::<f64>();
        for (e, t, want) in [(1.0, 2.0, 0.30), (5.0, 10.0, 0.22), (1.0, 10.0, 0.28)] {
            let got = v.vol_at(e, t, 0.031, 0.031).unwrap();
            assert!((got - want).abs() < 1e-14, "{e} {t}: {got}");
        }
        let (atm, _, _) = v.node_parameters(3.0, 6.0);
        assert!((v.vol_at(3.0, 6.0, 0.03, 0.03).unwrap() - atm).abs() < 1e-14);
    }

    #[test]
    fn the_read_is_flat_outside() {
        let s = surface();
        let v = s.view::<f64>();
        assert_eq!(v.node_parameters(0.1, 0.5), v.node_parameters(1.0, 2.0));
        assert_eq!(v.node_parameters(30.0, 50.0), v.node_parameters(5.0, 10.0));
    }

    /// Each lifted parameter's derivative through the read — α implied —
    /// agrees with a central difference.
    #[test]
    fn the_reads_derivatives_agree_with_bumps() {
        check_bumps(&surface());
    }

    #[test]
    fn alpha_interpolation_derivatives_agree_with_bumps() {
        check_bumps(
            &surface()
                .with_alpha_interpolation(&[vec![0.022, 0.028], vec![0.032, 0.037]])
                .unwrap(),
        );
    }

    fn check_bumps(s: &SabrVolSurface) {
        let (f, k, e, t) = (0.03, 0.04, 3.0, 6.0);
        for i in 0..s.len() {
            let mut lifted: Vec<FirstOrderForward<f64>> = s
                .parameters()
                .iter()
                .map(|&p| FirstOrderForward::with_derivative(p, 0.0))
                .collect();
            lifted[i] = FirstOrderForward::with_derivative(s.parameters()[i], 1.0);
            let forward_value = s
                .view_with(&lifted)
                .unwrap()
                .vol_at(e, t, FirstOrderForward::with_derivative(f, 0.0), k)
                .unwrap();
            let h = 1e-6;
            let at = |d: f64| {
                let mut p = s.parameters().to_vec();
                p[i] += d;
                s.view_with(&p).unwrap().vol_at(e, t, f, k).unwrap()
            };
            let fd = (at(h) - at(-h)) / (2.0 * h);
            assert!(
                (forward_value.first_derivative() - fd).abs() <= 1e-8 * fd.abs().max(1.0),
                "parameter {i}: {} vs {fd}",
                forward_value.first_derivative()
            );
        }
    }

    #[test]
    fn malformed_surfaces_are_refused() {
        let mk = |rho: f64, nu: f64, atm: f64, beta: f64| {
            SabrVolSurface::new(crate::SabrVolSurfaceTerms {
                expiries: vec![1.0],
                tenors: vec![5.0],
                formula: SabrFormula::HaganLognormal,
                beta,
                shift: 0.0,
                atm_vols: &[vec![atm]],
                rhos: &[vec![rho]],
                nus: &[vec![nu]],
            })
        };
        assert!(mk(0.0, 0.3, 0.2, 0.5).is_ok());
        for bad in [
            mk(1.0, 0.3, 0.2, 0.5),
            mk(0.0, -0.1, 0.2, 0.5),
            mk(0.0, 0.3, 0.0, 0.5),
            mk(0.0, 0.3, 0.2, 1.5),
        ] {
            assert!(matches!(bad, Err(RateVolError::Malformed(_))));
        }
    }

    #[test]
    fn a_scenario_moves_the_atm_vols_only() {
        let s = surface();
        let up = s.scaled(1.1);
        let n = 4;
        for i in 0..n {
            assert!((up.parameters()[i] - 1.1 * s.parameters()[i]).abs() < 1e-15);
        }
        assert_eq!(&up.parameters()[n..], &s.parameters()[n..]);
    }
}
