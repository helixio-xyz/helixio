//! What a market asked of its source, kept so the same can be asked again.
//!
//! A fetch fills only what a market lacks, so an input it holds never
//! reaches the source. The market therefore remembers, per snapshot, the
//! demand its fetches made and the state they left, and
//! [`MarketContext::refresh`] asks that demand again. An input the caller has
//! pinned since — its entry no longer the one the fetch left — is the
//! caller's, and is neither asked nor replaced.

use super::MarketContext;
use super::bindings::{curve_date, inflation_date, survival_date};
use super::state::{MarketState, Term};
use crate::market::risk::{CurveId, MarkId, VolSurfaceId};
use crate::market::source::Demand;
use crate::marketdata::fx::CurrencyPair;
use std::sync::Arc;

/// What a snapshot asked of a source, and the state its last fetch left.
#[derive(Clone, Debug)]
pub(super) struct Asked {
    /// Everything fetched into the snapshot and still held as fetched.
    demand: Demand,
    /// The snapshot's state when the last fetch returned: an entry that
    /// differs from it now was pinned since.
    state: MarketState,
}

/// The spot `state` quotes on `pair`, either way round, as it is quoted.
fn spot(state: &MarketState, pair: CurrencyPair) -> Option<(CurrencyPair, f64)> {
    let fx = &state.observations.fx;
    fx.parameter_keys()
        .iter()
        .copied()
        .zip(fx.parameters().iter().copied())
        .find(|(held, _)| *held == pair || *held == pair.inverse())
}

/// The store a term structure is bound into and its key there, as the
/// binders name them when they record a reference date.
fn slot(id: &CurveId) -> (&'static str, String) {
    match id {
        CurveId::Discount(key) => ("discount", key.to_string()),
        CurveId::Projection(index) => ("projection", index.clone()),
        CurveId::Credit(credit) => ("credit", credit.to_string()),
        CurveId::Repo(key) => ("repo", key.clone()),
        CurveId::SecuritySpread(key) => ("security_spread", key.clone()),
        CurveId::Inflation(key) => ("inflation", key.clone()),
    }
}

impl MarketContext {
    /// The demand of everything the current snapshot fetched from a source
    /// and still holds as fetched, or `None` where it fetched nothing. A key
    /// whose input the caller pinned after the fetch is left out, with its
    /// strips; a fixing read from a pin is left out too.
    pub(crate) fn fetched_demand(&self) -> Option<Demand> {
        let asked = self.asked.as_deref()?;
        let (now, then) = (&self.state, &asked.state);
        let same_term =
            |id: &CurveId| now.terms.get_ref(id.as_ref()) == then.terms.get_ref(id.as_ref());
        let same_mark =
            |id: &MarkId| now.marks.get_by(|k| k.cmp(id)) == then.marks.get_by(|k| k.cmp(id));
        let mut demand = asked.demand.clone();
        demand
            .keys
            .retain(|key| same_term(&CurveId::Discount(key.clone())));
        let keys = demand.keys.clone();
        demand.strips.retain(|strip| keys.contains(&strip.key));
        demand
            .fx
            .retain(|pair| spot(now, *pair) == spot(then, *pair));
        demand
            .equity_spots
            .retain(|name| same_mark(&MarkId::EquitySpot(name.clone())));
        demand
            .future_prices
            .retain(|contract| same_mark(&MarkId::FuturePrice(contract.clone())));
        demand.bond_quotes.retain(|id| {
            now.bond_quotes.get(id) == then.bond_quotes.get(id)
                && same_term(&CurveId::SecuritySpread(id.clone()))
        });
        demand
            .credit
            .retain(|credit| same_term(&CurveId::Credit(credit.clone())));
        demand.fx_vols.retain(|pair| {
            let id = VolSurfaceId::Fx(*pair);
            now.vols.get_by(|k| k.cmp(&id)) == then.vols.get_by(|k| k.cmp(&id))
        });
        if let Some(on) = self.as_of {
            demand
                .fixings
                .retain(|(series, date)| !self.history.reads_a_pin(series, *date, on));
        }
        Some(demand)
    }

    /// This market remembering that `demand` was asked of a source and built
    /// in: joined to what the snapshot had already fetched and still holds
    /// as fetched, beside the state as it now stands.
    #[must_use]
    pub(crate) fn remembering(mut self, demand: &Demand) -> Self {
        let mut all = match self.fetched_demand() {
            Some(held) => held.merged(demand),
            None => demand.clone(),
        };
        // What no source serves is not something to ask again.
        all.unresolved.clear();
        all.out_of_scope.clear();
        self.asked = all.asks().then(|| {
            Arc::new(Asked {
                demand: all,
                state: self.state.clone(),
            })
        });
        self
    }

    /// This market — a refresh of `held` — with every term structure the
    /// caller pinned in `held` after its last fetch put back, with its ladder
    /// and refit: a curve a refreshed recipe solved again beside the key it
    /// was asked for (a projection, say) stays the caller's.
    #[must_use]
    pub(crate) fn keeping_pins_of(mut self, held: &MarketContext) -> Self {
        let Some(asked) = held.asked.as_deref() else {
            return self;
        };
        for (id, term) in held.state.terms.iter() {
            let fetched = asked.state.terms.get_ref(id.as_ref()) == Some(term);
            if fetched || self.state.terms.get_ref(id.as_ref()) == Some(term) {
                continue;
            }
            // Bound again as a binder binds it: its date checked against the
            // market's, so a pin as of another date is refused as a binder
            // refuses it.
            let (store, key) = slot(id);
            let reference = match term {
                Term::Rate(curve) | Term::RepoSpread { spread: curve, .. } => curve_date(curve),
                Term::Survival(entry) => survival_date(&entry.curve),
                Term::Inflation(curve) => inflation_date(curve),
                // Composed from other keys at resolution: it has no date of
                // its own to disagree.
                Term::DiscountRatio { .. } => self.reference_date(),
            };
            self.note_reference_date(store, &key, reference);
            self.state.terms.insert(id.clone(), term.clone());
            match held.build.provenance.get(id) {
                Some(p) => self.build.provenance.insert(id.clone(), p.clone()),
                None => self.build.provenance.remove(id),
            };
            match held.build.curve_refits.get(id) {
                Some(r) => self.build.curve_refits.insert(id.clone(), r.clone()),
                None => self.build.curve_refits.remove(id),
            };
            match held.build.dropped.get(id) {
                Some(q) => self.build.dropped.insert(id.clone(), q.clone()),
                None => self.build.dropped.remove(id),
            };
            if let CurveId::Credit(credit) = id {
                match held.build.refits.get(credit) {
                    Some(r) => self.build.refits.insert(credit.clone(), r.clone()),
                    None => self.build.refits.remove(credit),
                };
            }
        }
        self.layout.take();
        self
    }
}
