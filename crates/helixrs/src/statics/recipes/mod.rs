//! Curve recipes: **how** a currency's curves are built, as topology.
//!
//! A recipe names, per role, the template that builds the curve — a deposit
//! at the front, a policy path on the meeting template, a futures strip, a
//! par-swap strip, or for a cross-collateral key FX swaps and then basis
//! swaps — and, per projection index, whether it telescopes onto the discount
//! curve or has its own strip. It carries no tenor and no pillar: the grid is
//! whatever the quote sheet quotes, bound to the templates by the shape of
//! each quote's locator. The one dated thing a recipe may carry is an explicit
//! window, for an author who fixes a window whatever the sheet says.
//!
//! The order of the discount segments is also their precedence. Where a
//! sheet's segments overlap — a future starting inside the policy path, a
//! swap maturing inside the futures strip — the binder keeps the earlier
//! segment's quotes and drops the later one's, reporting each, as the
//! recipe's [`Overlap`] setting says (`trim` by default; `refuse` and `allow`
//! otherwise). See [`bind_sheet`](crate::calibration::bind_sheet).
//!
//! Recipes are reference data. The shipped base ([`recipe_for`]) is immutable
//! and carried by every market; a [`CurveRecipes`] overlays it per book. A
//! recipe is never executed at pricing time: the sheet binder in the
//! calibration module reads it, and resolution never does.

mod czk;
mod eur;
mod eur_in_usd;
mod gbp;
mod huf;
mod offshore;
mod ois;
mod pln;
mod ron_in_eur;
mod spec;
mod try_in_usd;
mod usd;
mod usd_in_eur;

pub use spec::{ProjectionSpec, RecipeSpec, RecipeSpecError, WindowSpec};

use std::collections::{BTreeMap, HashMap};

use jiff::civil::Date;

use crate::core::vocabulary::impl_vocabulary;
use crate::statics::collateral::CollateralSpec;
use crate::statics::templates::{AnyTemplate, registry};

/// The recipe-registry key: a [`CollateralSpec`] (`{cashflow_ccy, collateral_ccy}`).
///
/// `{X, X}` keys a currency's own (self-/OIS-discounting) recipe; `{X, Y}` with
/// `X ≠ Y` keys a cross-collateral recipe (X discounted under Y collateral).
pub(crate) type RecipeKey = CollateralSpec;

/// The tagged-quote family of a floating-floating cross-currency basis swap:
/// the quote is the basis spread on the template's quoted leg.
pub const XCCY: &str = "Xccy";
/// The tagged-quote family of a turn-of-period one-period swap.
pub const TURN: &str = "Turn";

// --- Segments -------------------------------------------------------------------

/// What a discount segment contributes to the curve, in the order a desk
/// reads its sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Role {
    /// A money-market deposit at the front.
    Deposit,
    /// A policy path: one-period swaps on the meeting template over the
    /// windows the sheet or the schedule names.
    PolicyPath,
    /// A rate-futures strip.
    Futures,
    /// The par-swap strip, and any forward window on the same OIS template.
    ParSwaps,
    /// FX swaps against the collateral currency, the short end of a cross.
    FxSwaps,
    /// Floating-floating cross-currency basis swaps, the long end of a cross.
    Basis,
    /// A fixed-vs-float cross-currency swap quoted as a fixed rate.
    FixedFloatXccy,
    /// NDF outrights against the settlement currency: the short end of an
    /// offshore (NDF-implied) discount.
    Ndf,
    /// NDS par rates: a strip marking the floating index's projection
    /// against the held settlement and offshore discounts — an NDS's payments
    /// all convert by one factor, so its quotes identify the projection and
    /// barely the discount. Taken by [`CurveRecipe::with_nds_strip`], never as
    /// a discount segment.
    Nds,
    /// A single-currency tenor basis strip: its quotes mark one leg's
    /// projection against the other leg's, held, which the same recipe
    /// projects. Taken by [`CurveRecipe::with_basis_strip`], never as a
    /// discount segment.
    TenorBasis,
}

impl Role {
    /// The role's spelling in the recipe table and in refusals: its
    /// canonical [`code`](Self::code).
    #[must_use]
    pub fn name(self) -> &'static str {
        self.code()
    }

    /// Whether `template` is of a family this role builds from.
    fn takes(self, template: &AnyTemplate) -> bool {
        matches!(
            (self, template),
            (Role::Deposit, AnyTemplate::Deposit(_))
                | (Role::PolicyPath, AnyTemplate::MeetingOis(_))
                | (Role::Futures, AnyTemplate::Future(_))
                | (
                    Role::ParSwaps,
                    AnyTemplate::Ois(_) | AnyTemplate::Vanilla(_)
                )
                | (Role::FxSwaps, AnyTemplate::FxSwap(_))
                | (Role::Basis | Role::FixedFloatXccy, AnyTemplate::Xccy(_))
                | (Role::Ndf, AnyTemplate::Ndf(_))
                | (Role::Nds, AnyTemplate::Nds(_))
                | (Role::TenorBasis, AnyTemplate::TenorBasis(_))
        )
    }

    /// The family the role takes, for a refusal.
    fn family(self) -> &'static str {
        match self {
            Role::Deposit => "deposit",
            Role::PolicyPath => "meeting-date OIS",
            Role::Futures => "rate future",
            Role::ParSwaps => "OIS or IRS",
            Role::FxSwaps => "FX swap",
            Role::Basis | Role::FixedFloatXccy => "cross-currency swap",
            Role::Ndf => "NDF",
            Role::Nds => "NDS",
            Role::TenorBasis => "tenor basis swap",
        }
    }
}

impl_vocabulary! {
    Role, "recipe role";
    Deposit        => "deposit";
    PolicyPath     => "policy";
    Futures        => "futures";
    ParSwaps       => "swaps";
    FxSwaps        => "fx_swaps";
    Basis          => "basis";
    FixedFloatXccy => "fixed_float_xccy";
    Ndf            => "ndf";
    Nds            => "nds";
    TenorBasis     => "tenor_basis";
}

/// One discount segment: a role and the template that builds it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Segment {
    /// What the segment contributes.
    pub role: Role,
    /// The registered template code.
    pub template: String,
}

/// How a projection index's forward curve is sourced.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Projection {
    /// The forward curve telescopes onto the discount curve (a
    /// self-discounting overnight index) — no strip of its own.
    Telescoping,
    /// A distinct forward curve from its own swap strip (a term index).
    OwnStrip(String),
}

/// What a recipe does with a sheet whose segments overlap: a quote of a later
/// segment that starts (or, starting at spot, matures) on or before the last
/// pillar an earlier segment keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Overlap {
    /// The overlapping quote is dropped and reported; the earlier segment wins.
    #[default]
    Trim,
    /// A sheet in which any quote would be dropped is refused, naming it.
    Refuse,
    /// Every quote binds, overlapping or not.
    Allow,
}

impl Overlap {
    /// The setting's spelling: its canonical [`code`](Self::code).
    #[must_use]
    pub fn name(self) -> &'static str {
        self.code()
    }
}

impl_vocabulary! {
    Overlap, "overlap setting";
    Trim   => "trim";
    Refuse => "refuse";
    Allow  => "allow";
}

/// A window the recipe fixes whatever the sheet says: the template it is
/// quoted on and its dates.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ExplicitWindow {
    /// The meeting-OIS or OIS template the window's swap is built on.
    pub template: String,
    /// The window's first accrual date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub start: Date,
    /// The window's last accrual date, where the pillar sits.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub end: Date,
}

