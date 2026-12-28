//! Market construction, reference data and lookups.

use super::PinnedCurve;
use super::identifiers::{CurveIdRef, MarkIdRef, Span, VolSurfaceIdRef};
use super::snapshots::Snapshot;
use super::state::{BuildRecord, Mark, MarketState, Term, VolSurface};
use crate::calibration::CurveProvenance;
use crate::core::vocabulary::{eq_normalized, impl_vocabulary};
use crate::curves::family::Curve;
use crate::curves::inflation::Inflation;
use crate::curves::survival::Survival;
use crate::market::context::{CollateralSpec, PricingError, RiskFactors};
use crate::market::frame::{Column, Records};
use crate::market::risk::{CurveId, MarkId, VolSurfaceId};
use crate::marketdata::base_correlation::BaseCorrelation;
use crate::marketdata::credit_vol::CreditVolSurface;
use crate::marketdata::fixings::FixingHistory;
use crate::marketdata::future_option_vol::FutureOptionVolSurface;
use crate::marketdata::fx::CurrencyPair;
use crate::marketdata::fx_vol::FxVolSurface;
use crate::marketdata::inflation_vol::{CpiVolSurface, YoyVolSurface};
use crate::marketdata::rate_vol::RateVolSurface;
use crate::statics::credit_identity::{CreditCurveId, CreditIndexId};
use crate::statics::listed_future::ListedFutureId;
use crate::statics::money::Currency;
use crate::statics::recipes::{CurveRecipe, CurveRecipes, Projection};
use jiff::civil::Date;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, OnceLock};

/// A curve was bound to a market that is as of another date.
///
/// A market's inputs are all quoted as of some date. Two that disagree describe
/// no single market, and unchecked such a market would build, lift and
/// price without complaint.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReferenceDateMismatch {
    /// The key the disagreeing curve was bound under.
    pub key: String,
    /// The date the market is as of, or `None` for a market with no date,
    /// which takes no dated curve at all.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub market: Option<Date>,
    /// The date the curve is as of.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub curve: Date,
}

impl fmt::Display for ReferenceDateMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.market {
            Some(market) => write!(
                f,
                "the curve bound under {} is as of {}, but this market is as of {}",
                self.key, self.curve, market
            ),
            None => write!(
                f,
                "the curve bound under {} is as of {}, but this market has no date: \
                 move it to one with on(date) before binding a dated input",
                self.key, self.curve
            ),
        }
    }
}

impl std::error::Error for ReferenceDateMismatch {}

/// A triangulated discount declared through its key's collateral currency,
/// which collapses the triangle onto the key itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DegenerateHub {
    /// The key the declaration was for.
    pub key: CollateralSpec,
    /// The hub as declared.
    pub via: Currency,
}

impl fmt::Display for DegenerateHub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "with_discount_via for {} via {}: the hub must not be the collateral \
             currency, which reads the key through itself",
            self.key,
            self.via.code()
        )
    }
}

impl std::error::Error for DegenerateHub {}

/// The stored market: passive, immutable, shareable.
///
/// Three things by type, not by comment: the **state** a lift reads and
/// equality compares, the **build record** of how the market was or would
/// be built, and two caches derived from the state. Curves are held behind
/// `Arc`, so pinning one curve under two roles shares one allocation while
/// keeping two risk axes — a discount move and a projection move are
/// different facts even when one curve answers both, and a ladder that
/// merged them could not tell them apart.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MarketContext {
    /// The date this is a market **as of**.
    ///
    /// Declared at construction rather than derived from whichever curve
    /// happened to be bound first: bind order would otherwise decide which
    /// input a mismatch is blamed on, and an empty market would have no date to
    /// state. Every curve bound is checked against it.
    ///
    /// Part of equality, where the build record is not. It is not a record of
    /// how the market was built — it is state a valuation reads, and two
    /// markets as of different dates are different markets.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub(super) as_of: Option<Date>,
    /// What a lift reads: the four families. Part of equality — all of it,
    /// by derivation, so a family or input added here is compared without a
    /// line being written.
    pub(super) state: MarketState,
    /// How the market was, or would be, built. Not part of equality: two
    /// markets holding identical state are the same market whether one was
    /// calibrated and the other pinned by hand, and whether or not one also
    /// carries the recipes that would rebuild it.
    pub(super) build: BuildRecord,
    /// The curves bound through an infallible binder as of another date than
    /// `as_of`, keyed by store and key. Recorded where they are bound and
    /// refused by [`view`](Self::view) — in every profile, where a debug
    /// assertion would leave a release build to value against them — and
    /// cleared when the key is bound again with a curve as of `as_of`.
    /// Derived from the dated stores against `as_of`, so not part of equality.
    #[cfg_attr(
        feature = "serde",
        serde(deserialize_with = "crate::persist::interned")
    )]
    pub(super) misdated: BTreeMap<(&'static str, String), ReferenceDateMismatch>,
    /// The span layout, computed once per stored state and shared with every
    /// lift. Every builder method clears it, so it can never describe a
    /// market other than this one. Not part of equality: it is derived.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(super) layout: OnceLock<Arc<[Span]>>,
    /// Every print the market has seen, with the date each version was known
    /// on: the market's one fixing history. The `observations` family of the
    /// current snapshot holds it as known on the current date — what a market
    /// as of that date had seen — and the lift reads only that. Part of
    /// equality, every version.
    pub(super) history: FixingHistory,
    /// The snapshots held at dates other than the current one: each the state,
    /// ladders and refits the market had at that date, set aside by
    /// [`on`](Self::on) and brought back when the market moves there again.
    /// Their states are part of equality. An empty snapshot is never set
    /// aside.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub(super) others: BTreeMap<Date, Snapshot>,
    /// The market data the current snapshot was fetched from, where it was.
    /// Not part of equality.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub(super) fetched: Option<Arc<crate::market::source::MarketData>>,
    /// The recipes a source returned for the current date, by key — `None`
    /// for a key asked of the source that it had no recipe for. How the
    /// date's curves were built, under the caller's own overlay and over the
    /// shipped base; not part of equality.
    pub(super) source_recipes: BTreeMap<CollateralSpec, Option<CurveRecipe>>,
    /// What the current snapshot asked of a source, and the state those
    /// fetches left: what [`refresh`](Self::refresh) asks again. A record of
    /// how the market was filled, so not part of equality, and not saved: a
    /// market read back has nothing to refresh until it fetches.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(super) asked: Option<Arc<super::refresh::Asked>>,
    /// What this market's last fetch asked for and got. A record of how the
    /// market was filled, so not part of equality, and not saved.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(super) report: crate::market::source::FetchReport,
}

/// The date and the state, and nothing else: the build record and the caches
/// are not what a lift reads. Written once here; the state's own equality is
/// derived, so a family or input added there is compared without a line.
impl PartialEq for MarketContext {
    fn eq(&self, other: &Self) -> bool {
        self.as_of == other.as_of
            && self.state == other.state
            && self.history == other.history
            && self.others == other.others
    }
}

impl MarketContext {
    /// An empty market as of `as_of`.
    ///
    /// There is no date-less constructor. A market's inputs are all quoted as
    /// of some date, and one that did not say which could hold two curves that
    /// disagree about what day it is, and price silently.
    #[must_use]
    pub fn new(as_of: Date) -> Self {
        let mut market = Self::undated();
        market.as_of = Some(as_of);
        market
    }

