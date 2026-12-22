//! Borrowed market views and resolution of declared pricing inputs.

use super::identifiers::{CurveIdRef, InputId, MarkIdRef, SourceRef, VolSurfaceIdRef};
use super::inputs::Input;
use super::state::{Mark, Term, VolSurface};
use super::{LiftedMarket, MarketContext};
use crate::core::scalar::Scalar;
use crate::curves::family::Curve;
use crate::market::context::{
    Priceable, PricingError, PricingRiskFactors, PricingView, ResolvedCredit, ResolvedCurve,
    ResolvedInflation, RiskFactors,
};
use crate::market::risk::{CurveId, MarketInputId, RiskError, RiskVector};
use crate::marketdata::credit_vol::CreditVolView;
use crate::marketdata::future_option_vol::FutureOptionVolView;
use crate::marketdata::fx::{CurrencyPair, FxView};
use crate::marketdata::fx_vol::FxVolView;
use crate::marketdata::inflation_vol::InflationVolView;
use crate::marketdata::rate_vol::{RateVolSurface, RateVolView};
use crate::qad::{Adjoint, Tape};
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::listed_future::ListedFutureId;
use crate::statics::money::Currency;
use jiff::civil::Date;
use std::sync::Arc;

/// A bond yield vol reader has no strike, so it can use only an
/// at-the-money surface.
fn at_the_money(surface: &RateVolSurface) -> Result<(), PricingError> {
    if surface.is_smiled() {
        return Err(PricingError::MarketData(
            crate::marketdata::MarketDataError::Malformed(
                "a bond yield vol surface must be quoted at the money",
            ),
        ));
    }
    Ok(())
}

/// A registry whose reader names one kind of strike coordinate takes a smile
/// quoted on that axis and no other. A swaption knows its forward and so reads
/// spreads; a cap knows only its strike.
fn on_axis(
    surface: &RateVolSurface,
    wanted: crate::marketdata::rate_vol::StrikeAxis,
    what: &'static str,
) -> Result<(), PricingError> {
    if surface.is_smiled() && surface.strike_axis() != wanted {
        return Err(PricingError::MarketData(
            crate::marketdata::MarketDataError::Malformed(match what {
                "a swaption surface" => {
                    "a swaption smile is quoted at spreads to the forward, not at absolute strikes"
                }
                _ => "a cap smile is quoted at absolute strikes, not at spreads to the forward",
            }),
        ));
    }
    Ok(())
}

/// The curves a declaration cannot be valued without, as their keys: every
/// curve it names except a repo basket's, whose missing tiers fall back to
/// the discount curve by design.
fn declared_needs(factors: &RiskFactors<'_>) -> Vec<String> {
    let optional = |id: &CurveId| match id {
        CurveId::Repo(key) => factors
            .repo_basket
            .is_some_and(|basket| basket.iter().any(|k| k == key)),
        _ => false,
    };
    let mut needs: Vec<String> = Vec::new();
    for (_, id) in factors.curves() {
        let key = id.to_string();
        if !optional(&id) && !needs.contains(&key) {
            needs.push(key);
        }
    }
    needs
}

/// A [`MarketContext`] resolved at one mode.
///
/// Borrows both the market and the lifted vector, so it owns nothing and costs
/// nothing to drop. Resolving a product's market data re-slices the same vector;
/// it never copies a curve and never returns to the market to build one.
#[derive(Clone, Debug)]
pub struct MarketView<'a, R: Scalar> {
    pub(super) market: &'a MarketContext,
    pub(super) lifted: &'a LiftedMarket<R>,
    /// How many times this view has resolved a product's risk factors — the
    /// number a book valuation keeps at one per distinct key, and the count
    /// the test that says so reads. A `Cell` increment costs nothing next to
    /// a resolution and needs no `&mut` on a view that is shared by design.
    pub(super) resolutions: std::cell::Cell<usize>,
}

