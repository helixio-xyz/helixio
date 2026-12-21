//! A curve recipe stated as data.
//!
//! A [`RecipeSpec`] is what a recipe source — a desk's configuration, a
//! connector — hands over in place of builder calls. It is converted by
//! applying the **same builder operations in the same order** hand-built code
//! applies, so a spec is refused exactly where the builder chain would be, and
//! a recipe converted to a spec and back is the recipe it came from.

use std::collections::BTreeMap;

use jiff::civil::Date;

use super::{CurveRecipe, CurveRecipes, Overlap, Projection, RecipeError, Role, Segment};
use crate::statics::collateral::CollateralSpec;
use crate::statics::templates::{AnyTemplate, registry};

/// How a projection index is sourced, as data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectionSpec {
    /// The index telescopes onto the discount curve.
    Telescoping,
    /// The index has its own strip on this template — an IRS, an NDS whose
    /// floating leg is the index, or a tenor basis one of whose legs is it.
    Strip(String),
}

/// A window the recipe fixes, as data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowSpec {
    /// The meeting-OIS or OIS template.
    pub template: String,
    /// The window's first accrual date.
    pub start: Date,
    /// The window's last accrual date.
    pub end: Date,
}

/// A curve recipe stated as data: the collateral key it builds under, the
/// currency, the discount segments in order, a source per projection index,
/// the windows, and an optional triangulation hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeSpec {
    /// The collateral key the recipe builds the discount curve for.
    pub key: CollateralSpec,
    /// The currency the recipe builds for.
    pub currency: String,
    /// The discount segments, in the order the sheet reads them.
    pub discount: Vec<(Role, String)>,
    /// Per projection index, how it is sourced.
    pub projection: BTreeMap<String, ProjectionSpec>,
    /// The windows fixed whatever the sheet says.
    pub windows: Vec<WindowSpec>,
    /// The hub a triangulated discount is derived through.
    pub via: Option<String>,
    /// What binding a sheet does where the segments overlap.
    pub overlap: Overlap,
}

/// Why a [`RecipeSpec`] could not become a recipe — always naming its key.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RecipeSpecError {
    /// A segment, strip or window named a template the builder refuses.
    Template {
        /// The spec's key.
        key: CollateralSpec,
        /// The builder's refusal.
        error: RecipeError,
    },
}

impl std::fmt::Display for RecipeSpecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RecipeSpecError::Template { key, error } => write!(f, "recipe {key}: {error}"),
        }
    }
}

impl std::error::Error for RecipeSpecError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Template { error, .. } => Some(error),
        }
    }
}

impl RecipeSpec {
    /// An empty spec for `currency` under `key`.
    #[must_use]
    pub fn new(key: CollateralSpec, currency: impl Into<String>) -> Self {
        RecipeSpec {
            key,
            currency: currency.into(),
            discount: Vec::new(),
            projection: BTreeMap::new(),
            windows: Vec::new(),
            via: None,
            overlap: Overlap::Trim,
        }
    }

    /// The recipe this spec states, built through the recipe's own builder.
    ///
    /// A strip whose template is an NDS is declared as an NDS strip, one whose
    /// template is a tenor basis as a basis strip, any other as a swap strip —
    /// the only way the builder says each. The complete recipe's basis
    /// projections are then checked against it.
    ///
    /// # Errors
    /// [`RecipeSpecError::Template`] where the builder refuses a template.
    pub fn to_recipe(&self) -> Result<CurveRecipe, RecipeSpecError> {
        let refused = |error: RecipeError| RecipeSpecError::Template {
            key: self.key.clone(),
            error,
        };
        let mut recipe = CurveRecipe::new(self.currency.clone());
        for (role, code) in &self.discount {
            recipe = match role {
                Role::Deposit => recipe.with_deposit(code),
                Role::PolicyPath => recipe.with_policy_path(code),
                Role::Futures => recipe.with_futures(code),
                Role::ParSwaps => recipe.with_par_swaps(code),
                Role::FxSwaps => recipe.with_fx_swaps(code),
                Role::Basis => recipe.with_basis(code),
                Role::FixedFloatXccy => recipe.with_fixed_float_xccy(code),
                Role::Ndf => recipe.with_ndf(code),
                // An NDS or a tenor basis marks a projection, never the
                // discount: the builder has no discount verb for either, so
                // the refusal is its family's.
                Role::Nds | Role::TenorBasis => Err(RecipeError::Family {
                    template: code.clone(),
                    family: registry::lookup(code).map_or("unknown", |t| t.family()),
                    role: "discount",
                    takes: "deposit, policy, futures, swaps, fx_swaps, basis, fixed_float_xccy or ndf",
                }),
            }
            .map_err(refused)?;
        }
        for (index, source) in &self.projection {
            recipe = match source {
                ProjectionSpec::Telescoping => recipe.with_telescoping(index.clone()),
                ProjectionSpec::Strip(code) => match registry::lookup(code) {
                    Some(AnyTemplate::Nds(_)) => recipe.with_nds_strip(index.clone(), code),
                    Some(AnyTemplate::TenorBasis(_)) => {
                        recipe.with_basis_strip(index.clone(), code)
                    }
                    _ => recipe.with_own_strip(index.clone(), code),
                }
                .map_err(refused)?,
            };
        }
        for window in &self.windows {
            recipe = recipe
                .with_window(&window.template, window.start, window.end)
                .map_err(refused)?;
        }
        if let Some(via) = &self.via {
            recipe = recipe.with_discount_via(via.clone());
        }
        recipe.check_basis_projections().map_err(refused)?;
        Ok(recipe.with_overlap(self.overlap))
    }

