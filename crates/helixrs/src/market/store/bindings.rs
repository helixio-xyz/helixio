//! Binding market data and calibration results to a market.

use super::identifiers::{CurveIdRef, MarkIdRef};
use super::state::{CreditEntry, Mark, Term, VolSurface};
use super::{
    DegenerateHub, MarketContext, PinnedCurve, PinnedInflation, PinnedSurvival, ProjectionKey,
};
use crate::calibration::CurveProvenance;
use crate::curves::discount::{CurveError, YieldCurve};
use crate::curves::family::Curve;
use crate::curves::inflation::Inflation;
use crate::curves::survival::Survival;
use crate::market::context::{
    CollateralSpec, PricingError, ResolvedCredit, ResolvedCurve, ResolvedInflation,
};
use crate::market::risk::{CurveId, MarkId, MarketInputId, RiskError, VolSurfaceId};
use crate::marketdata::base_correlation::BaseCorrelation;
use crate::marketdata::cms_spread_correlation::CmsSpreadCorrelationCurve;
use crate::marketdata::credit_vol::CreditVolSurface;
use crate::marketdata::fixings::{FixingHistory, FixingStore};
use crate::marketdata::future_option_vol::FutureOptionVolSurface;
use crate::marketdata::fx::FxRates;
use crate::marketdata::fx_vol::FxVolSurface;
use crate::marketdata::inflation_vol::{CpiVolSurface, YoyVolSurface};
use crate::marketdata::rate_vol::RateVolSurface;
use crate::statics::credit_identity::{CreditCurveId, CreditIndexId};
use crate::statics::listed_future::ListedFutureId;
use crate::statics::money::Currency;
use jiff::civil::Date;
use std::sync::Arc;

/// A rate smile as the store holds it.
fn smile_store(smile: crate::marketdata::rate_vol::RateSmile) -> VolSurface {
    match smile {
        crate::marketdata::rate_vol::RateSmile::Grid(g) => VolSurface::Rate(g),
        crate::marketdata::rate_vol::RateSmile::Sabr(s) => VolSurface::Sabr(s),
    }
}

/// Refuses a repo spread pinned as a rate curve: it is pinned over its base
/// with `with_repo_spread`, and read alone it discounts off the spread.
fn refuse_spread(pinned: &PinnedCurve, store: &str, key: &str) {
    assert!(
        !matches!(pinned.curve.as_ref(), Curve::RepoSpread(_)),
        "a RepoSpread is a spread, not a {store} curve for {key}: pin it with \
         with_repo_spread over its base"
    );
}

/// The date a rate curve is a curve as of — what a bind checks it against.
///
/// Read through the passive lift, which borrows its parameters, so the check
/// allocates nothing.
pub(super) fn curve_date(curve: &Curve) -> Date {
    ResolvedCurve::<f64>::lift(curve).reference_date()
}

/// The date a survival curve is a curve as of.
pub(super) fn survival_date(curve: &Survival) -> Date {
    use crate::curves::survival::SurvivalProbability;
    ResolvedCredit::<f64>::lift(curve, None).reference_date()
}

/// The date an inflation curve is a curve as of.
pub(super) fn inflation_date(curve: &Inflation) -> Date {
    use crate::curves::inflation::InflationCurve;
    ResolvedInflation::<f64>::lift(curve).reference_date()
}