    /// An empty market with no date: reference data — recipes,
    /// counterparties, meeting schedules, the data source — and a fixing
    /// history, but no snapshot. A dated input is refused until the market is
    /// moved to a date with [`on`](Self::on), and it does not value.
    ///
    /// The process default data source, if one is set, is copied in here; a
    /// later [`set_data_source`](crate::market::source::set_data_source) does
    /// not reach a market built before it.
    #[must_use]
    pub fn undated() -> Self {
        MarketContext {
            as_of: None,
            state: MarketState::default(),
            build: BuildRecord {
                source: crate::market::source::SourceSetting::from_default(),
                ..BuildRecord::default()
            },
            misdated: BTreeMap::new(),
            layout: OnceLock::new(),
            history: FixingHistory::new(),
            others: BTreeMap::new(),
            fetched: None,
            source_recipes: BTreeMap::new(),
            asked: None,
            report: crate::market::source::FetchReport::default(),
        }
    }

    /// The date this market is as of, or `None` for an undated market.
    #[must_use]
    pub fn as_of(&self) -> Option<Date> {
        self.as_of
    }
}

impl MarketContext {
    /// The market data the current snapshot was fetched from, where it was.
    #[must_use]
    pub fn fetched(&self) -> Option<&crate::market::source::MarketData> {
        self.fetched.as_deref()
    }

    /// Records `data` beside what the current snapshot was already fetched
    /// from: a top-up adds to the record rather than replacing it.
    pub(crate) fn with_fetched_merged(mut self, data: &crate::market::source::MarketData) -> Self {
        let mut merged = self.fetched.as_deref().cloned().unwrap_or_default();
        merged.strips.extend(data.strips.iter().cloned());
        merged.fixings.extend(data.fixings.iter().cloned());
        merged.fx.extend(data.fx.iter().copied());
        merged
            .equity_spots
            .extend(data.equity_spots.iter().cloned());
        merged
            .future_prices
            .extend(data.future_prices.iter().cloned());
        merged.bond_quotes.extend(data.bond_quotes.iter().cloned());
        merged.credit.extend(data.credit.iter().cloned());
        merged.fx_vols.extend(data.fx_vols.iter().cloned());
        self.fetched = Some(Arc::new(merged));
        self
    }

    /// What this market's last fetch asked for and got, key by key:
    /// written by [`fetch`](Self::fetch), [`fetch_keys`](Self::fetch_keys)
    /// and [`with_securities_from`](Self::with_securities_from), and empty on
    /// a market no fetch built. A book keeps its own in
    /// [`Book::last_fetch`](crate::trading::Book::last_fetch).
    #[must_use]
    pub fn last_fetch(&self) -> &crate::market::source::FetchReport {
        &self.report
    }

    /// This market carrying `report` as its fetch report.
    #[must_use]
    pub(crate) fn with_fetch_report(mut self, report: crate::market::source::FetchReport) -> Self {
        self.report = report;
        self
    }

    // --- Bond quotes ---------------------------------------------------------------

    /// This market holding `value` as the quote of the security `id` — a
    /// canonical identifier or an alias — and the flat security spread that
    /// quote implies pinned under the security's canonical identifier, so a
    /// bond declaring that identifier as its spread key values to the quote.
    ///
    /// `measure` says what `value` is. A clean or a dirty price is per 100
    /// face, at the bond's settlement date from this market's date. A yield
    /// is a decimal on the security's own yield convention, converted to the
    /// dirty price it implies. Each is solved as
    /// [`z_spread`](crate::market::bond_readings::z_spread) solves it, over
    /// the discount curve of the bond's currency, which this market must
    /// hold. A spread is a decimal, pinned as it is and needing no curve.
    ///
    /// The quote and the spread are written together and only here, so they
    /// cannot disagree: pinning the currency's discount curve again at this
    /// date solves the spread again from the held quote.
    ///
    /// **The derived spread is flat, so it reports no security-spread risk**,
    /// as a flat spread pinned by hand reports none. A desk that wants spread
    /// risk pins a dated curve with
    /// [`with_security_spread`](Self::with_security_spread) instead.
    ///
    /// # Errors
    /// [`PricingError::MissingSecurity`] naming `id` where the market holds
    /// no security under it; [`PricingError::Undated`] on an undated market;
    /// [`PricingError::MissingCurve`] naming the currency's discount curve
    /// where the market does not hold it; [`PricingError::UnbracketedSolve`]
    /// where no spread reprices the quote. The receiver is consumed either
    /// way; nothing is bound on a refusal.
    pub fn with_bond_quote(
        mut self,
        id: &str,
        value: f64,
        measure: crate::statics::securities::BondMeasure,
    ) -> Result<Self, PricingError> {
        let stat = self.security(id)?;
        let spread = self.quoted_spread(&stat, value, measure)?;
        let curve = self.flat_spread(spread)?;
        let canonical = stat.instrument_id;
        self = self.with_security_spread(canonical.clone(), curve);
        self.state.bond_quotes.insert(canonical, (value, measure));
        Ok(self)
    }

    /// The quote held for the security `id` — a canonical identifier or an
    /// alias — as its value and what it measures.
    ///
    /// # Errors
    /// [`PricingError::MissingBondQuote`] naming `id` where the market holds
    /// no quote for it.
    pub fn bond_quote(
        &self,
        id: &str,
    ) -> Result<(f64, crate::statics::securities::BondMeasure), PricingError> {
        self.try_bond_quote(id)
            .ok_or_else(|| PricingError::MissingBondQuote { id: id.to_owned() })
    }

    /// The quote held for the security `id`, or `None` where the market
    /// holds none.
    #[must_use]
    pub fn try_bond_quote(
        &self,
        id: &str,
    ) -> Option<(f64, crate::statics::securities::BondMeasure)> {
        let canonical = self.build.securities.canonical(id)?;
        self.state.bond_quotes.get(canonical).copied()
    }

    /// The flat spread at which `stat`'s bond reprices to `value`, measured
    /// as `measure`, over its currency's discount curve on this market.
    fn quoted_spread(
        &self,
        stat: &crate::statics::securities::BondStatic,
        value: f64,
        measure: crate::statics::securities::BondMeasure,
    ) -> Result<f64, PricingError> {
        use crate::statics::securities::BondMeasure;
        let as_of = self.as_of.ok_or(PricingError::Undated)?;
        if measure == BondMeasure::Spread {
            return Ok(value);
        }
        let bond = crate::instruments::bonds::FixedRateBond::from_security(stat).map_err(|e| {
            PricingError::MalformedDeclaration {
                product: "bond quote",
                detail: e.to_string(),
            }
        })?;
        let collateral = CollateralSpec::Currency(bond.currency);
        let factors = RiskFactors::discounted_by(&collateral);
        let lifted = self.lift::<f64>();
        let view = self.view(&lifted)?;
        let resolved = view.resolve(&factors)?;
        Self::spread_over(&bond, stat, &resolved, as_of, value, measure)
    }

