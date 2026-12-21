//! Stored term structures, surfaces, observations, marks and build records.

use super::identifiers::CurveIdRef;
use super::inputs::{extend_family, family_labels, family_refusal};
use crate::calibration::CurveProvenance;
use crate::curves::family::Curve;
use crate::curves::inflation::Inflation;
use crate::curves::survival::Survival;
use crate::market::risk::{CurveId, MarkId, MarketInputId, VolSurfaceId};
use crate::marketdata::base_correlation::BaseCorrelation;
use crate::marketdata::cms_spread_correlation::CmsSpreadCorrelationCurve;
use crate::marketdata::credit_vol::CreditVolSurface;
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::future_option_vol::FutureOptionVolSurface;
use crate::marketdata::fx::FxRates;
use crate::marketdata::fx_vol::FxVolSurface;
use crate::marketdata::inflation_vol::{CpiVolSurface, YoyVolSurface};
use crate::marketdata::rate_vol::RateVolSurface;
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::recipes::CurveRecipes;
use std::collections::BTreeMap;
use std::sync::Arc;

/// An entity's credit data as the market stores it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(super) struct CreditEntry {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub(super) curve: Arc<Survival>,
    /// The stated recovery the curve is quoted against. Lifted: one parameter
    /// on the [`Recovery`](crate::market::risk::RiskAxis::Recovery) axis, so a
    /// product that settles default at the market recovery reports its
    /// sensitivity to it — with the curve held, as the bump analytic does.
    /// It rides with the curve rather than as a mark because a refit under a
    /// moved recovery needs both, and because reading one without the other
    /// hands back a curve whose units are unrecoverable.
    pub(super) recovery: Option<f64>,
}

/// One term structure as the store holds it: the payload a [`CurveId`] maps
/// to. The identity's role decides the arm — the four rate roles a rate
/// curve, `Credit` a survival curve with its stated recovery, `Inflation` an
/// inflation curve — which is what lets the three kinds of curve be one map
/// in the identity's one order.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(super) enum Term {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    Rate(Arc<Curve>),
    /// A repo spread declared over a base: the spread is this key's own curve
    /// (its parameters, its risk rows), and `over` is the key resolution
    /// composes it onto — a discount key, or another repo key.
    RepoSpread {
        #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
        spread: Arc<Curve>,
        over: CurveId,
    },
    Survival(CreditEntry),
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    Inflation(Arc<Inflation>),
    /// A discount ratio over three keys, `D = D_base · D_numerator /
    /// D_denominator`, composed at resolution: it owns no parameters, so its
    /// risk lands on the three keys it reads.
    DiscountRatio {
        base: CurveId,
        numerator: CurveId,
        denominator: CurveId,
    },
}

impl Term {
    pub(super) fn parameter_count(&self) -> usize {
        match self {
            Term::Rate(c) | Term::RepoSpread { spread: c, .. } => c.parameter_count(),
            Term::Survival(e) => e.curve.parameter_count(),
            Term::Inflation(c) => c.parameter_count(),
            Term::DiscountRatio { .. } => 0,
        }
    }

    /// Appends the curve's parameters to `out`, in `parameter_owners` order.
    pub(super) fn extend_into(&self, out: &mut Vec<f64>) {
        match self {
            Term::Rate(c) | Term::RepoSpread { spread: c, .. } => extend_family(c.as_ref(), out),
            Term::Survival(e) => extend_family(e.curve.as_ref(), out),
            Term::Inflation(c) => extend_family(c.as_ref(), out),
            Term::DiscountRatio { .. } => {}
        }
    }

    /// The curve's parameter labels as risk-vector keys under `id`.
    pub(super) fn labels(&self, id: &CurveId) -> Vec<MarketInputId> {
        match self {
            Term::Rate(c) | Term::RepoSpread { spread: c, .. } => family_labels(id, c.as_ref()),
            Term::Survival(e) => family_labels(id, e.curve.as_ref()),
            Term::Inflation(c) => family_labels(id, c.as_ref()),
            Term::DiscountRatio { .. } => Vec::new(),
        }
    }