impl MarketContext {
    /// This market with `curve` pinned as the discount curve for `collateral`.
    ///
    /// A currency is its own standard collateral, so the constant is passed
    /// as written; a named collateral is parsed or built.
    ///
    /// ```
    /// use helixrs::{Curve, Currency, DayCountFraction, MarketContext};
    ///
    /// let today = helixrs::dates::from_ymd(2026, 1, 5).expect("a real date");
    /// let curve = Curve::flat(today, 0.04, DayCountFraction::Act365Fixed)?;
    /// let market = MarketContext::new(today).with_discount(Currency::USD, curve);
    /// assert!(market.discount(&Currency::USD.into()).is_ok());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Panics
    /// If `curve` is a [`Curve::RepoSpread`]: a spread is pinned over its base
    /// with [`with_repo_spread`](Self::with_repo_spread), and as a rate curve
    /// it would discount off the spread alone.
    #[must_use]
    #[allow(
        clippy::needless_pass_by_value,
        reason = "the key is taken by value, as every pinning verb takes it; the requote reads it last"
    )]
    pub fn with_discount(
        mut self,
        collateral: impl Into<CollateralSpec>,
        curve: impl Into<PinnedCurve>,
    ) -> Self {
        let collateral = collateral.into();
        let pinned = curve.into();
        refuse_spread(&pinned, "discount", &collateral.to_string());
        self.note_reference_date(
            "discount",
            &collateral.to_string(),
            curve_date(&pinned.curve),
        );
        self.layout.take();
        self.record_provenance(CurveId::Discount(collateral.clone()), &pinned);
        self.state.terms.insert(
            CurveId::Discount(collateral.clone()),
            Term::Rate(pinned.curve),
        );
        // A held bond quote is the observation; the spread derived from it is
        // only right over the curve it was solved on.
        self.requoted_over(&collateral)
    }

    /// This market with cash flows in `currency` under a `collateral` CSA
    /// discounted through hub currency `via`: the key
    /// [`CollateralSpec::under_csa`] reads `D(collateral) · D(currency under
    /// via) / D(collateral under via)`, the three keys a triangulated recipe
    /// names, composed at resolution. Nothing is copied, so a later pin of a
    /// source moves the key, and its risk lands on the sources.
    ///
    /// `via` may be `currency` itself: the collateral switch, `D(collateral) ·
    /// D(currency) / D(collateral under currency)`, which reads one direction
    /// of a pair off the curve solved for the other.
    ///
    /// # Errors
    /// [`DegenerateHub`] where `via` is `collateral`.
    pub fn with_discount_via(
        mut self,
        currency: Currency,
        via: Currency,
        collateral: Currency,
    ) -> Result<Self, DegenerateHub> {
        let key = CollateralSpec::under_csa(currency, collateral);
        let Some([base, numerator, denominator]) =
            crate::statics::recipes::triangulated_sources(&key, via.code())
                .filter(|_| !crate::statics::recipes::is_degenerate_hub(&key, via.code()))
        else {
            return Err(DegenerateHub { key, via });
        };
        // A ratio holds no curve, so nothing it binds is dated; a curve it
        // replaces may have been, and that curve's mismatch goes with it.
        match self.as_of {
            Some(as_of) => self.note_reference_date("discount", &key.to_string(), as_of),
            None => {
                self.misdated.remove(&("discount", key.to_string()));
            }
        }
        self.layout.take();
        self.state.terms.insert(
            CurveId::Discount(key),
            Term::DiscountRatio {
                base: CurveId::Discount(base),
                numerator: CurveId::Discount(numerator),
                denominator: CurveId::Discount(denominator),
            },
        );
        Ok(self)
    }

    /// This market carrying `normal_vol` as the ATM normal volatility of the
    /// `currency` swaption expiring on `expiry` into a swap ending on `end`,
    /// under its canonical exogenous label.
    #[must_use]
    pub fn with_flat_swaption_vol(
        self,
        currency: Currency,
        expiry: Date,
        end: Date,
        normal_vol: f64,
    ) -> Self {
        self.with_pinned_input(
            crate::market::context::swaption_normal_vol_label(currency, expiry, end),
            normal_vol,
        )
    }

    /// This market with `curve` pinned as the projection curve for `index`.
    ///
    /// # Panics
    /// If `curve` is a [`Curve::RepoSpread`], as
    /// [`with_discount`](Self::with_discount) does.
    #[must_use]
    pub fn with_projection(
        mut self,
        index: impl Into<String>,
        curve: impl Into<PinnedCurve>,
    ) -> Self {
        let pinned = curve.into();
        let index = index.into();
        refuse_spread(&pinned, "projection", &index);
        self.note_reference_date("projection", &index, curve_date(&pinned.curve));
        self.layout.take();
        self.record_provenance(CurveId::Projection(index.clone()), &pinned);
        self.state
            .terms
            .insert(CurveId::Projection(index), Term::Rate(pinned.curve));
        self
    }

    /// This market with `curve` pinned as the projection curve for `index`,
    /// refusing an index the registry does not carry.
    ///
    /// The checked form of [`with_projection`](Self::with_projection). A
    /// projection key is drawn from the rate-index registry — the same
    /// namespace product construction already validates — so binding a curve
    /// under `"SOFR"`, or under a *template* code such as `"USD-SOFR-OIS"`
    /// where an index name belongs, stores a key no valuation will ever read
    /// and fails much later, elsewhere, as a missing curve.
    ///
    /// A caller who holds an index *value* rather than a typed string passes it
    /// instead, and no registry lookup happens: see [`ProjectionKey`]. Nothing
    /// must be registered to pin a curve.
    ///
    /// [`with_projection`](Self::with_projection) stays infallible because it
    /// sits mid-builder in many call sites that have the type system and
    /// the registry in front of them; this is the form the binding uses, where
    /// the caller is naming the index in a string and a refusal is the only way
    /// to say so.
    ///
    /// It checks the curve's **date** as well as its key. A form that
    /// validated the index and delegated the date to
    /// [`with_projection`](Self::with_projection) would only record the
    /// disagreement for a later valuation to refuse, and the caller who reaches
    /// this form is exactly the data-driven one a refusal at bind exists for.
    ///
    /// # Errors
    /// [`CurveError::UnknownIndex`] if `index` is not a registered rate index,
    /// naming the registered ones; [`CurveError::ReferenceDateMismatch`] if the
    /// curve is as of another date than this market.
    pub fn with_projection_checked(
        self,
        index: impl Into<ProjectionKey>,
        curve: impl Into<PinnedCurve>,
    ) -> Result<Self, CurveError> {
        let key = index.into();
        let checked = matches!(key, ProjectionKey::Typed(_));
        let index = match key {
            ProjectionKey::Typed(s) | ProjectionKey::Resolved(s) => s,
        };
        if checked && crate::statics::indices::registry::lookup(&index).is_none() {
            return Err(CurveError::UnknownIndex(Box::new(
                crate::curves::discount::UnknownIndexError {
                    index,
                    known: crate::statics::indices::registry::index_codes()
                        .into_iter()
                        .map(|(_, _, code)| code.to_owned())
                        .collect(),
                },
            )));
        }
        let pinned = curve.into();
        self.check_reference_date(&index, curve_date(&pinned.curve))
            .map_err(|e| CurveError::ReferenceDateMismatch(Box::new(e)))?;
        Ok(self.with_projection(index, pinned))
    }

    /// This market with `curve` pinned as the repo curve for `key`.
    ///
    /// # Panics
    /// If `curve` is a [`Curve::RepoSpread`], as
    /// [`with_discount`](Self::with_discount) does.
    #[must_use]
    pub fn with_repo_curve(
        mut self,
        key: impl Into<String>,
        curve: impl Into<PinnedCurve>,
    ) -> Self {
        let pinned = curve.into();
        let key = key.into();
        refuse_spread(&pinned, "repo", &key);
        self.note_reference_date("repo", &key, curve_date(&pinned.curve));
        self.layout.take();
        self.record_provenance(CurveId::Repo(key.clone()), &pinned);
        self.state
            .terms
            .insert(CurveId::Repo(key), Term::Rate(pinned.curve));
        self
    }

    /// This market with `spread` pinned under `repo(KEY)` as a spread **over**
    /// `over` — a discount key, or another repo key, so a special can sit
    /// over GC and GC over the overnight curve.
    ///
    /// Resolving the key composes the chain additively in simple-rate space,
    /// `1/P = 1/P_base + Σ s·τ`: the base's parameters report on the base's
    /// own axis and each spread's on `repo(KEY)`. Replaces whatever the key
    /// held, a whole curve included.
    ///
    /// # Panics
    /// If `spread` is not a [`Curve::RepoSpread`] or `over` is neither a
    /// discount nor a repo key — a construction error in the caller, refused
    /// the way every writer here refuses a misplaced curve.
    #[must_use]
    pub fn with_repo_spread(
        mut self,
        key: impl Into<String>,
        spread: impl Into<PinnedCurve>,
        over: CurveId,
    ) -> Self {
        let pinned = spread.into();
        let key = key.into();
        assert!(
            matches!(pinned.curve.as_ref(), Curve::RepoSpread(_)),
            "with_repo_spread takes a RepoSpread curve for repo({key})"
        );
        assert!(
            matches!(over, CurveId::Discount(_) | CurveId::Repo(_)),
            "repo({key}) can only be declared over a discount or a repo key, not {over}"
        );
        self.note_reference_date("repo", &key, curve_date(&pinned.curve));
        self.layout.take();
        self.record_provenance(CurveId::Repo(key.clone()), &pinned);
        self.state.terms.insert(
            CurveId::Repo(key),
            Term::RepoSpread {
                spread: pinned.curve,
                over,
            },
        );
        self
    }

    /// The discount factor a trade financed on `repo(KEY)` reads on `date`:
    /// a spread chain composed additively onto its base, `1/P = 1/P_base +
    /// Σ s·τ`, exactly as resolution composes it; a whole repo curve as it
    /// was pinned. [`curve`](Self::curve) reads back what was pinned, which
    /// for a spread is the spread over a unit base.
    ///
    /// # Errors
    /// Whatever resolution refuses: an absent key, a cycle, a basis
    /// mismatch, an undated market, a date before the curve's reference.
    pub fn repo_discount(&self, key: &str, date: Date) -> Result<f64, PricingError> {
        let lifted = self.lift::<f64>();
        let view = self.view(&lifted)?;
        let curve = view.curve(&CurveId::Repo(key.to_owned()))?;
        Ok(curve.discount(date)?)
    }

    /// The discount factor cash flows in `currency` under a `collateral` CSA
    /// read on `date`, exactly as pricing reads it: a triangulated key
    /// composed from its three sources, any other key as pinned.
    ///
    /// # Errors
    /// Whatever resolution refuses: an absent key or source, a chained
    /// triangulation, an undated market, a date before the curve's reference.
    pub fn discount_factor(
        &self,
        currency: Currency,
        collateral: Currency,
        date: Date,
    ) -> Result<f64, PricingError> {
        let lifted = self.lift::<f64>();
        let view = self.view(&lifted)?;
        let curve = view.curve(&CurveId::Discount(CollateralSpec::under_csa(
            currency, collateral,
        )))?;
        Ok(curve.discount(date)?)
    }

    /// The hub cash flows in `currency` under a `collateral` CSA were
    /// declared triangulated through, or `None` for a key held any other way
    /// — what a listing needs, beside its `discount` row, to declare the key
    /// again.
    #[must_use]
    pub fn discount_via(&self, currency: Currency, collateral: Currency) -> Option<Currency> {
        let key = CollateralSpec::under_csa(currency, collateral);
        let [_, numerator, _] = self.discount_ratio(CurveIdRef::Discount(&key))?;
        match numerator {
            CurveId::Discount(spec) => spec.collateral_ccy()?.parse().ok(),
            _ => None,
        }
    }

    /// The base, numerator and denominator keys `id` is composed from, where
    /// it was declared a triangulated discount.
    #[must_use]
    pub fn discount_ratio_sources(&self, id: &CurveId) -> Option<[&CurveId; 3]> {
        self.discount_ratio(id.as_ref())
    }

    /// Whether anything is stored under the rate key `key` — a curve, a
    /// spread or a triangulated discount. A view resolves no curve under a
    /// key this is `false` for, so a caller with a fallback asks this instead
    /// of building the missing-curve error to discard it.
    pub(crate) fn holds_term(&self, key: &CurveId) -> bool {
        self.state.terms.get_ref(key.as_ref()).is_some()
    }

    /// The base, numerator and denominator keys `key` reads, where it was
    /// declared a triangulated discount.
    pub(super) fn discount_ratio(&self, key: CurveIdRef<'_>) -> Option<[&CurveId; 3]> {
        match self.state.terms.get_ref(key)? {
            Term::DiscountRatio {
                base,
                numerator,
                denominator,
            } => Some([base, numerator, denominator]),
            _ => None,
        }
    }

    /// The base `repo(KEY)` is declared over, when it holds a spread; `None`
    /// for a whole curve or an absent key.
    #[must_use]
    pub fn repo_base(&self, key: &str) -> Option<&CurveId> {
        self.state.terms.get_ref(CurveIdRef::Repo(key))?.repo_base()
    }

    /// This market with `curve` pinned as the spread curve for security `key`.
    #[must_use]
    pub fn with_security_spread(
        mut self,
        key: impl Into<String>,
        curve: impl Into<PinnedCurve>,
    ) -> Self {
        let pinned = curve.into();
        let key = key.into();
        self.note_reference_date("security_spread", &key, curve_date(&pinned.curve));
        self.layout.take();
        self.record_provenance(CurveId::SecuritySpread(key.clone()), &pinned);
        self.state
            .terms
            .insert(CurveId::SecuritySpread(key), Term::Rate(pinned.curve));
        self
    }

    /// What the rate curve pinned under `id` was calibrated from, when it was
    /// pinned from a calibration rather than as a bare curve.
    #[must_use]
    pub fn curve_refit(&self, id: &CurveId) -> Option<&Arc<crate::calibration::CurveRefit>> {
        self.build.curve_refits.get(id)
    }

    /// Every rate curve role pinned with a refit, and the refit.
    #[must_use]
    pub fn curve_refits(&self) -> Vec<(CurveId, Arc<crate::calibration::CurveRefit>)> {
        self.build
            .curve_refits
            .iter()
            .map(|(id, refit)| (id.clone(), Arc::clone(refit)))
            .collect()
    }

    /// The quotes each recipe-built curve was solved without, as overlapping
    /// an earlier segment of its recipe: one row per dropped quote, keyed by
    /// the discount curve the recipe solved, curves in key order and quotes
    /// in sheet order. Empty where no recipe build dropped a quote, and for a
    /// curve pinned again since.
    #[must_use]
    pub fn dropped_quotes(&self) -> Vec<(CurveId, crate::calibration::DroppedQuote)> {
        self.build
            .dropped
            .iter()
            .flat_map(|(id, quotes)| quotes.iter().map(move |q| (id.clone(), q.clone())))
            .collect()
    }

    /// This market recording `quotes` as dropped from the curve pinned under
    /// `id`, replacing what it recorded there, and clearing it where
    /// `quotes` is empty.
    pub(crate) fn with_dropped_quotes(
        mut self,
        id: CurveId,
        quotes: Vec<crate::calibration::DroppedQuote>,
    ) -> Self {
        if quotes.is_empty() {
            self.build.dropped.remove(&id);
        } else {
            self.build.dropped.insert(id, quotes);
        }
        self
    }

    /// The ladder the curve pinned under `id` was calibrated from, where it was
    /// pinned with one.
    #[must_use]
    pub fn provenance(&self, id: &CurveId) -> Option<&Arc<CurveProvenance>> {
        self.build.provenance.get(id)
    }

    /// The first role, in role order, pinned with `ladder` itself — the label
    /// a par column on that ladder carries, whichever curve's pillar reached
    /// it. `None` where no role holds that ladder.
    #[must_use]
    pub fn role_of_ladder(&self, ladder: &Arc<CurveProvenance>) -> Option<&CurveId> {
        self.build
            .provenance
            .iter()
            .find(|(_, held)| Arc::ptr_eq(held, ladder))
            .map(|(id, _)| id)
    }

    /// The ladder a risk entry's pillar belongs to, and the row of `∂z/∂q` that
    /// pillar occupies.
    ///
    /// **The join is an index, not a search.** A `CurveNode` already carries the
    /// `CurveId` it belongs to and its position in that curve's flat parameter
    /// vector, and a ladder's rows are in exactly that order — so the row *is*
    /// `node_index`, and nothing here matches on dates.
    ///
    /// Nor does anything fold one role's pillars onto another's rows. A
    /// Jacobian keyed by `(role, date)` would need one, because a
    /// self-discounting curve read back on a projection axis would have no
    /// projection rows to land on. Here `CurveId::Discount` and `CurveId::Projection` are
    /// distinct identities from the start and a curve serving both is registered
    /// under both, sharing one ladder — so each role's pillars find rows under
    /// their own name, and the two roles' contributions meet in the shared
    /// ladder's columns rather than needing to be routed there.
    ///
    /// # Errors
    /// [`RiskError::NoLadder`] for a curve pinned without one,
    /// [`RiskError::NoLadderRow`] for an input that occupies no row — a meeting
    /// or turn the pinned step curve does not carry, or an input naming no
    /// curve — and [`RiskError::LadderTooShort`] if a ladder and its curve came
    /// apart after pinning.
    pub fn ladder_row(
        &self,
        id: &MarketInputId,
    ) -> Result<(&Arc<CurveProvenance>, usize), RiskError> {
        use crate::statics::meetings::KnotKind;
        let node_index = match id {
            MarketInputId::CurveNode { node_index, .. }
            | MarketInputId::CurveLevel { node_index, .. } => *node_index,
            // A meeting or turn pillar names its curve and its knot, not a
            // position; the pinned step curve knows which pillar carries it.
            MarketInputId::MeetingNode { curve, meeting } => self
                .step_knot_index(curve, &KnotKind::Meeting(meeting.clone()))
                .ok_or_else(|| RiskError::NoLadderRow { input: id.clone() })?,
            MarketInputId::TurnNode { curve, date } => self
                .step_knot_index(curve, &KnotKind::Turn(*date))
                .ok_or_else(|| RiskError::NoLadderRow { input: id.clone() })?,
            // An input naming no curve at all has no ladder by construction.
            _ => return Err(RiskError::NoLadderRow { input: id.clone() }),
        };
        let curve = id
            .curve()
            .ok_or_else(|| RiskError::NoLadderRow { input: id.clone() })?;
        let provenance = self
            .build
            .provenance
            .get(curve)
            .ok_or_else(|| RiskError::NoLadder {
                curve: curve.clone(),
            })?;
        let rows = provenance.jacobian().len();
        if node_index >= rows {
            return Err(RiskError::LadderTooShort {
                curve: curve.clone(),
                node_index,
                rows,
            });
        }
        Ok((provenance, node_index))
    }

    /// A SABR node's par row: the grid quotes the fit that built its surface
    /// read, each with the node parameter's derivative in it — the quote
    /// Jacobian's column for that parameter, keyed as the grid would key the
    /// quote had it been pinned (`RateVolNode` / `CapVolNode` at the quote's
    /// node and strike coordinate; none for an ATM matrix quote).
    ///
    /// # Errors
    /// [`RiskError::NoSabrFit`] for a surface pinned from parameters,
    /// [`RiskError::NoLadderRow`] for an input that is not a SABR node of a
    /// pinned SABR surface, and [`RiskError::Pricing`] for a surface the
    /// market does not hold.
    pub fn sabr_par_row(&self, id: &MarketInputId) -> Result<Vec<(MarketInputId, f64)>, RiskError> {
        use crate::marketdata::rate_vol::{RateSmileRef, rate_basis_points, years_basis_points};
        use crate::marketdata::sabr::{SabrParameter, SabrRegistry};
        let no_row = || RiskError::NoLadderRow { input: id.clone() };
        let MarketInputId::SabrNode {
            registry,
            currency,
            expiry_bp,
            tenor_bp,
            parameter,
        } = id
        else {
            return Err(no_row());
        };
        let (smile, surface_id) = match registry {
            SabrRegistry::Swaption => (
                self.swaption_smile(*currency)?,
                VolSurfaceId::Swaption(*currency),
            ),
            SabrRegistry::Cap => (self.cap_smile(*currency)?, VolSurfaceId::Cap(*currency)),
        };
        let RateSmileRef::Sabr(surface) = smile else {
            return Err(no_row());
        };
        let fit = surface.fit().ok_or(RiskError::NoSabrFit {
            surface: surface_id.clone(),
        })?;
        let at = |axis: &[f64], bp: u32| axis.iter().position(|&x| years_basis_points(x) == bp);
        let (Some(e), Some(t)) = (
            at(surface.expiries(), *expiry_bp),
            at(surface.tenors(), *tenor_bp),
        ) else {
            return Err(no_row());
        };
        let slice = fit
            .slice(e * surface.tenors().len() + t)
            .ok_or(RiskError::NoSabrFit {
                surface: surface_id,
            })?;
        let column = SabrParameter::ALL
            .iter()
            .position(|p| p == parameter)
            .ok_or_else(no_row)?;
        Ok(slice
            .quotes
            .iter()
            .map(|(q, row)| {
                let (expiry_bp, tenor_bp) =
                    (years_basis_points(q.expiry), years_basis_points(q.tenor));
                let column_bp = q.coordinate.map(rate_basis_points);
                let quote = match registry {
                    SabrRegistry::Swaption => MarketInputId::RateVolNode {
                        currency: *currency,
                        expiry_bp,
                        tenor_bp,
                        spread_bp: column_bp,
                    },
                    SabrRegistry::Cap => MarketInputId::CapVolNode {
                        currency: *currency,
                        expiry_bp,
                        tenor_bp,
                        strike_bp: column_bp,
                    },
                };
                (quote, row[column])
            })
            .collect())
    }

    /// The position of `knot` among the pillars of the step curve pinned under
    /// `curve`, where it is one and carries it.
    fn step_knot_index(
        &self,
        curve: &CurveId,
        knot: &crate::statics::meetings::KnotKind,
    ) -> Option<usize> {
        match self.curve(curve)?.0.as_ref() {
            Curve::Step(step) => step.knot_kinds().iter().position(|k| k == knot),
            _ => None,
        }
    }

    /// This market with `curve` pinned as `reference`'s survival curve, quoted
    /// against `recovery`.
    #[must_use]
    pub fn with_credit_curve(
        mut self,
        reference: CreditCurveId,
        curve: impl Into<PinnedSurvival>,
        recovery: Option<f64>,
    ) -> Self {
        self.layout.take();
        let pinned = curve.into();
        self.note_reference_date(
            "credit",
            &reference.to_string(),
            survival_date(&pinned.curve),
        );
        self.record_ladder(
            CurveId::Credit(reference.clone()),
            pinned.provenance.as_ref(),
            pinned.curve.parameters().len(),
        );
        match pinned.refit {
            Some(refit) => {
                self.build.refits.insert(reference.clone(), refit);
            }
            None => {
                self.build.refits.remove(&reference);
            }
        }
        self.state.terms.insert(
            CurveId::Credit(reference),
            Term::Survival(CreditEntry {
                curve: pinned.curve,
                recovery,
            }),
        );
        self
    }

    /// What `credit`'s survival curve was calibrated from, when it was pinned
    /// from a calibration rather than as a bare curve.
    #[must_use]
    pub fn survival_refit(
        &self,
        credit: &CreditCurveId,
    ) -> Option<&Arc<crate::calibration::SurvivalRefit>> {
        self.build.refits.get(credit)
    }

    /// This market with `curve` as the base-correlation curve of `credit_index`.
    /// Each quoted point is a lifted parameter on the
    /// [`Correlation`](crate::market::risk::RiskAxis::Correlation) axis, keyed
    /// by index and detachment.
    #[must_use]
    pub fn with_base_correlation(
        mut self,
        credit_index: CreditIndexId,
        curve: Arc<BaseCorrelation>,
    ) -> Self {
        // The curve's points join the lifted vector, so the layout moves.
        self.layout.take();
        self.state.marks.insert(
            MarkId::BaseCorrelation(credit_index),
            Mark::BaseCorrelation(curve),
        );
        self
    }

    /// This market with `curve` pinned as the term structure for price index
    /// `index`.
    #[must_use]
    pub fn with_inflation_curve(
        mut self,
        index: impl Into<String>,
        curve: impl Into<PinnedInflation>,
    ) -> Self {
        let index = index.into();
        let pinned = curve.into();
        self.note_reference_date("inflation", &index, inflation_date(&pinned.curve));
        self.record_ladder(
            CurveId::Inflation(index.clone()),
            pinned.provenance.as_ref(),
            pinned.curve.parameters().len(),
        );
        self.layout.take();
        self.state
            .terms
            .insert(CurveId::Inflation(index), Term::Inflation(pinned.curve));
        self
    }

    /// Whether an inflation curve is pinned under `key`.
    ///
    /// The fixings binder asks this. An index **print** is published into the
    /// fixing store under the caller's own inflation key — the same string
    /// [`with_inflation_curve`](Self::with_inflation_curve) took, drawn from no registry —
    /// and the linker and both inflation swaps read it back under that key.
    /// So when a fixing key is validated at publish time, a spelling this
    /// market already pins an inflation curve under is the caller's own
    /// namespace, and the market is the only authority on which spellings
    /// exist in it.
    #[must_use]
    pub fn has_inflation(&self, key: &str) -> bool {
        self.state
            .terms
            .get_ref(CurveIdRef::Inflation(key))
            .is_some()
    }

    /// Whether this market pins a projection curve under `key`.
    ///
    /// The rate-index sibling of [`has_inflation`](Self::has_inflation): an
    /// index bound as a **value** pins its projection under the name a leg on
    /// it carries, drawn from no registry, and a fixing published under that
    /// name is what such a leg reads. So a fixing key this market already
    /// projects under is the caller's own namespace, and the market is the
    /// authority on which spellings exist in it.
    #[must_use]
    pub fn has_projection(&self, key: &str) -> bool {
        self.state
            .terms
            .get_ref(CurveIdRef::Projection(key))
            .is_some()
    }

    /// This market with `fixings` as the prints it was given by hand, each
    /// known from this market's date (or its own, where later) and read over
    /// any fetched version: they replace the prints pinned before, and every
    /// version a fetch returned is kept.
    #[must_use]
    pub fn with_fixings(mut self, fixings: FixingStore) -> Self {
        self.history = std::mem::take(&mut self.history).with_pinned(fixings, self.as_of);
        self.refresh_fixings()
    }

    /// This market with `fixings` added to the prints given by hand, a print
    /// already pinned replaced — what a reset step publishes, leaving every
    /// other print and every fetched version as it was.
    #[must_use]
    pub(crate) fn with_fixings_added(mut self, fixings: &FixingStore) -> Self {
        self.history = std::mem::take(&mut self.history).with_pinned_added(fixings, self.as_of);
        let Some(on) = self.as_of else {
            return self.refresh_fixings();
        };
        // What `refresh_fixings` would rebuild, patched at the prints that
        // changed: only those keys can read differently, and a rebuild costs
        // a copy of every print the market holds.
        self.layout.take();
        for (index, date) in fixings.parameter_key_iter() {
            let value = self.history.known_on(index, date, on);
            self.state.observations.fixings.set(index, date, value);
        }
        self
    }

    /// This market reading `fixings` where it reads prints, with its history
    /// left as it was: a copy to value against and drop, never one to keep,
    /// fetch into or save, since its history no longer says what it reads.
    ///
    /// It reads what [`with_fixings_added`](Self::with_fixings_added) reads,
    /// without the copy of a history another market shares — every print the
    /// market holds — that adding a pin to it costs: a pin made on this
    /// market's date, of a print dated on or before it, is the latest pin
    /// known then, so it is read as given. Anything else goes through
    /// `with_fixings_added`.
    #[must_use]
    pub(crate) fn valuing_with_fixings(mut self, fixings: &FixingStore) -> Self {
        let Some(on) = self.as_of else {
            return self.with_fixings_added(fixings);
        };
        if fixings.parameter_key_iter().any(|(_, date)| date > on) {
            return self.with_fixings_added(fixings);
        }
        self.layout.take();
        for ((index, date), value) in fixings.parameter_key_iter().zip(fixings.parameters()) {
            self.state
                .observations
                .fixings
                .set(index, date, Some(*value));
        }
        self
    }

    /// This market without the fixing versions a fetch on `date` learnt, so
    /// a fetch at `date` asks for those prints again — the same-day re-fetch
    /// an explain makes, which must see a print restated during the day.
    #[must_use]
    pub fn without_fixings_fetched_on(mut self, date: Date) -> Self {
        self.history = std::mem::take(&mut self.history).without_fetched_on(date);
        self.refresh_fixings()
    }

    /// This market with `prints` learnt by a fetch on `on`.
    #[must_use]
    pub(crate) fn with_fixings_fetched(mut self, prints: &[(String, Date, f64)], on: Date) -> Self {
        self.history = std::mem::take(&mut self.history).with_fetched(prints, on);
        self.refresh_fixings()
    }

    /// The current view re-read from the history.
    pub(super) fn refresh_fixings(mut self) -> Self {
        self.layout.take();
        self.state.observations.fixings = match self.as_of {
            Some(date) => self.history.as_known_on(date),
            None => FixingStore::new(),
        };
        self
    }

    /// This market with the curves its recipe for `key` describes solved from
    /// `sheet` and pinned — one statement from a desk's quote sheet to a market
    /// that prices. The recipe says which templates build the curve; the sheet
    /// is the grid.
    ///
    /// [`calibrate_recipe`](crate::calibration::calibrate_recipe) under default
    /// [`CalibrationOptions`](crate::calibration::CalibrationOptions) with the
    /// solves dropped; a caller who wants the solves, or other options, calls
    /// the function.
    ///
    /// The sheet is kept as what the current snapshot was built from, beside
    /// anything a source answered, so [`fetched`](Self::fetched) reads it as
    /// strips and a book on this market can roll it to a later date — carry
    /// and roll — with no data source.
    ///
    /// # Errors
    /// As [`calibrate_recipe`](crate::calibration::calibrate_recipe).
    pub fn with_recipe_quotes(
        &self,
        key: impl Into<CollateralSpec>,
        sheet: &crate::calibration::QuoteSheet,
    ) -> Result<Self, crate::calibration::CalibrationError> {
        self.with_recipe_quotes_using(
            key,
            sheet,
            &crate::calibration::CalibrationOptions::default(),
        )
    }

    /// [`with_recipe_quotes`](Self::with_recipe_quotes) solving under
    /// `options`. The sheet is kept as the snapshot's quotes all the same; a
    /// roll rebuilds them under default options.
    ///
    /// # Errors
    /// As [`calibrate_recipe`](crate::calibration::calibrate_recipe).
    pub fn with_recipe_quotes_using(
        &self,
        key: impl Into<CollateralSpec>,
        sheet: &crate::calibration::QuoteSheet,
        options: &crate::calibration::CalibrationOptions,
    ) -> Result<Self, crate::calibration::CalibrationError> {
        let key = key.into();
        let market = crate::calibration::calibrate_recipe(self, &key, sheet, options)
            .map(|(market, _solves)| market)?;
        Ok(match market.as_of {
            Some(observed) => market.with_fetched_merged(&sheet_as_strips(sheet, observed)),
            None => market,
        })
    }

    /// The helpers `sheet` binds to under this market's recipe for `key`, in
    /// sheet order and unsolved — what [`with_recipe_quotes`](Self::with_recipe_quotes)
    /// solves, for a caller who checks every quote reprices on the market it
    /// marked. `with_recipe_quotes(key, sheet)` is
    /// `with_curve_helpers(&recipe_calibration_instruments(key, sheet)?)`. A quote the recipe
    /// drops as overlapping an earlier segment is not among them; see
    /// [`bind_sheet`](crate::calibration::bind_sheet).
    ///
    /// Each calibration instrument is built on a notional of one, the default the solve reads;
    /// [`recipe_calibration_instruments_at`](crate::calibration::recipe_calibration_instruments_at) takes another.
    ///
    /// # Errors
    /// [`RecipeQuoteError::NoRecipe`](crate::calibration::RecipeQuoteError::NoRecipe)
    /// where the market carries no recipe under `key`; otherwise as
    /// [`calibration_instruments_for`](crate::calibration::calibration_instruments_for).
    pub fn recipe_calibration_instruments(
        &self,
        key: &CollateralSpec,
        sheet: &crate::calibration::QuoteSheet,
    ) -> Result<Vec<crate::calibration::CalibrationInstrument>, crate::calibration::RecipeQuoteError>
    {
        crate::calibration::recipe_calibration_instruments_at(self, key, sheet, 1.0)
    }

    /// This market with every curve `calibration_instruments` solve pinned under the roles
    /// their instruments declare.
    ///
    /// [`calibrate_curve_helpers`](crate::calibration::calibrate_curve_helpers)
    /// under default [`CalibrationOptions`](crate::calibration::CalibrationOptions)
    /// with the solves dropped.
    ///
    /// # Errors
    /// As [`calibrate_curve_helpers`](crate::calibration::calibrate_curve_helpers).
    pub fn with_curve_helpers(
        &self,
        calibration_instruments: &[crate::calibration::CalibrationInstrument],
    ) -> Result<Self, crate::calibration::CalibrationError> {
        crate::calibration::calibrate_curve_helpers(
            self,
            calibration_instruments,
            &crate::calibration::CalibrationOptions::default(),
        )
        .map(|(market, _solves)| market)
    }

    /// This market watching the Hull-White parameters for `currency`: the
    /// mean reversion and the volatility the lattice and the analytic
    /// engines read, under the canonical labels — a flat volatility under
    /// `HW-{CCY}-SIGMA`, a term under one `HW-{CCY}-SIGMA-{date}` label per
    /// piece. Pinning either spelling removes every label of the other for
    /// the currency, so a re-pin never leaves the two side by side. What the
    /// Python `with_hull_white` pins.
    #[must_use]
    pub fn with_hull_white(
        mut self,
        currency: crate::statics::money::Currency,
        mean_reversion: f64,
        sigma: impl Into<SigmaPin>,
    ) -> Self {
        use crate::market::context::{
            hull_white_sigma_label, hull_white_sigma_piece_label,
            parse_hull_white_sigma_piece_label,
        };
        let flat = hull_white_sigma_label(currency);
        self.layout.take();
        self.state.marks.retain(|id, _| match id {
            MarkId::Exogenous(label) => {
                *label != flat && parse_hull_white_sigma_piece_label(currency, label).is_none()
            }
            _ => true,
        });
        let market = self.with_pinned_input(
            crate::market::context::hull_white_mean_reversion_label(currency),
            mean_reversion,
        );
        match sigma.into() {
            SigmaPin::Flat(value) => market.with_pinned_input(flat, value),
            SigmaPin::Dated(pieces) => pieces.into_iter().fold(market, |m, (end, value)| {
                m.with_pinned_input(hull_white_sigma_piece_label(currency, end), value)
            }),
        }
    }

    /// This market watching `reference`'s crises — the rate `κ`, the mean spread
    /// jump `m` and the probability `p` a crisis defaults at once — under the
    /// canonical labels the repack gap simulation reads. What the Python
    /// `with_credit_crisis` pins.
    #[must_use]
    pub fn with_credit_crisis(
        self,
        reference: &crate::statics::credit_identity::CreditCurveId,
        rate: f64,
        jump_mean: f64,
        default_probability: f64,
    ) -> Self {
        use crate::market::context::{
            credit_crisis_default_label, credit_crisis_jump_mean_label, credit_crisis_rate_label,
        };
        self.with_pinned_input(credit_crisis_rate_label(reference), rate)
            .with_pinned_input(credit_crisis_jump_mean_label(reference), jump_mean)
            .with_pinned_input(credit_crisis_default_label(reference), default_probability)
    }

    /// This market watching `reference`'s Gaussian intensity — its mean
    /// reversion `b`, volatility `η` and correlation `ρ` with `currency`'s
    /// Hull-White factor — under the canonical labels a correlated repack
    /// gap reads. What the Python `with_credit_intensity` pins.
    #[must_use]
    pub fn with_credit_intensity(
        self,
        reference: &crate::statics::credit_identity::CreditCurveId,
        currency: crate::statics::money::Currency,
        mean_reversion: f64,
        vol: f64,
        correlation: f64,
    ) -> Self {
        use crate::market::context::{
            credit_intensity_mean_reversion_label, credit_intensity_vol_label,
            credit_rate_correlation_label,
        };
        self.with_pinned_input(
            credit_intensity_mean_reversion_label(reference),
            mean_reversion,
        )
        .with_pinned_input(credit_intensity_vol_label(reference), vol)
        .with_pinned_input(
            credit_rate_correlation_label(currency, reference),
            correlation,
        )
    }

    /// This market with the correlation between the FX pair `pair` and
    /// `currency`'s Hull-White factor, which a cross-currency repack
    /// simulation reads on the correlation axis.
    #[must_use]
    pub fn with_fx_rate_correlation(
        self,
        pair: crate::marketdata::fx::CurrencyPair,
        currency: Currency,
        correlation: f64,
    ) -> Self {
        self.with_pinned_input(
            crate::market::context::fx_rate_correlation_label(pair, currency),
            correlation,
        )
    }

    /// This market with the correlation between the FX pair `pair` and the
    /// credit entity `reference`'s intensity.
    #[must_use]
    pub fn with_fx_credit_correlation(
        self,
        pair: crate::marketdata::fx::CurrencyPair,
        reference: &crate::statics::credit_identity::CreditCurveId,
        correlation: f64,
    ) -> Self {
        self.with_pinned_input(
            crate::market::context::fx_credit_correlation_label(pair, reference),
            correlation,
        )
    }

    /// This market with the correlation between two currencies' Hull-White
    /// factors.
    #[must_use]
    pub fn with_rate_correlation(
        self,
        first: Currency,
        second: Currency,
        correlation: f64,
    ) -> Self {
        self.with_pinned_input(
            crate::market::context::rate_rate_correlation_label(first, second),
            correlation,
        )
    }

    /// This market with `fx` as its quoted spot rates.
    #[must_use]
    pub fn with_fx_rates(mut self, fx: FxRates) -> Self {
        self.layout.take();
        self.state.observations.fx = fx.dated(self.reference_date());
        self
    }

    /// This market carrying `surface` as the vol surface for its pair.
    #[must_use]
    pub fn with_fx_vols(mut self, surface: FxVolSurface) -> Self {
        self.layout.take();
        self.state
            .vols
            .insert(VolSurfaceId::Fx(surface.pair()), VolSurface::Fx(surface));
        self
    }

    /// This market carrying `surface` as the swaption vol surface for
    /// `currency`.
    #[must_use]
    pub fn with_swaption_vols(
        mut self,
        currency: Currency,
        surface: impl Into<crate::marketdata::rate_vol::RateSmile>,
    ) -> Self {
        self.layout.take();
        self.state.vols.insert(
            VolSurfaceId::Swaption(currency),
            smile_store(surface.into()),
        );
        self
    }

    /// This market carrying `surface` as the bond yield vol surface under
    /// `key` — a currency code, or the security an option names: expiry ×
    /// forward-modified-duration, in years.
    #[must_use]
    pub fn with_bond_yield_vols(mut self, key: impl Into<String>, surface: RateVolSurface) -> Self {
        self.layout.take();
        self.state.vols.insert(
            VolSurfaceId::BondYield(key.into()),
            VolSurface::Rate(surface),
        );
        self
    }

    /// This market carrying `surface` as the cap vol surface for `currency`:
    /// expiry × index tenor, in years, at the money — what a cap or floor
    /// reads for each caplet at its fixing.
    #[must_use]
    pub fn with_cap_vols(
        mut self,
        currency: Currency,
        surface: impl Into<crate::marketdata::rate_vol::RateSmile>,
    ) -> Self {
        self.layout.take();
        self.state
            .vols
            .insert(VolSurfaceId::Cap(currency), smile_store(surface.into()));
        self
    }

    /// This market carrying `surface` as the year-on-year inflation optionlet
    /// vol surface for the price index `index` (its registry code, as the
    /// inflation curve is keyed): expiry × absolute YoY strike — what a YoY
    /// caplet, floorlet or collared YoY coupon reads.
    #[must_use]
    pub fn with_yoy_vols(mut self, index: impl Into<String>, surface: YoyVolSurface) -> Self {
        self.layout.take();
        self.state.vols.insert(
            VolSurfaceId::YoyInflation(index.into()),
            VolSurface::Yoy(surface),
        );
        self
    }

    /// This market carrying `surface` as the zero-coupon CPI option vol
    /// surface for the price index `index` (its registry code): expiry ×
    /// annualised zero-coupon strike — what a zero-coupon inflation cap or
    /// floor, or a collared CPI notional, reads.
    #[must_use]
    pub fn with_cpi_vols(mut self, index: impl Into<String>, surface: CpiVolSurface) -> Self {
        self.layout.take();
        self.state.vols.insert(
            VolSurfaceId::CpiInflation(index.into()),
            VolSurface::Cpi(surface),
        );
        self
    }

    /// This market carrying `surface` as the option vol surface of the equity
    /// `equity`: listed expiry × absolute strike, sticky strike, what every
    /// option on the equity reads.
    #[must_use]
    pub fn with_equity_vols(mut self, equity: &str, surface: FutureOptionVolSurface) -> Self {
        self.layout.take();
        self.state.vols.insert(
            VolSurfaceId::Equity(equity.to_owned()),
            VolSurface::FutureOption(surface),
        );
        self
    }

    /// This market carrying `surface` as the option vol surface of the listed
    /// future `contract`: listed expiry × strike, what every option exercising
    /// into that contract reads.
    #[must_use]
    pub fn with_future_option_vols(
        mut self,
        contract: ListedFutureId,
        surface: FutureOptionVolSurface,
    ) -> Self {
        self.layout.take();
        self.state.vols.insert(
            VolSurfaceId::FutureOption(contract),
            VolSurface::FutureOption(surface),
        );
        self
    }

    /// This market carrying `price`, per 100 face, as the quoted price of the
    /// listed future `contract` — one lifted parameter on the futures-price
    /// axis, what an option on the future reads as its underlying.
    ///
    /// # Errors
    /// [`MarketDataError::Malformed`](crate::marketdata::MarketDataError::Malformed)
    /// for a price that is not finite and positive.
    pub fn with_future_price(
        mut self,
        contract: ListedFutureId,
        price: f64,
    ) -> Result<Self, crate::marketdata::MarketDataError> {
        if !(price.is_finite() && price > 0.0) {
            return Err(crate::marketdata::MarketDataError::Malformed(
                "a quoted futures price must be finite and positive",
            ));
        }
        self.layout.take();
        self.state
            .marks
            .insert(MarkId::FuturePrice(contract), Mark::Scalar(price));
        Ok(self)
    }

    /// This market carrying `price` as the quoted spot of the equity `equity` —
    /// one lifted parameter on the equity axis.
    ///
    /// # Errors
    /// [`MarketDataError::Malformed`](crate::marketdata::MarketDataError::Malformed)
    /// for a price that is not finite and positive.
    pub fn with_equity_spot(
        mut self,
        equity: impl Into<String>,
        price: f64,
    ) -> Result<Self, crate::marketdata::MarketDataError> {
        if !(price.is_finite() && price > 0.0) {
            return Err(crate::marketdata::MarketDataError::Malformed(
                "a quoted equity spot must be finite and positive",
            ));
        }
        self.layout.take();
        self.state
            .marks
            .insert(MarkId::EquitySpot(equity.into()), Mark::Scalar(price));
        Ok(self)
    }

    /// This market carrying `surface` as the credit vol surface for `reference` —
    /// a single name's entity or an index's code: the Black vol of the
    /// forward spread by expiry, what a CDS option on it reads.
    #[must_use]
    pub fn with_credit_vols(mut self, reference: CreditCurveId, surface: CreditVolSurface) -> Self {
        self.layout.take();
        self.state
            .vols
            .insert(VolSurfaceId::Credit(reference), VolSurface::Credit(surface));
        self
    }

    /// This market carrying a basket's asset correlation under `key` — the
    /// correlation an nth-to-default basket on
    /// [`on_market_correlation`](crate::instruments::credit::NthToDefaultSwap::on_market_correlation)
    /// reads — as one lifted parameter on the correlation axis.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for a correlation outside `[0, 1)`.
    pub fn with_basket_correlation(
        mut self,
        key: impl Into<String>,
        correlation: f64,
    ) -> Result<Self, CurveError> {
        if !(0.0..1.0).contains(&correlation) {
            return Err(CurveError::Malformed(
                "a basket correlation must lie in [0, 1)",
            ));
        }
        self.layout.take();
        self.state.marks.insert(
            MarkId::BasketCorrelation(key.into()),
            Mark::Scalar(correlation),
        );
        Ok(self)
    }

    /// The basket correlation pinned under `key`, if any.
    #[must_use]
    pub fn basket_correlation(&self, key: &str) -> Option<f64> {
        self.mark(MarkIdRef::BasketCorrelation(key), Mark::scalar)
            .copied()
    }

    /// This market carrying the correlation between two swap indices' rates —
    /// what a CMS spread coupon on
    /// [`CmsSpreadCorrelation::Market`](crate::cashflows::coupons::CmsSpreadCorrelation::Market)
    /// on those indices reads — as lifted parameters on the correlation axis.
    /// `index` and `other` are swap-index codes
    /// ([`SwapIndex::code`](crate::market::cms::SwapIndex::code), e.g.
    /// `EUR-EURIBOR-6M-IRS-10Y`), in either order: a correlation is
    /// symmetric, so the pair is one mark. `correlation` is one number (an
    /// `f64` converts to the flat mark, one parameter) or a
    /// [`CmsSpreadCorrelationCurve`] by option expiry, one parameter per
    /// pillar, which a coupon reads at its fixing's expiry.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for a correlation outside `[-1, 1]`.
    pub fn with_cms_spread_correlation(
        mut self,
        index: impl Into<String>,
        other: impl Into<String>,
        correlation: impl Into<CmsSpreadCorrelationCurve>,
    ) -> Result<Self, CurveError> {
        let (index, other) = (index.into(), other.into());
        let correlation = correlation.into();
        if !correlation.in_range() {
            return Err(CurveError::Malformed(
                crate::marketdata::cms_spread_correlation::OUT_OF_RANGE,
            ));
        }
        let (a, b) = crate::market::cms::correlation_pair(&index, &other);
        self.layout.take();
        self.state.marks.insert(
            MarkId::CmsSpreadCorrelation(a.to_owned(), b.to_owned()),
            Mark::CmsSpreadCorrelation(correlation),
        );
        Ok(self)
    }

    /// The CMS spread correlation pinned for the swap indices `index` and
    /// `other`, in either order, if any — the flat mark or the term
    /// structure.
    #[must_use]
    pub fn cms_spread_correlation(
        &self,
        index: &str,
        other: &str,
    ) -> Option<&CmsSpreadCorrelationCurve> {
        let (a, b) = crate::market::cms::correlation_pair(index, other);
        self.mark(
            MarkIdRef::CmsSpreadCorrelation(a, b),
            Mark::cms_spread_correlation,
        )
    }

    /// This market carrying a credit index's Amraoui–Hitier recovery floor —
    /// what a tranche on
    /// [`on_market_recovery_floor`](crate::instruments::credit::CdoTranche::on_market_recovery_floor)
    /// reads — as one lifted parameter on the recovery axis. `credit_index` is the
    /// index id the index's base correlation is keyed by
    /// ([`CdoTranche::index`](crate::instruments::credit::CdoTranche::index),
    /// e.g. `CDX.NA.IG.46`). A tranche refuses a floor above its mean
    /// recovery when it prices.
    ///
    /// # Errors
    /// [`CreditError::RecoveryFloor`](crate::instruments::credit::CreditError::RecoveryFloor)
    /// for a floor outside `[0, 1)`.
    pub fn with_recovery_floor(
        mut self,
        credit_index: CreditIndexId,
        floor: f64,
    ) -> Result<Self, crate::instruments::credit::CreditError> {
        crate::instruments::credit::check_recovery_floor(floor)?;
        self.layout.take();
        self.state
            .marks
            .insert(MarkId::RecoveryFloor(credit_index), Mark::Scalar(floor));
        Ok(self)
    }

    /// The recovery floor pinned for the credit index `credit_index`, if any.
    #[must_use]
    pub fn recovery_floor(&self, credit_index: &CreditIndexId) -> Option<f64> {
        self.mark(MarkIdRef::RecoveryFloor(credit_index), Mark::scalar)
            .copied()
    }

    /// This market carrying a credit index's double-t degrees of freedom —
    /// what a tranche on
    /// [`on_market_copula_dof`](crate::instruments::credit::CdoTranche::on_market_copula_dof)
    /// reads — as two lifted parameters on the correlation axis, the
    /// factor's and each name's. `credit_index` is the index id, as for
    /// [`with_recovery_floor`](Self::with_recovery_floor).
    ///
    /// # Errors
    /// [`CreditError::DegreesOfFreedom`](crate::instruments::credit::CreditError::DegreesOfFreedom)
    /// naming the first value not in `(2, ∞)`.
    pub fn with_copula_dof(
        mut self,
        credit_index: CreditIndexId,
        factor_dof: f64,
        idiosyncratic_dof: f64,
    ) -> Result<Self, crate::instruments::credit::CreditError> {
        crate::models::credit::Copula::student_t(factor_dof, idiosyncratic_dof)?;
        self.layout.take();
        self.state.marks.insert(
            MarkId::CopulaDof(credit_index),
            Mark::Pair((factor_dof, idiosyncratic_dof)),
        );
        Ok(self)
    }

    /// The degrees of freedom `(factor, idiosyncratic)` pinned for the credit
    /// index `credit_index`, if any.
    #[must_use]
    pub fn copula_dof(&self, credit_index: &CreditIndexId) -> Option<(f64, f64)> {
        self.mark(MarkIdRef::CopulaDof(credit_index), Mark::pair)
            .copied()
    }

    /// This market watching a named scalar as a differentiable input.
    ///
    /// The generalisation of a scenario-shock magnitude: anything a caller wants
    /// a derivative with respect to that is not a curve parameter, a fixing or a
    /// spot. It has no natural bump unit, so it belongs to no delta axis and
    /// reports on its own.
    #[must_use]
    pub fn with_pinned_input(mut self, label: impl Into<String>, value: f64) -> Self {
        self.layout.take();
        self.state
            .marks
            .insert(MarkId::Exogenous(label.into()), Mark::Scalar(value));
        self
    }

    /// The published observations as known on this market's date: for each
    /// print dated on or before it, the latest version known on or before it.
    /// What a valuation, a calibration and a refit read.
    #[must_use]
    pub fn fixings(&self) -> &FixingStore {
        &self.state.observations.fixings
    }

    /// Every print the market has seen, every version with the date it was
    /// known on.
    #[must_use]
    pub fn fixing_history(&self) -> &FixingHistory {
        &self.history
    }

    /// The rate `index` fixed at on `date`.
    ///
    /// # Errors
    /// The fixing store's refusal naming the index and the date where no
    /// print was published.
    pub fn fixing(
        &self,
        index: &str,
        date: Date,
    ) -> Result<f64, crate::marketdata::MarketDataError> {
        self.fixings().view::<f64>().fixing(index, date)
    }

    /// The rate `index` fixed at on `date`, or `None` if it was never
    /// published — for deciding *whether* a reset has been observed, where
    /// absence is an ordinary answer rather than a failure.
    #[must_use]
    pub fn try_fixing(&self, index: &str, date: Date) -> Option<f64> {
        self.fixings().view::<f64>().try_fixing(index, date)
    }

    /// The quoted spot rates.
    #[must_use]
    pub fn fx(&self) -> &FxRates {
        &self.state.observations.fx
    }

    /// Every curve-shaped input this market holds, by identifier.
    ///
    /// What a scenario walks to decide what it shocks. The credit store is
    /// reported separately by [`credit_curves`](Self::credit_curves), since a
    /// survival curve is a different closed set with a different shock.
    #[must_use]
    pub fn curves(&self) -> Vec<(CurveId, Arc<Curve>)> {
        self.state
            .terms
            .iter()
            .filter_map(|(id, term)| term.rate().map(|c| (id.clone(), Arc::clone(c))))
            .collect()
    }

    /// Every credit curve, with the entity it belongs to and the recovery its
    /// quote assumes — what re-pinning a shocked one needs.
    #[must_use]
    pub fn credit_curves(&self) -> Vec<(CreditCurveId, Arc<Survival>, Option<f64>)> {
        self.state
            .terms
            .iter()
            .filter_map(|(id, term)| match (id, term) {
                (CurveId::Credit(credit), Term::Survival(e)) => {
                    Some((credit.clone(), Arc::clone(&e.curve), e.recovery))
                }
                _ => None,
            })
            .collect()
    }

    /// Every inflation curve, with the price-index key it is pinned under —
    /// what a scenario walks to shock one.
    #[must_use]
    pub fn inflation_curves(&self) -> Vec<(String, Arc<Inflation>)> {
        self.state
            .terms
            .iter()
            .filter_map(|(id, term)| match (id, term) {
                (CurveId::Inflation(key), Term::Inflation(c)) => Some((key.clone(), Arc::clone(c))),
                _ => None,
            })
            .collect()
    }

    /// A watched scalar's stored value.
    #[must_use]
    pub fn try_pinned_input(&self, label: &str) -> Option<f64> {
        self.mark(MarkIdRef::Exogenous(label), Mark::scalar)
            .copied()
    }

    /// The Hull–White parameters pinned for `currency` — its mean reversion
    /// and its volatility as [`with_hull_white`](Self::with_hull_white) took
    /// it, flat or in dated pieces by interval end — or `None` where either
    /// is missing. The pair pins back unchanged.
    #[must_use]
    pub fn try_hull_white(&self, currency: Currency) -> Option<(f64, SigmaPin)> {
        use crate::market::context::{
            hull_white_mean_reversion_label, hull_white_sigma_label,
            parse_hull_white_sigma_piece_label,
        };
        let mean_reversion = self.try_pinned_input(&hull_white_mean_reversion_label(currency))?;
        if let Some(flat) = self.try_pinned_input(&hull_white_sigma_label(currency)) {
            return Some((mean_reversion, SigmaPin::Flat(flat)));
        }
        let mut pieces: Vec<(Date, f64)> = self
            .watched_label_iter()
            .filter_map(|label| {
                let end = parse_hull_white_sigma_piece_label(currency, label)?;
                Some((end, self.try_pinned_input(label)?))
            })
            .collect();
        pieces.sort_by_key(|(end, _)| *end);
        (!pieces.is_empty()).then_some((mean_reversion, SigmaPin::Dated(pieces)))
    }

    /// The Gaussian intensity pinned for `reference` against `currency`'s
    /// Hull–White factor, as `(mean_reversion, vol, correlation)` — what
    /// [`with_credit_intensity`](Self::with_credit_intensity) took — or
    /// `None` where any of the three is missing.
    #[must_use]
    pub fn try_credit_intensity(
        &self,
        reference: &crate::statics::credit_identity::CreditCurveId,
        currency: Currency,
    ) -> Option<(f64, f64, f64)> {
        use crate::market::context::{
            credit_intensity_mean_reversion_label, credit_intensity_vol_label,
            credit_rate_correlation_label,
        };
        Some((
            self.try_pinned_input(&credit_intensity_mean_reversion_label(reference))?,
            self.try_pinned_input(&credit_intensity_vol_label(reference))?,
            self.try_pinned_input(&credit_rate_correlation_label(currency, reference))?,
        ))
    }

    /// The crises pinned for `reference`, as `(rate, jump_mean,
    /// default_probability)` — what
    /// [`with_credit_crisis`](Self::with_credit_crisis) took — or `None`
    /// where any of the three is missing.
    #[must_use]
    pub fn try_credit_crisis(
        &self,
        reference: &crate::statics::credit_identity::CreditCurveId,
    ) -> Option<(f64, f64, f64)> {
        use crate::market::context::{
            credit_crisis_default_label, credit_crisis_jump_mean_label, credit_crisis_rate_label,
        };
        Some((
            self.try_pinned_input(&credit_crisis_rate_label(reference))?,
            self.try_pinned_input(&credit_crisis_jump_mean_label(reference))?,
            self.try_pinned_input(&credit_crisis_default_label(reference))?,
        ))
    }

    /// The correlation pinned between the FX pair and `currency`'s
    /// Hull–White factor, or `None`.
    #[must_use]
    pub fn try_fx_rate_correlation(
        &self,
        pair: crate::marketdata::fx::CurrencyPair,
        currency: Currency,
    ) -> Option<f64> {
        self.try_pinned_input(&crate::market::context::fx_rate_correlation_label(
            pair, currency,
        ))
    }

    /// The correlation pinned between the FX pair and `reference`'s intensity,
    /// or `None`.
    #[must_use]
    pub fn try_fx_credit_correlation(
        &self,
        pair: crate::marketdata::fx::CurrencyPair,
        reference: &crate::statics::credit_identity::CreditCurveId,
    ) -> Option<f64> {
        self.try_pinned_input(&crate::market::context::fx_credit_correlation_label(
            pair, reference,
        ))
    }

    /// The correlation pinned between two currencies' Hull–White factors, in
    /// either order, or `None`.
    #[must_use]
    pub fn try_rate_correlation(&self, first: Currency, second: Currency) -> Option<f64> {
        self.try_pinned_input(&crate::market::context::rate_rate_correlation_label(
            first, second,
        ))
    }

    /// Every pinned FX spot, as `(pair, rate)` in the direction each was
    /// given — the quotes [`with_fx_rates`](Self::with_fx_rates) took.
    #[must_use]
    pub fn fx_rates(&self) -> Vec<(crate::marketdata::fx::CurrencyPair, f64)> {
        let fx = self.fx();
        fx.parameter_keys()
            .iter()
            .copied()
            .zip(fx.parameters().iter().copied())
            .collect()
    }

    /// Every counterparty of the master this market carries, by acronym;
    /// empty on a market given none.
    #[must_use]
    pub fn counterparties(&self) -> Vec<&crate::statics::counterparty::Counterparty> {
        self.build
            .counterparties
            .as_ref()
            .map_or_else(Vec::new, |master| {
                master
                    .acronyms()
                    .into_iter()
                    .filter_map(|acronym| master.resolve(acronym))
                    .collect()
            })
    }
}