    /// The flat spread at which `bond`, built from `stat`, reprices to
    /// `value` measured as `measure` over the discount curve `resolved`
    /// holds: the solve of [`quoted_spread`](Self::quoted_spread), on a
    /// curve already resolved, so several bonds on one curve share the one
    /// resolution.
    fn spread_over(
        bond: &crate::instruments::bonds::FixedRateBond,
        stat: &crate::statics::securities::BondStatic,
        resolved: &crate::market::context::PricingView<'_, f64>,
        as_of: Date,
        value: f64,
        measure: crate::statics::securities::BondMeasure,
    ) -> Result<f64, PricingError> {
        use crate::statics::securities::{BondMeasure, PriceBasis};
        // A price is quoted per 100 of the face alive at settlement; the
        // bond prices per 100 of its original face.
        let original = |price: f64| bond.per_original_face(price, bond.settlement_date(as_of));
        let (price, basis) = match measure {
            BondMeasure::CleanPrice => (original(value), PriceBasis::Clean),
            BondMeasure::DirtyPrice => (original(value), PriceBasis::Dirty),
            BondMeasure::Yield => {
                let settlement = bond.settlement_date(as_of);
                // A yield quoted on the calculation type's own method (a
                // bill's simple yield) is priced back on it; every other
                // yield on the security's quoted basis, as the handle reads.
                let dirty = if bond.quote_method.is_some() {
                    let kernel = bond.kernel_for(
                        crate::statics::calc_methods::YieldQuoteConvention::Default,
                        None,
                    );
                    crate::instruments::bonds::quoted_clean_price(bond, value, settlement, kernel)
                        + bond.accrued(settlement)
                } else {
                    let basis = stat.quoted_yield_basis();
                    crate::instruments::bonds::dirty_price(bond, value, settlement, basis)
                };
                (dirty, PriceBasis::Dirty)
            }
            BondMeasure::Spread => return Ok(value),
        };
        crate::market::pricers::z_spread_with(bond, resolved, price, basis)
    }

    /// `spread` as a flat spread curve as of this market's date.
    fn flat_spread(&self, spread: f64) -> Result<Arc<Curve>, PricingError> {
        let as_of = self.as_of.ok_or(PricingError::Undated)?;
        Ok(Arc::new(Curve::FlatSpread(
            crate::curves::spread::FlatSpread::new(as_of, spread)?,
        )))
    }

    /// This market holding no bond quote, its spreads as they stand: pinning a
    /// discount curve over it solves none of them again. For a market no
    /// security spread is read from.
    pub(crate) fn without_requotes(mut self) -> Self {
        self.state.bond_quotes.clear();
        self
    }

    /// This market with the spread of every held price or yield quote whose
    /// bond discounts on `collateral` solved again. A quote that no longer
    /// solves keeps its place and loses its spread, so the bond refuses at
    /// pricing naming the key rather than valuing to a spread from another
    /// curve.
    pub(super) fn requoted_over(mut self, collateral: &CollateralSpec) -> Self {
        use crate::statics::securities::BondMeasure;
        if self.state.bond_quotes.is_empty() {
            return self;
        }
        // Every quote here discounts on the one curve, and pinning a
        // security's spread moves no discount curve: the market is lifted
        // and the curve resolved once, each spread solved over that, and
        // the spreads pinned after. A market the curve does not resolve on
        // solves no quote, as each quote's own resolution found.
        let solved: Vec<(String, Option<Arc<Curve>>)> = {
            let lifted = self.lift::<f64>();
            let factors = RiskFactors::discounted_by(collateral);
            let view = self.view(&lifted);
            let resolved = view.as_ref().ok().and_then(|v| v.resolve(&factors).ok());
            self.state
                .bond_quotes
                .iter()
                .filter(|(_, (_, measure))| *measure != BondMeasure::Spread)
                .filter_map(|(id, (value, measure))| {
                    let stat = self.build.securities.resolve(id)?;
                    let discounts_here = stat
                        .currency
                        .parse::<Currency>()
                        .is_ok_and(|currency| CollateralSpec::Currency(currency) == *collateral);
                    if !discounts_here {
                        return None;
                    }
                    let curve = self.as_of.zip(resolved.as_ref()).and_then(|(as_of, over)| {
                        let bond =
                            crate::instruments::bonds::FixedRateBond::from_security(&stat).ok()?;
                        let spread =
                            Self::spread_over(&bond, &stat, over, as_of, *value, *measure).ok()?;
                        self.flat_spread(spread).ok()
                    });
                    Some((id.clone(), curve))
                })
                .collect()
        };
        for (id, curve) in solved {
            if let Some(curve) = curve {
                self = self.with_security_spread(id, curve);
            } else {
                self.layout.take();
                self.state
                    .terms
                    .retain(|key, _| *key != CurveId::SecuritySpread(id.clone()));
            }
        }
        self
    }

    /// The data source this market fetches from, or `None` where it is
    /// offline or none was ever set.
    #[must_use]
    pub fn data_source(&self) -> Option<&crate::market::source::DataSource> {
        self.build.source.source()
    }

    /// This market fetching from `source`, or — with `None` — offline: it
    /// never fetches, even where a process default is set.
    #[must_use]
    pub fn with_data_source(mut self, source: Option<crate::market::source::DataSource>) -> Self {
        self.build.source = match source {
            Some(source) => crate::market::source::SourceSetting::Source(source),
            None => crate::market::source::SourceSetting::Offline,
        };
        self
    }

    /// The date this is a market as of.
    ///
    /// Spelled as every curve spells it, because it is the same fact: a market
    /// and the curves it holds agree on their reference date, which is what the
    /// bind-time check enforces.
    #[must_use]
    pub fn reference_date(&self) -> Date {
        // An undated market answers the earliest date, which no dated curve
        // is as of; its view refuses before any pricer reads it.
        self.as_of.unwrap_or(Date::MIN)
    }

    /// Records whether the curve bound under `store`'s `key` agrees with this
    /// market's date.
    ///
    /// The infallible half of the reference-date invariant. The mid-builder
    /// binders stay infallible for the call sites that have the curves in
    /// front of them; a disagreeing date is recorded here and refused by
    /// [`view`](Self::view), the gate every valuation passes, with the same
    /// typed error the checked form ([`check_reference_date`](Self::check_reference_date))
    /// returns at bind. A matching bind clears the key's record.
    ///
    /// Every store a dated curve is bound into calls it — discount, projection,
    /// repo, security spread, credit and inflation.
    pub(super) fn note_reference_date(&mut self, store: &'static str, key: &str, reference: Date) {
        let slot = (store, key.to_owned());
        match self.check_reference_date(key, reference) {
            Ok(()) => {
                self.misdated.remove(&slot);
            }
            Err(mismatch) => {
                self.misdated.insert(slot, mismatch);
            }
        }
    }

    /// The refusal for a curve this market does not hold under `id`: the key,
    /// the keys it holds of the same kind, those it holds of every other kind,
    /// and the recipe that would build it where one is carried.
    ///
    /// The one constructor every lookup builds the refusal through — a
    /// valuation's resolution and the binding's lookups alike — so the text is
    /// the same wherever the curve was missed. Read only once a lookup has
    /// failed, so its allocations are off the pricing path.
    #[must_use]
    pub fn missing_curve(&self, id: &CurveId) -> PricingError {
        self.missing_curve_ref(id.as_ref())
    }

    /// [`missing_curve`](Self::missing_curve) by borrowed key.
    pub(super) fn missing_curve_ref(&self, key: CurveIdRef<'_>) -> PricingError {
        if self.discount_ratio(key).is_some() {
            return PricingError::TriangulatedRead {
                key: key.to_owned().to_string(),
            };
        }
        let held = self.held_like(key);
        let mut elsewhere: Vec<String> = self
            .state
            .terms
            .keys()
            .filter(|id| !id.as_ref().same_role(key))
            .map(ToString::to_string)
            .collect();
        elsewhere.sort_unstable();
        PricingError::MissingCurve {
            key: key.to_owned().to_string(),
            detail: Box::new(crate::market::context::MissingCurveDetail {
                held,
                elsewhere,
                recipe: self.recipe_like(key),
                needs: Vec::new(),
            }),
        }
    }