impl<'a, R: Scalar> MarketView<'a, R> {
    /// The market this view was lifted from.
    #[must_use]
    pub fn market(&self) -> &'a MarketContext {
        self.market
    }

    /// The lift this view reads, for a second view over the same market: what
    /// a valuation split across threads gives each of them.
    pub(crate) fn lifted(&self) -> &'a LiftedMarket<R> {
        self.lifted
    }

    /// How many risk-factor resolutions this view has performed.
    #[must_use]
    pub fn resolutions(&self) -> usize {
        self.resolutions.get()
    }

    /// The parameters of the input `key` names, as this view holds them.
    ///
    /// A linear scan over a handful of spans comparing borrowed keys: nothing
    /// is owned to ask, and a market has few enough inputs that an index
    /// would cost more to keep than the scan.
    pub(super) fn slice_for(&self, key: SourceRef<'_>) -> Option<&'a [R]> {
        self.lifted
            .spans
            .iter()
            .find(|s| s.source.matches(key))
            .map(|s| &self.lifted.values[s.range()])
    }

    /// The curve pinned under `id`, resolved at this mode.
    ///
    /// # Errors
    /// [`PricingError::MissingCurve`] naming the key if the market holds none.
    pub fn curve(&self, id: &CurveId) -> Result<ResolvedCurve<'a, R>, PricingError> {
        self.curve_ref(id.as_ref())
    }

    /// [`curve`](Self::curve) by borrowed key — what resolution calls, so a
    /// trade's declared names are looked up without being copied.
    fn curve_ref(&self, key: CurveIdRef<'_>) -> Result<ResolvedCurve<'a, R>, PricingError> {
        // The key is looked up once: what is stored under it says whether
        // it is a repo chain, a triangulated discount or a curve of its own.
        let found = self.market.state.terms.position_ref(key);
        match (key, found) {
            (CurveIdRef::Repo(repo_key), Some((_, Term::RepoSpread { .. }))) => {
                self.repo_chain(repo_key)
            }
            (
                _,
                Some((
                    _,
                    Term::DiscountRatio {
                        base,
                        numerator,
                        denominator,
                    },
                )),
            ) => {
                let source = |id: &CurveId| match self.market.discount_ratio(id.as_ref()) {
                    Some(_) => Err(PricingError::TriangulatedChain {
                        key: key.to_owned().to_string(),
                        source: id.to_string(),
                    }),
                    None => self.leaf_ref(id.as_ref()),
                };
                Ok(source(base)?.with_ratio(source(numerator)?, source(denominator)?))
            }
            (_, found) => self.leaf_found(key, found),
        }
    }

    /// A repo key declared over a base: walk the chain to a discount key or a
    /// whole-curve repo key, and compose every spread on the way onto it.
    fn repo_chain(&self, key: &str) -> Result<ResolvedCurve<'a, R>, PricingError> {
        let mut walked: Vec<String> = vec![key.to_owned()];
        let mut spreads = Vec::new();
        let mut basis: Option<(String, crate::statics::daycounts::DayCountFraction)> = None;
        let mut current = key.to_owned();
        let base = loop {
            let spread = self.leaf_ref(CurveIdRef::Repo(&current))?;
            if let Curve::RepoSpread(c) = spread.storage() {
                match &basis {
                    None => basis = Some((current.clone(), c.day_count())),
                    Some((first, b)) if *b != c.day_count() => {
                        return Err(PricingError::RepoBasisMismatch {
                            first: first.clone(),
                            second: current,
                        });
                    }
                    Some(_) => {}
                }
            }
            spreads.push(spread);
            let over = self
                .market
                .repo_base(&current)
                .expect("the walk only visits spread-declared keys");
            match over {
                CurveId::Repo(next) => {
                    if walked.iter().any(|k| k == next) {
                        walked.push(next.clone());
                        return Err(PricingError::RepoChainCycle { keys: walked });
                    }
                    walked.push(next.clone());
                    if self.market.repo_base(next).is_some() {
                        current.clone_from(next);
                    } else {
                        break self.leaf_ref(CurveIdRef::Repo(next))?;
                    }
                }
                other => break self.leaf_ref(other.as_ref())?,
            }
        };
        Ok(base.with_repo_spreads(spreads))
    }

    /// The curve stored under `key` alone, lifted over its own parameters.
    fn leaf_ref(&self, key: CurveIdRef<'_>) -> Result<ResolvedCurve<'a, R>, PricingError> {
        self.leaf_found(key, self.market.state.terms.position_ref(key))
    }

    /// [`leaf_ref`](Self::leaf_ref) given what the store holds under `key`
    /// and where: the rate curve there, over its span's parameters.
    fn leaf_found(
        &self,
        key: CurveIdRef<'_>,
        found: Option<(usize, &'a Term)>,
    ) -> Result<ResolvedCurve<'a, R>, PricingError> {
        let missing = || self.market.missing_curve_ref(key);
        let (at, term) = match key {
            CurveIdRef::Credit(_) | CurveIdRef::Inflation(_) => None,
            _ => found,
        }
        .ok_or_else(missing)?;
        let stored = match term.rate() {
            Some(curve) => curve.as_ref(),
            // A discount ratio holds no curve: a reader asking for one finds
            // none, which is reported as such.
            None if matches!(term, Term::DiscountRatio { .. }) => return Err(missing()),
            None => unreachable!("{key:?} is stored under another term arm"),
        };
        let params = self.term_slice(at, key).ok_or_else(missing)?;
        ResolvedCurve::substituted(stored, params)
    }

    /// The parameters of the term at position `at` of the store, named
    /// `key`: its span is the `at`-th, which is checked before it is read —
    /// a lift laid down otherwise is searched instead.
    pub(super) fn term_slice(&self, at: usize, key: CurveIdRef<'_>) -> Option<&'a [R]> {
        self.slice_at(at, SourceRef::Term(key))
    }

    /// The parameters of `key`, read from the `at`-th span where that span
    /// names it, else found by [`slice_for`](Self::slice_for)'s scan.
    fn slice_at(&self, at: usize, key: SourceRef<'_>) -> Option<&'a [R]> {
        match self.lifted.spans.get(at) {
            Some(span) if span.source.matches(key) => Some(&self.lifted.values[span.range()]),
            _ => self.slice_for(key),
        }
    }

    /// The fixings' parameters: their span follows the terms'.
    pub(super) fn fixings_slice(&self) -> &'a [R] {
        self.slice_at(self.market.state.terms.len(), SourceRef::Fixings)
            .unwrap_or(&[])
    }

    /// The FX spots' parameters: their span follows the fixings'.
    pub(super) fn fx_slice(&self) -> &'a [R] {
        self.slice_at(self.market.state.terms.len() + 1, SourceRef::Fx)
            .unwrap_or(&[])
    }

    // MarketContext::inputs emits the stated recoveries in credit-id
    // order after terms, observations and vols, before marks. Searching
    // this ordered block avoids a full span walk for every constituent.
    fn recovery_value(&self, credit: &CreditCurveId) -> Option<R> {
        let spans = &self.lifted.spans;
        if spans.len() < 16 {
            return self
                .slice_for(SourceRef::Recovery(credit))?
                .first()
                .copied();
        }
        let at = spans
            .binary_search_by(|span| match &span.source {
                InputId::Recovery(id) => id.cmp(credit),
                InputId::Mark(_) => std::cmp::Ordering::Greater,
                InputId::Term(_) | InputId::Fixings | InputId::Fx | InputId::Vol(_) => {
                    std::cmp::Ordering::Less
                }
            })
            .ok()?;
        self.lifted.values[spans[at].range()].first().copied()
    }

    /// `credit`'s survival curve and stated recovery, resolved at this mode.
    ///
    /// # Errors
    /// The market's missing-curve refusal naming `credit` if the market holds
    /// no survival curve for it.
    pub fn credit(&self, credit: &CreditCurveId) -> Result<ResolvedCredit<'a, R>, PricingError> {
        let missing = || self.market.missing_curve_ref(CurveIdRef::Credit(credit));
        let key = CurveIdRef::Credit(credit);
        let (at, term) = self
            .market
            .state
            .terms
            .position_ref(key)
            .ok_or_else(missing)?;
        let entry = match term.survival() {
            Some(entry) => entry,
            None if matches!(term, Term::DiscountRatio { .. }) => return Err(missing()),
            None => unreachable!("{key:?} is stored under another term arm"),
        };
        let params = self.term_slice(at, key).ok_or_else(missing)?;
        let recovery = match entry.recovery {
            Some(_) => Some(self.recovery_value(credit).ok_or_else(missing)?),
            None => None,
        };
        let id = match &self.market.state.terms.entries[at].0 {
            CurveId::Credit(id) => id,
            id => unreachable!("{key:?} is stored under {id:?}"),
        };
        Ok(ResolvedCredit::substituted(&entry.curve, params, recovery)?.under(id))
    }

    /// The inflation curve under `index`, lifted with this market at this mode.
    ///
    /// # Errors
    /// [`PricingError::MissingCurve`] naming the index if no curve is stored
    /// under it.
    pub fn inflation(&self, index: &str) -> Result<ResolvedInflation<'a, R>, PricingError> {
        let missing = || self.market.missing_curve_ref(CurveIdRef::Inflation(index));
        let key = CurveIdRef::Inflation(index);
        let (at, term) = self
            .market
            .state
            .terms
            .position_ref(key)
            .ok_or_else(missing)?;
        let curve = match term.inflation() {
            Some(curve) => curve,
            None if matches!(term, Term::DiscountRatio { .. }) => return Err(missing()),
            None => unreachable!("{key:?} is stored under another term arm"),
        };
        let params = self.term_slice(at, key).ok_or_else(missing)?;
        ResolvedInflation::substituted(curve, params)
    }

    /// The FX spots lifted with this market, viewed at this mode.
    ///
    /// The seam book-level aggregation converts through: conversion inside the
    /// lifted mode is what puts the converted amount's sensitivity on the FX
    /// spot's own risk axis.
    ///
    /// # Errors
    /// [`PricingError::MarketData`] if the FX store rejects the substituted
    /// length.
    pub fn fx_view(&self) -> Result<FxView<'a, R>, PricingError> {
        Ok(self
            .market
            .state
            .observations
            .fx
            .view_with(self.fx_slice())?)
    }

    /// One pair's vol surface lifted with this market, viewed at this mode.
    ///
    /// # Errors
    /// [`PricingError::MissingVolSurface`] if the market carries none for the
    /// pair; [`PricingError::MarketData`] if the surface rejects the
    /// substituted length.
    pub fn fx_vol_view(&self, pair: CurrencyPair) -> Result<FxVolView<'a, R>, PricingError> {
        let id = VolSurfaceIdRef::Fx(pair);
        let surface =
            self.market
                .vol(id, VolSurface::fx)
                .ok_or_else(|| PricingError::MissingVolSurface {
                    pair: pair.to_string(),
                })?;
        Ok(surface
            .view_with(self.slice_for(SourceRef::Vol(id)).unwrap_or(&[]))
            .map_err(crate::marketdata::MarketDataError::from)?)
    }

    /// One currency's swaption vol surface lifted with this market, viewed at
    /// this mode.
    ///
    /// # Errors
    /// [`PricingError::MissingSwaptionVols`] if the market carries none for
    /// the currency; [`PricingError::MarketData`] if the surface rejects the
    /// substituted length or carries a smile this read cannot name.
    pub fn swaption_vol_view(
        &self,
        currency: Currency,
    ) -> Result<crate::marketdata::rate_vol::RateSmileView<'a, R>, PricingError> {
        let id = VolSurfaceIdRef::Swaption(currency);
        let smile = self
            .market
            .smile_of(id)
            .ok_or(PricingError::MissingSwaptionVols { currency })?;
        self.smile_view(
            id,
            smile,
            crate::marketdata::rate_vol::StrikeAxis::SpreadToAtm,
            "a swaption surface",
        )
    }

    /// A rate smile viewed at this mode: a grid checked for the strike axis
    /// its registry's readers name, a SABR surface as it stands.
    fn smile_view(
        &self,
        id: VolSurfaceIdRef<'_>,
        smile: crate::marketdata::rate_vol::RateSmileRef<'a>,
        axis: crate::marketdata::rate_vol::StrikeAxis,
        what: &'static str,
    ) -> Result<crate::marketdata::rate_vol::RateSmileView<'a, R>, PricingError> {
        use crate::marketdata::rate_vol::{RateSmileRef, RateSmileView};
        let slice = self.slice_for(SourceRef::Vol(id)).unwrap_or(&[]);
        Ok(match smile {
            RateSmileRef::Grid(surface) => {
                on_axis(surface, axis, what)?;
                RateSmileView::Grid(
                    surface
                        .view_with(slice)
                        .map_err(crate::marketdata::MarketDataError::from)?,
                )
            }
            RateSmileRef::Sabr(surface) => RateSmileView::Sabr(
                surface
                    .view_with(slice)
                    .map_err(crate::marketdata::MarketDataError::from)?,
            ),
        })
    }

    /// The bond yield vol surface under `key` — a currency code or the
    /// security an option names — lifted with this market, viewed at this mode.
    ///
    /// # Errors
    /// [`PricingError::MissingBondYieldVols`] if the market carries none under
    /// the key; [`PricingError::MarketData`] if the surface rejects the
    /// substituted length or is smiled, which this strike-less read refuses.
    pub fn bond_yield_vol_view(&self, key: &str) -> Result<RateVolView<'a, R>, PricingError> {
        let id = VolSurfaceIdRef::BondYield(key);
        let surface = self.market.vol(id, VolSurface::rate).ok_or_else(|| {
            PricingError::MissingBondYieldVols {
                key: key.to_owned(),
            }
        })?;
        at_the_money(surface)?;
        Ok(surface
            .view_with(self.slice_for(SourceRef::Vol(id)).unwrap_or(&[]))
            .map_err(crate::marketdata::MarketDataError::from)?)
    }

    /// The currency's cap vol surface in this view's mode.
    ///
    /// # Errors
    /// [`PricingError::MissingCapVols`] if the market carries none for the
    /// currency; [`PricingError::MarketData`] if the surface rejects the
    /// substituted length.
    pub fn cap_vol_view(
        &self,
        currency: Currency,
    ) -> Result<crate::marketdata::rate_vol::RateSmileView<'a, R>, PricingError> {
        let id = VolSurfaceIdRef::Cap(currency);
        let smile = self
            .market
            .smile_of(id)
            .ok_or(PricingError::MissingCapVols { currency })?;
        self.smile_view(
            id,
            smile,
            crate::marketdata::rate_vol::StrikeAxis::Absolute,
            "a cap surface",
        )
    }

    /// The credit name's vol surface in this view's mode.
    ///
    /// # Errors
    /// [`PricingError::MissingCreditVols`] if the market carries none for the
    /// name; [`PricingError::MarketData`] if the surface rejects the
    /// substituted length.
    pub fn credit_vol_view(
        &self,
        credit: &CreditCurveId,
    ) -> Result<CreditVolView<'a, R>, PricingError> {
        let id = VolSurfaceIdRef::Credit(credit);
        let surface = self.market.vol(id, VolSurface::credit).ok_or_else(|| {
            PricingError::MissingCreditVols {
                credit: credit.clone(),
            }
        })?;
        let slice = self.slice_for(SourceRef::Vol(id)).unwrap_or(&[]);
        Ok(surface.view_with(slice).map_err(|_| {
            crate::marketdata::MarketDataError::ParameterCountMismatch {
                expected: surface.parameters().len(),
                given: slice.len(),
            }
        })?)
    }

    /// The price index's zero-coupon CPI option vol surface in this view's
    /// mode.
    ///
    /// # Errors
    /// [`PricingError::MissingCpiInflationVols`] if the market carries none for
    /// the index; [`PricingError::MarketData`] if the surface rejects the
    /// substituted length.
    pub fn cpi_vol_view(&self, index: &str) -> Result<InflationVolView<'a, R>, PricingError> {
        let id = VolSurfaceIdRef::CpiInflation(index);
        let surface = self.market.vol(id, VolSurface::cpi).ok_or_else(|| {
            PricingError::MissingCpiInflationVols {
                index: index.to_owned(),
            }
        })?;
        let slice = self.slice_for(SourceRef::Vol(id)).unwrap_or(&[]);
        Ok(surface
            .view_with(slice)
            .map_err(crate::marketdata::MarketDataError::from)?)
    }

    /// The listed future's option vol surface in this view's mode.
    ///
    /// # Errors
    /// [`PricingError::MissingFutureOptionVols`] if the market carries none
    /// for the contract; [`PricingError::MarketData`] if the surface rejects
    /// the substituted length.
    pub fn future_option_vol_view(
        &self,
        contract: &ListedFutureId,
    ) -> Result<FutureOptionVolView<'a, R>, PricingError> {
        let id = VolSurfaceIdRef::FutureOption(contract);
        let surface = self
            .market
            .vol(id, VolSurface::future_option)
            .ok_or_else(|| PricingError::MissingFutureOptionVols {
                contract: contract.clone(),
            })?;
        let slice = self.slice_for(SourceRef::Vol(id)).unwrap_or(&[]);
        Ok(surface
            .view_with(slice)
            .map_err(crate::marketdata::MarketDataError::from)?)
    }

    /// The equity's option vol surface in this view's mode.
    ///
    /// # Errors
    /// [`PricingError::MissingEquityVols`] if the market carries none for the
    /// equity; [`PricingError::MarketData`] if the surface rejects the
    /// substituted length.
    pub fn equity_vol_view(&self, name: &str) -> Result<FutureOptionVolView<'a, R>, PricingError> {
        let id = VolSurfaceIdRef::Equity(name);
        let surface = self
            .market
            .vol(id, VolSurface::future_option)
            .ok_or_else(|| PricingError::MissingEquityVols {
                name: name.to_owned(),
            })?;
        let slice = self.slice_for(SourceRef::Vol(id)).unwrap_or(&[]);
        Ok(surface
            .view_with(slice)
            .map_err(crate::marketdata::MarketDataError::from)?)
    }

    /// The listed future's quoted price in this view's mode.
    ///
    /// # Errors
    /// [`PricingError::MissingFuturePrice`] if the market quotes none for the
    /// contract.
    pub fn future_price(&self, contract: &ListedFutureId) -> Result<R, PricingError> {
        self.slice_for(SourceRef::Mark(MarkIdRef::FuturePrice(contract)))
            .and_then(|s| s.first().copied())
            .ok_or_else(|| PricingError::MissingFuturePrice {
                contract: contract.clone(),
            })
    }

    /// The equity's quoted spot in this view's mode.
    ///
    /// # Errors
    /// [`PricingError::MissingEquitySpot`] if the market quotes none.
    pub fn equity_spot(&self, equity: &str) -> Result<R, PricingError> {
        self.slice_for(SourceRef::Mark(MarkIdRef::EquitySpot(equity)))
            .and_then(|s| s.first().copied())
            .ok_or_else(|| PricingError::MissingEquitySpot {
                name: equity.to_owned(),
            })
    }

    /// The price index's YoY optionlet vol surface in this view's mode.
    ///
    /// # Errors
    /// [`PricingError::MissingYoyInflationVols`] if the market carries none for
    /// the index; [`PricingError::MarketData`] if the surface rejects the
    /// substituted length.
    pub fn yoy_vol_view(&self, index: &str) -> Result<InflationVolView<'a, R>, PricingError> {
        let id = VolSurfaceIdRef::YoyInflation(index);
        let surface = self.market.vol(id, VolSurface::yoy).ok_or_else(|| {
            PricingError::MissingYoyInflationVols {
                index: index.to_owned(),
            }
        })?;
        let slice = self.slice_for(SourceRef::Vol(id)).unwrap_or(&[]);
        Ok(surface
            .view_with(slice)
            .map_err(crate::marketdata::MarketDataError::from)?)
    }

    /// A currency's Hull-White parameters at this mode, from the canonical
    /// exogenous labels: the mean reversion, and the volatility either flat
    /// under `HW-{CCY}-SIGMA` or as a term under one dated label per piece,
    /// `HW-{CCY}-SIGMA-{date}`, each date its piece's interval end.
    ///
    /// Pieces ending on or before the valuation date have expired and are
    /// dropped; when every piece has, the last value remains as a flat tail.
    /// Each piece is its own exogenous input, so vega arrives per piece.
    ///
    /// # Errors
    /// [`PricingError::MissingExogenous`] naming the label that is not pinned —
    /// the flat sigma label when neither spelling is;
    /// [`PricingError::AmbiguousHullWhiteSigma`] when both spellings are;
    /// [`PricingError::MalformedDeclaration`] naming a mean reversion that is
    /// not finite and strictly positive, or a volatility that is not finite
    /// and non-negative.
    pub fn hull_white(
        &self,
        currency: Currency,
    ) -> Result<crate::market::context::HullWhiteParameters<R>, PricingError> {
        self.market
            .resolve_hull_white(currency, |label| self.pinned_input(label))
    }
}