/// The volatility [`MarketContext::with_hull_white`] pins: one flat value,
/// or dated pieces `(interval end, σ)`, the last extending flat beyond its
/// date.
#[derive(Clone, Debug, PartialEq)]
pub enum SigmaPin {
    /// One volatility for all time, under `HW-{CCY}-SIGMA`.
    Flat(f64),
    /// One `(end, σ)` per piece, under `HW-{CCY}-SIGMA-{end}`.
    Dated(Vec<(Date, f64)>),
}

impl From<f64> for SigmaPin {
    fn from(sigma: f64) -> Self {
        SigmaPin::Flat(sigma)
    }
}

impl From<Vec<(Date, f64)>> for SigmaPin {
    fn from(pieces: Vec<(Date, f64)>) -> Self {
        SigmaPin::Dated(pieces)
    }
}

impl From<&[(Date, f64)]> for SigmaPin {
    fn from(pieces: &[(Date, f64)]) -> Self {
        SigmaPin::Dated(pieces.to_vec())
    }
}

/// `sheet` as the strips a source would have answered on `observed`: one strip
/// per template, in sheet order, each future's convexity beside its quote.
fn sheet_as_strips(
    sheet: &crate::calibration::QuoteSheet,
    observed: Date,
) -> crate::market::source::MarketData {
    let mut strips: Vec<crate::market::source::StripQuotes> = Vec::new();
    for entry in sheet.entries() {
        let template = entry.template.to_ascii_uppercase();
        let at = if let Some(at) = strips.iter().position(|s| s.template == template) {
            at
        } else {
            strips.push(crate::market::source::StripQuotes {
                template,
                observed,
                entries: Vec::new(),
                convexity: Vec::new(),
            });
            strips.len() - 1
        };
        strips[at]
            .entries
            .push((entry.locator.clone(), entry.value));
        if let Some(convexity) = entry.convexity {
            strips[at]
                .convexity
                .push((entry.locator.clone(), convexity));
        }
    }
    crate::market::source::MarketData {
        strips,
        ..crate::market::source::MarketData::default()
    }
}