    /// How a curve under `key` would be built, where this market carries an
    /// effective recipe for it.
    ///
    /// Only a **discount** key can have one: recipes are keyed by the
    /// collateral spec, which is what a discount key is. A projection, repo,
    /// spread, credit or inflation key names no recipe, and says so.
    ///
    /// Read only when a resolution has already failed, so the formatting is off
    /// the pricing path — the same ground `held_like` is read on.
    fn recipe_like(&self, key: CurveIdRef<'_>) -> Option<String> {
        let CurveIdRef::Discount(collateral) = key else {
            return None;
        };
        Some(self.try_recipe(collateral)?.to_string())
    }

    /// The keys of the same kind as `key` that this market does hold.
    ///
    /// Read only when a resolution has already failed, so the allocation is off
    /// the pricing path. It is what turns "no curve under projection(USD-SOFR)"
    /// into a message a caller can act on: the mismatch is usually a spelling,
    /// and the spelling that *is* held is the correction.
    fn held_like(&self, key: CurveIdRef<'_>) -> Vec<String> {
        let mut keys: Vec<String> = self
            .state
            .terms
            .keys()
            .filter(|id| id.as_ref().same_role(key))
            .map(ToString::to_string)
            .collect();
        keys.sort_unstable();
        keys
    }

    /// Refuses `reference` where it is not this market's `as_of`.
    ///
    /// The typed half of the reference-date invariant, for the data-driven
    /// paths — the binding, and any caller assembling a market from a feed —
    /// where a disagreeing date is a fact about the data rather than a mistake
    /// visible in the source. The infallible builders record the same check
    /// and [`view`](Self::view) refuses it, so the refusal holds in every
    /// profile either way.
    ///
    /// # Errors
    /// [`ReferenceDateMismatch`] naming the key and both dates.
    pub fn check_reference_date(
        &self,
        key: &str,
        reference: Date,
    ) -> Result<(), ReferenceDateMismatch> {
        if Some(reference) == self.as_of {
            return Ok(());
        }
        Err(ReferenceDateMismatch {
            key: key.to_owned(),
            market: self.as_of,
            curve: reference,
        })
    }

    /// Records `pinned`'s ladder under `id`, if it brought one.
    ///
    /// A curve pinned **without** a ladder clears whatever ladder the key held:
    /// re-pinning is a replacement, and a stale ladder describing the previous
    /// curve is worse than none. That is what makes a scenario's shocked curve
    /// drop its provenance without the scenario code saying anything.
    ///
    /// The calibration instrument count is not re-checked here — [`PinnedCurve::with_provenance`]
    /// refuses a mismatch before one can be built, and [`From<Calibrated>`]
    /// cannot produce one — so the invariant holds by construction and the
    /// debug assertion in [`record_ladder`](Self::record_ladder) only guards a
    /// future third constructor.
    pub(super) fn record_provenance(&mut self, id: CurveId, pinned: &PinnedCurve) {
        match &pinned.refit {
            Some(refit) => {
                self.build
                    .curve_refits
                    .insert(id.clone(), Arc::clone(refit));
            }
            None => {
                self.build.curve_refits.remove(&id);
            }
        }
        self.build.dropped.remove(&id);
        self.record_ladder(
            id,
            pinned.provenance.as_ref(),
            pinned.curve.parameter_count(),
        );
    }

    /// The same, for any pin that knows its ladder and its parameter count.
    pub(super) fn record_ladder(
        &mut self,
        id: CurveId,
        provenance: Option<&Arc<CurveProvenance>>,
        parameter_count: usize,
    ) {
        let Some(provenance) = provenance else {
            self.build.provenance.remove(&id);
            return;
        };
        debug_assert_eq!(
            provenance.len(),
            parameter_count,
            "a ladder reached a market without passing a count check"
        );
        self.build.provenance.insert(id, Arc::clone(provenance));
    }

    /// This market with `recipes` as its effective curve recipes.
    ///
    /// The layout is **not** cleared: a recipe contributes no lifted parameter,
    /// so the span layout this market may already have computed still describes
    /// it. Clearing it would force a recomputation inside a pinned allocation
    /// budget for a change that moves nothing the lift reads.
    #[must_use]
    pub fn with_recipes(mut self, recipes: CurveRecipes) -> Self {
        self.build.recipes = Some(recipes);
        self
    }

    /// This market carrying `counterparties` as the master a draft's
    /// counterparty is resolved from. The layout and the compared state are
    /// untouched: a master is reference data, not a market input.
    #[must_use]
    pub fn with_counterparties(
        mut self,
        counterparties: crate::statics::counterparty::Counterparties,
    ) -> Self {
        self.build.counterparties = Some(counterparties);
        self
    }

    /// This market holding `specs` in its security master, each under its own
    /// `instrument_id` with its aliases resolving to it. A security already
    /// held under an identifier is replaced, aliases included. The master is
    /// undated reference data: an undated market takes it and every date
    /// sees it. The layout and the compared state are untouched.
    ///
    /// # Errors
    /// [`SecurityConflict`](crate::statics::security_master::SecurityConflict)
    /// where an identifier or alias already names a different security; no
    /// market is returned.
    pub fn with_securities(
        mut self,
        specs: impl IntoIterator<Item = crate::statics::securities::BondStatic>,
    ) -> Result<Self, crate::statics::security_master::SecurityConflict> {
        for spec in specs {
            self.build.securities.bind(spec)?;
        }
        Ok(self)
    }

    /// The security master this market holds: what a pricer taking a
    /// separate master is handed where the market's own is meant.
    #[must_use]
    pub fn securities(&self) -> &crate::statics::security_master::Securities {
        &self.build.securities
    }

    /// The static held under `id` — a canonical identifier or an alias.
    ///
    /// # Errors
    /// [`PricingError::MissingSecurity`] naming `id` where the master holds
    /// no security under it.
    pub fn security(
        &self,
        id: &str,
    ) -> Result<crate::statics::securities::BondStatic, PricingError> {
        self.try_security(id)
            .ok_or_else(|| PricingError::MissingSecurity { id: id.to_owned() })
    }

    /// The static held under `id`, or `None` where the master holds none.
    #[must_use]
    pub fn try_security(&self, id: &str) -> Option<crate::statics::securities::BondStatic> {
        self.build.securities.resolve(id)
    }

    /// This market carrying `schedule` as the bank's calendar of decisions.
    /// The layout and the compared state are untouched: a schedule is
    /// reference data, not a market input, and a window on a step curve is
    /// named from it without a number moving.
    #[must_use]
    pub fn with_meetings(mut self, schedule: crate::statics::meetings::MeetingSchedule) -> Self {
        self.build
            .meetings
            .insert(schedule.bank().clone(), schedule);
        self
    }

    /// The schedule pinned for `bank`, or the seed where none is pinned, or
    /// `None` for a bank with neither.
    #[must_use]
    pub fn try_meetings(
        &self,
        bank: &crate::statics::meetings::CentralBank,
    ) -> Option<crate::statics::meetings::MeetingSchedule> {
        self.build
            .meetings
            .get(bank)
            .cloned()
            .or_else(|| crate::statics::meetings::MeetingSchedule::seeded(bank.clone()))
    }

