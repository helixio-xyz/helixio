//! Dated snapshots and transitions between valuation dates.

use super::state::{BuildRecord, MarketState, Observations, Term};
use super::{MarketContext, ReferenceDateMismatch};
use crate::calibration::CurveProvenance;
use crate::curves::discount::CurveError;
use crate::curves::family::Curve;
use crate::curves::spread::RepoSpread;
use crate::market::context::CollateralSpec;
use crate::market::risk::CurveId;
use crate::marketdata::fixings::FixingStore;
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::recipes::CurveRecipe;
use jiff::civil::Date;
use std::collections::BTreeMap;
use std::sync::Arc;

/// One date's snapshot, set aside while the market is at another date: the
/// state as of that date (its fixings excepted, which live in the history),
/// the ladders and refits behind its curves, its misdated record, and the
/// data it was fetched from.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(super) struct Snapshot {
    pub(super) state: MarketState,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub(super) provenance: BTreeMap<CurveId, Arc<CurveProvenance>>,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub(super) refits: BTreeMap<CreditCurveId, Arc<crate::calibration::SurvivalRefit>>,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub(super) curve_refits: BTreeMap<CurveId, Arc<crate::calibration::CurveRefit>>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub(super) dropped: BTreeMap<CurveId, Vec<crate::calibration::DroppedQuote>>,
    #[cfg_attr(
        feature = "serde",
        serde(deserialize_with = "crate::persist::interned")
    )]
    pub(super) misdated: BTreeMap<(&'static str, String), ReferenceDateMismatch>,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub(super) fetched: Option<Arc<crate::market::source::MarketData>>,
    pub(super) source_recipes: BTreeMap<CollateralSpec, Option<CurveRecipe>>,
    /// What the snapshot asked of a source; not saved, as the market's own.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(super) asked: Option<Arc<super::refresh::Asked>>,
}

#[cfg(feature = "serde")]
crate::persist::undated!(Snapshot);

/// A set-aside snapshot is its state: its ladders, refits and records are how
/// it was built, as for the current one.
impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        self.state == other.state
    }
}

impl Snapshot {
    /// Whether the snapshot holds nothing a valuation reads.
    fn is_empty(&self) -> bool {
        self.state == MarketState::default() && self.source_recipes.is_empty()
    }
}

impl MarketContext {
    /// This market at `date`: the same reference data and fixing history,
    /// with the snapshot held at `date` current — an empty one where none is
    /// held. The snapshot current until now is set aside, not dropped, and
    /// comes back when the market is moved to its date again. Curves are
    /// shared, not copied.
    #[must_use]
    pub fn on(mut self, date: Date) -> Self {
        if self.as_of == Some(date) {
            return self;
        }
        if let Some(current) = self.as_of {
            let set_aside = Snapshot {
                state: MarketState {
                    observations: Observations {
                        fx: std::mem::take(&mut self.state.observations.fx),
                        fixings: FixingStore::new(),
                    },
                    ..std::mem::take(&mut self.state)
                },
                provenance: std::mem::take(&mut self.build.provenance),
                refits: std::mem::take(&mut self.build.refits),
                curve_refits: std::mem::take(&mut self.build.curve_refits),
                dropped: std::mem::take(&mut self.build.dropped),
                misdated: std::mem::take(&mut self.misdated),
                fetched: self.fetched.take(),
                source_recipes: std::mem::take(&mut self.source_recipes),
                asked: self.asked.take(),
            };
            // An empty snapshot is no snapshot: it is not kept.
            if !set_aside.is_empty() {
                self.others.insert(current, set_aside);
            }
        }
        let brought = self.others.remove(&date).unwrap_or_default();
        self.state = brought.state;
        self.state.observations.fixings = self.history.as_known_on(date);
        self.build.provenance = brought.provenance;
        self.build.refits = brought.refits;
        self.build.curve_refits = brought.curve_refits;
        self.build.dropped = brought.dropped;
        self.misdated = brought.misdated;
        self.fetched = brought.fetched;
        self.source_recipes = brought.source_recipes;
        self.asked = brought.asked;
        self.as_of = Some(date);
        self.layout.take();
        self
    }

    /// The dates this market holds a snapshot for, the current one included.
    #[must_use]
    pub fn dates(&self) -> Vec<Date> {
        let mut dates: Vec<Date> = self.others.keys().copied().collect();
        dates.extend(self.as_of);
        dates.sort_unstable();
        dates.dedup();
        dates
    }