impl MarketContext {
    // Passive quotes and lifted risk passes share validation and dated sigma rules.
    pub(super) fn resolve_hull_white<R: Scalar>(
        &self,
        currency: Currency,
        pin: impl Fn(&str) -> Option<R>,
    ) -> Result<crate::market::context::HullWhiteParameters<R>, PricingError> {
        use crate::market::context::{
            HullWhiteLabels, HullWhiteParameters, SigmaTerm, parse_hull_white_sigma_piece_label,
        };
        // The constructors' rules, held here too: `B = (1 − e^{−aτ})/a` is
        // 0/0 at a = 0, and a NaN exercise value is never taken, so a zero
        // pin would price a Bermudan at exactly zero.
        let refuse = |label: &str, value: f64, rule: &str| PricingError::MalformedDeclaration {
            product: "a Hull-White model",
            detail: format!("{label} = {value} must be {rule}"),
        };
        let labels = HullWhiteLabels::new(currency);
        let a_label = labels.mean_reversion();
        let s_label = labels.sigma();
        let mean_reversion = pin(a_label).ok_or_else(|| PricingError::MissingExogenous {
            label: a_label.to_owned(),
        })?;
        let a = mean_reversion.value();
        if !(a.is_finite() && a > 0.0) {
            return Err(refuse(a_label, a, "finite and strictly positive"));
        }
        let flat_ok = |sigma: R| {
            let v = sigma.value();
            if v.is_finite() && v >= 0.0 {
                Ok(sigma)
            } else {
                Err(refuse(s_label, v, "finite and non-negative"))
            }
        };
        let dated_labels = || {
            self.watched_label_iter().filter_map(move |label| {
                parse_hull_white_sigma_piece_label(currency, label).map(|end| (end, label))
            })
        };
        // A flat pin with no dated label — the common case — reads without
        // collecting anything.
        let flat = pin(s_label);
        let mut dated: Vec<(Date, &str)> = match (flat, dated_labels().next()) {
            (Some(sigma), None) => {
                return Ok(HullWhiteParameters {
                    mean_reversion,
                    sigma: SigmaTerm::Flat(flat_ok(sigma)?),
                });
            }
            _ => dated_labels().collect(),
        };
        dated.sort_unstable();
        let sigma = match (flat, dated.last()) {
            (Some(_), Some(_)) => {
                return Err(PricingError::AmbiguousHullWhiteSigma {
                    flat: s_label.to_owned(),
                    dated: dated[0].1.to_owned(),
                });
            }
            (Some(flat), None) => SigmaTerm::Flat(flat_ok(flat)?),
            (None, None) => {
                return Err(PricingError::MissingExogenous {
                    label: s_label.to_owned(),
                });
            }
            (None, Some(&(_, last))) => {
                let as_of = self.reference_date();
                let read = |label: &str| {
                    pin(label).ok_or_else(|| PricingError::MissingExogenous {
                        label: label.to_owned(),
                    })
                };
                let live: Vec<&(Date, &str)> =
                    dated.iter().filter(|(end, _)| *end > as_of).collect();
                if live.is_empty() {
                    let tail = read(last)?;
                    let v = tail.value();
                    if !(v.is_finite() && v >= 0.0) {
                        return Err(refuse(last, v, "finite and non-negative"));
                    }
                    SigmaTerm::Flat(tail)
                } else {
                    let mut ends = Vec::with_capacity(live.len());
                    let mut values = Vec::with_capacity(live.len());
                    for (end, label) in live {
                        ends.push(crate::curves::discount::year_fraction(as_of, *end)?);
                        values.push(read(label)?);
                    }
                    SigmaTerm::pieces(ends, values)?
                }
            }
        };
        Ok(HullWhiteParameters {
            mean_reversion,
            sigma,
        })
    }
}