    /// The counterparty under `acronym`, or `None` on a market given no
    /// master or an acronym it does not hold.
    #[must_use]
    pub fn try_counterparty(
        &self,
        acronym: &str,
    ) -> Option<&crate::statics::counterparty::Counterparty> {
        self.build.counterparties.as_ref()?.resolve(acronym)
    }

    /// The effective recipe for `key` — how a curve under that key would be
    /// built — or `None` where this market carries none.
    ///
    /// Resolution is [`CurveRecipes::resolve`]'s: overlay ▸ base ▸ absence, so
    /// the precedence is decided in one place rather than restated here.
    ///
    /// This answers *how a curve is built*, never *whether one is held*: a key
    /// this returns a recipe for may or may not resolve to a stored curve, and
    /// the two questions are asked of the same [`CollateralSpec`].
    #[must_use]
    pub fn try_recipe(&self, key: &CollateralSpec) -> Option<CurveRecipe> {
        // The caller's own recipe wins; then the recipe a source returned for
        // this date; then the overlay's resolution down to the shipped base.
        if self.caller_overrides(key) {
            return self
                .build
                .recipes
                .as_ref()
                .and_then(|book| book.resolve(key));
        }
        if let Some(Some(recipe)) = self.source_recipes.get(key) {
            return Some(recipe.clone());
        }
        match self.build.recipes.as_ref() {
            Some(book) => book.resolve(key),
            // A market carrying no overlay carries the shipped base: a
            // topology-only base claims how a currency's curves are built,
            // which the registry knows, and nothing about their grid.
            None => crate::statics::recipes::recipe_for(key),
        }
    }

    /// The curve pinned under `id`, with the provenance it was pinned with.
    ///
    /// The pair is the point: a curve read out and pinned into another market
    /// keeps the ladder par risk reads, so a read-back is lossless rather than
    /// a copy that has forgotten how it was built. A curve pinned bare answers
    /// `Some((curve, None))` — held, with no ladder — which is a different
    /// answer from `None`, not held.
    ///
    /// Serves the rate-curve roles. A `Credit` or `Inflation` identity holds a
    /// payload of its own type in the same store and answers `None` here; those
    /// are read through
    /// [`credit_curve`](Self::credit_curve) and
    /// [`inflation_curve`](Self::inflation_curve).
    #[must_use]
    pub fn curve(&self, id: &CurveId) -> Option<(Arc<Curve>, Option<Arc<CurveProvenance>>)> {
        let stored = self.rate_curve(id)?;
        Some((Arc::clone(stored), self.provenance(id).map(Arc::clone)))
    }

    /// The rate curve pinned under `id`, borrowed and without its ladder: the
    /// read a hot path takes when [`curve`](Self::curve)'s provenance lookup
    /// would go unused.
    pub(crate) fn rate_curve(&self, id: &CurveId) -> Option<&Arc<Curve>> {
        // A credit or inflation id is served by its own reader; asking this
        // one is a caller's miss, not a store defect, so it is a plain `None`.
        match id {
            CurveId::Credit(_) | CurveId::Inflation(_) => None,
            rate_role => self.term(rate_role.as_ref(), Term::rate),
        }
    }

    /// The survival curve and stated recovery pinned for `entity`.
    ///
    /// The recovery rides with the curve because it is the assumption the
    /// quote carries: reading one without the other would hand back a curve
    /// whose units are unrecoverable.
    ///
    /// # Errors
    /// The market's missing-curve refusal naming `credit(<id>)` where no
    /// survival curve is pinned for it.
    pub fn credit_curve(
        &self,
        reference: &CreditCurveId,
    ) -> Result<(Arc<Survival>, Option<f64>), PricingError> {
        self.term(CurveIdRef::Credit(reference), Term::survival)
            .map(|e| (Arc::clone(&e.curve), e.recovery))
            .ok_or_else(|| self.missing_curve_ref(CurveIdRef::Credit(reference)))
    }

    /// The inflation curve pinned under `index`.
    #[must_use]
    pub fn inflation_curve(&self, index: &str) -> Option<Arc<Inflation>> {
        self.term(CurveIdRef::Inflation(index), Term::inflation)
            .map(Arc::clone)
    }

    /// The term under `id`, as the arm `pick` names — the terms' twin of
    /// [`vol`](Self::vol) and [`mark`](Self::mark), with the same reading of
    /// a mismatch: the identity's role decides the arm, so another arm under
    /// it is a defect in this store.
    pub(super) fn term<T>(
        &self,
        id: CurveIdRef<'_>,
        pick: impl FnOnce(&Term) -> Option<&T>,
    ) -> Option<&T> {
        let term = self.state.terms.get_ref(id)?;
        match pick(term) {
            Some(found) => Some(found),
            // A discount ratio holds no curve: a reader asking for one finds
            // none, which its caller reports as such.
            None if matches!(term, Term::DiscountRatio { .. }) => None,
            None => unreachable!("{id:?} is stored under another term arm"),
        }
    }

    /// The base correlation pinned under `credit_index`.
    ///
    /// This and the readers that follow are the read-back side of the pins: a
    /// caller who pinned a correlation, a rate or a surface can read each one
    /// back, so a market can be rebuilt from its own contents.
    #[must_use]
    pub fn base_correlation(&self, index: &CreditIndexId) -> Option<Arc<BaseCorrelation>> {
        self.mark(MarkIdRef::BaseCorrelation(index), Mark::base_correlation)
            .map(Arc::clone)
    }

    /// The mark under `id`, as the arm `pick` names — the marks' twin of
    /// [`vol`](Self::vol), with the same reading of a mismatch.
    pub(super) fn mark<T>(
        &self,
        id: MarkIdRef<'_>,
        pick: impl FnOnce(&Mark) -> Option<&T>,
    ) -> Option<&T> {
        let mark = self.state.marks.get_by(|k| k.as_ref().cmp(&id))?;
        Some(pick(mark).unwrap_or_else(|| unreachable!("{id:?} is stored under another mark arm")))
    }

    /// Every vol surface the market holds, by identity, in the identity's
    /// order — the order the lift reads them.
    #[must_use]
    pub fn vol_surface_ids(&self) -> Vec<VolSurfaceId> {
        self.state.vols.keys().cloned().collect()
    }

    /// Every base-correlation curve, with the credit index it is pinned
    /// under, in store order.
    #[must_use]
    pub fn base_correlations(&self) -> Vec<(CreditIndexId, Arc<BaseCorrelation>)> {
        self.state
            .marks
            .iter()
            .filter_map(|(id, mark)| match (id, mark) {
                (MarkId::BaseCorrelation(index), Mark::BaseCorrelation(curve)) => {
                    Some((index.clone(), Arc::clone(curve)))
                }
                _ => None,
            })
            .collect()
    }

    /// The FX rate pinned for `pair`, as stored.
    ///
    /// **What was pinned, not what can be derived.** A cross reachable only
    /// through a pivot is a valuation-time derivation and belongs to the lift,
    /// where `FxView::rate` triangulates; this states the input, so a market
    /// can be rebuilt from its own contents without inventing quotes it never
    /// held. The inverse is not reported either: a pinned EURUSD does not make
    /// USDEUR a pinned input.
    #[must_use]
    pub fn fx_rate(&self, pair: CurrencyPair) -> Option<f64> {
        let at = self
            .state
            .observations
            .fx
            .parameter_keys()
            .iter()
            .position(|k| *k == pair)?;
        self.state.observations.fx.parameters().get(at).copied()
    }