/// Why a template could not take the place a recipe builder gave it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RecipeError {
    /// The code names no registered template.
    UnknownTemplate {
        /// The code as given.
        template: String,
    },
    /// The template is of a family the role does not build from.
    Family {
        /// The code as given.
        template: String,
        /// The family the registry holds it under.
        family: &'static str,
        /// The role, with the family it takes.
        role: &'static str,
        /// The family the role takes.
        takes: &'static str,
    },
    /// A projection sourced from a tenor basis strip whose legs do not fit
    /// the recipe — see [`CurveRecipe::check_basis_projections`].
    BasisLegs {
        /// The projection index as the recipe labels it.
        index: String,
        /// The tenor basis template.
        template: String,
        /// What does not fit, boxed so the error stays small.
        reason: Box<BasisLegsReason>,
    },
}

/// Why a tenor basis strip cannot source a projection.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BasisLegsReason {
    /// The projection's label is neither leg's index code.
    NotALeg {
        /// The spread leg's index code.
        spread: String,
        /// The base leg's index code.
        base: String,
    },
    /// The label is the index name both legs share, not a code.
    Ambiguous {
        /// The spread leg's index code.
        spread: String,
        /// The base leg's index code.
        base: String,
    },
    /// The recipe does not project the other leg's index.
    PeerNotProjected {
        /// The other leg's index code: the curve the basis is quoted against.
        peer: String,
    },
}

impl std::fmt::Display for RecipeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RecipeError::UnknownTemplate { template } => {
                write!(f, "no template is registered under {template}")
            }
            RecipeError::Family {
                template,
                family,
                role,
                takes,
            } => write!(
                f,
                "{template} is a {family} template; the {role} segment of a recipe takes a {takes} template"
            ),
            RecipeError::BasisLegs {
                index,
                template,
                reason,
            } => match reason.as_ref() {
                BasisLegsReason::NotALeg { spread, base } => write!(
                    f,
                    "projection {index} cannot be sourced from {template}: {index} is neither \
                     of its legs; the template's legs are {spread} and {base}"
                ),
                BasisLegsReason::Ambiguous { spread, base } => write!(
                    f,
                    "projection {index} cannot be sourced from {template}: both of its legs, \
                     {spread} and {base}, are {index}; name the projection by its index code"
                ),
                BasisLegsReason::PeerNotProjected { peer } => write!(
                    f,
                    "projection {index} cannot be sourced from {template}: the basis is quoted \
                     against {peer}, which this recipe does not project"
                ),
            },
        }
    }
}

impl std::error::Error for RecipeError {}

/// One line: the currency, the discount segments as `role template`, and
/// the projection indices with their source —
/// `"USD discount [deposit USD-SOFR-DEPO, policy USD-SOFR-MeetingOIS, futures USD-SOFR-3M-FUT, swaps USD-SOFR-OIS], projection [SOFR telescoping]"`.
impl std::fmt::Display for CurveRecipe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let discount: Vec<String> = self
            .discount
            .iter()
            .map(|s| format!("{} {}", s.role, s.template))
            .collect();
        let projection: Vec<String> = self
            .projection
            .iter()
            .map(|(index, source)| match source {
                Projection::Telescoping => format!("{index} telescoping"),
                Projection::OwnStrip(code) => format!("{index} {code}"),
            })
            .collect();
        write!(
            f,
            "{} discount [{}], projection [{}]",
            self.currency,
            discount.join(", "),
            projection.join(", ")
        )?;
        if let Some(via) = &self.triangulated {
            write!(f, ", triangulated via {via}")?;
        }
        if !self.windows.is_empty() {
            write!(f, ", windows [{}]", self.windows.len())?;
        }
        if self.overlap != Overlap::Trim {
            write!(f, ", overlap {}", self.overlap)?;
        }
        Ok(())
    }
}

/// A quote-less, per-currency topology: the discount segments in order, per
/// projection index its source, and any windows the recipe fixes. Keyed by
/// currency code (ISO 4217).
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CurveRecipe {
    currency: String,
    discount: Vec<Segment>,
    projection: BTreeMap<String, Projection>,
    windows: Vec<ExplicitWindow>,
    /// `Some(via)` declares a triangulated cross discount derived through hub
    /// currency `via` (see [`with_discount_via`](Self::with_discount_via)).
    triangulated: Option<String>,
    /// What binding a sheet does where its segments overlap.
    #[cfg_attr(feature = "serde", serde(default))]
    overlap: Overlap,
}

impl CurveRecipe {
    /// An empty recipe for `currency`, trimming overlapping segments.
    pub fn new(currency: impl Into<String>) -> Self {
        CurveRecipe {
            currency: currency.into(),
            discount: Vec::new(),
            projection: BTreeMap::new(),
            windows: Vec::new(),
            triangulated: None,
            overlap: Overlap::Trim,
        }
    }

    /// This recipe treating overlapping segments as `overlap` says.
    #[must_use]
    pub fn with_overlap(mut self, overlap: Overlap) -> Self {
        self.overlap = overlap;
        self
    }

    /// What binding a sheet does where its segments overlap.
    #[must_use]
    pub fn overlap(&self) -> Overlap {
        self.overlap
    }

    fn checked(code: &str, role: Role) -> Result<String, RecipeError> {
        let template = registry::lookup(code).ok_or_else(|| RecipeError::UnknownTemplate {
            template: code.to_owned(),
        })?;
        if !role.takes(&template) {
            return Err(RecipeError::Family {
                template: code.to_owned(),
                family: template.family(),
                role: role.name(),
                takes: role.family(),
            });
        }
        Ok(canonical(code))
    }

    fn with_segment(mut self, role: Role, code: &str) -> Result<Self, RecipeError> {
        let template = Self::checked(code, role)?;
        self.discount.push(Segment { role, template });
        Ok(self)
    }

    /// Appends a deposit segment on a money-market template.
    ///
    /// # Errors
    /// [`RecipeError`] for an unknown code or a template of another family.
    pub fn with_deposit(self, code: &str) -> Result<Self, RecipeError> {
        self.with_segment(Role::Deposit, code)
    }

    /// Appends a policy-path segment on a meeting-OIS template.
    ///
    /// # Errors
    /// As [`with_deposit`](Self::with_deposit).
    pub fn with_policy_path(self, code: &str) -> Result<Self, RecipeError> {
        self.with_segment(Role::PolicyPath, code)
    }

    /// Appends a futures segment on a rate-future template.
    ///
    /// # Errors
    /// As [`with_deposit`](Self::with_deposit).
    pub fn with_futures(self, code: &str) -> Result<Self, RecipeError> {
        self.with_segment(Role::Futures, code)
    }

    /// Appends a par-swap segment on an OIS or IRS template.
    ///
    /// # Errors
    /// As [`with_deposit`](Self::with_deposit).
    pub fn with_par_swaps(self, code: &str) -> Result<Self, RecipeError> {
        self.with_segment(Role::ParSwaps, code)
    }

    /// Appends an FX-swap segment on an FX-swap template: the short end of a
    /// cross-collateral discount, quoted as outrights or points against the
    /// collateral currency.
    ///
    /// # Errors
    /// As [`with_deposit`](Self::with_deposit).
    pub fn with_fx_swaps(self, code: &str) -> Result<Self, RecipeError> {
        self.with_segment(Role::FxSwaps, code)
    }

    /// Appends a basis segment on a floating-floating cross-currency template,
    /// without clearing what precedes it, so an FX-swap short end may be
    /// followed by a basis long end on one discount list.
    ///
    /// # Errors
    /// As [`with_deposit`](Self::with_deposit).
    pub fn with_basis(self, code: &str) -> Result<Self, RecipeError> {
        self.with_segment(Role::Basis, code)
    }

    /// Appends a fixed-vs-float cross-currency segment: the quote is the
    /// observable fixed rate, and the segment pins the cross discount directly
    /// from the collateral curves and the FX spot.
    ///
    /// # Errors
    /// As [`with_deposit`](Self::with_deposit).
    pub fn with_fixed_float_xccy(self, code: &str) -> Result<Self, RecipeError> {
        self.with_segment(Role::FixedFloatXccy, code)
    }