    /// Why the curve cannot report correct sensitivities, if it cannot.
    pub(super) fn adjoint_refusal(&self, id: &CurveId) -> Option<(CurveId, &'static str)> {
        match self {
            Term::Rate(c) | Term::RepoSpread { spread: c, .. } => {
                family_refusal(|| id.clone(), c.as_ref())
            }
            Term::Survival(e) => family_refusal(|| id.clone(), e.curve.as_ref()),
            Term::Inflation(c) => family_refusal(|| id.clone(), c.as_ref()),
            Term::DiscountRatio { .. } => None,
        }
    }

    /// The rate curve held — for a repo spread, the spread itself: the
    /// curve whose parameters this key owns.
    pub(super) fn rate(&self) -> Option<&Arc<Curve>> {
        match self {
            Term::Rate(c) | Term::RepoSpread { spread: c, .. } => Some(c),
            _ => None,
        }
    }

    /// The base a repo spread is declared over; `None` for a whole curve.
    pub(super) fn repo_base(&self) -> Option<&CurveId> {
        match self {
            Term::RepoSpread { over, .. } => Some(over),
            _ => None,
        }
    }

    pub(super) fn survival(&self) -> Option<&CreditEntry> {
        match self {
            Term::Survival(e) => Some(e),
            _ => None,
        }
    }

    pub(super) fn inflation(&self) -> Option<&Arc<Inflation>> {
        match self {
            Term::Inflation(c) => Some(c),
            _ => None,
        }
    }
}

/// One vol surface as the store holds it: the payload a [`VolSurfaceId`]
/// maps to. The three `RateVolSurface` registries — swaption, cap, bond
/// yield — share one arm and are told apart by the identity alone, which is
/// what lets every vol registry be one map.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(super) enum VolSurface {
    Fx(FxVolSurface),
    Rate(RateVolSurface),
    Credit(CreditVolSurface),
    Yoy(YoyVolSurface),
    Cpi(CpiVolSurface),
    FutureOption(FutureOptionVolSurface),
    Sabr(crate::marketdata::sabr::SabrVolSurface),
}

impl VolSurface {
    /// The node vols, end to end — what the lift carries for this surface.
    pub(super) fn parameters(&self) -> &[f64] {
        match self {
            VolSurface::Fx(s) => s.parameters(),
            VolSurface::Rate(s) => s.parameters(),
            VolSurface::Credit(s) => s.parameters(),
            VolSurface::Yoy(s) => s.parameters(),
            VolSurface::Cpi(s) => s.parameters(),
            VolSurface::FutureOption(s) => s.parameters(),
            VolSurface::Sabr(s) => s.parameters(),
        }
    }

    pub(super) fn fx(&self) -> Option<&FxVolSurface> {
        match self {
            VolSurface::Fx(s) => Some(s),
            _ => None,
        }
    }

    pub(super) fn rate(&self) -> Option<&RateVolSurface> {
        match self {
            VolSurface::Rate(s) => Some(s),
            _ => None,
        }
    }

    pub(super) fn smile(&self) -> Option<crate::marketdata::rate_vol::RateSmileRef<'_>> {
        use crate::marketdata::rate_vol::RateSmileRef;
        match self {
            VolSurface::Rate(s) => Some(RateSmileRef::Grid(s)),
            VolSurface::Sabr(s) => Some(RateSmileRef::Sabr(s)),
            _ => None,
        }
    }

    pub(super) fn credit(&self) -> Option<&CreditVolSurface> {
        match self {
            VolSurface::Credit(s) => Some(s),
            _ => None,
        }
    }

    pub(super) fn yoy(&self) -> Option<&YoyVolSurface> {
        match self {
            VolSurface::Yoy(s) => Some(s),
            _ => None,
        }
    }

    pub(super) fn cpi(&self) -> Option<&CpiVolSurface> {
        match self {
            VolSurface::Cpi(s) => Some(s),
            _ => None,
        }
    }

    pub(super) fn future_option(&self) -> Option<&FutureOptionVolSurface> {
        match self {
            VolSurface::FutureOption(s) => Some(s),
            _ => None,
        }
    }
}

/// One model mark as the store holds it: the payload a [`MarkId`] maps to.
/// A mark is a parameter someone chose rather than a curve calibrated from
/// instruments or a fact already printed — a correlation, a floor, a degree
/// of freedom, a listed-future price, an equity spot, a watched scalar — and
/// the identity decides its shape: a base
/// correlation is a curve over detachments, a CMS spread correlation a flat
/// mark or a term structure, a copula's degrees of freedom a pair, the rest
/// one number.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(super) enum Mark {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    BaseCorrelation(Arc<BaseCorrelation>),
    CmsSpreadCorrelation(CmsSpreadCorrelationCurve),
    Scalar(f64),
    Pair((f64, f64)),
}