    /// The spec stating `recipe` under `key` — the inverse of
    /// [`to_recipe`](Self::to_recipe).
    #[must_use]
    pub fn of(key: CollateralSpec, recipe: &CurveRecipe) -> Self {
        RecipeSpec {
            key,
            currency: recipe.currency().to_owned(),
            discount: recipe
                .discount()
                .iter()
                .map(|Segment { role, template }| (*role, template.clone()))
                .collect(),
            projection: recipe
                .projection_indices()
                .filter_map(|index| {
                    let source = match recipe.projection(index)? {
                        Projection::Telescoping => ProjectionSpec::Telescoping,
                        Projection::OwnStrip(code) => ProjectionSpec::Strip(code.clone()),
                    };
                    Some((index.to_owned(), source))
                })
                .collect(),
            windows: recipe
                .windows()
                .iter()
                .map(|w| WindowSpec {
                    template: w.template.clone(),
                    start: w.start,
                    end: w.end,
                })
                .collect(),
            via: recipe.discount_via().map(str::to_owned),
            overlap: recipe.overlap(),
        }
    }
}

impl CurveRecipes {
    /// Whether the overlay — not the shipped base — holds a recipe for `key`.
    #[must_use]
    pub fn overrides(&self, key: &CollateralSpec) -> bool {
        self.overlay.contains_key(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statics::recipes::{CrossRecipeError, collaterals, recipe_for};

    #[test]
    fn every_shipped_recipe_round_trips_through_its_spec() {
        for key in collaterals() {
            let shipped = recipe_for(&key).expect("registered");
            let back = RecipeSpec::of(key.clone(), &shipped)
                .to_recipe()
                .unwrap_or_else(|e| panic!("{key}: {e}"));
            assert_eq!(back, shipped, "{key}");
            assert_eq!(back.to_string(), shipped.to_string(), "{key}");
        }
    }

    /// The overlap setting is part of the recipe as data: a spec states it, the
    /// recipe it builds carries it, and the spec read back states it again.
    #[test]
    fn the_overlap_setting_round_trips_through_a_spec() {
        let key: CollateralSpec = "USD".parse().unwrap();
        let shipped = recipe_for(&key).expect("registered");
        assert_eq!(RecipeSpec::of(key.clone(), &shipped).overlap, Overlap::Trim);
        for overlap in [Overlap::Trim, Overlap::Refuse, Overlap::Allow] {
            let mut spec = RecipeSpec::of(key.clone(), &shipped);
            spec.overlap = overlap;
            let recipe = spec.to_recipe().expect("builds");
            assert_eq!(recipe.overlap(), overlap);
            assert_eq!(RecipeSpec::of(key.clone(), &recipe), spec);
        }
    }

    #[test]
    fn a_wrong_family_template_is_refused_by_key() {
        let key: CollateralSpec = "USD".parse().unwrap();
        let mut spec = RecipeSpec::new(key, "USD");
        spec.discount
            .push((Role::Deposit, "USD-EUR-FXSWAP".to_owned()));
        let err = spec.to_recipe().unwrap_err();
        let message = err.to_string();
        for part in ["USD", "USD-EUR-FXSWAP", "deposit"] {
            assert!(message.contains(part), "{part} missing from {message}");
        }
        assert!(matches!(
            err,
            RecipeSpecError::Template {
                error: RecipeError::Family { .. },
                ..
            }
        ));
    }

    #[test]
    fn an_unknown_template_is_refused_by_key() {
        let mut spec = RecipeSpec::new("EUR".parse().unwrap(), "EUR");
        spec.discount
            .push((Role::ParSwaps, "EUR-NOPE-OIS".to_owned()));
        let message = spec.to_recipe().unwrap_err().to_string();
        assert!(
            message.contains("EUR") && message.contains("EUR-NOPE-OIS"),
            "{message}"
        );
    }

    #[test]
    fn a_cross_keyed_spec_may_not_carry_a_projection() {
        let key = CollateralSpec::under_csa("USD".parse().unwrap(), "EUR".parse().unwrap());
        let mut spec = RecipeSpec::of(key.clone(), &recipe_for(&key).expect("shipped"));
        spec.projection
            .insert("SOFR".to_owned(), ProjectionSpec::Telescoping);
        let mut book = CurveRecipes::with_defaults();
        let recipe = spec.to_recipe().expect("the builder takes it");
        let err = book.insert(key.clone(), recipe).unwrap_err();
        assert!(matches!(err, CrossRecipeError::Projection(_)));
        assert!(err.to_string().contains("SOFR"), "{err}");
        assert!(!book.overrides(&key));
    }
}