    /// Appends an NDF segment on an NDF template: the short end of an
    /// offshore discount, quoted as outrights or points against the
    /// settlement currency.
    ///
    /// # Errors
    /// As [`with_deposit`](Self::with_deposit).
    pub fn with_ndf(self, code: &str) -> Result<Self, RecipeError> {
        self.with_segment(Role::Ndf, code)
    }

    /// Declares that projection `index` has its own strip on `code`, an NDS
    /// template whose floating leg is that index: its par rates mark the
    /// index's forward curve against the settlement-currency discount and the
    /// local currency's discount under that collateral, both held. It belongs
    /// on the index's own-currency recipe, where its projection lives.
    ///
    /// # Errors
    /// [`RecipeError`] for an unknown code or a template that is not an NDS.
    pub fn with_nds_strip(
        mut self,
        index: impl Into<String>,
        code: &str,
    ) -> Result<Self, RecipeError> {
        let template = Self::checked(code, Role::Nds)?;
        self.projection
            .insert(index.into(), Projection::OwnStrip(template));
        Ok(self)
    }

    /// Declares that projection `index` has its own strip on `code`, a tenor
    /// basis template one of whose legs is that index: its quotes mark the
    /// index's forward curve against the other leg's, which this recipe must
    /// also project and which is solved first. `index` is the leg's index
    /// code (`EUR-EURIBOR-6M`), whichever leg carries the spread.
    ///
    /// The legs are checked against the whole recipe once it is complete:
    /// see [`check_basis_projections`](Self::check_basis_projections).
    ///
    /// # Errors
    /// [`RecipeError`] for an unknown code or a template that is not a tenor
    /// basis.
    pub fn with_basis_strip(
        mut self,
        index: impl Into<String>,
        code: &str,
    ) -> Result<Self, RecipeError> {
        let template = Self::checked(code, Role::TenorBasis)?;
        self.projection
            .insert(index.into(), Projection::OwnStrip(template));
        Ok(self)
    }

    /// For projection `index` sourced from a tenor basis strip, the index
    /// codes of the leg it solves and of the other leg, held: `None` where
    /// `index` is not sourced from one, or does not name a leg.
    #[must_use]
    pub fn basis_legs(&self, index: &str) -> Option<(String, String)> {
        let code = self.own_strip(index)?;
        let Some(AnyTemplate::TenorBasis(t)) = registry::lookup(code) else {
            return None;
        };
        let (spread, base) = (&t.spread.index_code, &t.base.index_code);
        if index.eq_ignore_ascii_case(spread) {
            Some((spread.clone(), base.clone()))
        } else if index.eq_ignore_ascii_case(base) {
            Some((base.clone(), spread.clone()))
        } else {
            None
        }
    }

    /// Whether this recipe projects the index with registry code `code`: an
    /// own swap strip floating on it, or a telescoping projection labelled by
    /// it or by its name in this recipe's currency.
    fn projects_index(&self, code: &str) -> bool {
        self.projection.iter().any(|(label, source)| match source {
            Projection::Telescoping => {
                label.eq_ignore_ascii_case(code)
                    || format!("{}-{label}", self.currency).eq_ignore_ascii_case(code)
            }
            Projection::OwnStrip(strip) => registry::lookup(strip)
                .and_then(|t| crate::products::swap_index_code(&t))
                .is_some_and(|i| i.eq_ignore_ascii_case(code)),
        })
    }

    /// Checks every projection sourced from a tenor basis strip against the
    /// complete recipe: its label is one leg's index code, not the name both
    /// legs share, and the other leg is projected by a swap strip or a
    /// telescoping projection of this recipe. A basis is never the peer of
    /// another basis.
    ///
    /// # Errors
    /// [`RecipeError::BasisLegs`] naming the projection, the template and
    /// what does not fit.
    pub fn check_basis_projections(&self) -> Result<(), RecipeError> {
        for (index, source) in &self.projection {
            let Projection::OwnStrip(code) = source else {
                continue;
            };
            let Some(AnyTemplate::TenorBasis(t)) = registry::lookup(code) else {
                continue;
            };
            let refused = |reason| RecipeError::BasisLegs {
                index: index.clone(),
                template: code.clone(),
                reason: Box::new(reason),
            };
            let (spread, base) = (t.spread.index_code.clone(), t.base.index_code.clone());
            let Some((_, peer)) = self.basis_legs(index) else {
                let shared = t.spread.index_name == t.base.index_name
                    && index.eq_ignore_ascii_case(&t.spread.index_name);
                return Err(refused(if shared {
                    BasisLegsReason::Ambiguous { spread, base }
                } else {
                    BasisLegsReason::NotALeg { spread, base }
                }));
            };
            if !self.projects_index(&peer) {
                return Err(refused(BasisLegsReason::PeerNotProjected { peer }));
            }
        }
        Ok(())
    }

    /// Declares that projection `index` telescopes onto the discount curve:
    /// a self-discounting overnight index with no strip of its own.
    #[must_use]
    pub fn with_telescoping(mut self, index: impl Into<String>) -> Self {
        self.projection
            .insert(index.into(), Projection::Telescoping);
        self
    }

    /// Declares that projection `index` has its own strip on `code`, an IRS
    /// template whose floating leg is that index.
    ///
    /// # Errors
    /// [`RecipeError`] for an unknown code or a template that is not a swap.
    pub fn with_own_strip(
        mut self,
        index: impl Into<String>,
        code: &str,
    ) -> Result<Self, RecipeError> {
        let template = Self::checked(code, Role::ParSwaps)?;
        self.projection
            .insert(index.into(), Projection::OwnStrip(template));
        Ok(self)
    }

    /// Fixes a window on `code`, a meeting-OIS or OIS template, whatever the
    /// sheet says: its quote is read from the sheet under that window.
    ///
    /// # Errors
    /// [`RecipeError`] for an unknown code or a template of another family.
    pub fn with_window(mut self, code: &str, start: Date, end: Date) -> Result<Self, RecipeError> {
        let template = registry::lookup(code).ok_or_else(|| RecipeError::UnknownTemplate {
            template: code.to_owned(),
        })?;
        if !matches!(template, AnyTemplate::MeetingOis(_) | AnyTemplate::Ois(_)) {
            return Err(RecipeError::Family {
                template: code.to_owned(),
                family: template.family(),
                role: "window",
                takes: "meeting-date OIS or OIS",
            });
        }
        self.windows.push(ExplicitWindow {
            template: canonical(code),
            start,
            end,
        });
        Ok(self)
    }

    /// Declares the discount curve as **triangulated** through hub currency
    /// `via`: derived as the discount ratio `DF(collateral-own) ×
    /// DF(cashflow-via) / DF(collateral-via)` with no quotes of its own. A
    /// triangulated recipe carries no segments: this clears any, and
    /// [`CurveRecipes::insert`] enforces the rest (cross key only,
    /// non-degenerate `via`, sources effective and themselves non-triangulated).
    #[must_use]
    pub fn with_discount_via(mut self, via: impl Into<String>) -> Self {
        self.discount.clear();
        self.triangulated = Some(via.into());
        self
    }

    /// The currency code this recipe builds for.
    pub fn currency(&self) -> &str {
        &self.currency
    }

    /// The discount segments in declaration order.
    pub fn discount(&self) -> &[Segment] {
        &self.discount
    }

    /// The template of the segment playing `role`, if the recipe has one.
    #[must_use]
    pub fn segment(&self, role: Role) -> Option<&str> {
        self.discount
            .iter()
            .find(|s| s.role == role)
            .map(|s| s.template.as_str())
    }