impl Mark {
    pub(super) fn parameter_count(&self) -> usize {
        match self {
            Mark::BaseCorrelation(curve) => curve.parameters().len(),
            Mark::CmsSpreadCorrelation(curve) => curve.parameters().len(),
            Mark::Scalar(_) => 1,
            Mark::Pair(_) => 2,
        }
    }

    /// Appends the mark's parameters to `out`, in the order its labels name.
    pub(super) fn extend_into(&self, out: &mut Vec<f64>) {
        match self {
            Mark::BaseCorrelation(curve) => out.extend_from_slice(curve.parameters()),
            Mark::CmsSpreadCorrelation(curve) => out.extend(curve.parameters()),
            Mark::Scalar(value) => out.push(*value),
            Mark::Pair((first, second)) => out.extend([*first, *second]),
        }
    }

    pub(super) fn base_correlation(&self) -> Option<&Arc<BaseCorrelation>> {
        match self {
            Mark::BaseCorrelation(curve) => Some(curve),
            _ => None,
        }
    }

    pub(super) fn cms_spread_correlation(&self) -> Option<&CmsSpreadCorrelationCurve> {
        match self {
            Mark::CmsSpreadCorrelation(curve) => Some(curve),
            _ => None,
        }
    }

    pub(super) fn scalar(&self) -> Option<&f64> {
        match self {
            Mark::Scalar(value) => Some(value),
            _ => None,
        }
    }

    pub(super) fn pair(&self) -> Option<&(f64, f64)> {
        match self {
            Mark::Pair(pair) => Some(pair),
            _ => None,
        }
    }
}

/// A family's inputs sorted by identity.
///
/// A sorted vector rather than a map: a store holds a handful of inputs, is
/// written only by the binders, and is read on the resolution path by a
/// **borrowed** identity — which a map keyed by the owned identity could not
/// look up without allocating a key. A binary search over the borrowed
/// identity's own order costs nothing per lookup, and iteration is the
/// identity's order for free, which is the lift order.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(super) struct IdStore<K, V> {
    pub(super) entries: Vec<(K, V)>,
}

impl<K, V> Default for IdStore<K, V> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<K: Ord, V> IdStore<K, V> {
    /// Pins `value` under `id`, replacing what was pinned there.
    pub(super) fn insert(&mut self, id: K, value: V) {
        match self.entries.binary_search_by(|(k, _)| k.cmp(&id)) {
            Ok(i) => self.entries[i].1 = value,
            Err(i) => self.entries.insert(i, (id, value)),
        }
    }

    /// The value pinned under the identity `order` places — how a borrowed
    /// identity is looked up without building an owned key.
    pub(super) fn get_by(&self, order: impl FnMut(&K) -> std::cmp::Ordering) -> Option<&V> {
        let mut order = order;
        self.entries
            .binary_search_by(|(k, _)| order(k))
            .ok()
            .map(|i| &self.entries[i].1)
    }

    /// [`get_by`](Self::get_by) with the entry's position among the
    /// identities, which is also its input's place in a lift's layout.
    fn position_by(&self, order: impl FnMut(&K) -> std::cmp::Ordering) -> Option<(usize, &V)> {
        let mut order = order;
        self.entries
            .binary_search_by(|(k, _)| order(k))
            .ok()
            .map(|i| (i, &self.entries[i].1))
    }

    /// Every entry, in identity order.
    pub(super) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter().map(|(k, v)| (k, v))
    }

    /// How many identities are pinned.
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Every identity, in order.
    pub(super) fn keys(&self) -> impl Iterator<Item = &K> {
        self.entries.iter().map(|(k, _)| k)
    }

    /// Keeps only the entries `keep` accepts, in order.
    pub(super) fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        self.entries.retain(|(k, v)| keep(k, v));
    }

    /// Pins every entry of `other` whose identity this store lacks, leaving
    /// the ones it holds; returns the identities added.
    pub(super) fn fill_from(&mut self, other: &Self) -> Vec<K>
    where
        K: Clone,
        V: Clone,
    {
        let mut added = Vec::new();
        for (k, v) in other.iter() {
            if let Err(i) = self.entries.binary_search_by(|(own, _)| own.cmp(k)) {
                self.entries.insert(i, (k.clone(), v.clone()));
                added.push(k.clone());
            }
        }
        added
    }
}