    /// The date the quote for `pair` settles on, either way round: the
    /// pair's spot date off the reference date, as the pin dated it. `None`
    /// where the market holds no quote for the pair, or the pair settles
    /// today.
    #[must_use]
    pub fn fx_settlement(&self, pair: CurrencyPair) -> Option<Date> {
        self.state.observations.fx.settlement(pair)
    }

    /// The rate `pair` converts at today, as a book translates a trade's
    /// value: each currency on its curve under `collateral` where this
    /// market holds one, else on its own curve. What a book has to go on —
    /// the trade's collateral — where [`fx_rate_today`](Self::fx_rate_today)
    /// takes each currency's collateral as stated.
    ///
    /// # Errors
    /// The FX error where no route quotes the pair; the missing-curve error
    /// naming the currency's own key where it holds neither curve.
    pub fn fx_rate_today_under(
        &self,
        pair: CurrencyPair,
        collateral: Currency,
    ) -> Result<f64, PricingError> {
        self.state
            .observations
            .fx
            .view::<f64>()
            .today_rate(pair, |currency, date| {
                let under = CollateralSpec::under_csa(currency, collateral);
                if currency != collateral
                    && self.rate_curve(&CurveId::Discount(under.clone())).is_some()
                {
                    return self.discount_factor(currency, collateral, date);
                }
                self.discount_factor(currency, currency, date)
            })
    }

    /// The rate `pair` converts at today: the quote carried from its
    /// settlement date through the base currency's discount curve under
    /// `base_collateral` and the quote currency's under `quote_collateral`
    /// — [`FxView::today_rate`](crate::marketdata::fx::FxView::today_rate) read off this market. A bridge currency
    /// discounts on its own curve.
    ///
    /// # Errors
    /// The FX error where no route quotes the pair; the missing-curve error
    /// where a currency's curve under its collateral is not held.
    pub fn fx_rate_today(
        &self,
        pair: CurrencyPair,
        base_collateral: Currency,
        quote_collateral: Currency,
    ) -> Result<f64, PricingError> {
        self.state
            .observations
            .fx
            .view::<f64>()
            .today_rate(pair, |currency, date| {
                let collateral = if currency == pair.base {
                    base_collateral
                } else if currency == pair.quote {
                    quote_collateral
                } else {
                    currency
                };
                self.discount_factor(currency, collateral, date)
            })
    }

    /// The surface under `id`, as the arm `pick` names.
    ///
    /// The verbs insert each identity with its own arm, so an identity found
    /// under another arm is a defect in this store rather than a caller's
    /// mistake, and is treated as one.
    pub(super) fn vol<T>(
        &self,
        id: VolSurfaceIdRef<'_>,
        pick: impl FnOnce(&VolSurface) -> Option<&T>,
    ) -> Option<&T> {
        let surface = self.state.vols.get_by(|k| k.as_ref().cmp(&id))?;
        Some(
            pick(surface)
                .unwrap_or_else(|| unreachable!("{id:?} is stored under another surface arm")),
        )
    }