    /// Every template the recipe names: the discount segments' in order, then
    /// the own-strip projections', then the explicit windows'.
    pub fn templates(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self.discount.iter().map(|s| s.template.as_str()).collect();
        for source in self.projection.values() {
            if let Projection::OwnStrip(code) = source
                && !out.contains(&code.as_str())
            {
                out.push(code);
            }
        }
        for w in &self.windows {
            if !out.contains(&w.template.as_str()) {
                out.push(&w.template);
            }
        }
        out
    }

    /// The windows the recipe fixes.
    pub fn windows(&self) -> &[ExplicitWindow] {
        &self.windows
    }

    /// The FX-swap segment's template, or `None`.
    #[must_use]
    pub fn fx_swaps_segment(&self) -> Option<&str> {
        self.segment(Role::FxSwaps)
    }

    /// Whether the discount is FX-swap-implied alone: every segment is FX swaps.
    pub fn is_fx_implied(&self) -> bool {
        !self.discount.is_empty() && self.discount.iter().all(|s| s.role == Role::FxSwaps)
    }

    /// The hub currency of a triangulated cross discount, or `None`.
    pub fn discount_via(&self) -> Option<&str> {
        self.triangulated.as_deref()
    }

    /// Whether this recipe's discount curve is triangulated through a hub currency.
    pub fn is_triangulated(&self) -> bool {
        self.triangulated.is_some()
    }

    /// The projection-index names this recipe covers.
    pub fn projection_indices(&self) -> impl Iterator<Item = &str> {
        self.projection.keys().map(std::string::String::as_str)
    }

    /// How projection `index` is sourced, or `None` if the recipe does not cover it.
    pub fn projection(&self, index: &str) -> Option<&Projection> {
        self.projection.get(index)
    }

    /// The own-strip template of projection `index`, or `None` where it
    /// telescopes or is not covered.
    #[must_use]
    pub fn own_strip(&self, index: &str) -> Option<&str> {
        match self.projection.get(index) {
            Some(Projection::OwnStrip(code)) => Some(code),
            _ => None,
        }
    }

    /// Whether projection `index` telescopes onto the discount curve.
    pub fn telescopes(&self, index: &str) -> bool {
        matches!(self.projection.get(index), Some(Projection::Telescoping))
    }
}

// --- Declarative base registry ------------------------------------------------

/// A recipe constructor, registered against a `(cashflow_ccy, collateral_ccy)` key.
type RecipeMake = fn() -> CurveRecipe;

/// The registered default recipes, keyed by `(cashflow_ccy, collateral_ccy)`, each
/// single-sourced: a richer recipe in its own file, a par-OIS-only one as a row of
/// `ois::OIS_ONLY`. `(X, X)` is a currency's own recipe; `(X, Y)`
/// (X ≠ Y) is a cross-collateral recipe. This is the **immutable base**: never
/// mutated at runtime, and a recipe added here appears to callers without restating.
static REGISTRY: &[((&str, &str), RecipeMake)] = &[
    (("USD", "USD"), usd::recipe),
    (("EUR", "EUR"), eur::recipe),
    (("GBP", "GBP"), gbp::recipe),
    (("EUR", "USD"), eur_in_usd::recipe),
    (("USD", "EUR"), usd_in_eur::recipe),
    (("TRY", "USD"), try_in_usd::recipe),
    (("RON", "EUR"), ron_in_eur::recipe),
    (("JPY", "JPY"), ois::jpy),
    (("CHF", "CHF"), ois::chf),
    (("CAD", "CAD"), ois::cad),
    (("AUD", "AUD"), ois::aud),
    (("NZD", "NZD"), ois::nzd),
    (("TRY", "TRY"), ois::try_),
    (("ZAR", "ZAR"), ois::zar),
    (("ILS", "ILS"), ois::ils),
    (("INR", "INR"), ois::inr),
    (("NOK", "NOK"), ois::nok),
    (("SEK", "SEK"), ois::sek),
    (("MXN", "MXN"), ois::mxn),
    (("HKD", "HKD"), ois::hkd),
    (("SGD", "SGD"), ois::sgd),
    (("DKK", "DKK"), ois::dkk),
    (("THB", "THB"), ois::thb),
    (("KRW", "KRW"), ois::krw),
    // Central Europe: POLSTR with 3M WIBOR over it, and the two markets
    // marked as one curve off their term-index swaps.
    (("PLN", "PLN"), pln::recipe),
    (("HUF", "HUF"), huf::recipe),
    (("CZK", "CZK"), czk::recipe),
    // The offshore curves: each NDF currency with an NDS market under USD
    // collateral, marked from NDF outrights.
    (("KRW", "USD"), offshore::krw),
    (("INR", "USD"), offshore::inr),
    (("CNY", "USD"), offshore::cny),
    (("TWD", "USD"), offshore::twd),
    (("CLP", "USD"), offshore::clp),
    (("COP", "USD"), offshore::cop),
    (("BRL", "USD"), offshore::brl),
    (("MYR", "USD"), offshore::myr),
    (("IDR", "USD"), offshore::idr),
    (("PHP", "USD"), offshore::php),
];

/// The default recipe for `key`, or `None` if unregistered. Reads the immutable
/// base; for the *effective* recipe under user overrides, use [`CurveRecipes`].
pub fn recipe_for(key: &CollateralSpec) -> Option<CurveRecipe> {
    let (cashflow, collateral) = key.parts()?;
    REGISTRY
        .iter()
        .find(|((cf, col), _)| *cf == cashflow && *col == collateral)
        .map(|(_, make)| make())
}

/// The registered spelling of `code`, which the registry matches without
/// regard to case; `code` as given where it is not registered.
pub fn canonical(code: &str) -> String {
    let wanted = code.trim();
    registry::codes()
        .into_iter()
        .map(|(_, _, registered)| registered)
        .find(|registered| registered.eq_ignore_ascii_case(wanted))
        .map_or_else(|| wanted.to_owned(), str::to_owned)
}

/// A registry key from two currency codes, or `None` where either names no
/// currency.
///
/// The registry is keyed by currency **pairs**; a caller-chosen label outside
/// that space — a CSA agreement name, an implied-curve label — names no recipe,
/// which is why every entry point here answers absence for one rather than
/// failing on it.
fn keyed(cashflow: &str, collateral: &str) -> Option<CollateralSpec> {
    Some(CollateralSpec::under_csa(
        cashflow.parse().ok()?,
        collateral.parse().ok()?,
    ))
}

/// The registered base collateral keys.
pub fn collaterals() -> Vec<CollateralSpec> {
    REGISTRY
        .iter()
        .filter_map(|((cf, col), _)| keyed(cf, col))
        .collect()
}

/// A shipped recipe's segment, which names a registered template of the
/// role's family: a wrong code in a shipped file is a defect the unit test
/// over the registry catches, not a runtime condition.
pub(super) fn shipped(recipe: Result<CurveRecipe, RecipeError>) -> CurveRecipe {
    recipe.expect("a shipped recipe names registered templates of its roles' families")
}

// --- CurveRecipes: immutable base + mutable overlay -----------------------------

/// A cross-collateral-keyed recipe carried a projection entry — rejected at
/// [`CurveRecipes::insert`]. The projection namespace is flat and index-keyed: an
/// index projects off its **own-currency** curves, so a cross recipe's projection
/// entry would silently overwrite the own-currency projection pin for every trade
/// in a context. Only discounting varies by collateral.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrossRecipeProjectionError {
    /// The cross key the recipe was inserted under.
    pub key: CollateralSpec,
    /// The offending projection index (the first, when several).
    pub index: String,
}

impl std::fmt::Display for CrossRecipeProjectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "cross-collateral recipe {} must be projection-free, but declares projection \
             index {:?}: an index projects off its own-currency curves — only discounting \
             varies by collateral. Move the projection to the {} recipe.",
            self.key,
            self.index,
            own_recipe_of(&self.key),
        )
    }
}

impl std::error::Error for CrossRecipeProjectionError {}