/// Every term structure in one store, sorted by curve identity.
type TermStore = IdStore<CurveId, Term>;

impl TermStore {
    /// The term pinned under a borrowed `id`, without building an owned key.
    pub(super) fn get_ref(&self, id: CurveIdRef<'_>) -> Option<&Term> {
        self.get_by(|k| k.as_ref().cmp(&id))
    }

    /// [`get_ref`](Self::get_ref) with the term's position: the terms are
    /// the first inputs a lift lays down, in this order, so the position is
    /// also the index of the term's span.
    pub(super) fn position_ref(&self, id: CurveIdRef<'_>) -> Option<(usize, &Term)> {
        self.position_by(|k| k.as_ref().cmp(&id))
    }
}

/// The stored state a lift reads, as four families **by shape** — what the
/// machinery branches on, not the asset class, which stays a label derived
/// from each input's risk axis. The walk is the families in this order,
/// each family in its identity's own order.
///
/// | family         | holds                                                | keyed by        | lifted as                      |
/// |----------------|------------------------------------------------------|-----------------|--------------------------------|
/// | `terms`        | rate curves (every rate role), survival curves + recovery, inflation curves | [`CurveId`]     | the curve's parameters; the recovery its own span |
/// | `vols`         | every vol surface: FX, rate, bond-yield, credit, inflation, future-option, equity | [`VolSurfaceId`] | one parameter per node          |
/// | `observations` | FX spots, published fixings                           | —               | always yielded, even when empty |
/// | `marks`        | correlations, recovery floors, copula degrees of freedom, future prices, equity spots, watched scalars | [`MarkId`] | per mark; walked last |
///
/// Equality is derived: a store cannot join this struct and stay out of it.
#[derive(Clone, Debug, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(super) struct MarketState {
    /// Every term structure — the rate-curve roles, the survival curves
    /// with their stated recovery, the inflation curves — in one store keyed
    /// by curve identity. The identity's own order is the lift order: every
    /// discount curve, then every projection, then every credit, repo,
    /// spread and inflation curve, each role by its key; no per-role store
    /// exists to be reordered on its own. The identity's role decides which
    /// arm of [`Term`] sits under it, as for `vols` and `marks`.
    pub(super) terms: TermStore,
    /// Every vol surface — FX by pair; swaption and cap by currency; bond
    /// yield by a currency code or a security; credit by name; year-on-year
    /// and zero-coupon inflation by price-index code; future option by
    /// contract; equity by name — in one store keyed by surface identity. The
    /// identity's own order is the lift order, and the identity decides
    /// which arm of [`VolSurface`] sits under it: the verbs insert each with
    /// its own, so a reader asking for another arm meets a defect in this
    /// store, never a caller's.
    pub(super) vols: IdStore<VolSurfaceId, VolSurface>,
    /// The facts already printed — spots and fixings — which no identity
    /// keys and which are always yielded, even when empty, so a market that
    /// later gains one moves no other input.
    pub(super) observations: Observations,
    /// Every model mark — base correlation per credit index, CMS spread
    /// correlation per pair of swap-index codes (the pair in the order
    /// [`correlation_pair`](crate::market::cms::correlation_pair) puts it),
    /// basket correlation by the caller's key, tranche recovery floor and
    /// double-t degrees of freedom per credit index, listed-future prices by
    /// contract, equity spots by name, and the watched exogenous scalars by
    /// label — in one store keyed by mark identity, in
    /// the identity's order, walked **last** so a market that gains a mark
    /// moves no other input. Each is lifted: one parameter per base-
    /// correlation point or CMS pillar, two per copula, one otherwise, on the
    /// correlation axis (floors on the recovery axis, future prices and equity
    /// spots on their own axes, exogenous scalars on none). The identity
    /// decides the [`Mark`] arm under it, as for `vols`.
    pub(super) marks: IdStore<MarkId, Mark>,
    /// The bond quotes held at this date, by the security's canonical
    /// identifier: the observed value and what it measures. Not lifted — the
    /// flat security spread each derives is what a valuation reads, pinned in
    /// `terms` under the same identifier by
    /// [`with_bond_quote`](super::MarketContext::with_bond_quote), which is the only
    /// writer of both.
    pub(super) bond_quotes: BTreeMap<String, (f64, crate::statics::securities::BondMeasure)>,
}