    /// The rate smile pinned under `id`, grid or SABR.
    pub(super) fn smile_of(
        &self,
        id: VolSurfaceIdRef<'_>,
    ) -> Option<crate::marketdata::rate_vol::RateSmileRef<'_>> {
        self.state
            .vols
            .get_by(|k| k.as_ref().cmp(&id))
            .and_then(VolSurface::smile)
    }

    /// The FX volatility surface pinned for `pair`.
    ///
    /// # Errors
    /// [`PricingError::MissingVolSurface`] naming the pair where the market
    /// pins no surface.
    pub fn fx_vols(&self, pair: CurrencyPair) -> Result<&FxVolSurface, PricingError> {
        self.vol(VolSurfaceIdRef::Fx(pair), VolSurface::fx)
            .ok_or_else(|| PricingError::MissingVolSurface {
                pair: pair.to_string(),
            })
    }

    /// The swaption volatility surface pinned for `currency`.
    ///
    /// # Errors
    /// [`PricingError::MissingSwaptionVols`] naming the currency where the
    /// market pins no surface.
    pub fn swaption_vols(&self, currency: Currency) -> Result<&RateVolSurface, PricingError> {
        match self.swaption_smile(currency)? {
            crate::marketdata::rate_vol::RateSmileRef::Grid(g) => Ok(g),
            crate::marketdata::rate_vol::RateSmileRef::Sabr(_) => {
                Err(PricingError::GridReadOfSabr {
                    surface: VolSurfaceId::Swaption(currency).to_string(),
                })
            }
        }
    }

    /// The swaption smile pinned for `currency`, grid or SABR.
    ///
    /// # Errors
    /// [`PricingError::MissingSwaptionVols`] naming the currency where the
    /// market pins none.
    pub fn swaption_smile(
        &self,
        currency: Currency,
    ) -> Result<crate::marketdata::rate_vol::RateSmileRef<'_>, PricingError> {
        self.smile_of(VolSurfaceIdRef::Swaption(currency))
            .ok_or(PricingError::MissingSwaptionVols { currency })
    }

    /// The caplet smile pinned for `currency`, grid or SABR.
    ///
    /// # Errors
    /// [`PricingError::MissingCapVols`] naming the currency where the market
    /// pins none.
    pub fn cap_smile(
        &self,
        currency: Currency,
    ) -> Result<crate::marketdata::rate_vol::RateSmileRef<'_>, PricingError> {
        self.smile_of(VolSurfaceIdRef::Cap(currency))
            .ok_or(PricingError::MissingCapVols { currency })
    }

    /// The bond-yield volatility surface pinned under `key`: a currency
    /// code, or the security an option names.
    ///
    /// # Errors
    /// [`PricingError::MissingBondYieldVols`] naming the key where the
    /// market pins no surface.
    pub fn bond_yield_vols(&self, key: &str) -> Result<&RateVolSurface, PricingError> {
        self.vol(VolSurfaceIdRef::BondYield(key), VolSurface::rate)
            .ok_or_else(|| PricingError::MissingBondYieldVols {
                key: key.to_owned(),
            })
    }

    /// The cap volatility surface pinned for `currency`.
    ///
    /// # Errors
    /// [`PricingError::MissingCapVols`] naming the currency where the market
    /// pins no surface.
    pub fn cap_vols(&self, currency: Currency) -> Result<&RateVolSurface, PricingError> {
        match self.cap_smile(currency)? {
            crate::marketdata::rate_vol::RateSmileRef::Grid(g) => Ok(g),
            crate::marketdata::rate_vol::RateSmileRef::Sabr(_) => {
                Err(PricingError::GridReadOfSabr {
                    surface: VolSurfaceId::Cap(currency).to_string(),
                })
            }
        }
    }

    /// The year-on-year inflation optionlet vol surface pinned for the price
    /// index `index`.
    ///
    /// # Errors
    /// [`PricingError::MissingYoyInflationVols`] naming the index where the
    /// market pins no surface.
    pub fn yoy_vols(&self, index: &str) -> Result<&YoyVolSurface, PricingError> {
        self.vol(VolSurfaceIdRef::YoyInflation(index), VolSurface::yoy)
            .ok_or_else(|| PricingError::MissingYoyInflationVols {
                index: index.to_owned(),
            })
    }

    /// The zero-coupon CPI option vol surface pinned for the price index
    /// `index`.
    ///
    /// # Errors
    /// [`PricingError::MissingCpiInflationVols`] naming the index where the
    /// market pins no surface.
    pub fn cpi_vols(&self, index: &str) -> Result<&CpiVolSurface, PricingError> {
        self.vol(VolSurfaceIdRef::CpiInflation(index), VolSurface::cpi)
            .ok_or_else(|| PricingError::MissingCpiInflationVols {
                index: index.to_owned(),
            })
    }

    /// The option vol surface pinned for the equity `equity`.
    ///
    /// # Errors
    /// [`PricingError::MissingEquityVols`] naming the equity where the market
    /// pins no surface.
    pub fn equity_vols(&self, equity: &str) -> Result<&FutureOptionVolSurface, PricingError> {
        self.vol(VolSurfaceIdRef::Equity(equity), VolSurface::future_option)
            .ok_or_else(|| PricingError::MissingEquityVols {
                name: equity.to_owned(),
            })
    }

    /// The option vol surface pinned for the listed future `contract`.
    ///
    /// # Errors
    /// [`PricingError::MissingFutureOptionVols`] naming the contract where the
    /// market pins no surface.
    pub fn future_option_vols(
        &self,
        contract: &ListedFutureId,
    ) -> Result<&FutureOptionVolSurface, PricingError> {
        self.vol(
            VolSurfaceIdRef::FutureOption(contract),
            VolSurface::future_option,
        )
        .ok_or_else(|| PricingError::MissingFutureOptionVols {
            contract: contract.clone(),
        })
    }

    /// The quoted price of the listed future `contract`, per 100 face, if the
    /// market carries one.
    #[must_use]
    pub fn future_price(&self, contract: &ListedFutureId) -> Option<f64> {
        self.mark(MarkIdRef::FuturePrice(contract), Mark::scalar)
            .copied()
    }

    /// The quoted spot of the equity `equity`, if the market carries one.
    #[must_use]
    pub fn equity_spot(&self, equity: &str) -> Option<f64> {
        self.mark(MarkIdRef::EquitySpot(equity), Mark::scalar)
            .copied()
    }

    /// Every quoted futures price, as `(contract, price)` in key order.
    pub fn future_prices(&self) -> impl Iterator<Item = (&ListedFutureId, f64)> + '_ {
        self.state
            .marks
            .iter()
            .filter_map(|(id, mark)| match (id, mark) {
                (MarkId::FuturePrice(contract), Mark::Scalar(price)) => Some((contract, *price)),
                _ => None,
            })
    }

    /// The credit volatility surface pinned for `reference`.
    ///
    /// # Errors
    /// [`PricingError::MissingCreditVols`] naming the identity where the
    /// market pins no surface.
    pub fn credit_vols(
        &self,
        reference: &CreditCurveId,
    ) -> Result<&CreditVolSurface, PricingError> {
        self.vol(VolSurfaceIdRef::Credit(reference), VolSurface::credit)
            .ok_or_else(|| PricingError::MissingCreditVols {
                credit: reference.clone(),
            })
    }

    /// Every stored input's identifier, as `(kind, key)` rows in lift order.
    ///
    /// The listing is produced from the **same walk the lift reads**, so a
    /// store cannot be filled by a builder and stay invisible here: adding one
    /// without giving `Input::contents` an arm is a compile error, not a silent
    /// omission. The kinds name the builder verbs, so a row reads as the call
    /// that would put it back — except `recovery`, which `with_credit_curve` pins
    /// beside the entity's `credit` row: it is a lifted parameter of its own,
    /// and no parameter is held unlisted.
    ///
    /// **Stored inputs, then held securities.** After the lifted inputs come
    /// the securities the master holds, one `security` row per canonical
    /// identifier, sorted: reference data a valuation resolves by key, held
    /// at every date and lifting nothing. After those come the bond quotes
    /// held at this date, one `bond_quote` row per canonical identifier: the
    /// observed price behind the `security-spread` row of the same key.
    /// Curve recipes are not contents:
    /// they are construction instructions for curves this market does *not*
    /// hold, they contribute no lifted parameter, and they are read through
    /// [`recipe`](Self::recipe) and [`recipe_keys`](Self::recipe_keys). Nor is
    /// [`reference_date`](Self::reference_date) a row — every context has one,
    /// so it is a property of the listing rather than an entry in it.
    #[must_use]
    pub fn contents(&self) -> Vec<(&'static str, String)> {
        self.inputs()
            .flat_map(|input| input.contents())
            .chain(
                self.build
                    .securities
                    .identifiers()
                    .map(|id| ("security", id.to_owned())),
            )
            .chain(
                self.state
                    .bond_quotes
                    .keys()
                    .map(|id| ("bond_quote", id.clone())),
            )
            .collect()
    }

    /// Whether this market holds the input [`contents`](Self::contents) lists
    /// as `(kind, key)`. A key the listing never prints is `false` — except a
    /// security's alias, which answers for the security it names, and for
    /// that security's bond quote.
    #[must_use]
    pub fn has(&self, kind: MarketKind, key: &str) -> bool {
        match kind {
            MarketKind::Security => self.build.securities.canonical(key).is_some(),
            MarketKind::BondQuote => self.try_bond_quote(key).is_some(),
            _ => self
                .inputs()
                .flat_map(|input| input.contents())
                .any(|(k, held)| eq_normalized(k, kind.code()) && held == key),
        }
    }

    /// [`has`](Self::has) for a kind given by its spelling, as a caller
    /// outside Rust names one.
    ///
    /// # Errors
    /// A `kind` that is none of [`MarketKind`]'s: a misspelt kind is told so,
    /// with the kinds there are, rather than answered `false` as though the
    /// input were merely absent.
    pub fn has_spelled(
        &self,
        kind: &str,
        key: &str,
    ) -> Result<bool, crate::core::vocabulary::VocabularyParseError> {
        Ok(self.has(kind.parse()?, key))
    }

    /// Every exogenous label this market watches, in store order.
    ///
    /// [`pinned_input`](super::MarketView::pinned_input) answers a label already
    /// known; this is how a caller learns which labels there are. Also reachable
    /// through [`contents`](Self::contents) under the `watched` kind — this is
    /// the typed form for a caller who wants only those.
    #[must_use]
    pub fn watched_labels(&self) -> Vec<&str> {
        self.watched_label_iter().collect()
    }

    /// [`watched_labels`](Self::watched_labels) without collecting them.
    pub(crate) fn watched_label_iter(&self) -> impl Iterator<Item = &str> {
        self.state.marks.keys().filter_map(|id| match id {
            MarkId::Exogenous(label) => Some(label.as_str()),
            _ => None,
        })
    }

    /// The effective recipe keys this market carries.
    #[must_use]
    pub fn recipe_keys(&self) -> Vec<CollateralSpec> {
        let mut keys = self.build.recipes.as_ref().map_or_else(
            crate::statics::recipes::collaterals,
            CurveRecipes::effective_keys,
        );
        for (key, recipe) in &self.source_recipes {
            if recipe.is_some() && !keys.contains(key) {
                keys.push(key.clone());
            }
        }
        keys
    }

    /// Whether the caller's own overlay sets a recipe for `key`.
    pub(crate) fn caller_overrides(&self, key: &CollateralSpec) -> bool {
        self.build
            .recipes
            .as_ref()
            .is_some_and(|book| book.overrides(key))
    }

    /// Whether `key` was already asked of a source at the current date.
    pub(crate) fn asked_of_source(&self, key: &CollateralSpec) -> bool {
        self.source_recipes.contains_key(key)
    }

    /// This market with `recipes` as what a source answered for the current
    /// date, by key — `None` for a key asked and not answered.
    #[must_use]
    pub(crate) fn with_source_recipes(
        mut self,
        recipes: impl IntoIterator<Item = (CollateralSpec, Option<CurveRecipe>)>,
    ) -> Self {
        self.source_recipes.extend(recipes);
        self
    }

    /// The effective recipes as one table — one row per discount segment, per
    /// dated window and per projection index, plus one for a discount curve
    /// that is triangulated through another.
    ///
    /// Columns are `(key, curve, role, template, window)`. The `key` column
    /// carries the canonical [`CollateralSpec`] spelling, so every listed row
    /// is addressable through [`recipe`](Self::recipe) rather than merely
    /// readable. `curve` is `discount` or `projection(<index>)`; `role` is the
    /// segment's role, `window`, `own_strip`, `telescoping` or `triangulated`;
    /// `window` is filled as `start..end` on a window row only.
    ///
    /// A telescoping projection is listed because it is a topology fact a
    /// pillar-only listing would hide: the index resolves onto the discount
    /// curve rather than onto a forward curve of its own, and a reader who saw
    /// no row could not tell that from the index being absent.
    #[must_use]
    pub fn recipes(&self) -> Records {
        let mut key = Vec::new();
        let mut curve = Vec::new();
        let mut role = Vec::new();
        let mut template = Vec::new();
        let mut window = Vec::new();
        let mut push = |k: &str, c: String, r: &str, t: &str, w: String| {
            key.push(k.to_owned());
            curve.push(c);
            role.push(r.to_owned());
            template.push(t.to_owned());
            window.push(w);
        };
        for spec in self.recipe_keys() {
            let Some(recipe) = self.try_recipe(&spec) else {
                continue;
            };
            let spelling = spec.to_string();
            for segment in recipe.discount() {
                push(
                    &spelling,
                    "discount".to_owned(),
                    segment.role.name(),
                    &segment.template,
                    String::new(),
                );
            }
            for w in recipe.windows() {
                push(
                    &spelling,
                    "discount".to_owned(),
                    "window",
                    &w.template,
                    format!("{}..{}", w.start, w.end),
                );
            }
            for index in recipe.projection_indices() {
                let column = format!("projection({index})");
                match recipe.projection(index) {
                    Some(Projection::OwnStrip(code)) => {
                        push(&spelling, column, "own_strip", code, String::new());
                    }
                    _ => push(&spelling, column, "telescoping", "", String::new()),
                }
            }
            if let Some(via) = recipe.discount_via() {
                push(
                    &spelling,
                    "discount".to_owned(),
                    "triangulated",
                    via,
                    String::new(),
                );
            }
        }

        Records::new(vec![
            ("key", Column::Text(key)),
            ("curve", Column::Text(curve)),
            ("role", Column::Text(role)),
            ("template", Column::Text(template)),
            ("window", Column::Text(window)),
        ])
    }
}