impl<'a, R: Scalar> MarketView<'a, R> {
    /// A credit entity's crisis parameters at this mode, from the three
    /// canonical labels.
    ///
    /// # Errors
    /// [`PricingError::MissingExogenous`] naming a label that is not pinned;
    /// [`PricingError::MalformedDeclaration`] naming a label whose value is
    /// out of range — a negative rate or jump mean, a probability outside
    /// `[0, 1]`.
    pub fn credit_crisis(
        &self,
        reference: &crate::statics::credit_identity::CreditCurveId,
    ) -> Result<crate::market::context::CrisisParameters<R>, PricingError> {
        use crate::market::context::{
            credit_crisis_default_label, credit_crisis_jump_mean_label, credit_crisis_rate_label,
        };
        let read = |label: String, admissible: fn(f64) -> bool, rule: &str| {
            let value =
                self.pinned_input(&label)
                    .ok_or_else(|| PricingError::MissingExogenous {
                        label: label.clone(),
                    })?;
            if admissible(value.value()) {
                Ok(value)
            } else {
                Err(PricingError::MalformedDeclaration {
                    product: "a credit crisis",
                    detail: format!("{label} = {} must be {rule}", value.value()),
                })
            }
        };
        Ok(crate::market::context::CrisisParameters {
            rate: read(
                credit_crisis_rate_label(reference),
                |k| k >= 0.0,
                "non-negative",
            )?,
            jump_mean: read(
                credit_crisis_jump_mean_label(reference),
                |m| m >= 0.0,
                "non-negative",
            )?,
            default_probability: read(
                credit_crisis_default_label(reference),
                |p| (0.0..=1.0).contains(&p),
                "in [0, 1]",
            )?,
        })
    }