    /// This market without the snapshot held at `date`. Dropping the current
    /// date's snapshot leaves the market at that date with an empty one.
    #[must_use]
    pub fn without(mut self, date: Date) -> Self {
        if self.as_of == Some(date) {
            let history = std::mem::take(&mut self.history);
            let build = BuildRecord {
                provenance: BTreeMap::new(),
                refits: BTreeMap::new(),
                curve_refits: BTreeMap::new(),
                dropped: BTreeMap::new(),
                ..std::mem::take(&mut self.build)
            };
            let others = std::mem::take(&mut self.others);
            let mut fresh = Self::undated();
            fresh.build = build;
            fresh.history = history;
            fresh.others = others;
            return fresh.on(date);
        }
        self.others.remove(&date);
        self
    }

    /// This market at `date` with an empty snapshot, keeping the recipes a
    /// source answered for its current date: what a rebuild of other quotes
    /// at `date` starts from — its own date included, where an explain
    /// rebuilds the day's quotes.
    pub(crate) fn emptied_at(self, date: Date) -> Self {
        let recipes = self.source_recipes.clone();
        match self.as_of {
            Some(_) => self.on(date).without(date).with_source_recipes(recipes),
            None => self,
        }
    }

    /// This market moved to `horizon` with whole rate curves read forward
    /// from `horizon` ([`Curve::rebased`]). Simple repo overlays retain their
    /// dated spreads and accrue from the new date. The fixing history is
    /// as known at `horizon`. Credit and inflation curves, vol surfaces, model
    /// marks, FX spots and bond quotes are held as they are; the second value
    /// names each held input by its identity, in identity order.
    ///
    /// # Errors
    /// [`CurveError`] where a curve cannot be read forward to `horizon` — one
    /// referenced after it.
    pub(crate) fn forwards_realised(
        &self,
        horizon: Date,
    ) -> Result<(Self, Vec<String>), CurveError> {
        let mut market = self.clone();
        let mut held = Vec::new();
        for (id, term) in &mut market.state.terms.entries {
            match term {
                Term::Rate(curve) => {
                    if matches!(id, CurveId::SecuritySpread(_)) {
                        held.push(id.to_string());
                    }
                    *curve = Arc::new((**curve).clone().rebased(horizon)?);
                }
                Term::RepoSpread { spread, .. } => {
                    // The resolver adds spread times accrual to the inverse
                    // base discount. A rebased discount leaf loses that basis.
                    let Curve::RepoSpread(s) = spread.as_ref() else {
                        return Err(CurveError::Malformed("expected a simple repo spread"));
                    };
                    let first = horizon
                        .tomorrow()
                        .map_err(|_| CurveError::Malformed("no day after repo roll"))?;
                    let mut pillars = vec![(first, s.spread(first)?)];
                    pillars.extend(s.pillars().into_iter().filter(|(d, _)| *d > first));
                    *spread = Arc::new(Curve::RepoSpread(RepoSpread::new(
                        horizon,
                        &pillars,
                        s.day_count(),
                    )?));
                }
                Term::Survival(_) | Term::Inflation(_) => held.push(id.to_string()),
                Term::DiscountRatio { .. } => {}
            }
        }
        held.extend(market.state.vols.keys().map(ToString::to_string));
        held.extend(market.state.marks.keys().map(ToString::to_string));
        let fx = std::mem::take(&mut market.state.observations.fx);
        held.extend(fx.parameter_keys().iter().map(|p| format!("fx({p})")));
        market.as_of = Some(horizon);
        // The same quote, now settling its spot lag after the horizon.
        market.state.observations.fx = fx.redated(horizon);
        market.asked = None;
        market.others.remove(&horizon);
        Ok((market.refresh_fixings(), held))
    }

    /// This market with every term structure, vol surface and mark that
    /// `held` carries and the current snapshot lacks pinned back, with the
    /// carried curves' ladders and refits: what a re-fetch of the same date
    /// leaves behind because its source does not serve it. What the fetch did
    /// bring is kept as fetched.
    pub(crate) fn carrying_unfetched(mut self, held: &MarketContext) -> Self {
        self.layout.take();
        for id in self.state.terms.fill_from(&held.state.terms) {
            if let Some(p) = held.build.provenance.get(&id) {
                self.build
                    .provenance
                    .entry(id.clone())
                    .or_insert_with(|| p.clone());
            }
            if let Some(r) = held.build.curve_refits.get(&id) {
                self.build
                    .curve_refits
                    .entry(id.clone())
                    .or_insert_with(|| r.clone());
            }
            if let Some(q) = held.build.dropped.get(&id) {
                self.build
                    .dropped
                    .entry(id.clone())
                    .or_insert_with(|| q.clone());
            }
            if let CurveId::Credit(credit) = &id
                && let Some(r) = held.build.refits.get(credit)
            {
                self.build
                    .refits
                    .entry(credit.clone())
                    .or_insert_with(|| r.clone());
            }
        }
        self.state.vols.fill_from(&held.state.vols);
        self.state.marks.fill_from(&held.state.marks);
        for (id, quote) in &held.state.bond_quotes {
            self.state.bond_quotes.entry(id.clone()).or_insert(*quote);
        }
        self
    }
}