/// A cross-collateral-keyed recipe carried a policy path or an explicit
/// window — rejected at [`CurveRecipes::insert`]. Policy steps shape an
/// index's own-currency short end; under a cross key only discounting varies
/// by collateral.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrossRecipeStepError {
    /// The cross key the recipe was inserted under.
    pub key: CollateralSpec,
    /// What was declared: `"policy"` or `"window"`.
    pub kind: String,
}

impl std::fmt::Display for CrossRecipeStepError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "cross-collateral recipe {} must carry no policy steps, but declares a \
             {} segment: meeting steps shape the {}-own short end — only \
             discounting varies by collateral. Move the policy path to the {} \
             recipe.",
            self.key,
            self.kind,
            self.key.cashflow_ccy().unwrap_or_default(),
            own_recipe_of(&self.key),
        )
    }
}

impl std::error::Error for CrossRecipeStepError {}

/// Why a triangulated declaration was rejected at [`CurveRecipes::insert`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TriangulatedRecipeError {
    /// A triangulated recipe was inserted under an own-currency key.
    OwnKey {
        /// The key.
        key: CollateralSpec,
    },
    /// The key decomposes into no currency pair.
    UnpairedKey {
        /// The key.
        key: CollateralSpec,
    },
    /// `via` is the key's collateral currency.
    DegenerateVia {
        /// The key.
        key: CollateralSpec,
        /// The hub as declared.
        via: String,
    },
    /// A source key the triangle needs resolves to nothing in this book.
    MissingSource {
        /// The key.
        key: CollateralSpec,
        /// The source key.
        source: CollateralSpec,
    },
    /// A source key is itself triangulated: chains are not supported.
    ChainedSource {
        /// The key.
        key: CollateralSpec,
        /// The source key.
        source: CollateralSpec,
    },
    /// A triangulated recipe carried a discount segment.
    MixedSegments {
        /// The key.
        key: CollateralSpec,
        /// The offending segment's role.
        role: Role,
    },
}

impl std::fmt::Display for TriangulatedRecipeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TriangulatedRecipeError::OwnKey { key } => write!(
                f,
                "triangulated recipe {key} is keyed to its own currency: a triangulated \
                 discount is a cross-collateral derivation — key it {{cashflow, collateral}}"
            ),
            TriangulatedRecipeError::UnpairedKey { key } => write!(
                f,
                "triangulated recipe {key} names no currency pair, so no triangle closes \
                 through it"
            ),
            TriangulatedRecipeError::DegenerateVia { key, via } => write!(
                f,
                "triangulated recipe {key} declares via={via:?}, which degenerates the \
                 triangle: use the direct cross routes (FX swaps / basis) for a \
                 directly-quoted pair"
            ),
            TriangulatedRecipeError::MissingSource { key, source } => write!(
                f,
                "triangulated recipe {key} needs source key {source}, which this book \
                 does not resolve: insert a recipe for {source} first"
            ),
            TriangulatedRecipeError::ChainedSource { key, source } => write!(
                f,
                "triangulated recipe {key} references source {source}, which is itself \
                 triangulated: chains are not supported (one hop only) — point both at \
                 quote-calibrated keys"
            ),
            TriangulatedRecipeError::MixedSegments { key, role } => write!(
                f,
                "triangulated recipe {key} must carry no segments, but declares a \
                 {role} segment: a triangulated discount is derived, not calibrated"
            ),
        }
    }
}

impl std::error::Error for TriangulatedRecipeError {}

/// Why a [`CurveRecipes::insert`] rejected a cross-collateral-keyed recipe.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CrossRecipeError {
    /// The cross recipe carried a projection entry.
    Projection(CrossRecipeProjectionError),
    /// The cross recipe carried a policy path or an explicit window.
    StepPillar(CrossRecipeStepError),
    /// A triangulated declaration was malformed (wrong key shape, degenerate via,
    /// missing or chained source).
    Triangulated(TriangulatedRecipeError),
}

impl std::fmt::Display for CrossRecipeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CrossRecipeError::Projection(e) => e.fmt(f),
            CrossRecipeError::StepPillar(e) => e.fmt(f),
            CrossRecipeError::Triangulated(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for CrossRecipeError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Projection(error) => Some(error),
            Self::StepPillar(error) => Some(error),
            Self::Triangulated(error) => Some(error),
        }
    }
}

/// A resolver layering user overrides over the immutable default base.
///
/// A book holds only the overlay; the defaults are resolved live from the immutable
/// base ([`recipe_for`]), so every book shares the one base copy and an override
/// never mutates it. [`resolve`](CurveRecipes::resolve) returns overlay ▸ base ▸
/// absence.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CurveRecipes {
    overlay: HashMap<RecipeKey, CurveRecipe>,
}

impl CurveRecipes {
    /// A book seeded from the immutable base: the overlay starts empty and every key
    /// falls through to the base until overridden.
    #[must_use]
    pub fn with_defaults() -> Self {
        CurveRecipes::default()
    }

    /// Adds an overlay entry for `key`, shadowing any default. The base is untouched:
    /// another book created with defaults still resolves `key` to the original
    /// default.
    ///
    /// A recipe stored under a **cross** key (`cashflow ≠ collateral`) MUST be
    /// projection-free (no own-forward entries, no telescoping entries) and
    /// policy-free (no policy path, no explicit window) — see
    /// [`CrossRecipeError`]. Rejection leaves the book unchanged.
    ///
    /// # Errors
    ///
    /// [`CrossRecipeError::Projection`] naming the key and the offending index
    /// when a cross-keyed recipe carries a projection entry, and the step
    /// variant when it carries a policy path or a window. Either way the book
    /// is left as it was.
    pub fn insert(
        &mut self,
        key: CollateralSpec,
        recipe: CurveRecipe,
    ) -> Result<(), CrossRecipeError> {
        if !key.is_own_collateral() {
            if let Some(index) = recipe.projection_indices().next() {
                return Err(CrossRecipeError::Projection(CrossRecipeProjectionError {
                    key,
                    index: index.to_string(),
                }));
            }
            if recipe.segment(Role::PolicyPath).is_some() {
                return Err(CrossRecipeError::StepPillar(CrossRecipeStepError {
                    key,
                    kind: "policy".to_owned(),
                }));
            }
            if !recipe.windows().is_empty() {
                return Err(CrossRecipeError::StepPillar(CrossRecipeStepError {
                    key,
                    kind: "window".to_owned(),
                }));
            }
        }
        if let Some(via) = recipe.discount_via() {
            self.validate_triangulated(&key, via, &recipe)?;
        }
        self.overlay.insert(key, recipe);
        Ok(())
    }

    /// The effective recipe for `key`: the overlay entry if present, otherwise the
    /// base default, otherwise `None` (the caller fails loud by key name).
    pub fn resolve(&self, key: &CollateralSpec) -> Option<CurveRecipe> {
        self.overlay.get(key).cloned().or_else(|| recipe_for(key))
    }