/// The observed inputs: facts already printed, with no identity to key a map
/// by and nothing to calibrate. A struct of two fields rather than a map, so
/// each yields its span unconditionally.
#[derive(Clone, Debug, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(super) struct Observations {
    pub(super) fx: FxRates,
    pub(super) fixings: FixingStore,
}

/// How the market was, or would be, built. Addressed by the keys the pricing
/// seam declares, and contributing no lifted parameter: never read by the
/// lift, never compared.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(super) struct BuildRecord {
    /// The ladders behind the calibrated curves, keyed by the role each curve was
    /// pinned under. A curve pinned under two roles appears twice, sharing one
    /// handle — which is what lets both roles' risk meet in the same par column.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub(super) provenance: BTreeMap<CurveId, Arc<CurveProvenance>>,
    /// What each credit entity's calibrated survival curve was solved from,
    /// so it can be solved again under a moved recovery with its quotes held.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub(super) refits: BTreeMap<CreditCurveId, Arc<crate::calibration::SurvivalRefit>>,
    /// What each calibrated rate curve was solved from, keyed by the role it
    /// was pinned under — a curve pinned under two roles appears twice,
    /// sharing one handle — so a scenario can solve it again from moved
    /// quotes. Written and cleared with `provenance`.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub(super) curve_refits: BTreeMap<CurveId, Arc<crate::calibration::CurveRefit>>,
    /// The quotes each recipe-built discount curve was solved without, as
    /// overlapping an earlier segment of its recipe, keyed by that curve.
    /// Cleared when the curve is pinned again; a recipe build records it
    /// after pinning.
    #[cfg_attr(feature = "serde", serde(default))]
    pub(super) dropped: BTreeMap<CurveId, Vec<crate::calibration::DroppedQuote>>,
    /// The effective curve recipes: how a curve this market does **not** hold
    /// would be built, keyed by the same [`CollateralSpec`] a trade already
    /// declares as its discount key.
    ///
    /// The future-tense twin of `provenance`, which records how a curve that
    /// *is* held was built. Both are addressed by the key the pricing seam
    /// declares.
    ///
    /// It is read by [`MarketContext::recipe`], the recipe listings and the
    /// failure that could not resolve a curve — never by the lift, and never
    /// by the span layout, which is inside a pinned allocation budget.
    ///
    /// `None` — the default — is a market that carries no overlay of its own.
    /// [`MarketContext::recipe`] then answers from the shipped base directly,
    /// as an empty [`CurveRecipes`] would: both resolve
    /// overlay ▸ base ▸ absence against the same immutable registry, which
    /// states how a currency's curves are built and nothing about their grid.
    pub(super) recipes: Option<CurveRecipes>,
    /// The counterparties a desk books against, keyed by acronym, so a draft
    /// can be collateralised under the CSA the counterparty's record names.
    /// Opt-in like `recipes`: a market carries none unless given some, and a
    /// master contributes no lifted parameter and is never compared.
    pub(super) counterparties: Option<crate::statics::counterparty::Counterparties>,
    /// The security master: bond statics by identifier and alias. Undated
    /// reference data like the counterparty master — it belongs to the market
    /// and not to one date's snapshot, so every date sees it; it contributes
    /// no lifted parameter and is never compared.
    pub(super) securities: crate::statics::security_master::Securities,
    /// The central-bank schedules a desk pins — a bank's published decision
    /// days, from which its rule derives the dates the overnight rate moves —
    /// keyed by bank. Reference data like the counterparty master: a window
    /// takes its meeting's name from here, and the seed answers where no
    /// schedule is pinned.
    pub(super) meetings: std::collections::BTreeMap<
        crate::statics::meetings::CentralBank,
        crate::statics::meetings::MeetingSchedule,
    >,
    /// Where the market's missing data is fetched from: the process default
    /// copied when the market was built, a source given by
    /// [`with_data_source`](MarketContext::with_data_source), or offline.
    #[cfg_attr(
        feature = "serde",
        serde(with = "crate::market::source::saved_setting")
    )]
    pub(super) source: crate::market::source::SourceSetting,
}