    /// A credit entity's Gaussian intensity at this mode, correlated with
    /// `currency`'s Hull-White factor, from the three canonical labels.
    ///
    /// # Errors
    /// [`PricingError::MissingExogenous`] naming a label that is not pinned;
    /// [`PricingError::MalformedDeclaration`] naming a label whose value is
    /// out of range — a mean reversion that is not positive, a negative
    /// volatility, a correlation outside `[−1, 1]`.
    pub fn credit_intensity(
        &self,
        reference: &crate::statics::credit_identity::CreditCurveId,
        currency: Currency,
    ) -> Result<crate::market::context::GaussianIntensity<R>, PricingError> {
        use crate::market::context::{
            credit_intensity_mean_reversion_label, credit_intensity_vol_label,
            credit_rate_correlation_label,
        };
        let read = |label: String, admissible: fn(f64) -> bool, rule: &str| {
            let value =
                self.pinned_input(&label)
                    .ok_or_else(|| PricingError::MissingExogenous {
                        label: label.clone(),
                    })?;
            if admissible(value.value()) {
                Ok(value)
            } else {
                Err(PricingError::MalformedDeclaration {
                    product: "a credit intensity",
                    detail: format!("{label} = {} must be {rule}", value.value()),
                })
            }
        };
        Ok(crate::market::context::GaussianIntensity {
            mean_reversion: read(
                credit_intensity_mean_reversion_label(reference),
                |b| b > 0.0,
                "positive",
            )?,
            vol: read(
                credit_intensity_vol_label(reference),
                |v| v >= 0.0,
                "non-negative",
            )?,
            correlation: read(
                credit_rate_correlation_label(currency, reference),
                |r| (-1.0..=1.0).contains(&r),
                "in [-1, 1]",
            )?,
        })
    }

    /// The correlations a cross-currency simulation of `pair` reads, the note
    /// currency `domestic`, the bond currency `foreign` and the issuer
    /// `credit` named, each in `[−1, 1]`, and jointly a correlation matrix
    /// of the four factors (FX, both rates, the intensity) with the
    /// intensity's own correlation to the note currency's rate.
    ///
    /// # Errors
    /// [`PricingError::MissingExogenous`] naming a label that is not pinned;
    /// [`PricingError::MalformedDeclaration`] for a correlation outside
    /// `[−1, 1]` or a set that is not a correlation matrix.
    pub fn cross_currency_dynamics(
        &self,
        pair: crate::marketdata::fx::CurrencyPair,
        domestic: Currency,
        foreign: Currency,
        credit: &crate::statics::credit_identity::CreditCurveId,
    ) -> Result<crate::market::context::CrossCurrencyDynamics<R>, PricingError> {
        use crate::market::context::{
            credit_rate_correlation_label, fx_credit_correlation_label, fx_rate_correlation_label,
            rate_rate_correlation_label,
        };
        let read = |label: String| {
            let value =
                self.pinned_input(&label)
                    .ok_or_else(|| PricingError::MissingExogenous {
                        label: label.clone(),
                    })?;
            if (-1.0..=1.0).contains(&value.value()) {
                Ok(value)
            } else {
                Err(PricingError::MalformedDeclaration {
                    product: "a cross-currency simulation",
                    detail: format!("{label} = {} must be in [-1, 1]", value.value()),
                })
            }
        };
        let dynamics = crate::market::context::CrossCurrencyDynamics {
            fx_domestic_rate: read(fx_rate_correlation_label(pair, domestic))?,
            fx_foreign_rate: read(fx_rate_correlation_label(pair, foreign))?,
            fx_credit: read(fx_credit_correlation_label(pair, credit))?,
            domestic_foreign_rate: read(rate_rate_correlation_label(domestic, foreign))?,
            foreign_rate_credit: read(credit_rate_correlation_label(foreign, credit))?,
        };
        let credit_domestic = read(credit_rate_correlation_label(domestic, credit))?.value();
        let d = dynamics.passive();
        // Order: FX, domestic rate, foreign rate, intensity.
        let matrix = [
            [1.0, d.fx_domestic_rate, d.fx_foreign_rate, d.fx_credit],
            [
                d.fx_domestic_rate,
                1.0,
                d.domestic_foreign_rate,
                credit_domestic,
            ],
            [
                d.fx_foreign_rate,
                d.domestic_foreign_rate,
                1.0,
                d.foreign_rate_credit,
            ],
            [d.fx_credit, credit_domestic, d.foreign_rate_credit, 1.0],
        ];
        if !positive_semidefinite(&matrix) {
            return Err(PricingError::MalformedDeclaration {
                product: "a cross-currency simulation",
                detail: "its correlations are not a correlation matrix".to_owned(),
            });
        }
        Ok(dynamics)
    }