    /// Validates a triangulated declaration against this book: cross key only,
    /// non-degenerate `via`, no leftover segments, and all three source keys —
    /// `{collateral, collateral}`, `{cashflow, via}`, `{collateral, via}` —
    /// effective and themselves non-triangulated (one hop only).
    fn validate_triangulated(
        &self,
        key: &CollateralSpec,
        via: &str,
        recipe: &CurveRecipe,
    ) -> Result<(), CrossRecipeError> {
        use TriangulatedRecipeError as E;
        let fail = |e: E| Err(CrossRecipeError::Triangulated(e));
        if key.is_own_collateral() {
            return fail(E::OwnKey { key: key.clone() });
        }
        if key.parts().is_none() {
            return fail(E::UnpairedKey { key: key.clone() });
        }
        if is_degenerate_hub(key, via) {
            return fail(E::DegenerateVia {
                key: key.clone(),
                via: via.to_string(),
            });
        }
        if let Some(segment) = recipe.discount().first() {
            return fail(E::MixedSegments {
                key: key.clone(),
                role: segment.role,
            });
        }
        let Some(sources) = triangulated_sources(key, via) else {
            return fail(E::UnpairedKey { key: key.clone() });
        };
        for source in sources {
            match self.resolve(&source) {
                None => {
                    return fail(E::MissingSource {
                        key: key.clone(),
                        source,
                    });
                }
                Some(r) if r.is_triangulated() => {
                    return fail(E::ChainedSource {
                        key: key.clone(),
                        source,
                    });
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// The effective collateral keys this book can resolve: the de-duplicated union of
    /// the immutable base registry keys ([`collaterals`]) and the overlay keys, sorted
    /// by `(cashflow, collateral)` so the order is deterministic. Every returned key
    /// resolves (via [`resolve`](CurveRecipes::resolve)) to a recipe — including
    /// from-scratch overlay keys absent from the base; an overridden base key appears
    /// exactly once. The overlay map itself is never exposed, only its keys.
    pub fn effective_keys(&self) -> Vec<RecipeKey> {
        let mut keys: Vec<RecipeKey> = collaterals();
        for k in self.overlay.keys() {
            if !keys.contains(k) {
                keys.push(k.clone());
            }
        }
        keys.sort_by(|a, b| {
            (a.cashflow_ccy(), a.collateral_ccy()).cmp(&(b.cashflow_ccy(), b.collateral_ccy()))
        });
        keys
    }
}

/// Whether `via` is `key`'s collateral currency, which collapses the triangle
/// onto the key itself (`{Y,Y} · {X,Y} / {Y,Y}`): the one rule a recipe and a
/// market pin share.
///
/// A hub equal to the cash-flow currency is not degenerate. It is the
/// collateral switch: X under Y is `{Y,Y} · {X,X} / {Y,X}`, the opposite
/// collateral direction of a pair read off the one curve solved for it, so
/// both directions agree on every FX forward.
pub(crate) fn is_degenerate_hub(key: &CollateralSpec, via: &str) -> bool {
    key.parts().is_some_and(|(_, collateral)| via == collateral)
}

/// The three source keys of a triangulated cross discount `{cashflow, collateral}`
/// derived through `via`, in ratio order: base `{collateral, collateral}`,
/// numerator `{cashflow, via}`, denominator `{collateral, via}`.
pub(crate) fn triangulated_sources(key: &CollateralSpec, via: &str) -> Option<[CollateralSpec; 3]> {
    let (cashflow, collateral) = key.parts()?;
    Some([
        keyed(collateral, collateral)?,
        keyed(cashflow, via)?,
        keyed(collateral, via)?,
    ])
}

/// The `{cashflow}-own` recipe a cross key's misplaced entry belongs in, named
/// for a message. A key that decomposes into no currency pair has no own
/// recipe to name, and says so rather than inventing a currency.
fn own_recipe_of(key: &CollateralSpec) -> String {
    match key.cashflow_ccy() {
        Some(ccy) => format!("{ccy}-own"),
        None => "cashflow-currency's own".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    /// Own-currency cash collateral, from a code — the shape the base registry
    /// is keyed by. Panics on a non-currency, which in a test is the point.
    fn cash(currency: &str) -> CollateralSpec {
        keyed(currency, currency).expect("a currency code")
    }

    /// A cross-collateral key from two codes.
    fn cross(cashflow: &str, collateral: &str) -> CollateralSpec {
        keyed(cashflow, collateral).expect("two currency codes")
    }

    /// A recipe prints one line: currency, segments as role and template, and
    /// the projection indices with their source — what Python's `str(recipe)`
    /// shows.
    #[test]
    fn a_recipe_prints_its_one_line_summary() {
        let recipe = recipe_for(&cash("USD")).unwrap();
        assert_eq!(
            recipe.to_string(),
            "USD discount [deposit USD-SOFR-DEPO, policy USD-SOFR-MeetingOIS, futures USD-SOFR-3M-FUT, swaps USD-SOFR-OIS], projection [SOFR telescoping]"
        );
    }

    /// A recipe trims by default and says so only when it does not: the
    /// summary names `allow` and `refuse`, and is unchanged under `trim`.
    #[test]
    fn a_recipe_names_its_overlap_setting_only_when_not_trimming() {
        let recipe = recipe_for(&cash("USD")).unwrap();
        assert_eq!(recipe.overlap(), Overlap::Trim);
        let plain = recipe.to_string();
        assert_eq!(
            recipe.clone().with_overlap(Overlap::Trim).to_string(),
            plain
        );
        for (overlap, tail) in [
            (Overlap::Allow, ", overlap allow"),
            (Overlap::Refuse, ", overlap refuse"),
        ] {
            let shown = recipe.clone().with_overlap(overlap).to_string();
            assert_eq!(shown, format!("{plain}{tail}"));
        }
        for (spelling, overlap) in [
            ("trim", Overlap::Trim),
            (" Refuse ", Overlap::Refuse),
            ("ALLOW", Overlap::Allow),
        ] {
            assert_eq!(spelling.parse::<Overlap>(), Ok(overlap));
        }
        let err = "skip".parse::<Overlap>().expect_err("not a setting");
        assert!(err.to_string().contains("trim, refuse, allow"), "{err}");
    }

    /// The shipped USD, EUR and GBP recipes have the expected topologies,
    /// and every template they name is of its role's family.
    #[test]
    fn the_shipped_recipes_have_the_expected_topologies() {
        let usd = recipe_for(&cash("USD")).unwrap();
        let codes: Vec<&str> = usd.discount().iter().map(|s| s.template.as_str()).collect();
        assert_eq!(
            codes,
            [
                "USD-SOFR-DEPO",
                "USD-SOFR-MeetingOIS",
                "USD-SOFR-3M-FUT",
                "USD-SOFR-OIS"
            ]
        );
        assert!(usd.telescopes("SOFR") && usd.windows().is_empty());
        let eur = recipe_for(&cash("EUR")).unwrap();
        assert_eq!(eur.segment(Role::ParSwaps), Some("EUR-ESTR-OIS"));
        assert_eq!(eur.own_strip("EURIBOR"), Some("EUR-EURIBOR-3M-IRS"));
        assert!(eur.telescopes("ESTR"));
        let gbp = recipe_for(&cash("GBP")).unwrap();
        assert_eq!(gbp.segment(Role::Deposit), Some("GBP-SONIA-DEPO"));
        assert_eq!(gbp.segment(Role::PolicyPath), Some("GBP-SONIA-MeetingOIS"));
        assert!(gbp.telescopes("SONIA"));
        for key in collaterals() {
            let recipe = recipe_for(&key).unwrap();
            for code in recipe.templates() {
                assert!(
                    registry::lookup(code).is_some(),
                    "{key}: {code} is registered"
                );
            }
        }
    }

    /// A template of the wrong family is refused by name at the builder.
    #[test]
    fn a_template_of_the_wrong_family_is_refused() {
        let err = CurveRecipe::new("USD")
            .with_futures("USD-SOFR-OIS")
            .expect_err("an OIS is not a future");
        assert!(
            matches!(err, RecipeError::Family { role, .. } if role == "futures"),
            "{err}"
        );
        assert!(err.to_string().contains("rate future"), "{err}");
        let err = CurveRecipe::new("USD")
            .with_policy_path("USD-SOFR-3M-FUT")
            .expect_err("a future is not a meeting template");
        assert!(err.to_string().contains("meeting-date OIS"), "{err}");
        let err = CurveRecipe::new("USD")
            .with_deposit("NO-SUCH-TEMPLATE")
            .expect_err("unknown");
        assert!(matches!(err, RecipeError::UnknownTemplate { .. }));
        let err = CurveRecipe::new("USD")
            .with_window("USD-SOFR-DEPO", d(2026, 10, 29), d(2026, 12, 10))
            .expect_err("a deposit takes no window");
        assert!(err.to_string().contains("window"), "{err}");
    }

    /// An explicit window rides beside the segments and shows in the summary.
    #[test]
    fn an_explicit_window_is_carried() {
        let recipe = CurveRecipe::new("GBP")
            .with_par_swaps("GBP-SONIA-OIS")
            .unwrap()
            .with_window("GBP-SONIA-MeetingOIS", d(2026, 11, 5), d(2026, 12, 17))
            .unwrap();
        assert_eq!(recipe.windows().len(), 1);
        assert!(recipe.to_string().ends_with("windows [1]"));
        assert_eq!(
            recipe.templates(),
            ["GBP-SONIA-OIS", "GBP-SONIA-MeetingOIS"]
        );
    }

    #[test]
    fn the_shipped_cross_recipes_read_back_their_routes() {
        let ffx = recipe_for(&cross("TRY", "USD")).unwrap();
        assert_eq!(
            ffx.discount(),
            &[Segment {
                role: Role::FixedFloatXccy,
                template: "TRY-USD-CCS".to_owned(),
            }]
        );
        let blended = recipe_for(&cross("EUR", "USD")).unwrap();
        assert_eq!(blended.fx_swaps_segment(), Some("EUR-USD-FXSWAP"));
        assert_eq!(
            blended.segment(Role::Basis),
            Some("EUR-USD-ESTR-SOFR-BASIS")
        );
        assert!(!blended.is_fx_implied());
        let switch = recipe_for(&cross("USD", "EUR")).unwrap();
        assert!(switch.is_triangulated() && switch.discount().is_empty());
        assert_eq!(switch.discount_via(), Some("USD"));
    }

    #[test]
    fn unregistered_currency_is_absent() {
        // RON has no own-currency recipe: its only curve is under EUR.
        assert!(recipe_for(&cash("RON")).is_none());
    }

    #[test]
    fn the_pln_recipe_is_polstr_with_wibor_over_it() {
        let recipe = recipe_for(&cash("PLN")).expect("PLN ships a recipe");
        assert_eq!(
            recipe.discount(),
            &[Segment {
                role: Role::ParSwaps,
                template: "PLN-POLSTR-OIS".to_owned(),
            }]
        );
        assert!(recipe.telescopes("POLSTR"));
        assert_eq!(recipe.own_strip("WIBOR"), Some("PLN-WIBOR-3M-IRS"));
        assert_eq!(recipe.projection_indices().count(), 2);
    }

    #[test]
    fn the_huf_and_czk_recipes_are_one_term_index_strip() {
        for (ccy, template, index) in [
            ("HUF", "HUF-BUBOR-6M-IRS", "HUF-BUBOR-6M"),
            ("CZK", "CZK-PRIBOR-6M-IRS", "CZK-PRIBOR-6M"),
        ] {
            let recipe = recipe_for(&cash(ccy)).unwrap_or_else(|| panic!("{ccy} ships a recipe"));
            assert_eq!(
                recipe.discount(),
                &[Segment {
                    role: Role::ParSwaps,
                    template: template.to_owned(),
                }],
                "{ccy}"
            );
            assert!(recipe.telescopes(index), "{ccy}");
            assert_eq!(recipe.projection_indices().count(), 1, "{ccy}");
        }
    }

    #[test]
    fn the_ron_recipe_is_the_fixed_float_cross_under_eur_and_nothing_else() {
        let recipe = recipe_for(&cross("RON", "EUR")).expect("RON under EUR ships");
        assert_eq!(
            recipe.discount(),
            &[Segment {
                role: Role::FixedFloatXccy,
                template: "RON-EUR-CCS".to_owned(),
            }]
        );
        assert!(recipe_for(&cash("RON")).is_none());
    }

    #[test]
    fn the_krw_recipe_carries_the_cd_nds_strip() {
        let recipe = recipe_for(&cash("KRW")).expect("KRW ships a recipe");
        assert!(recipe.telescopes("KOFR"));
        assert_eq!(recipe.projection_indices().count(), 2);
        assert!(recipe.projection_indices().any(|i| i == "KRW-CD-3M"));
    }

    #[test]
    fn every_ois_only_recipe_is_its_template_and_a_telescope() {
        for (ccy, template, index) in ois::OIS_ONLY {
            let recipe = recipe_for(&cash(ccy)).unwrap_or_else(|| panic!("{ccy} ships a recipe"));
            assert_eq!(recipe.currency(), ccy);
            assert_eq!(
                recipe.discount(),
                &[Segment {
                    role: Role::ParSwaps,
                    template: template.to_owned(),
                }],
                "{ccy}"
            );
            assert!(recipe.telescopes(index), "{ccy} telescopes {index}");
            assert_eq!(recipe.projection_indices().count(), 1, "{ccy}");
            assert!(recipe.windows().is_empty(), "{ccy}");
            // The label is the template's own index code without its currency.
            let code = crate::products::swap_index_code(
                &registry::lookup(template).expect("a registered template"),
            )
            .expect("an indexed OIS template");
            assert_eq!(code, format!("{ccy}-{index}"), "{template}");
        }
    }

    #[test]
    fn registered_currencies_enumerable() {
        let keys = collaterals();
        assert!(keys.contains(&cash("USD")) && keys.contains(&cash("GBP")));
        assert_eq!(keys.len(), REGISTRY.len());
    }

    fn sonia_only() -> CurveRecipe {
        CurveRecipe::new("GBP")
            .with_par_swaps("GBP-SONIA-OIS")
            .unwrap()
            .with_telescoping("SONIA")
    }

    #[test]
    fn override_shadows_default_without_mutating_base() {
        let key = cash("USD");
        let mut book = CurveRecipes::with_defaults();
        book.insert(key.clone(), sonia_only()).unwrap();
        assert_eq!(book.resolve(&key).unwrap().discount().len(), 1);
        assert_eq!(recipe_for(&key).unwrap().discount().len(), 4);
        assert_eq!(
            CurveRecipes::with_defaults()
                .resolve(&key)
                .unwrap()
                .discount()
                .len(),
            4
        );
    }

    #[test]
    fn unoverridden_key_falls_through_to_base() {
        let book = CurveRecipes::with_defaults();
        assert_eq!(book.resolve(&cash("EUR")), recipe_for(&cash("EUR")));
    }

    #[test]
    fn absent_key_fails_loud_across_both_layers() {
        let book = CurveRecipes::with_defaults();
        assert!(book.resolve(&cash("RON")).is_none());
    }

    #[test]
    fn effective_keys_span_base_and_overlay_without_duplication() {
        let mut book = CurveRecipes::with_defaults();
        book.insert(cash("RON"), CurveRecipe::new("RON")).unwrap();
        book.insert(cash("USD"), sonia_only()).unwrap();
        let keys = book.effective_keys();
        assert_eq!(keys.iter().filter(|k| **k == cash("USD")).count(), 1);
        assert!(keys.contains(&cash("RON")));
        assert_eq!(keys.len(), collaterals().len() + 1);
        for k in &keys {
            assert!(book.resolve(k).is_some(), "{k}");
        }
    }

    #[test]
    fn projected_cross_recipe_rejected_at_insert_book_unchanged() {
        let mut book = CurveRecipes::with_defaults();
        let before = book.clone();
        let err = book
            .insert(
                cross("GBP", "USD"),
                CurveRecipe::new("GBP")
                    .with_basis("GBP-USD-SONIA-SOFR-BASIS")
                    .unwrap()
                    .with_telescoping("SONIA"),
            )
            .expect_err("a cross recipe carries no projection");
        assert!(matches!(err, CrossRecipeError::Projection(ref e) if e.index == "SONIA"));
        assert!(err.to_string().contains("GBP-own"), "{err}");
        assert_eq!(book, before);
    }

    #[test]
    fn policy_cross_recipe_rejected_at_insert() {
        let mut book = CurveRecipes::with_defaults();
        let err = book
            .insert(
                cross("GBP", "USD"),
                CurveRecipe::new("GBP")
                    .with_policy_path("GBP-SONIA-MeetingOIS")
                    .unwrap(),
            )
            .expect_err("a cross recipe carries no policy path");
        assert!(matches!(err, CrossRecipeError::StepPillar(ref e) if e.kind == "policy"));
        assert!(err.to_string().contains("policy"), "{err}");
        let err = book
            .insert(
                cross("GBP", "USD"),
                CurveRecipe::new("GBP")
                    .with_window("GBP-SONIA-OIS", d(2026, 11, 5), d(2026, 12, 17))
                    .unwrap(),
            )
            .expect_err("a cross recipe carries no window");
        assert!(matches!(err, CrossRecipeError::StepPillar(ref e) if e.kind == "window"));
    }

    #[test]
    fn discount_only_cross_recipe_inserts() {
        let mut book = CurveRecipes::with_defaults();
        book.insert(
            cross("GBP", "USD"),
            CurveRecipe::new("GBP")
                .with_basis("GBP-USD-SONIA-SOFR-BASIS")
                .unwrap(),
        )
        .unwrap();
        assert!(book.resolve(&cross("GBP", "USD")).is_some());
    }

    #[test]
    fn shipped_cross_recipes_are_projection_free() {
        for key in collaterals().into_iter().filter(|k| !k.is_own_collateral()) {
            let recipe = recipe_for(&key).unwrap();
            assert_eq!(recipe.projection_indices().count(), 0, "{key}");
            assert!(
                recipe.segment(Role::PolicyPath).is_none() && recipe.windows().is_empty(),
                "{key}"
            );
            let mut book = CurveRecipes::with_defaults();
            book.insert(key.clone(), recipe)
                .expect("a shipped cross recipe re-inserts");
        }
    }

    // --- triangulated cross discounts ---------------------------------------------

    fn basis_under_usd(cash: &str) -> CurveRecipe {
        let code = match cash {
            "GBP" => "GBP-USD-SONIA-SOFR-BASIS",
            "EUR" => "EUR-USD-ESTR-SOFR-BASIS",
            other => panic!("no basis template for {other}"),
        };
        CurveRecipe::new(cash).with_basis(code).unwrap()
    }

    fn gbp_eur_book() -> CurveRecipes {
        // {GBP,USD} and {EUR,USD} overlays so a {GBP,EUR}-via-USD triangle closes
        // (EUR-own is a shipped default).
        let mut book = CurveRecipes::with_defaults();
        book.insert(cross("GBP", "USD"), basis_under_usd("GBP"))
            .unwrap();
        book.insert(cross("EUR", "USD"), basis_under_usd("EUR"))
            .unwrap();
        book
    }

    #[test]
    fn triangulated_insert_resolves_with_readback() {
        let mut book = gbp_eur_book();
        let key = cross("GBP", "EUR");
        book.insert(
            key.clone(),
            CurveRecipe::new("GBP").with_discount_via("USD"),
        )
        .unwrap();
        let recipe = book.resolve(&key).unwrap();
        assert_eq!(recipe.discount_via(), Some("USD"));
        assert!(recipe.is_triangulated() && recipe.discount().is_empty());
        assert!(recipe.to_string().contains("triangulated via USD"));
    }

    #[test]
    fn triangulated_own_key_rejected() {
        let mut book = gbp_eur_book();
        let err = book
            .insert(
                cash("GBP"),
                CurveRecipe::new("GBP").with_discount_via("USD"),
            )
            .expect_err("own key");
        assert!(matches!(
            err,
            CrossRecipeError::Triangulated(TriangulatedRecipeError::OwnKey { .. })
        ));
    }

    #[test]
    fn triangulated_degenerate_via_rejected_naming_direct_routes() {
        let mut book = gbp_eur_book();
        let err = book
            .insert(
                cross("GBP", "EUR"),
                CurveRecipe::new("GBP").with_discount_via("EUR"),
            )
            .expect_err("degenerate via");
        assert!(err.to_string().contains("direct cross routes"), "{err}");
    }

    #[test]
    fn eur_under_usd_is_one_ladder_of_fx_swaps_then_basis() {
        let recipe = recipe_for(&cross("EUR", "USD")).expect("shipped");
        let segments: Vec<(Role, &str)> = recipe
            .discount()
            .iter()
            .map(|s| (s.role, s.template.as_str()))
            .collect();
        assert_eq!(
            segments,
            [
                (Role::FxSwaps, "EUR-USD-FXSWAP"),
                (Role::Basis, "EUR-USD-ESTR-SOFR-BASIS"),
            ]
        );
        assert_eq!(recipe.currency(), "EUR");
        assert_eq!(recipe.projection_indices().count(), 0);
    }

    #[test]
    fn triangulated_via_the_cashflow_currency_is_the_collateral_switch() {
        // USD under EUR via USD reads EUR, USD and EUR-under-USD.
        let mut book = gbp_eur_book();
        let key = cross("USD", "EUR");
        book.insert(
            key.clone(),
            CurveRecipe::new("USD").with_discount_via("USD"),
        )
        .expect("the switch hub is not degenerate");
        assert_eq!(book.resolve(&key).unwrap().discount_via(), Some("USD"));
        assert_eq!(
            triangulated_sources(&key, "USD").unwrap(),
            [
                CollateralSpec::Currency("EUR".parse().unwrap()),
                CollateralSpec::Currency("USD".parse().unwrap()),
                cross("EUR", "USD"),
            ]
        );
        assert!(!is_degenerate_hub(&key, "USD") && is_degenerate_hub(&key, "EUR"));
    }

    #[test]
    fn triangulated_missing_source_names_the_key() {
        let mut book = CurveRecipes::with_defaults();
        let err = book
            .insert(
                cross("GBP", "EUR"),
                CurveRecipe::new("GBP").with_discount_via("USD"),
            )
            .expect_err("no {GBP,USD}");
        assert!(
            matches!(err, CrossRecipeError::Triangulated(TriangulatedRecipeError::MissingSource { ref source, .. }) if *source == cross("GBP", "USD")),
            "{err}"
        );
    }

    #[test]
    fn triangulated_chained_source_rejected() {
        let mut book = gbp_eur_book();
        book.insert(
            cross("GBP", "EUR"),
            CurveRecipe::new("GBP").with_discount_via("USD"),
        )
        .unwrap();
        // {USD,GBP} via EUR would read {USD,EUR} (shipped) and {GBP,EUR} (triangulated).
        let err = book
            .insert(
                cross("USD", "GBP"),
                CurveRecipe::new("USD").with_discount_via("EUR"),
            )
            .expect_err("a chained source");
        assert!(
            matches!(
                err,
                CrossRecipeError::Triangulated(TriangulatedRecipeError::ChainedSource { .. })
            ),
            "{err}"
        );
    }

    #[test]
    fn triangulated_mixed_segments_rejected() {
        let mut book = gbp_eur_book();
        let mixed = CurveRecipe::new("GBP")
            .with_discount_via("USD")
            .with_basis("GBP-USD-SONIA-SOFR-BASIS")
            .unwrap();
        let err = book
            .insert(cross("GBP", "EUR"), mixed)
            .expect_err("segments beside a triangulation");
        assert!(
            matches!(
                err,
                CrossRecipeError::Triangulated(TriangulatedRecipeError::MixedSegments {
                    role: Role::Basis,
                    ..
                })
            ),
            "{err}"
        );
        assert!(err.to_string().contains("derived, not calibrated"), "{err}");
    }
}