impl MarketContext {
    /// Compare the inputs read by a pricing view. A changed layout, date or
    /// shared model input requires a full pass, signalled by None.
    pub(crate) fn changed_inputs(&self, other: &Self) -> Option<Vec<crate::trading::Dependency>> {
        use crate::trading::Dependency;
        let (a, b) = (&self.state, &other.state);
        if self.as_of != other.as_of
            || !other.misdated.is_empty()
            || a.marks != b.marks
            || a.bond_quotes != b.bond_quotes
            || a.observations.fixings != b.observations.fixings
            || a.terms.len() != b.terms.len()
            || a.vols.len() != b.vols.len()
        {
            return None;
        }
        let mut changed = Vec::new();
        if a.observations.fx != b.observations.fx {
            changed.push(Dependency::Fx);
        }
        for ((id, x), (key, y)) in a.terms.iter().zip(b.terms.iter()) {
            if id != key {
                return None;
            }
            if x != y {
                changed.push(Dependency::Curve(id.clone()));
            }
        }
        for ((id, x), (key, y)) in a.vols.iter().zip(b.vols.iter()) {
            if id != key {
                return None;
            }
            if x != y {
                let VolSurfaceId::Fx(pair) = id else {
                    return None;
                };
                changed.push(Dependency::Vol(*pair));
            }
        }
        Some(changed)
    }
}

/// The kind of an input a market holds, as [`MarketContext::contents`] spells
/// it in the first half of each `(kind, key)` row.
///
/// `security_spread` is the code; the listing prints that kind as
/// [`CurveId`] spells its role, `security-spread`, so that a row composes
/// into an id `curve` reads back. Matching ignores the separator, so either
/// spelling names the kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MarketKind {
    /// A discount curve, keyed by collateral.
    Discount,
    /// A projection curve, keyed by index.
    Projection,
    /// A repo curve.
    Repo,
    /// A security's spread curve.
    SecuritySpread,
    /// A credit curve.
    Credit,
    /// An inflation curve.
    Inflation,
    /// A published fixing, keyed `index@date`.
    Fixing,
    /// An FX spot rate, keyed by pair.
    Fx,
    /// An FX volatility surface.
    FxVol,
    /// A swaption volatility surface.
    SwaptionVol,
    /// A bond yield volatility surface.
    BondYieldVol,
    /// A cap volatility surface.
    CapVol,
    /// A credit volatility surface.
    CreditVol,
    /// A year-on-year inflation volatility surface.
    YoyInflationVol,
    /// A CPI inflation volatility surface.
    CpiInflationVol,
    /// A future option volatility surface.
    FutureOptionVol,
    /// An equity volatility surface.
    EquityVol,
    /// A recovery rate.
    Recovery,
    /// A base correlation curve.
    BaseCorrelation,
    /// A CMS spread correlation.
    CmsSpreadCorrelation,
    /// A basket correlation.
    BasketCorrelation,
    /// A recovery floor.
    RecoveryFloor,
    /// A copula's degrees of freedom.
    CopulaDof,
    /// A listed future's price.
    FuturePrice,
    /// An equity spot price.
    EquitySpot,
    /// A watched exogenous label.
    Watched,
    /// A security in the master.
    Security,
    /// A bond quote.
    BondQuote,
}

impl_vocabulary! {
    MarketKind, "market input kind";
    Discount             => "discount";
    Projection           => "projection";
    Repo                 => "repo";
    SecuritySpread       => "security_spread";
    Credit               => "credit";
    Inflation            => "inflation";
    Fixing               => "fixing";
    Fx                   => "fx";
    FxVol                => "fx_vol";
    SwaptionVol          => "swaption_vol";
    BondYieldVol         => "bond_yield_vol";
    CapVol               => "cap_vol";
    CreditVol            => "credit_vol";
    YoyInflationVol      => "yoy_inflation_vol";
    CpiInflationVol      => "cpi_inflation_vol";
    FutureOptionVol      => "future_option_vol";
    EquityVol            => "equity_vol";
    Recovery             => "recovery";
    BaseCorrelation      => "base_correlation";
    CmsSpreadCorrelation => "cms_spread_correlation";
    BasketCorrelation    => "basket_correlation";
    RecoveryFloor        => "recovery_floor";
    CopulaDof            => "copula_dof";
    FuturePrice          => "future_price";
    EquitySpot           => "equity_spot";
    Watched              => "watched";
    Security             => "security";
    BondQuote            => "bond_quote";
}