    /// The market data `factors` declares, resolved into a pricing view.
    ///
    /// A product declares identifiers; this turns them into data at one mode.
    /// Every component is a re-slice of the one lifted vector, so resolving a
    /// hundred trades against the same market allocates no parameters at all.
    ///
    /// # Errors
    /// [`PricingError::MissingCurve`] naming the first key the market cannot
    /// answer, or [`PricingError::MarketData`] if the fixing or FX store rejects
    /// the substituted length.
    pub fn resolve(&self, factors: &RiskFactors<'a>) -> Result<PricingView<'a, R>, PricingError> {
        self.resolve_declared(factors).map_err(|mut e| {
            // A curve missed while resolving a declaration: name what the
            // declaration needs, so the refusal says how to fix the market.
            if let PricingError::MissingCurve { detail, .. } = &mut e {
                detail.needs = declared_needs(factors);
            }
            e
        })
    }

    /// [`resolve`](Self::resolve)'s walk, before a missing curve is told what
    /// the declaration needs.
    #[allow(
        clippy::too_many_lines,
        reason = "the one walk that turns declared identifiers into data, so a \
                  product cannot declare something the view then fails to carry"
    )]
    fn resolve_declared(
        &self,
        factors: &RiskFactors<'a>,
    ) -> Result<PricingView<'a, R>, PricingError> {
        self.resolutions.set(self.resolutions.get() + 1);
        let mut disc = self.curve_ref(CurveIdRef::Discount(factors.discount))?;
        // A declared security spread composes onto the discounting: declaring
        // one and being priced without it would be a silent mispricing.
        if let Some(key) = factors.security_spread {
            let spread = self.curve_ref(CurveIdRef::SecuritySpread(key))?;
            disc = disc.with_spread(spread);
        }
        let fwd = match factors.projection {
            Some(index) => Some(self.curve_ref(CurveIdRef::Projection(index))?),
            None => None,
        };
        let credit = match factors.credit_entity {
            Some(credit) => Some(self.credit(credit)?),
            None => None,
        };
        let fixings = self
            .market
            .state
            .observations
            .fixings
            .view_with(self.fixings_slice())?;
        let fx = self
            .market
            .state
            .observations
            .fx
            .view_with(self.fx_slice())?;
        let hull_white = match factors.hull_white {
            Some(ccy) => Some(self.hull_white(ccy)?),
            None => None,
        };
        let credit_crisis = if factors.credit_dynamics
            == crate::market::context::CreditDynamics::IntensityWithCrises
        {
            match factors.credit_entity {
                Some(credit) => Some(self.credit_crisis(credit)?),
                None => {
                    return Err(PricingError::MalformedDeclaration {
                        product: "a credit-crisis declaration",
                        detail: "a credit crisis needs a credit entity".to_owned(),
                    });
                }
            }
        } else {
            None
        };
        let credit_intensity = match factors.credit_dynamics {
            crate::market::context::CreditDynamics::None => None,
            _ => match (factors.credit_entity, factors.hull_white) {
                (Some(credit), Some(ccy)) => Some(self.credit_intensity(credit, ccy)?),
                _ => {
                    return Err(PricingError::MalformedDeclaration {
                        product: "a credit-intensity declaration",
                        detail:
                            "a credit intensity needs a credit entity and a Hull-White currency"
                                .to_owned(),
                    });
                }
            },
        };
        let (hull_white_foreign, cross_currency) = match factors.cross_currency {
            None => (None, None),
            Some((pair, foreign)) => match (factors.hull_white, factors.credit_entity) {
                (Some(domestic), Some(credit)) => (
                    Some(self.hull_white(foreign)?),
                    Some(self.cross_currency_dynamics(pair, domestic, foreign, credit)?),
                ),
                _ => {
                    return Err(PricingError::MalformedDeclaration {
                        product: "a cross-currency declaration",
                        detail: "a cross-currency simulation needs a credit entity and the note \
                                 currency's Hull-White factor"
                            .to_owned(),
                    });
                }
            },
        };
        // The other currency of an FX pair, resolved exactly as the first key
        // is — same lookup, same missing-curve error naming the key.
        let foreign = match factors.foreign_discount {
            Some(spec) => Some(self.curve_ref(CurveIdRef::Discount(spec))?),
            None => None,
        };
        let fx_vol = match factors.fx_vol {
            Some(pair) => Some(self.fx_vol_view(pair)?),
            None => None,
        };
        let swaption_vol = match factors.swaption_vol {
            Some(currency) => Some(self.swaption_vol_view(currency)?),
            None => None,
        };
        let bond_yield_vol = match factors.bond_yield_vol {
            Some(key) => Some(self.bond_yield_vol_view(key)?),
            None => None,
        };
        let cap_vol = match factors.cap_vol {
            Some(currency) => Some(self.cap_vol_view(currency)?),
            None => None,
        };
        let credit_vol = match factors.credit_vol {
            Some(credit) => Some(self.credit_vol_view(credit)?),
            None => None,
        };
        let yoy_vol = match factors.yoy_vol {
            Some(index) => Some(self.yoy_vol_view(index)?),
            None => None,
        };
        let cpi_vol = match factors.cpi_vol {
            Some(index) => Some(self.cpi_vol_view(index)?),
            None => None,
        };
        let future_price = match factors.future_price {
            Some(contract) => Some(self.future_price(contract)?),
            None => None,
        };
        let equity_spots = factors
            .equity_spots
            .unwrap_or_default()
            .iter()
            .map(|name| self.equity_spot(name))
            .collect::<Result<Vec<_>, _>>()?;
        let equity_vol = match factors.equity_vol {
            Some(name) => Some(self.equity_vol_view(name)?),
            None => None,
        };
        let future_option_vol = match factors.future_option_vol {
            Some(contract) => Some(self.future_option_vol_view(contract)?),
            None => None,
        };
        // The repo curve, by the same lookup as every other curve key.
        let repo = match factors.repo {
            Some(key) => Some(self.curve_ref(CurveIdRef::Repo(key))?),
            None => None,
        };
        let second_fwd = match factors.second_projection {
            Some(index) => Some(self.curve_ref(CurveIdRef::Projection(index))?),
            None => None,
        };
        let inflation = match factors.inflation {
            Some(index) => Some(self.inflation(index)?),
            None => None,
        };
        // Base correlation is keyed by the index the declared credit names;
        // a single name has no capital structure to read one on.
        let base_correlation = if factors.needs_base_correlation {
            let index = factors.credit_entity.and_then(CreditCurveId::index).ok_or(
                PricingError::UnsupportedForProduct {
                    entry_point: "resolve with base correlation on no index",
                    product: "<declaration>",
                },
            )?;
            let id = MarkIdRef::BaseCorrelation(index);
            let curve = self
                .market
                .mark(id, Mark::base_correlation)
                .ok_or_else(|| PricingError::MissingBaseCorrelation {
                    index: index.clone(),
                })?;
            let params = self.slice_for(SourceRef::Mark(id)).unwrap_or(&[]);
            Some(curve.view_with(params).map_err(|_| {
                crate::marketdata::MarketDataError::ParameterCountMismatch {
                    expected: curve.parameters().len(),
                    given: params.len(),
                }
            })?)
        } else {
            None
        };
        // A basket correlation is keyed by the caller; its one lifted
        // parameter is read in the mode, so the copula's adjoint reaches it.
        let basket_correlation = match factors.basket_correlation {
            Some(key) => Some(
                self.slice_for(SourceRef::Mark(MarkIdRef::BasketCorrelation(key)))
                    .and_then(|s| s.first().copied())
                    .ok_or_else(|| PricingError::MissingBasketCorrelation {
                        basket: key.to_owned(),
                    })?,
            ),
            None => None,
        };
        let cms_spread_correlation = match factors.cms_spread_correlation {
            Some((first, second)) => {
                let missing = || PricingError::MissingCmsSpreadCorrelation {
                    first: first.to_owned(),
                    second: second.to_owned(),
                };
                let id = MarkIdRef::CmsSpreadCorrelation(first, second);
                let curve = self
                    .market
                    .mark(id, Mark::cms_spread_correlation)
                    .ok_or_else(missing)?;
                let params = self.slice_for(SourceRef::Mark(id)).ok_or_else(missing)?;
                Some(curve.view_with(params).map_err(|_| {
                    crate::marketdata::MarketDataError::ParameterCountMismatch {
                        expected: curve.parameters().len(),
                        given: params.len(),
                    }
                })?)
            }
            None => None,
        };
        let (recovery_floor, copula_dof) = self.tranche_marks(factors)?;
        let mut basket = Vec::new();
        if let Some(entities) = factors.credit_basket {
            for entity in entities {
                basket.push(self.credit(entity)?);
            }
        }
        // The repo basket resolves *optionally*, unlike the credit basket. A
        // credit entity the market lacks is a missing input and fails loud; a
        // repo curve the market lacks is the documented fall back to the
        // discount curve, which the deliverable-basket analytics already apply
        // and record per row. Anything other than a missing curve — a curve
        // that will not answer — still fails.
        let mut repo_basket = Vec::new();
        if let Some(keys) = factors.repo_basket {
            for key in keys {
                match self.curve_ref(CurveIdRef::Repo(key)) {
                    Ok(curve) => repo_basket.push(Some(curve)),
                    Err(PricingError::MissingCurve { .. }) => repo_basket.push(None),
                    Err(e) => return Err(e),
                }
            }
        }
        let mut projection_basket = Vec::new();
        if let Some(indices) = factors.projection_basket {
            for index in indices {
                projection_basket.push(self.curve_ref(CurveIdRef::Projection(index))?);
            }
        }
        // Further discount keys resolve exactly as the first two do: same
        // lookup, same missing-curve error naming the key.
        let mut foreign_basket = Vec::new();
        if let Some(specs) = factors.foreign_discount_basket {
            for spec in specs {
                foreign_basket.push(self.curve_ref(CurveIdRef::Discount(spec))?);
            }
        }
        Ok(PricingView {
            // The view carries the key it was resolved for: a book's table is
            // keyed by exactly this, and holding it beside the view rather than
            // inside it would make two things that must agree into two kept in
            // step by hand. Every field is a borrow or a `Copy` scalar, so the
            // clone is a memcpy and resolution allocates nothing.
            factors: factors.clone(),
            as_of: self.market.reference_date(),
            disc,
            fwd,
            credit,
            fixings,
            fx,
            hull_white,
            credit_intensity,
            credit_crisis,
            hull_white_foreign,
            cross_currency,
            foreign,
            foreign_basket,
            fx_vol,
            swaption_vol,
            bond_yield_vol,
            cap_vol,
            credit_vol,
            yoy_vol,
            cpi_vol,
            future_price,
            equity_spots,
            future_option_vol,
            equity_vol,
            repo,
            second_fwd,
            inflation,
            base_correlation,
            basket,
            repo_basket,
            basket_correlation,
            cms_spread_correlation,
            recovery_floor,
            copula_dof,
            projection_basket,
        })
    }

    /// A tranche's market recovery floor and double-t degrees of freedom, as
    /// declared: each read in the mode off its index's lifted parameters, a
    /// declared one the market lacks refused by name.
    #[allow(clippy::type_complexity)]
    fn tranche_marks(
        &self,
        factors: &RiskFactors<'_>,
    ) -> Result<(Option<R>, Option<(R, R)>), PricingError> {
        let recovery_floor = match factors.recovery_floor {
            Some(index) => Some(
                self.slice_for(SourceRef::Mark(MarkIdRef::RecoveryFloor(index)))
                    .and_then(|s| s.first().copied())
                    .ok_or_else(|| PricingError::MissingRecoveryFloor {
                        index: index.to_owned(),
                    })?,
            ),
            None => None,
        };
        let copula_dof = match factors.copula_dof {
            Some(index) => Some(
                self.slice_for(SourceRef::Mark(MarkIdRef::CopulaDof(index)))
                    .and_then(|s| match s {
                        [factor, idiosyncratic] => Some((*factor, *idiosyncratic)),
                        _ => None,
                    })
                    .ok_or_else(|| PricingError::MissingCopulaDof {
                        index: index.to_owned(),
                    })?,
            ),
            None => None,
        };
        Ok((recovery_floor, copula_dof))
    }

    /// A watched scalar at this mode.
    #[must_use]
    pub fn pinned_input(&self, label: &str) -> Option<R> {
        self.slice_for(SourceRef::Mark(MarkIdRef::Exogenous(label)))
            .and_then(|s| s.first().copied())
    }

    /// The present value of `product` against this market at this mode.
    ///
    /// # Errors
    /// [`PricingError`] from the resolution or from the pricer.
    pub fn npv<P>(&self, product: &P) -> Result<R, PricingError>
    where
        P: Priceable<R> + PricingRiskFactors + ?Sized,
    {
        let factors = product.risk_factors()?;
        // Read in place: the view is some two kilobytes, and moving it out
        // of its `Result` into a local of its own is a copy per valuation.
        match self.resolve(&factors) {
            Ok(ref view) => product.npv(view),
            Err(e) => Err(e),
        }
    }

    /// Every lifted market input, in lift order — the axes this view could
    /// report on.
    ///
    /// The order matches [`LiftedMarket::parameters`] element for element, so a
    /// caller bumping parameter `i` knows which input it moved.
    ///
    /// Walks `MarketContext::inputs` — the same enumeration that laid the vector
    /// out — rather than looking each span's input back up by key, which is
    /// what makes the match element for element rather than by convention. A
    /// lift accepted by [`MarketContext::view`] shares this market's layout or equals
    /// it by value, so the walk describes the lift too.
    #[must_use]
    pub fn input_ids(&self) -> Vec<MarketInputId> {
        // One id per parameter, so the list is sized once.
        let mut ids = Vec::with_capacity(self.lifted.parameters().len());
        self.for_each_input_id(|id| ids.push(id));
        ids
    }

    /// Each of [`input_ids`](Self::input_ids), in lift order, handed to `f`
    /// as it is made — so a caller building something per input writes each
    /// id once, where it is kept, rather than collecting them first. A
    /// store's prints are named straight off its keys.
    pub(crate) fn for_each_input_id(&self, mut f: impl FnMut(MarketInputId)) {
        for input in self.market.inputs() {
            if let Input::Fixings(fixings) = input {
                for (index, date) in fixings.shared_key_iter() {
                    f(MarketInputId::Fixing {
                        index: Arc::clone(index),
                        date,
                    });
                }
            } else {
                for id in input.labels() {
                    f(id);
                }
            }
        }
    }

    /// The first position, in lift order, at which this view's inputs are not
    /// `ids`: where the two name different inputs, or where the shorter ends.
    /// `None` when they are the same walk.
    ///
    /// What comparing against [`input_ids`](Self::input_ids) answers, without
    /// building the list: a market's prints are compared where they are kept,
    /// so a store of thousands allocates nothing to be checked.
    pub(crate) fn first_input_mismatch<'i>(
        &self,
        ids: impl IntoIterator<Item = &'i MarketInputId>,
    ) -> Option<usize> {
        let mut given = ids.into_iter();
        let mut at = 0;
        for input in self.market.inputs() {
            if let Input::Fixings(fixings) = input {
                for (index, date) in fixings.shared_key_iter() {
                    match given.next() {
                        Some(MarketInputId::Fixing { index: i, date: d })
                            if *d == date && same_name(i, index) => {}
                        _ => return Some(at),
                    }
                    at += 1;
                }
            } else {
                for label in input.labels() {
                    match given.next() {
                        Some(id) if *id == label => {}
                        _ => return Some(at),
                    }
                    at += 1;
                }
            }
        }
        given.next().map(|_| at)
    }

    /// This view's inputs walked against `ids`, another market's
    /// [`input_ids`](Self::input_ids), allowing this side prints `ids` lacks
    /// when `new_prints` is set. Returns those prints as (position in this
    /// view's lift order, index, date), or `None` when the walks differ any
    /// other way — a print `ids` holds and this view does not included.
    ///
    /// When it answers, the answer is what removing every print `ids` does not
    /// hold from [`input_ids`](Self::input_ids) and comparing the rest with
    /// `ids` would give, without building this side's list: both stores are
    /// sorted by key, so a print missing from `ids` is one that sorts before
    /// the next print `ids` has, and the prints are compared where they are
    /// kept.
    pub(crate) fn prints_beyond<T>(
        &self,
        ids: &[T],
        id_of: impl Fn(&T) -> &MarketInputId,
        new_prints: bool,
    ) -> Option<Vec<(usize, String, Date)>> {
        let mut new = Vec::new();
        let mut j = 0;
        let mut at = 0;
        for input in self.market.inputs() {
            if let Input::Fixings(fixings) = input {
                for (index, date) in fixings.shared_key_iter() {
                    match ids.get(j).map(&id_of) {
                        Some(MarketInputId::Fixing { index: i, date: d })
                            if *d == date && same_name(i, index) =>
                        {
                            j += 1;
                        }
                        Some(MarketInputId::Fixing { index: i, date: d })
                            if new_prints && (&**index, date) < (&**i, *d) =>
                        {
                            new.push((at, index.to_string(), date));
                        }
                        Some(MarketInputId::Fixing { .. }) => return None,
                        _ if new_prints => new.push((at, index.to_string(), date)),
                        _ => return None,
                    }
                    at += 1;
                }
            } else {
                for label in input.labels() {
                    if ids.get(j).map(&id_of) != Some(&label) {
                        return None;
                    }
                    j += 1;
                    at += 1;
                }
            }
        }
        (j == ids.len()).then_some(new)
    }

    /// The first stored input that cannot report correct sensitivities, if any.
    ///
    /// Asked of every lifted curve rather than only the ones a valuation
    /// touched: a ladder that silently omitted the refusing curve would be a
    /// ladder with a hole in it, and the point of the refusal is that the hole
    /// is visible.
    pub(super) fn refusal(&self) -> Option<RiskError> {
        self.market
            .inputs()
            .find_map(|input| input.adjoint_refusal())
            .map(|(curve, reason)| RiskError::NonDifferentiable { curve, reason })
    }
}

/// Whether two index names are the same: by identity first, as a market
/// and the markets copied from it share their names, then by text.
fn same_name(a: &Arc<str>, b: &Arc<str>) -> bool {
    Arc::ptr_eq(a, b) || **a == **b
}

impl MarketView<'_, Adjoint<f64>> {
    /// **The read-back.** The adjoint of every lifted market input, after a
    /// reverse sweep.
    ///
    /// Sparse by construction: an input the valuation did not touch has a zero
    /// adjoint and produces no row. That is the difference between "this trade
    /// has no exposure here" and "this ladder forgot an axis" — the second one
    /// shows up as a missing axis rather than as a plausible-looking zero.
    ///
    /// # Errors
    /// [`RiskError::NonDifferentiable`] if any lifted curve refuses, and
    /// [`RiskError::Unlifted`] if a parameter reached the read-back without a
    /// tape slot, which would otherwise read as a silent zero.
    pub fn collect_adjoints(&self, tape: &Tape<f64>) -> Result<RiskVector, RiskError> {
        self.readable()?;
        let values = &self.lifted.values;
        Ok(self.market.risk_vector(|at| values[at].adjoint(tape)))
    }

    /// The adjoint of every lifted parameter after a reverse sweep, dense and
    /// in the lift's order: what one block of a risk pass split into blocks
    /// hands back, to be added to the other blocks' and labelled once by
    /// [`MarketContext::risk_vector`].
    ///
    /// # Errors
    /// As [`collect_adjoints`](Self::collect_adjoints).
    pub(crate) fn dense_adjoints(&self, tape: &Tape<f64>) -> Result<Vec<f64>, RiskError> {
        self.readable()?;
        Ok(self.lifted.values.iter().map(|p| p.adjoint(tape)).collect())
    }

    /// The tape slot of every lifted parameter, in the lift's order: where
    /// a sweep into a buffer of the caller's leaves each parameter's
    /// adjoint, for a pass that sweeps one recording once per trade.
    ///
    /// # Errors
    /// As [`collect_adjoints`](Self::collect_adjoints).
    pub(crate) fn adjoint_slots(&self) -> Result<Vec<usize>, RiskError> {
        self.readable()?;
        Ok(self
            .lifted
            .values
            .iter()
            .map(|p| usize::try_from(p.slot()).expect("a slot"))
            .collect())
    }

    /// Whether the read-back may be taken: no lifted curve refuses, and every
    /// parameter reached it with a tape slot.
    fn readable(&self) -> Result<(), RiskError> {
        if let Some(refusal) = self.refusal() {
            return Err(refusal);
        }
        for (span, input) in self.lifted.spans.iter().zip(self.market.inputs()) {
            let values = &self.lifted.values[span.range()];
            if let Some(at) = values.iter().position(|p| !p.is_recorded()) {
                let mut labels = input.labels();
                return Err(RiskError::Unlifted {
                    input: labels.swap_remove(at),
                });
            }
        }
        Ok(())
    }
}

/// Whether a symmetric matrix is positive semi-definite, by an `LDLᵀ` walk
/// that allows a zero pivot only on a zero remainder.
fn positive_semidefinite<const N: usize>(m: &[[f64; N]; N]) -> bool {
    let mut l = [[0.0; N]; N];
    let mut d = [0.0; N];
    for j in 0..N {
        d[j] = m[j][j] - (0..j).map(|k| l[j][k] * l[j][k] * d[k]).sum::<f64>();
        if d[j] < -1e-12 {
            return false;
        }
        for i in j + 1..N {
            let v = m[i][j] - (0..j).map(|k| l[i][k] * l[j][k] * d[k]).sum::<f64>();
            if d[j] > 1e-12 {
                l[i][j] = v / d[j];
            } else if v.abs() > 1e-9 {
                return false;
            }
        }
    }
    true
}
