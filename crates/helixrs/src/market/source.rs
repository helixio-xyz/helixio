//! Fetching a market through a source: the port an external system implements.
//!
//! A book already says what it is priced against — every trade's
//! [`RiskFactors`](crate::market::context::RiskFactors), the market's curve
//! recipes, every reset already set. [`MarketContext::demand`] folds that into
//! one [`Demand`]; a [`MarketDataSource`] answers it in **one** call;
//! [`MarketContext::with_market_data`] builds a new market from the answer or
//! refuses naming every gap. [`MarketContext::fetch`] is those three in order,
//! from the [`DataSource`] the market carries — given with
//! [`MarketContext::with_data_source`], or the process default
//! [`set_data_source`] copied when the market was built — and returns the
//! market built; [`MarketContext::fetch_keys`] is the same for a demand stated
//! from explicit keys ([`MarketContext::demand_of`]) rather than a book. A
//! book's [`fetch_market_data`](crate::trading::Book::fetch_market_data) moves
//! its own market to a date, fetches, and keeps the result.
//!
//! # What crosses the port
//!
//! Seven families, each demanded by key and answered with the date it was
//! observed:
//!
//! - **strips** — every pillar a source publishes on a quote template;
//! - **fixings** — published prints, by series and date;
//! - **FX spots** — by pair, in either orientation;
//! - **equity spots** — by the equity's name;
//! - **future prices** — a listed future's quoted price, by contract;
//! - **bond quotes** — a security's quoted price, yield or spread, by its
//!   identifier;
//! - **credit quotes** — a ladder of CDS quotes for one credit curve, by the
//!   curve's full identity.
//!
//! Equity spots and future prices are scalar marks: an answered one is pinned
//! as the market's own mark, exactly as [`MarketContext::with_equity_spot`]
//! and [`MarketContext::with_future_price`] pin it. A bond quote is bound as
//! [`MarketContext::with_bond_quote`] binds it, after every curve is built,
//! because the security spread it derives is solved over them. A credit
//! ladder is solved there too — see below. An FX vol surface crosses for a
//! pair helixio registers an FX vol template for — see below. Other vol
//! surfaces, inflation, repo and model inputs do not cross yet; a demand lists
//! them under [`Demand::out_of_scope`].
//!
//! # FX vol surfaces
//!
//! A demand lists, by pair, every FX vol surface a book reads that the market
//! does not hold, where a template of the `FX vol` family is registered for
//! the pair ([`Demand::fx_vols`]). A source answers with [`FxVolQuotes`]: the
//! numbers the interbank market quotes, each under its tenor and quote name
//! (`3M`, `25RR`). The template gives them meaning: it dates each tenor, says
//! which delta and which butterfly the quotes are in, and how option time is
//! counted. The fetch builds the surface from the tenors that carry ATM and the
//! 25-delta risk reversal and butterfly — a tenor lacking one is left out —
//! with the 10-delta wings only where every kept tenor has both, and pins it
//! as [`MarketContext::with_fx_vols`] pins a hand-built one. What it leaves out
//! is written in the fetch report under the pair. A pair with no template stays
//! out of scope.
//!
//! # Credit curves
//!
//! A demand lists every credit curve a book reads that the market does not
//! hold ([`Demand::credit`]), and with each the discount curve of the curve's
//! own currency. A source answers a curve with [`CreditQuotes`]: the recovery
//! its quotes assume and one quote per tenor **it** chooses, each a par
//! spread, a quoted spread or an upfront. The fetch builds the standard contract of the
//! identity at each tenor on the fetch date, solves the survival curve on the
//! currency's own-collateral discount curve, and pins it as
//! [`MarketContext::with_credit_curve`] pins a hand-calibrated one — with its
//! ladder, so quote scenarios and quote-basis risk read a fetched curve as
//! they read any other. A credit quote is collateral-agnostic market data:
//! one curve per identity serves trades under every CSA.
//!
//! # A book's reporting currency
//!
//! A book reporting in a currency other than a trade's converts that trade's
//! value at today's rate — the quoted spot carried back from its settlement on
//! both currencies' discount curves. Its demand therefore names the pair's
//! spot **and** the reporting currency's discount curve, with the strips that
//! curve's recipe names, so a market fetched for the book values it. A source
//! may be asked for the strips of a currency the book holds no trade in.
//!
//! # The contract a source keeps
//!
//! - **Absence is a gap, never a value.** A source answers only what it holds.
//!   It never pads a strip, interpolates a pillar or repeats yesterday's mark
//!   to keep a calibration alive: a market that prices, and prices wrong, with
//!   nothing to see is the failure this port exists to remove. An empty strip
//!   is absent.
//! - **A failure is not a gap.** [`SourceError`] means the source itself
//!   failed — transport, authentication, a payload it could not read.
//! - **Stamp from the source's clock.** Each strip, spot and mark carries the
//!   date it was observed; one after the market's `as_of` is refused.
//! - **One call per snapshot.** The whole demand crosses at once — a source
//!   that batches by vendor endpoint does so on its own side.
//! - **Calendars before trades.** A [`CalendarSource`] is a session input:
//!   ingest its calendars before drafting the trades that should roll on them,
//!   because a trade keeps the calendar it was drafted on.
//!
//! The ports are synchronous on purpose. An asynchronous connector — Python's
//! `asyncio`, an HTTP client — runs between [`MarketContext::demand`] and
//! [`MarketContext::with_market_data`] on its own side, so nothing here drives
//! another runtime's event loop.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use jiff::civil::Date;

use super::context::{CollateralSpec, PricingError, PricingRiskFactors};
use super::risk::CurveId;
use super::store::MarketContext;
use crate::calibration::{
    CalibrationError, CalibrationInstrument, CalibrationOptions, QuoteSheet, calibrate_recipe,
    calibrate_survival,
};
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::{CurrencyPair, FxRates};
use crate::marketdata::fx_vol::{FxVolQuote, FxVolSurface};
use crate::products::Locator;
use crate::statics::calendars::CalendarSpec;
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::listed_future::ListedFutureId;
use crate::statics::money::Currency;
use crate::statics::recipes::{RecipeSpec, RecipeSpecError, Role};
use crate::statics::time::period::Period;
use crate::trading::Book;

// --- The ports -------------------------------------------------------------------

/// A source of business calendars — a **session** input, ingested with
/// [`ingest_calendars`](crate::statics::calendars::ingest_calendars) before any
/// trade that should roll on them is drafted.
pub trait CalendarSource: Send + Sync {
    /// Every calendar the source holds.
    ///
    /// # Errors
    /// [`SourceError`] where the source itself failed.
    fn calendars(&self) -> Result<Vec<CalendarSpec>, SourceError>;
}

/// A source of curve recipes — per snapshot, layered between the caller's
/// overlay and the shipped base.
pub trait RecipeSource: Send + Sync {
    /// The recipes the source holds for the keys `ask` names. A recipe for a
    /// key not asked about is accepted and used like any other.
    ///
    /// # Errors
    /// [`SourceError`] where the source itself failed.
    fn recipes(&self, ask: &RecipeAsk) -> Result<Vec<RecipeSpec>, SourceError>;
}

/// A source of market data — per snapshot, one call carrying the whole demand.
pub trait MarketDataSource: Send + Sync {
    /// What the source holds of `demand`, observed on or before `as_of`.
    /// Whatever it does not hold it leaves out.
    ///
    /// # Errors
    /// [`SourceError`] where the source itself failed; never for a key it does
    /// not hold.
    fn fetch(&self, demand: &Demand, as_of: Date) -> Result<MarketData, SourceError>;

    /// [`fetch`](Self::fetch) for inputs the market already holds: what the
    /// source holds of `demand` **now**. A source that keeps its answers
    /// reads past them here; one that keeps nothing has nothing to add, and
    /// the default asks through `fetch`.
    ///
    /// # Errors
    /// As [`fetch`](Self::fetch).
    fn refresh(&self, demand: &Demand, as_of: Date) -> Result<MarketData, SourceError> {
        self.fetch(demand, as_of)
    }
}

/// What a recipe source is asked about: the collateral keys a book reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeAsk {
    /// The date the market is as of.
    pub as_of: Date,
    /// Every discount key the book's trades declare, sorted.
    pub keys: Vec<CollateralSpec>,
}

// --- The demand ------------------------------------------------------------------

/// One quote strip a snapshot needs: the template it is quoted on and the
/// collateral key whose recipe names it. A recipe is topology, so the strip —
/// every pillar the source publishes on the template — is the key, never one
/// pillar.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StripKey {
    /// The collateral key whose recipe lists the template.
    pub key: CollateralSpec,
    /// The registered template code.
    pub template: String,
}

impl fmt::Display for StripKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.key, self.template)
    }
}

/// A curve a book reads that the snapshot cannot build, and why.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Unresolved {
    /// The curve.
    pub curve: CurveId,
    /// Why it cannot be built.
    pub reason: String,
}

/// Everything a book needs from outside, derived from what its trades declare
/// and the market's recipes. Sorted and de-duplicated, so two equal books on
/// one market demand equal things.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Demand {
    /// The date the market is as of.
    pub as_of: Date,
    /// The currency the book reports in, where it has one.
    pub reporting: Option<Currency>,
    /// The collateral keys whose recipes the snapshot builds, in build order:
    /// every own-collateral key, then every cross key.
    pub keys: Vec<CollateralSpec>,
    /// The quote strips, one per template a built key's recipe names.
    pub strips: Vec<StripKey>,
    /// The published fixings a valuation reads — rate indices and FX fixing
    /// series alike — as `(series, date)`.
    pub fixings: Vec<(String, Date)>,
    /// The FX spots, each in its conventional quotation.
    pub fx: Vec<CurrencyPair>,
    /// The curves the book reads that no recipe builds.
    pub unresolved: Vec<Unresolved>,
    /// What the book declares that sources do not yet serve — vol, inflation,
    /// repo, spread and model inputs — so a caller sees what a snapshot will
    /// not fill.
    pub out_of_scope: Vec<String>,
    // --- Scalar marks ---
    /// The equities whose quoted spot the market lacks, by name.
    pub equity_spots: Vec<String>,
    /// The listed futures whose quoted price the market lacks.
    pub future_prices: Vec<ListedFutureId>,
    // --- Bond quotes ---
    /// The securities whose quote the market lacks, each by its canonical
    /// identifier: one per security spread a trade reads that the market does
    /// not pin, where it holds a security under that key.
    pub bond_quotes: Vec<String>,
    // --- Credit ---
    /// The credit curves the book reads that the market does not hold, each
    /// by its full identity. The discount curve of each one's currency is
    /// demanded with it, among [`keys`](Self::keys).
    pub credit: Vec<CreditCurveId>,
    // --- FX vol surfaces ---
    /// The FX vol surfaces the book reads that the market does not hold, each
    /// by the pair of the FX vol template registered for it.
    pub fx_vols: Vec<CurrencyPair>,
}

impl Demand {
    /// The recipe keys a source is asked about.
    #[must_use]
    pub fn recipe_ask(&self) -> RecipeAsk {
        RecipeAsk {
            as_of: self.as_of,
            keys: self.keys.clone(),
        }
    }

    /// Drops what `held` can answer by being carried over: spots, scalar
    /// marks, credit curves, FX vols and bond spreads. Rate curves stay
    /// demanded, since a static curve is rebuilt from quotes, not carried.
    pub(crate) fn without_held_by(&mut self, held: &MarketContext) {
        let spots = held.fx().view::<f64>();
        self.fx.retain(|pair| spots.rate(*pair).is_err());
        self.equity_spots
            .retain(|name| held.equity_spot(name).is_none());
        self.future_prices
            .retain(|contract| held.future_price(contract).is_none());
        self.credit
            .retain(|id| !held.holds_term(&CurveId::Credit(id.clone())));
        self.bond_quotes
            .retain(|id| !held.holds_term(&CurveId::SecuritySpread(id.clone())));
        self.unresolved.retain(|u| {
            !matches!(u.curve, CurveId::Credit(_) | CurveId::SecuritySpread(_))
                || !held.holds_term(&u.curve)
        });
        self.fx_vols.retain(|pair| {
            held.fx_vols(*pair)
                .or_else(|_| held.fx_vols(pair.inverse()))
                .is_err()
        });
    }
}

impl MarketData {
    /// Drops every answer `market` no longer reads as it was fetched: a spot
    /// or mark, which it holds as a number either way, and a credit ladder,
    /// FX vol surface or bond quote that a hand-pinned one has replaced.
    pub(crate) fn without_overridden_on(&mut self, market: &MarketContext) {
        self.fx.clear();
        self.equity_spots.clear();
        self.future_prices.clear();
        self.credit
            .retain(|q| market.survival_refit(&q.credit).is_some());
        self.fx_vols.retain(|q| {
            market
                .with_fx_vol_quotes(q)
                .is_ok_and(|fresh| fresh.fx_vols(q.pair).ok() == market.fx_vols(q.pair).ok())
        });
        self.bond_quotes.retain(|q| {
            market
                .clone()
                .with_bond_quote(&q.id, q.value, q.measure)
                .is_ok_and(|fresh| {
                    fresh.try_security_spread(&q.id) == market.try_security_spread(&q.id)
                })
        });
    }
}

// --- The answer ------------------------------------------------------------------

/// One strip as a source publishes it: the template, the date it was
/// observed, and its pillars in the template's own units.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StripQuotes {
    /// The registered template code.
    pub template: String,
    /// The date the strip was observed.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub observed: Date,
    /// Each pillar's locator and quote.
    pub entries: Vec<(Locator, f64)>,
    /// The convexity adjustment of each rate-future pillar that has one, by
    /// the pillar's locator, as a decimal rate: the curve fits the futures
    /// rate less it. Empty on a strip that states none; a locator with no
    /// entry here is solved at an adjustment of zero.
    pub convexity: Vec<(Locator, f64)>,
}

/// One FX spot as a source publishes it, in either orientation.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FxSpot {
    /// The pair as quoted.
    pub pair: CurrencyPair,
    /// Quote units per one base.
    pub rate: f64,
    /// The date the spot was observed.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub observed: Date,
}

/// One equity's quoted spot as a source publishes it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EquitySpotMark {
    /// The equity, by name.
    pub name: String,
    /// The quoted spot.
    pub price: f64,
    /// The date the spot was observed.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub observed: Date,
}

/// One listed future's quoted price as a source publishes it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FuturePriceMark {
    /// The contract.
    pub contract: ListedFutureId,
    /// The quoted price, per 100 face.
    pub price: f64,
    /// The date the price was observed.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub observed: Date,
}

/// One security's quote as a source publishes it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BondQuoteMark {
    /// The security, by its canonical identifier or an alias.
    pub id: String,
    /// The quoted number: a price per 100 face, or a yield or spread as a
    /// decimal.
    pub value: f64,
    /// What the number measures.
    pub measure: crate::statics::securities::BondMeasure,
    /// The date the quote was observed.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub observed: Date,
}

/// How one credit quote is stated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CreditQuoteKind {
    /// A par spread, as a decimal: the running coupon a contract with no
    /// upfront is worth nothing at.
    Spread,
    /// A quoted (conventional) spread, as a decimal, against the ladder's
    /// running coupon: the flat spread the market quotes a standard contract
    /// at. A fetch converts it to the upfront that contract trades at — on
    /// the flat hazard at which a contract struck at the quote is worth
    /// nothing — and solves the curve from that upfront, which is what the
    /// pinned ladder then holds.
    Quoted,
    /// An upfront, as a fraction of notional, against the ladder's running
    /// coupon: positive where the protection buyer pays.
    Upfront,
}

crate::core::vocabulary::impl_vocabulary! {
    CreditQuoteKind, "credit quote kind";
    Spread  => "spread";
    Quoted  => "quoted";
    Upfront => "upfront";
}

/// One credit curve as a source publishes it: a ladder of CDS quotes, the
/// recovery they assume and, for upfronts and quoted spreads, the running
/// coupon they are quoted against. The source chooses the tenors.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CreditQuotes {
    /// The curve, by its full identity.
    pub credit: CreditCurveId,
    /// The date the ladder was observed.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub observed: Date,
    /// The recovery the quotes assume, in `[0, 1)`.
    pub recovery: f64,
    /// The running coupon the upfronts and quoted spreads are quoted
    /// against, as a decimal: required where any entry is either.
    pub coupon: Option<f64>,
    /// Each tenor's quote, tenors in whole months or years and strictly
    /// increasing: a par or quoted spread as a decimal, an upfront as a
    /// fraction of notional.
    pub entries: Vec<(Period, f64, CreditQuoteKind)>,
}

/// One FX vol surface as a source publishes it: the numbers the interbank
/// market quotes for the pair, each under its tenor and quote name. The
/// pair's FX vol template gives them their meaning — the dates, the delta,
/// the butterfly form — so the source states none of it. The source chooses
/// the tenors; a tenor beyond the template's reach is refused.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FxVolQuotes {
    /// The pair, as its FX vol template states it.
    pub pair: CurrencyPair,
    /// The date the quotes were observed.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub observed: Date,
    /// Each quote: its tenor, its name, and its value as a decimal vol (a
    /// risk reversal and a butterfly as decimal vol differences).
    pub entries: Vec<(Period, FxVolQuote, f64)>,
}

/// What a source answered: strips, fixings, spots, marks, bond quotes,
/// credit quotes and FX vol quotes.
/// Anything a demand names and this does not carry is a gap. Every list defaults to empty, so a
/// source states only the families it serves:
/// `MarketData { strips, ..Default::default() }`.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MarketData {
    /// The strips held.
    pub strips: Vec<StripQuotes>,
    /// The fixings held, as `(series, date, value)`.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub fixings: Vec<(String, Date, f64)>,
    /// The spots held.
    pub fx: Vec<FxSpot>,
    // --- Scalar marks ---
    /// The equity spots held.
    pub equity_spots: Vec<EquitySpotMark>,
    /// The listed-future prices held.
    pub future_prices: Vec<FuturePriceMark>,
    // --- Bond quotes ---
    /// The bond quotes held.
    pub bond_quotes: Vec<BondQuoteMark>,
    // --- Credit ---
    /// The credit ladders held.
    pub credit: Vec<CreditQuotes>,
    // --- FX vol surfaces ---
    /// The FX vol quotes held, one entry per pair.
    pub fx_vols: Vec<FxVolQuotes>,
}

// --- Errors ----------------------------------------------------------------------

/// A source itself failed — distinct from a gap, which is a key it does not
/// hold.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SourceError {
    /// The source raised: transport, authentication, a vendor error.
    Source {
        /// The source, by name.
        source: String,
        /// What it said.
        message: String,
    },
    /// The source answered something that is not market data.
    Malformed {
        /// The source, by name.
        source: String,
        /// What was wrong.
        detail: String,
    },
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SourceError::Source { source, message } => {
                write!(f, "source {source} failed: {message}")
            }
            SourceError::Malformed { source, detail } => {
                write!(f, "source {source} answered malformed data: {detail}")
            }
        }
    }
}

impl std::error::Error for SourceError {}

/// One thing a snapshot needed and did not get.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Gap {
    /// A strip the source did not publish, or published empty.
    Strip(StripKey),
    /// A fixing the source did not hold.
    Fixing {
        /// The series.
        series: String,
        /// The fixing date.
        date: Date,
    },
    /// A spot the source did not hold, in either orientation.
    Fx(String),
    /// A curve no recipe builds.
    Unresolved(Unresolved),
    /// An equity spot the source did not hold, by the equity's name.
    EquitySpot(String),
    /// A listed future's price the source did not hold.
    FuturePrice(ListedFutureId),
    /// A bond quote the source did not hold, by the security's identifier.
    BondQuote(String),
    /// A credit curve the source did not answer, or answered with no quote.
    Credit(CreditCurveId),
    /// An FX vol surface the source did not answer, or answered with no
    /// tenor carrying ATM and the 25-delta risk reversal and butterfly; by
    /// its pair.
    FxVol(String),
}

impl fmt::Display for Gap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Gap::Strip(key) => write!(f, "strip {key}"),
            Gap::Fixing { series, date } => write!(f, "fixing {series} {date}"),
            Gap::Fx(pair) => write!(f, "fx {pair}"),
            Gap::Unresolved(u) => write!(f, "unresolved {} ({})", u.curve, u.reason),
            Gap::EquitySpot(name) => write!(f, "equity_spot {name}"),
            Gap::FuturePrice(contract) => write!(f, "future_price {contract}"),
            Gap::BondQuote(id) => write!(f, "bond_quote {id}"),
            Gap::Credit(credit) => write!(f, "credit {credit}"),
            Gap::FxVol(pair) => write!(f, "fx_vol {pair}"),
        }
    }
}

/// Why a snapshot built no market.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum SnapshotError {
    /// What the demand named and the data did not carry — every one of them.
    Gaps(Vec<Gap>),
    /// A strip, spot or mark observed after the market's `as_of`.
    FromTheFuture {
        /// The strip's template, the spot's pair, or the mark as
        /// `equity_spot NAME` / `future_price CONTRACT`.
        what: String,
        /// When it says it was observed.
        observed: Date,
        /// The market's date.
        as_of: Date,
    },
    /// The source failed.
    Source(SourceError),
    /// A recipe the source supplied was refused.
    Recipe(RecipeSpecError),
    /// The data arrived and a curve still did not solve.
    Calibration {
        /// The key whose recipe was being solved.
        key: CollateralSpec,
        /// Why.
        error: Box<CalibrationError>,
    },
    /// A credit ladder arrived and its survival curve still did not solve.
    Credit {
        /// The credit curve being solved.
        credit: CreditCurveId,
        /// Why.
        error: Box<CalibrationError>,
    },
    /// The book could not state its demand.
    Pricing(PricingError),
    /// The data does not form a market (a fixing printed twice, two values).
    Malformed(String),
    /// A key a fetch was asked for that names no input a source serves.
    Key(MarketKeyError),
    /// A security a keyed fetch needed was not filled from the security
    /// source: not answered, refused, or the source failed.
    Securities(super::security_source::SecurityFillError),
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SnapshotError::Gaps(gaps) => {
                write!(f, "the source left {} gap(s): ", gaps.len())?;
                let listed: Vec<String> = gaps.iter().map(ToString::to_string).collect();
                f.write_str(&listed.join("; "))
            }
            SnapshotError::FromTheFuture {
                what,
                observed,
                as_of,
            } => write!(
                f,
                "{what} is stamped {observed}, after the market's as-of {as_of}"
            ),
            SnapshotError::Source(e) => e.fmt(f),
            SnapshotError::Recipe(e) => e.fmt(f),
            SnapshotError::Calibration { key, error } => {
                write!(
                    f,
                    "the {key} curves did not solve from the fetched strips: {error}"
                )
            }
            SnapshotError::Credit { credit, error } => {
                write!(
                    f,
                    "the {credit} credit curve did not solve from the fetched quotes: {error}"
                )
            }
            SnapshotError::Pricing(e) => e.fmt(f),
            SnapshotError::Malformed(detail) => {
                write!(f, "the fetched data is malformed: {detail}")
            }
            SnapshotError::Key(e) => e.fmt(f),
            SnapshotError::Securities(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for SnapshotError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Source(error) => Some(error),
            Self::Recipe(error) => Some(error),
            Self::Pricing(error) => Some(error),
            Self::Key(error) => Some(error),
            Self::Securities(error) => Some(error),
            Self::Calibration { error, .. } | Self::Credit { error, .. } => Some(error.as_ref()),
            _ => None,
        }
    }
}

impl From<SourceError> for SnapshotError {
    fn from(e: SourceError) -> Self {
        SnapshotError::Source(e)
    }
}

// --- The fold --------------------------------------------------------------------

/// The two currencies as the pair a demand lists their spot under — its
/// conventional quotation: the higher-ranked currency is the base (`EURUSD`,
/// `GBPUSD`, `USDJPY`); a currency ranked nowhere quotes against USD with USD
/// as base (`USDKRW`), and two unranked currencies take the alphabetically
/// first as base. The order the two are given in does not matter.
///
/// What a source keying its spots by pair asks before a demand exists: a key
/// spelled the other way round is one no demand ever names.
#[must_use]
pub fn conventional_pair(a: Currency, b: Currency) -> CurrencyPair {
    const RANK: [&str; 11] = [
        "EUR", "GBP", "AUD", "NZD", "USD", "CAD", "CHF", "NOK", "SEK", "DKK", "JPY",
    ];
    let rank = |c: Currency| RANK.iter().position(|r| *r == c.code());
    let a_first = match (rank(a), rank(b)) {
        (Some(x), Some(y)) => x < y,
        (Some(x), None) => x <= 4,
        (None, Some(y)) => y > 4,
        (None, None) => a.code() < b.code(),
    };
    if a_first {
        CurrencyPair::new(a, b)
    } else {
        CurrencyPair::new(b, a)
    }
}

fn pair_order(p: CurrencyPair) -> (String, String) {
    (p.base.code().to_owned(), p.quote.code().to_owned())
}

/// A demand being folded: each family as a set, so it comes out sorted and
/// de-duplicated.
#[derive(Default)]
struct Fold {
    keys: BTreeSet<CollateralSpec>,
    strips: BTreeSet<StripKey>,
    fixings: BTreeSet<(String, Date)>,
    fx: BTreeMap<(String, String), CurrencyPair>,
    unresolved: BTreeSet<Unresolved>,
    out_of_scope: BTreeSet<String>,
    equity_spots: BTreeSet<String>,
    future_prices: BTreeSet<ListedFutureId>,
    bond_quotes: BTreeSet<String>,
    credit: BTreeSet<CreditCurveId>,
    fx_vols: BTreeMap<(String, String), CurrencyPair>,
}

impl Fold {
    fn into_demand(self, as_of: Date, reporting: Option<Currency>) -> Demand {
        // Own-collateral keys first, so a cross key's peers are built before it.
        let (own, cross): (Vec<CollateralSpec>, Vec<CollateralSpec>) = self
            .keys
            .into_iter()
            .partition(CollateralSpec::is_own_collateral);
        Demand {
            as_of,
            reporting,
            keys: own.into_iter().chain(cross).collect(),
            strips: self.strips.into_iter().collect(),
            fixings: self.fixings.into_iter().collect(),
            fx: self.fx.into_values().collect(),
            unresolved: self.unresolved.into_iter().collect(),
            out_of_scope: self.out_of_scope.into_iter().collect(),
            equity_spots: self.equity_spots.into_iter().collect(),
            future_prices: self.future_prices.into_iter().collect(),
            bond_quotes: self.bond_quotes.into_iter().collect(),
            credit: self.credit.into_iter().collect(),
            fx_vols: self.fx_vols.into_values().collect(),
        }
    }
}

impl Fold {
    /// Everything `demand` asks for joined to the fold.
    fn joining(mut self, demand: &Demand) -> Self {
        self.keys.extend(demand.keys.iter().cloned());
        self.strips.extend(demand.strips.iter().cloned());
        self.fixings.extend(demand.fixings.iter().cloned());
        self.fx
            .extend(demand.fx.iter().map(|pair| (pair_order(*pair), *pair)));
        self.unresolved.extend(demand.unresolved.iter().cloned());
        self.out_of_scope
            .extend(demand.out_of_scope.iter().cloned());
        self.equity_spots
            .extend(demand.equity_spots.iter().cloned());
        self.future_prices
            .extend(demand.future_prices.iter().cloned());
        self.bond_quotes.extend(demand.bond_quotes.iter().cloned());
        self.credit.extend(demand.credit.iter().cloned());
        self.fx_vols
            .extend(demand.fx_vols.iter().map(|pair| (pair_order(*pair), *pair)));
        self
    }
}

impl Demand {
    /// This demand and `other` as one, sorted and de-duplicated as a demand
    /// is, at `other`'s date and in its reporting currency where it has one.
    #[must_use]
    pub(crate) fn merged(&self, other: &Demand) -> Demand {
        Fold::default()
            .joining(self)
            .joining(other)
            .into_demand(other.as_of, other.reporting.or(self.reporting))
    }

    /// A demand for the quotes of `ids` alone, as of `as_of`.
    pub(crate) fn of_bond_quotes(as_of: Date, ids: impl IntoIterator<Item = String>) -> Self {
        let mut fold = Fold::default();
        fold.bond_quotes.extend(ids);
        fold.into_demand(as_of, None)
    }
}

impl MarketContext {
    /// What `book` needs from outside to price on this market — see the
    /// [module notes](self).
    ///
    /// A curve this market already holds is not demanded; a spot, fixing,
    /// equity spot or future price it already holds is not either. A credit
    /// curve it lacks is demanded by its identity, with the discount curve of
    /// the curve's currency, and its recovery is not listed as out of scope:
    /// the answer carries it. A security spread it lacks demands the
    /// security's bond quote where it holds a security under that key, and is
    /// listed as unresolved where it holds none.
    ///
    /// A book that reports in another currency than a trade's demands the
    /// pair's spot and the reporting currency's discount curve: the book
    /// converts at today's rate, the quoted spot carried back from its
    /// settlement on both currencies' curves. The curve is not demanded where
    /// the market holds it, on its own collateral or under the trade's.
    ///
    /// A curve no recipe builds is listed under [`Demand::unresolved`] rather
    /// than refused, so a snapshot names it with every other gap.
    ///
    /// # Errors
    /// [`PricingError`] where a trade cannot state its risk factors, or the
    /// book spans currencies without declaring one to report in.
    pub fn demand(&self, book: &Book) -> Result<Demand, PricingError> {
        let as_of = self.reference_date();
        let reporting = book.reporting_currency()?;
        let mut keys: BTreeSet<CollateralSpec> = BTreeSet::new();
        let mut strips: BTreeSet<StripKey> = BTreeSet::new();
        let mut fixings: BTreeSet<(String, Date)> = BTreeSet::new();
        let mut fx: BTreeMap<(String, String), CurrencyPair> = BTreeMap::new();
        let mut unresolved: BTreeSet<Unresolved> = BTreeSet::new();
        let mut out_of_scope: BTreeSet<String> = BTreeSet::new();
        let mut equity_spots: BTreeSet<String> = BTreeSet::new();
        let mut future_prices: BTreeSet<ListedFutureId> = BTreeSet::new();
        let mut bond_quotes: BTreeSet<String> = BTreeSet::new();
        let mut credit: BTreeSet<CreditCurveId> = BTreeSet::new();
        let mut fx_vols: BTreeMap<(String, String), CurrencyPair> = BTreeMap::new();

        let mut want_fx = |a: Currency, b: Currency| self.want_fx(&mut fx, a, b);

        for trade in book.trades() {
            let factors = trade.risk_factors()?;
            if let Some((a, b)) = converted_pair(&factors) {
                want_fx(a, b);
            }
            for (_, curve) in factors.curves() {
                match &curve {
                    CurveId::Discount(key) => {
                        if self.curve(&curve).is_none() {
                            self.demand_key(
                                key,
                                &mut keys,
                                &mut strips,
                                &mut unresolved,
                                &mut want_fx,
                            );
                        }
                    }
                    CurveId::Projection(index) => {
                        if self.curve(&curve).is_none() {
                            self.demand_projection(index, &mut keys, &mut strips, &mut unresolved);
                        }
                    }
                    CurveId::SecuritySpread(key) => {
                        // A spread the market pins is read as it is; one it
                        // lacks is derived from the security's quote.
                        if self.curve(&curve).is_none() {
                            self.demand_quote(key, &mut bond_quotes, &mut unresolved);
                        }
                    }
                    CurveId::Credit(id) => {
                        if !self.holds_term(&curve) {
                            self.demand_credit(
                                id,
                                &mut credit,
                                &mut keys,
                                &mut strips,
                                &mut unresolved,
                                &mut want_fx,
                            );
                        }
                    }
                    other => {
                        out_of_scope.insert(other.to_string());
                    }
                }
            }
            let vol_served = self.demand_fx_vol(&factors, &mut fx_vols);
            for label in out_of_scope_inputs(&factors, &credit, vol_served) {
                out_of_scope.insert(label);
            }
            self.demand_marks(&factors, &mut equity_spots, &mut future_prices);
            self.demand_fixings(trade.instrument.fixings_needed(as_of), &mut fixings);
            if let Some(reporting) = reporting {
                let currency = trade.instrument.currency();
                want_fx(currency, reporting);
                if currency != reporting {
                    // The collateral the book converts this trade under, read
                    // off its discount key as the valuation reads it.
                    let collateral = factors
                        .discount
                        .collateral_ccy()
                        .and_then(|ccy| ccy.parse().ok())
                        .unwrap_or(currency);
                    self.demand_reporting_curve(
                        reporting,
                        collateral,
                        &mut keys,
                        &mut strips,
                        &mut unresolved,
                        &mut want_fx,
                    );
                }
            }
        }

        Ok(Fold {
            keys,
            strips,
            fixings,
            fx,
            unresolved,
            out_of_scope,
            equity_spots,
            future_prices,
            bond_quotes,
            credit,
            fx_vols,
        }
        .into_demand(as_of, reporting))
    }

    /// Demands the FX vol surface `factors` reads, where a template is
    /// registered for its pair and the market lacks it, and says whether the
    /// surface is served: one on a pair with a template is, demanded or held,
    /// and is not out of scope.
    fn demand_fx_vol(
        &self,
        factors: &super::context::RiskFactors<'_>,
        fx_vols: &mut BTreeMap<(String, String), CurrencyPair>,
    ) -> bool {
        factors.fx_vol.is_some_and(|pair| {
            let Some(template) = crate::statics::templates::fx_vol::for_pair(pair) else {
                return false;
            };
            self.want_fx_vol(fx_vols, template.pair(), pair);
            true
        })
    }

    /// Demands the FX vol surface of `template_pair` — the pair its template
    /// states — where this market holds one neither under it nor under
    /// `declared`, the pair a trade read it under.
    fn want_fx_vol(
        &self,
        fx_vols: &mut BTreeMap<(String, String), CurrencyPair>,
        template_pair: CurrencyPair,
        declared: CurrencyPair,
    ) {
        let held = [template_pair, declared, declared.inverse()]
            .into_iter()
            .any(|p| self.fx_vols(p).is_ok());
        if !held {
            fx_vols.insert(pair_order(template_pair), template_pair);
        }
    }

    /// Demands the scalar marks `factors` reads that this market pins none
    /// of: each equity's spot and the listed future's price.
    fn demand_marks(
        &self,
        factors: &super::context::RiskFactors<'_>,
        equity_spots: &mut BTreeSet<String>,
        future_prices: &mut BTreeSet<ListedFutureId>,
    ) {
        for name in factors.equity_spots.unwrap_or_default() {
            if self.equity_spot(name).is_none() {
                equity_spots.insert(name.clone());
            }
        }
        if let Some(contract) = factors.future_price
            && self.future_price(contract).is_none()
        {
            future_prices.insert(contract.clone());
        }
    }

    /// Demands each of `needed` this market must ask for: a print it has not
    /// seen, or one it learnt by a fetch on an earlier date, which may since
    /// have been restated. A print pinned by hand, or learnt today, is not
    /// asked again.
    fn demand_fixings(
        &self,
        needed: impl IntoIterator<Item = (String, Date)>,
        fixings: &mut BTreeSet<(String, Date)>,
    ) {
        let as_of = self.reference_date();
        for (series, date) in needed {
            if self.try_fixing(&series, date).is_none()
                || self.fixing_history().learnt_before(&series, date, as_of)
            {
                fixings.insert((series, date));
            }
        }
    }

    /// Demands the credit curve `id` and the discount curve its ladder is
    /// solved on: the own-collateral curve of the curve's currency — the
    /// name's, or the index family's. An index whose family is not registered
    /// has no standard contract to solve, and is listed as unresolved.
    fn demand_credit(
        &self,
        id: &CreditCurveId,
        credit: &mut BTreeSet<CreditCurveId>,
        keys: &mut BTreeSet<CollateralSpec>,
        strips: &mut BTreeSet<StripKey>,
        unresolved: &mut BTreeSet<Unresolved>,
        want_fx: &mut impl FnMut(Currency, Currency),
    ) {
        let currency = match credit_currency(id) {
            Ok(currency) => currency,
            Err(reason) => {
                unresolved.insert(Unresolved {
                    curve: CurveId::Credit(id.clone()),
                    reason,
                });
                return;
            }
        };
        credit.insert(id.clone());
        let own = CollateralSpec::Currency(currency);
        if self.curve(&CurveId::Discount(own.clone())).is_none() {
            self.demand_key(&own, keys, strips, unresolved, want_fx);
        }
    }

    /// Demands the quote behind the security spread `key`: the spread a quote
    /// derives is pinned under the security's canonical identifier, so only a
    /// key that is one is served by a quote. Any other key is listed as
    /// unresolved, naming it.
    fn demand_quote(
        &self,
        key: &str,
        quotes: &mut BTreeSet<String>,
        unresolved: &mut BTreeSet<Unresolved>,
    ) {
        let reason = match self.securities().canonical(key) {
            Some(canonical) if canonical == key => {
                quotes.insert(key.to_owned());
                return;
            }
            Some(canonical) => format!(
                "{key} is an alias of {canonical}; a quote's spread is pinned under the \
                 canonical identifier, so declare that as the spread key"
            ),
            None => format!("no security is held under {key}"),
        };
        unresolved.insert(Unresolved {
            curve: CurveId::SecuritySpread(key.to_owned()),
            reason,
        });
    }

    /// Demands the spot between `a` and `b`, in conventional quotation, where
    /// this market holds it in neither orientation.
    fn want_fx(&self, fx: &mut BTreeMap<(String, String), CurrencyPair>, a: Currency, b: Currency) {
        if a != b {
            let pair = conventional_pair(a, b);
            if self.fx_rate(pair).is_none() && self.fx_rate(pair.inverse()).is_none() {
                fx.insert(pair_order(pair), pair);
            }
        }
    }

    /// Demands the discount curve a value is carried into `reporting` on, for
    /// a trade converted under `collateral`.
    ///
    /// A book converts at today's rate: the quoted spot carried back from the
    /// pair's settlement on both currencies' discount curves. The trade's own
    /// currency always has its curve — the trade discounts on it. The
    /// reporting currency has one only where some trade happens to discount
    /// in it, so it is demanded here.
    ///
    /// This mirrors the lookup the valuation makes (`curve_under` in
    /// `trading.rs`), in the same order: `reporting` under `collateral` where
    /// the market holds that curve, otherwise `reporting` on its own
    /// collateral. Nothing is demanded where either is held; otherwise the
    /// own-collateral key is, because one recipe always builds it. The two
    /// must change together.
    fn demand_reporting_curve(
        &self,
        reporting: Currency,
        collateral: Currency,
        keys: &mut BTreeSet<CollateralSpec>,
        strips: &mut BTreeSet<StripKey>,
        unresolved: &mut BTreeSet<Unresolved>,
        want_fx: &mut impl FnMut(Currency, Currency),
    ) {
        if reporting != collateral
            && self.holds_term(&CurveId::Discount(CollateralSpec::under_csa(
                reporting, collateral,
            )))
        {
            return;
        }
        let own = CollateralSpec::Currency(reporting);
        if self.curve(&CurveId::Discount(own.clone())).is_none() {
            self.demand_key(&own, keys, strips, unresolved, want_fx);
        }
    }

    /// Demands the strips `key`'s recipe names, and — for a cross key — the
    /// pair and the own keys its segments read.
    fn demand_key(
        &self,
        key: &CollateralSpec,
        keys: &mut BTreeSet<CollateralSpec>,
        strips: &mut BTreeSet<StripKey>,
        unresolved: &mut BTreeSet<Unresolved>,
        want_fx: &mut impl FnMut(Currency, Currency),
    ) {
        if keys.contains(key) {
            return;
        }
        let curve = CurveId::Discount(key.clone());
        let Some(recipe) = self.try_recipe(key) else {
            unresolved.insert(Unresolved {
                curve,
                reason: "no recipe builds it".to_owned(),
            });
            return;
        };
        if let Some(via) = recipe.discount_via() {
            // Built from its three sources at pricing: demand those, and
            // declare the key once they are calibrated.
            keys.insert(key.clone());
            for source in crate::statics::recipes::triangulated_sources(key, via)
                .into_iter()
                .flatten()
            {
                if self.curve(&CurveId::Discount(source.clone())).is_none() {
                    self.demand_key(&source, keys, strips, unresolved, want_fx);
                }
            }
            return;
        }
        keys.insert(key.clone());
        for template in recipe
            .discount()
            .iter()
            .map(|s| s.template.clone())
            .chain(recipe.windows().iter().map(|w| w.template.clone()))
        {
            strips.insert(StripKey {
                key: key.clone(),
                template,
            });
        }
        if !key.is_own_collateral()
            && let Some((cashflow, collateral)) = key.parts()
            && let (Ok(cashflow), Ok(collateral)) =
                (cashflow.parse::<Currency>(), collateral.parse::<Currency>())
        {
            want_fx(cashflow, collateral);
            // Every cross segment reads the collateral currency's discount; a
            // basis or fixed-float swap also projects the cashflow currency's
            // index, so it reads that currency's own curves too. FX swaps and
            // NDFs read the collateral side alone.
            let projects_cashflow = recipe
                .discount()
                .iter()
                .any(|s| matches!(s.role, Role::Basis | Role::FixedFloatXccy));
            let peers: &[Currency] = if projects_cashflow {
                &[cashflow, collateral]
            } else {
                &[collateral]
            };
            for &peer in peers {
                let own = CollateralSpec::Currency(peer);
                if self.curve(&CurveId::Discount(own.clone())).is_none() {
                    self.demand_key(&own, keys, strips, unresolved, want_fx);
                }
            }
        }
    }

    /// Demands the strip that marks projection `index`: the own-collateral
    /// recipe whose swap template — a par-swap segment or an own strip —
    /// floats on the index, or whose basis strip solves it, with the
    /// projection the basis is quoted against. A curve is pinned under the index its calibration instruments'
    /// instruments carry, so that, and not a recipe's label for the index, is
    /// what identifies the strip. The recipe's discount is demanded with it:
    /// a projection solves over its currency's discount.
    fn demand_projection(
        &self,
        index: &str,
        keys: &mut BTreeSet<CollateralSpec>,
        strips: &mut BTreeSet<StripKey>,
        unresolved: &mut BTreeSet<Unresolved>,
    ) {
        use crate::statics::templates::{AnyTemplate, registry};
        // An NDS strip marks the index its local swap floats on (KRW-CD-NDS
        // marks KRW-CD-3M), so it floats on that index here too.
        let floats_on = |code: &str| {
            registry::lookup(code)
                .and_then(|t| match t {
                    AnyTemplate::Nds(n) => crate::products::swap_index_code(&n.swap),
                    t => crate::products::swap_index_code(&t),
                })
                .is_some_and(|i| i.eq_ignore_ascii_case(index))
        };
        let owner = self
            .recipe_keys()
            .into_iter()
            .filter(CollateralSpec::is_own_collateral)
            .find_map(|key| {
                let recipe = self.try_recipe(&key)?;
                if recipe.discount_via().is_some() {
                    return None;
                }
                // A swap strip floating on the index, or a basis strip solving
                // it, with the other leg's index the basis is quoted against.
                let own = recipe.projection_indices().find_map(|i| {
                    let code = recipe.own_strip(i)?;
                    match recipe.basis_legs(i) {
                        Some((solved, peer)) => solved
                            .eq_ignore_ascii_case(index)
                            .then(|| (code.to_owned(), Some(peer))),
                        None => floats_on(code).then(|| (code.to_owned(), None)),
                    }
                });
                let on_discount = recipe.discount().iter().any(|s| floats_on(&s.template));
                (own.is_some() || on_discount).then_some((key, own))
            });
        let Some((key, own)) = owner else {
            unresolved.insert(Unresolved {
                curve: CurveId::Projection(index.to_owned()),
                reason: "no recipe has a swap template floating on it".to_owned(),
            });
            return;
        };
        // The discount first: `demand_key` asks nothing of a key already
        // listed, and the own strip below lists it.
        if self.curve(&CurveId::Discount(key.clone())).is_none() {
            self.demand_key(&key, keys, strips, unresolved, &mut |_, _| {});
        }
        if let Some((template, peer)) = own {
            strips.insert(StripKey {
                key: key.clone(),
                template,
            });
            keys.insert(key.clone());
            // A basis is solved over the other leg's curve: demand that too,
            // unless the market holds it. A recipe's basis is never another
            // basis's peer, so this goes one level deep.
            if let Some(peer) = peer
                && self.curve(&CurveId::Projection(peer.clone())).is_none()
            {
                self.demand_projection(&peer, keys, strips, unresolved);
            }
        }
    }

    /// This market with what `data` carries of `demand` built in: spots, then
    /// fixings, then equity spots and future prices, then every
    /// own-collateral curve, then every cross curve, then every credit curve
    /// and every bond quote over those curves — or, where anything demanded
    /// is missing, no market and every gap named.
    ///
    /// The receiver is unchanged. Spots, fixings and marks join those it
    /// already holds. A strip that arrived but does not solve is a
    /// [`SnapshotError::Calibration`], not a gap: the source answered.
    ///
    /// # Errors
    /// [`SnapshotError`] as above, or for a strip, spot or mark stamped after
    /// `as_of`.
    pub fn with_market_data(
        &self,
        demand: &Demand,
        data: &MarketData,
    ) -> Result<MarketContext, SnapshotError> {
        self.with_market_data_using(demand, data, &CalibrationOptions::default())
    }

    /// [`with_market_data`](Self::with_market_data) solving every curve under
    /// `options`.
    ///
    /// # Errors
    /// As [`with_market_data`](Self::with_market_data).
    pub fn with_market_data_using(
        &self,
        demand: &Demand,
        data: &MarketData,
        options: &CalibrationOptions,
    ) -> Result<MarketContext, SnapshotError> {
        // A quote answered under an alias is the canonical security's quote.
        let canonical = self.canonical_quotes(data);
        let data = canonical.as_ref();
        refuse_future_stamps(data, self.reference_date())?;
        check_credit_quotes(data)?;
        let gaps = gaps_in(demand, data);
        if !gaps.is_empty() {
            return Err(SnapshotError::Gaps(gaps));
        }
        let mut market = self.with_observed(data)?.with_fetched_merged(data);

        // An NDS strip marks its index's projection against the settlement
        // discount and the offshore discount, both held: a cross key and,
        // often, another currency's own key. Its quotes are solved once every
        // key is built, in a second pass, rather than with the rest of its
        // recipe.
        let mut deferred: Vec<(CollateralSpec, QuoteSheet)> = Vec::new();
        for key in &demand.keys {
            let (sheet, nds_sheet) = key_sheets(demand, data, key)?;
            if !nds_sheet.entries().is_empty() {
                deferred.push((key.clone(), nds_sheet));
            }
            if sheet.entries().is_empty() {
                continue;
            }
            market = calibrate_recipe(&market, key, &sheet, options)
                .map(|(m, _solves)| m)
                .map_err(|error| SnapshotError::Calibration {
                    key: key.clone(),
                    error: Box::new(error),
                })?;
        }
        for (key, sheet) in &deferred {
            market = calibrate_recipe(&market, key, sheet, options)
                .map(|(m, _solves)| m)
                .map_err(|error| SnapshotError::Calibration {
                    key: key.clone(),
                    error: Box::new(error),
                })?;
        }
        // Triangulated keys calibrate nothing: each is declared over the
        // sources the loop above built, and composed from them at pricing.
        for key in &demand.keys {
            let Some(via) = self
                .try_recipe(key)
                .and_then(|r| r.discount_via().map(str::to_owned))
            else {
                continue;
            };
            let currencies = key
                .parts()
                .and_then(|(c, k)| Some((c.parse().ok()?, k.parse().ok()?, via.parse().ok()?)));
            let Some((currency, collateral, hub)) = currencies else {
                return Err(SnapshotError::Malformed(format!(
                    "{key} is triangulated via {via}, which names no currency triangle"
                )));
            };
            market = market
                .with_discount_via(currency, hub, collateral)
                .map_err(|e| SnapshotError::Malformed(e.to_string()))?;
        }
        // Credit ladders: each survival curve is solved over the discount
        // curve of its own currency, built above.
        for (quotes, solved) in data
            .credit
            .iter()
            .zip(market.solved_credit_ladders(&data.credit, options))
        {
            market =
                market.with_credit_curve(quotes.credit.clone(), solved?, Some(quotes.recovery));
        }
        // FX vol surfaces: dated and given meaning by their templates. They
        // read no curve, so any place after the spots would do.
        for pair in &demand.fx_vols {
            if let Some(quotes) = held_fx_vols(data, *pair) {
                market = market.with_fx_vol_quotes(quotes)?;
            }
        }
        // Bond quotes last: each spread is solved over the curves built above.
        for quote in &data.bond_quotes {
            market = market
                .with_bond_quote(&quote.id, quote.value, quote.measure)
                .map_err(SnapshotError::Pricing)?;
        }
        Ok(market)
    }

    /// This market with the credit curve `quotes` solves pinned, under the
    /// default calibration options. See
    /// [`with_credit_quotes_using`](Self::with_credit_quotes_using).
    ///
    /// # Errors
    /// As [`with_credit_quotes_using`](Self::with_credit_quotes_using).
    pub fn with_credit_quotes(
        &self,
        quotes: &CreditQuotes,
    ) -> Result<MarketContext, SnapshotError> {
        self.with_credit_quotes_using(quotes, &CalibrationOptions::default())
    }

    /// This market with the survival curve `quotes` implies pinned under its
    /// identity, with the stated recovery and the ladder it was solved from —
    /// the build a fetch runs for each credit curve a source answers, callable
    /// with a ladder in hand and no source.
    ///
    /// One calibration instrument per entry, each the standard contract of the identity at that
    /// tenor on this market's date: the identity's own seniority and clause
    /// for a name, the series' own maturity for an index. A par spread is the
    /// contract struck at it; an upfront is the contract at the ladder's
    /// coupon against that upfront; a quoted spread is first converted to the
    /// upfront of the contract at the ladder's coupon
    /// ([`quoted_to_upfront`](Self::quoted_to_upfront)) and its calibration instrument is that
    /// upfront's, so **the pinned ladder holds upfronts** for quoted entries
    /// and a quote scenario moves those. The curve is solved on the
    /// own-collateral discount curve of the curve's currency, which this
    /// market must hold, and replaces any curve held under the identity.
    ///
    /// # Errors
    /// [`SnapshotError::Malformed`] naming the curve where the ladder states
    /// no curve (see [`CreditQuotes`]), a tenor's contract has matured, or
    /// the market does not hold the currency's discount curve;
    /// [`SnapshotError::Credit`] where the ladder does not solve.
    pub fn with_credit_quotes_using(
        &self,
        quotes: &CreditQuotes,
        options: &CalibrationOptions,
    ) -> Result<MarketContext, SnapshotError> {
        self.clone().pinning_credit_quotes(quotes, options)
    }

    /// [`with_credit_quotes`](Self::with_credit_quotes) on a market the
    /// caller gives up: the curve is pinned on the receiver, where a build
    /// of many names would otherwise copy the growing market once per name.
    fn pinning_credit_quotes(
        self,
        quotes: &CreditQuotes,
        options: &CalibrationOptions,
    ) -> Result<MarketContext, SnapshotError> {
        let solved = self.solved_credit_quotes(quotes, options)?;
        Ok(self.with_credit_curve(quotes.credit.clone(), solved, Some(quotes.recovery)))
    }

    /// The curve each of `ladders` solves on this market, in their order:
    /// what [`with_credit_quotes`](Self::with_credit_quotes) pins for each.
    ///
    /// A ladder reads this market's discount curve, fixings and spots and
    /// no other credit curve, so the ladders are independent and are solved
    /// on as many threads as the machine offers. Each curve is the one a
    /// solve on the calling thread returns: threads decide where a ladder
    /// is solved, not what it solves to. A caller differentiating through
    /// the build, with a recording open on its thread, solves them in turn
    /// there, as the size of a ladder's Jacobian pass depends on that
    /// recording.
    fn solved_credit_ladders(
        &self,
        ladders: &[CreditQuotes],
        options: &CalibrationOptions,
    ) -> Vec<Result<crate::calibration::CalibratedSurvival, SnapshotError>> {
        /// Fewer ladders than this per thread and starting it costs more
        /// than it saves: a six-tenor ladder solves in about 0.2 ms.
        const LADDERS_PER_WORKER: usize = 4;
        let workers = if crate::qad::Tape::<f64>::get_active().is_some() {
            1
        } else {
            std::thread::available_parallelism()
                .map_or(1, std::num::NonZero::get)
                .min(ladders.len() / LADDERS_PER_WORKER)
                .max(1)
        };
        if workers == 1 {
            return ladders
                .iter()
                .map(|quotes| self.solved_credit_quotes(quotes, options))
                .collect();
        }
        // Ladders are claimed one at a time from one counter, and each
        // result is placed by its ladder's position.
        let next = std::sync::atomic::AtomicUsize::new(0);
        let run = || {
            let mut done = Vec::new();
            loop {
                let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(quotes) = ladders.get(at) else {
                    return done;
                };
                done.push((at, self.solved_credit_quotes(quotes, options)));
            }
        };
        let mut solved: Vec<Option<_>> = ladders.iter().map(|_| None).collect();
        std::thread::scope(|scope| {
            let handles: Vec<_> = (1..workers).map(|_| scope.spawn(run)).collect();
            let mut place = |done: Vec<(usize, _)>| {
                for (at, result) in done {
                    solved[at] = Some(result);
                }
            };
            place(run());
            for handle in handles {
                place(
                    handle
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                );
            }
        });
        solved
            .into_iter()
            .map(|result| result.expect("every ladder was claimed"))
            .collect()
    }

    /// The curve `quotes` solves on this market: the solve of
    /// [`with_credit_quotes`](Self::with_credit_quotes), with nothing
    /// pinned.
    fn solved_credit_quotes(
        &self,
        quotes: &CreditQuotes,
        options: &CalibrationOptions,
    ) -> Result<crate::calibration::CalibratedSurvival, SnapshotError> {
        check_credit_ladder(quotes)?;
        // One copy of this market serves every quoted tenor's conversion:
        // each pins its own flat curve over the last one's.
        let mut flat_on: Option<MarketContext> = None;
        let credit = &quotes.credit;
        let discount = self.credit_discount(credit)?;
        let mut calibration_instruments: Vec<CalibrationInstrument> =
            Vec::with_capacity(quotes.entries.len());
        for (tenor, quote, kind) in &quotes.entries {
            let coupon = match kind {
                CreditQuoteKind::Spread => *quote,
                // `check_credit_ladder` has refused a ladder without one.
                CreditQuoteKind::Upfront | CreditQuoteKind::Quoted => {
                    quotes.coupon.unwrap_or_default()
                }
            };
            let (maturity, instrument) =
                self.standard_credit_contract(credit, *tenor, coupon, options)?;
            calibration_instruments.push(match kind {
                CreditQuoteKind::Spread => CalibrationInstrument::par(maturity, instrument, *quote),
                CreditQuoteKind::Upfront => {
                    CalibrationInstrument::upfront(maturity, instrument, *quote)
                }
                CreditQuoteKind::Quoted => {
                    let upfront = self.quoted_upfront(
                        credit,
                        &discount,
                        *tenor,
                        *quote,
                        &instrument,
                        quotes.recovery,
                        options,
                        &mut flat_on,
                    )?;
                    CalibrationInstrument::upfront(maturity, instrument, upfront)
                }
            });
        }
        calibrate_survival(
            self.reference_date(),
            &calibration_instruments,
            discount.as_ref(),
            Some(quotes.recovery),
            self.fixings(),
            self.fx(),
            options.tolerance,
            DayCountFraction::Act365Fixed,
        )
        .map_err(|error| SnapshotError::Credit {
            credit: credit.clone(),
            error: Box::new(error),
        })
    }

    /// This market with the FX vol surface `quotes` gives pinned for its pair
    /// — the build a fetch runs for each surface a source answers.
    ///
    /// The pair's FX vol template gives the quotes their meaning: each tenor
    /// is dated by it from this market's date, each kept tenor's smile is
    /// built under its butterfly form, and the surface takes its delta
    /// convention and day count. Which tenors and wings are kept is
    /// [`assemble_fx_vols`]'s rule.
    ///
    /// # Errors
    /// [`SnapshotError::Malformed`] naming the pair where no template is
    /// registered for it, a tenor lies beyond the template's reach, a quote
    /// is one it does not take, no tenor carries the core quotes, or the
    /// smiles do not form a surface.
    pub(crate) fn with_fx_vol_quotes(
        &self,
        quotes: &FxVolQuotes,
    ) -> Result<MarketContext, SnapshotError> {
        let pair = quotes.pair;
        let malformed = |why: String| SnapshotError::Malformed(format!("fx_vol {pair}: {why}"));
        let template = crate::statics::templates::fx_vol::for_pair(pair)
            .ok_or_else(|| malformed("no FX vol template is registered for the pair".into()))?;
        for (tenor, quote, _) in &quotes.entries {
            template
                .check_tenor(*tenor)
                .map_err(|e| malformed(e.to_string()))?;
            template
                .read_quote(&quote.to_string())
                .map_err(|e| malformed(e.to_string()))?;
        }
        let assembly = assemble_fx_vols(quotes);
        if assembly.tenors.is_empty() {
            return Err(malformed(
                "no tenor carries ATM and the 25-delta risk reversal and butterfly".into(),
            ));
        }
        let as_of = self.reference_date();
        let smiles = assembly
            .tenors
            .iter()
            .map(|(tenor, held)| {
                let (expiry, _delivery) = template.dates(as_of, *tenor);
                template
                    .smile(held)
                    .map(|smile| (expiry, smile))
                    .map_err(|e| malformed(format!("{tenor}: {e}")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let surface = FxVolSurface::new(template.pair(), template.delta_convention, as_of, smiles)
            .map_err(|e| malformed(e.to_string()))?
            .with_day_count(template.day_count);
        Ok(self.clone().with_fx_vols(surface))
    }

    /// The upfront a quoted `spread` converts to, under the default
    /// calibration options. See
    /// [`quoted_to_upfront_using`](Self::quoted_to_upfront_using).
    ///
    /// # Errors
    /// As [`quoted_to_upfront_using`](Self::quoted_to_upfront_using).
    pub fn quoted_to_upfront(
        &self,
        credit: &CreditCurveId,
        tenor: Period,
        spread: f64,
        coupon: f64,
        recovery: f64,
    ) -> Result<f64, SnapshotError> {
        self.quoted_to_upfront_using(
            credit,
            tenor,
            spread,
            coupon,
            recovery,
            &CalibrationOptions::default(),
        )
    }

    /// The upfront a quoted (conventional) spread means for the standard
    /// contract of `credit` at `tenor`, carrying `coupon`: a fraction of
    /// notional on the protection buyer's side, positive where the buyer pays.
    ///
    /// The market's conversion: the one flat hazard at which the contract
    /// struck at `spread` is worth nothing at `recovery`, and the upfront at
    /// which the contract at `coupon` is worth nothing on that flat curve —
    /// discounted on the own-collateral curve of the curve's currency, which
    /// this market must hold. It is what a fetch does to a
    /// [`CreditQuoteKind::Quoted`] entry. Nothing is pinned.
    ///
    /// # Errors
    /// [`SnapshotError::Malformed`] naming the curve for a number that is not
    /// one, a recovery outside `[0, 1)`, a tenor that is not whole months (or
    /// whole years, for an index) or has matured, or a missing discount
    /// curve; [`SnapshotError::Credit`] where the flat hazard does not solve.
    pub fn quoted_to_upfront_using(
        &self,
        credit: &CreditCurveId,
        tenor: Period,
        spread: f64,
        coupon: f64,
        recovery: f64,
        options: &CalibrationOptions,
    ) -> Result<f64, SnapshotError> {
        check_conversion(credit, spread, coupon, recovery)?;
        let discount = self.credit_discount(credit)?;
        let (_, contract) = self.standard_credit_contract(credit, tenor, coupon, options)?;
        self.quoted_upfront(
            credit, &discount, tenor, spread, &contract, recovery, options, &mut None,
        )
    }

    /// The quoted spread an `upfront` converts to, under the default
    /// calibration options. See
    /// [`upfront_to_quoted_using`](Self::upfront_to_quoted_using).
    ///
    /// # Errors
    /// As [`upfront_to_quoted_using`](Self::upfront_to_quoted_using).
    pub fn upfront_to_quoted(
        &self,
        credit: &CreditCurveId,
        tenor: Period,
        upfront: f64,
        coupon: f64,
        recovery: f64,
    ) -> Result<f64, SnapshotError> {
        self.upfront_to_quoted_using(
            credit,
            tenor,
            upfront,
            coupon,
            recovery,
            &CalibrationOptions::default(),
        )
    }

    /// The quoted (conventional) spread an `upfront` means for the standard
    /// contract of `credit` at `tenor`, carrying `coupon`: the inverse of
    /// [`quoted_to_upfront`](Self::quoted_to_upfront), on the same flat
    /// hazard. The flat hazard is the one at which the contract at `coupon`
    /// paying `upfront` is worth nothing, and the quoted spread is that
    /// contract's fair spread on it. Nothing is pinned.
    ///
    /// # Errors
    /// As [`quoted_to_upfront`](Self::quoted_to_upfront).
    pub fn upfront_to_quoted_using(
        &self,
        credit: &CreditCurveId,
        tenor: Period,
        upfront: f64,
        coupon: f64,
        recovery: f64,
        options: &CalibrationOptions,
    ) -> Result<f64, SnapshotError> {
        // The fair spread is where the value crosses nothing, and the value is
        // linear in the running coupon: two coupons this far apart fix it.
        const STEP: f64 = 0.01;
        check_conversion(credit, upfront, coupon, recovery)?;
        let discount = self.credit_discount(credit)?;
        let (maturity, contract) = self.standard_credit_contract(credit, tenor, coupon, options)?;
        let (_, wider) = self.standard_credit_contract(credit, tenor, coupon + STEP, options)?;
        let on_flat = self.on_flat_hazard(
            self.clone(),
            credit,
            &discount,
            &CalibrationInstrument::upfront(maturity, contract.clone(), upfront),
            recovery,
            options,
        )?;
        let at_coupon = value_on(&on_flat, &contract)?;
        let at_wider = value_on(&on_flat, &wider)?;
        Ok(coupon + STEP * at_coupon / (at_coupon - at_wider))
    }

    /// The own-collateral discount curve of `credit`'s currency, which its
    /// quotes are solved on.
    fn credit_discount(
        &self,
        credit: &CreditCurveId,
    ) -> Result<Arc<crate::curves::family::Curve>, SnapshotError> {
        let malformed =
            |detail: String| SnapshotError::Malformed(format!("credit {credit}: {detail}"));
        let currency = credit_currency(credit).map_err(&malformed)?;
        let own = CurveId::Discount(CollateralSpec::Currency(currency));
        match self.curve(&own) {
            Some((discount, _)) => Ok(discount),
            None => Err(malformed(format!(
                "its quotes are solved on the {currency} discount curve, which the market does \
                 not hold"
            ))),
        }
    }

    /// The standard contract of `credit` at `tenor` on this market's date,
    /// carrying `running` and no upfront, with its maturity: the identity's
    /// own seniority and clause for a name, the series' own maturity and the
    /// family's conventions for an index.
    fn standard_credit_contract(
        &self,
        credit: &CreditCurveId,
        tenor: Period,
        running: f64,
        options: &CalibrationOptions,
    ) -> Result<(Date, crate::instruments::AnyInstrument), SnapshotError> {
        use crate::instruments::AnyInstrument;
        use crate::instruments::credit::{CreditDefaultSwap, IndexCreditDefaultSwap};
        use crate::statics::imm::cds_standard_maturity_months;
        use crate::statics::templates::credit::{CreditIndexFamily, cds_standard};

        let malformed =
            |detail: String| SnapshotError::Malformed(format!("credit {credit}: {detail}"));
        let today = self.reference_date();
        let currency = credit_currency(credit).map_err(&malformed)?;
        let months = tenor_months(tenor).map_err(&malformed)?;
        let (template, maturity) = match credit {
            CreditCurveId::Index(index) => {
                let family = index
                    .family
                    .parse::<CreditIndexFamily>()
                    .map_err(|e| malformed(e.to_string()))?
                    .template();
                if months % 12 != 0 {
                    return Err(malformed(format!(
                        "an index series is quoted at whole years, not {tenor}"
                    )));
                }
                let maturity = family.series_maturity(index.series, months / 12);
                (family.cds, maturity)
            }
            CreditCurveId::Name { .. } => {
                (cds_standard(), cds_standard_maturity_months(today, months))
            }
        };
        if maturity <= today + jiff::Span::new().days(1) {
            return Err(malformed(format!(
                "the {tenor} contract matured on {maturity}, so it has no quote to solve"
            )));
        }
        let cds = CreditDefaultSwap::standard(
            &template,
            today,
            credit.clone(),
            currency,
            maturity,
            options.notional,
        )
        .with_coupon(running)
        .build()
        .map_err(|e| malformed(format!("the {tenor} contract: {e}")))?;
        let instrument = match credit {
            CreditCurveId::Index(_) => AnyInstrument::IndexCds(Box::new(IndexCreditDefaultSwap {
                cds,
                index_factor: 1.0,
            })),
            CreditCurveId::Name { .. } => AnyInstrument::Cds(cds),
        };
        Ok((maturity, instrument))
    }

    /// `onto` — this market, or a copy of it holding an earlier flat curve
    /// under `credit` — with the flat hazard the one-calibration instrument ladder `calibration_instrument`
    /// solves on this market pinned under `credit`, at `recovery`: what a
    /// quoted spread is converted on.
    fn on_flat_hazard(
        &self,
        onto: MarketContext,
        credit: &CreditCurveId,
        discount: &crate::curves::family::Curve,
        calibration_instrument: &CalibrationInstrument,
        recovery: f64,
        options: &CalibrationOptions,
    ) -> Result<MarketContext, SnapshotError> {
        let flat = calibrate_survival(
            self.reference_date(),
            std::slice::from_ref(calibration_instrument),
            discount,
            Some(recovery),
            self.fixings(),
            self.fx(),
            options.tolerance,
            DayCountFraction::Act365Fixed,
        )
        .map_err(|error| SnapshotError::Credit {
            credit: credit.clone(),
            error: Box::new(error),
        })?;
        Ok(onto.with_credit_curve(credit.clone(), flat, Some(recovery)))
    }

    /// The upfront of `contract` — the standard contract of `credit` at
    /// `tenor`, at its coupon — on the flat hazard at which the same contract
    /// struck at `spread` is worth nothing: the conversion
    /// [`quoted_to_upfront`](Self::quoted_to_upfront) states.
    ///
    /// The upfront is read as the one at which the contract is worth nothing
    /// on that flat curve, so it carries the discounting from the
    /// cash-settlement date an upfront calibration instrument compares against.
    #[allow(clippy::too_many_arguments)]
    fn quoted_upfront(
        &self,
        credit: &CreditCurveId,
        discount: &crate::curves::family::Curve,
        tenor: Period,
        spread: f64,
        contract: &crate::instruments::AnyInstrument,
        recovery: f64,
        options: &CalibrationOptions,
        flat_on: &mut Option<MarketContext>,
    ) -> Result<f64, SnapshotError> {
        use crate::instruments::AnyInstrument;

        let (maturity, struck) = self.standard_credit_contract(credit, tenor, spread, options)?;
        let on_flat = self.on_flat_hazard(
            flat_on.take().unwrap_or_else(|| self.clone()),
            credit,
            discount,
            &CalibrationInstrument::par(maturity, struck, spread),
            recovery,
            options,
        )?;
        let paying_all = match contract.clone() {
            AnyInstrument::Cds(c) => AnyInstrument::Cds(c.with_upfront(1.0)),
            AnyInstrument::IndexCds(i) => AnyInstrument::IndexCds(Box::new((*i).with_upfront(1.0))),
            other => other,
        };
        // The value is linear in the upfront: none paid, and the whole
        // notional paid, fix the upfront at which it is worth nothing.
        let bare = value_on(&on_flat, contract)?;
        let paid = value_on(&on_flat, &paying_all)?;
        *flat_on = Some(on_flat);
        Ok(bare / (bare - paid))
    }

    /// `data` with every bond quote keyed by its security's canonical
    /// identifier — borrowed where none was answered under an alias.
    pub(crate) fn canonical_quotes<'d>(
        &self,
        data: &'d MarketData,
    ) -> std::borrow::Cow<'d, MarketData> {
        let canonical_of = |id: &str| {
            self.securities()
                .canonical(id)
                .filter(|canonical| *canonical != id)
                .map(str::to_owned)
        };
        if !data
            .bond_quotes
            .iter()
            .any(|q| canonical_of(&q.id).is_some())
        {
            return std::borrow::Cow::Borrowed(data);
        }
        let mut owned = data.clone();
        for quote in &mut owned.bond_quotes {
            if let Some(canonical) = canonical_of(&quote.id) {
                quote.id = canonical;
            }
        }
        std::borrow::Cow::Owned(owned)
    }

    /// What a recipe source must be asked for `book` at this market's date:
    /// the collateral keys the book reads that the caller's own overlay does
    /// not set and that were not already asked at this date — or `None` where
    /// no key is left to ask.
    ///
    /// # Errors
    /// [`SnapshotError::Pricing`] where a trade cannot state its keys.
    pub fn recipe_ask(&self, book: &Book) -> Result<Option<RecipeAsk>, SnapshotError> {
        Ok(self.recipe_ask_of(discount_keys(book).map_err(SnapshotError::Pricing)?))
    }

    /// The ask for those of `keys` the caller's overlay does not set and that
    /// were not already asked at this date, or `None` where none is left.
    fn recipe_ask_of(&self, keys: Vec<CollateralSpec>) -> Option<RecipeAsk> {
        let keys: Vec<CollateralSpec> = keys
            .into_iter()
            .filter(|key| !self.caller_overrides(key) && !self.asked_of_source(key))
            .collect();
        (!keys.is_empty()).then(|| RecipeAsk {
            as_of: self.reference_date(),
            keys,
        })
    }

    /// This market with `specs` — a source's answer to `ask` — kept as the
    /// current date's source recipes: each validated through the builder, a
    /// key the caller's overlay sets left to the caller, and every asked key
    /// the answer leaves out recorded as asked. The caller's overlay is not
    /// touched.
    ///
    /// # Errors
    /// [`SnapshotError::Recipe`] naming a recipe the builder refuses.
    pub fn with_source_recipes_answered(
        &self,
        ask: &RecipeAsk,
        specs: &[RecipeSpec],
    ) -> Result<MarketContext, SnapshotError> {
        let mut answered: BTreeMap<CollateralSpec, Option<crate::statics::recipes::CurveRecipe>> =
            ask.keys.iter().map(|key| (key.clone(), None)).collect();
        for spec in specs {
            if self.caller_overrides(&spec.key) {
                continue;
            }
            let recipe = spec.to_recipe().map_err(SnapshotError::Recipe)?;
            answered.insert(spec.key.clone(), Some(recipe));
        }
        Ok(self.clone().with_source_recipes(answered))
    }

    /// This market with the recipes `source` holds for `book`'s keys, kept as
    /// the current date's source recipes: the caller's own recipes win, a
    /// source's beat the shipped base, and a key already asked at this date
    /// is not asked again. [`recipe_ask`](Self::recipe_ask), the source's
    /// answer, then [`with_source_recipes_answered`](Self::with_source_recipes_answered).
    ///
    /// # Errors
    /// [`SnapshotError::Source`] where the source failed;
    /// [`SnapshotError::Recipe`] naming a recipe the builder refuses;
    /// [`SnapshotError::Pricing`] where a trade cannot state its keys.
    pub fn with_recipes_from(
        &self,
        book: &Book,
        source: &dyn RecipeSource,
    ) -> Result<MarketContext, SnapshotError> {
        let Some(ask) = self.recipe_ask(book)? else {
            return Ok(self.clone());
        };
        let specs = source.recipes(&ask)?;
        self.with_source_recipes_answered(&ask, &specs)
    }
}

/// The prints the curve instruments of `demand`'s keys read up to `as_of`,
/// bound from `data`'s strips under `market`'s recipes: what a rebuild of
/// those quotes at a later date needs beyond the book's own prints — a meeting
/// swap or a futures contract whose window has started. A key whose sheet does
/// not bind names none; its rebuild reports the refusal.
pub(crate) fn calibration_instrument_fixings(
    market: &MarketContext,
    demand: &Demand,
    data: &MarketData,
    as_of: Date,
) -> Vec<(String, Date)> {
    let mut needed = Vec::new();
    for key in &demand.keys {
        let Ok((sheet, nds)) = key_sheets(demand, data, key) else {
            continue;
        };
        for sheet in [sheet, nds] {
            if sheet.entries().is_empty() {
                continue;
            }
            let Ok(calibration_instruments) = market.recipe_calibration_instruments(key, &sheet)
            else {
                continue;
            };
            for calibration_instrument in calibration_instruments {
                for print in calibration_instrument.instrument.fixings_needed(as_of) {
                    if !needed.contains(&print) {
                        needed.push(print);
                    }
                }
            }
        }
    }
    needed
}

/// The quote sheets `key`'s strips make: the sheet its recipe is solved
/// from, and the NDS strips' quotes, solved in a second pass once every key
/// is built.
///
/// # Errors
/// [`SnapshotError::Calibration`] for a convexity adjustment stated for a
/// pillar the strip does not quote.
fn key_sheets(
    demand: &Demand,
    data: &MarketData,
    key: &CollateralSpec,
) -> Result<(QuoteSheet, QuoteSheet), SnapshotError> {
    let is_nds = |template: &str| {
        matches!(
            crate::statics::templates::registry::lookup(template),
            Some(crate::statics::templates::AnyTemplate::Nds(_))
        )
    };
    let mut sheet = QuoteSheet::new();
    let mut nds_sheet = QuoteSheet::new();
    for strip in demand.strips.iter().filter(|s| &s.key == key) {
        let Some(held) = held_strip(data, &strip.template) else {
            continue;
        };
        // An adjustment belongs to a pillar the strip quotes.
        if let Some((orphan, _)) = held
            .convexity
            .iter()
            .find(|(l, _)| !held.entries.iter().any(|(e, _)| e == l))
        {
            return Err(SnapshotError::Calibration {
                key: key.clone(),
                error: Box::new(crate::calibration::CalibrationError::Recipe(Box::new(
                    crate::calibration::RecipeQuoteError::ConvexityWithoutQuote {
                        template: strip.template.clone(),
                        locator: orphan.to_string(),
                    },
                ))),
            });
        }
        if is_nds(&strip.template) {
            for (locator, value) in &held.entries {
                nds_sheet.push(&strip.template, locator.clone(), *value);
            }
            continue;
        }
        for (locator, value) in &held.entries {
            match held.convexity.iter().find(|(l, _)| l == locator) {
                Some((_, convexity)) => {
                    sheet.push_with_convexity(&strip.template, locator.clone(), *value, *convexity);
                }
                None => sheet.push(&strip.template, locator.clone(), *value),
            }
        }
    }
    Ok((sheet, nds_sheet))
}

/// The strip `data` holds on `template`, if it holds a non-empty one.
fn held_strip<'d>(data: &'d MarketData, template: &str) -> Option<&'d StripQuotes> {
    data.strips
        .iter()
        .find(|s| s.template.eq_ignore_ascii_case(template) && !s.entries.is_empty())
}

/// The ladder `data` holds for `credit`, if it holds a non-empty one.
fn held_credit<'d>(data: &'d MarketData, credit: &CreditCurveId) -> Option<&'d CreditQuotes> {
    data.credit
        .iter()
        .find(|q| &q.credit == credit && !q.entries.is_empty())
}

/// The vol quotes `data` holds for `pair`, in either orientation, if it holds
/// any.
fn held_fx_vols(data: &MarketData, pair: CurrencyPair) -> Option<&FxVolQuotes> {
    data.fx_vols
        .iter()
        .find(|q| (q.pair == pair || q.pair == pair.inverse()) && !q.entries.is_empty())
}

/// What a fetch keeps of one pair's vol quotes: the tenors it builds a smile
/// at, each with the quotes the smile is built from, and a note for every
/// tenor or wing it left out.
struct FxVolAssembly {
    tenors: Vec<(Period, Vec<(FxVolQuote, f64)>)>,
    left_out: Vec<String>,
}

/// Every surface carries ATM and the 25-delta risk reversal and butterfly.
const CORE_VOL_QUOTES: [FxVolQuote; 3] = [
    FxVolQuote::Atm,
    FxVolQuote::RiskReversal(25),
    FxVolQuote::Butterfly(25),
];

/// The tenors and wings a surface is built from: every tenor carrying the
/// core quotes, and each further delta's risk reversal and butterfly only
/// where every kept tenor carries both — a surface quotes the same deltas at
/// every expiry. Nothing is filled; what is left out is noted.
fn assemble_fx_vols(quotes: &FxVolQuotes) -> FxVolAssembly {
    // Group by tenor, in tenor order (days and weeks before months).
    let span = |p: Period| {
        p.in_days()
            .map(i64::from)
            .or_else(|| p.in_months().map(|m| i64::from(m) * 31))
            .unwrap_or(i64::MAX)
    };
    let mut grouped: Vec<(Period, Vec<(FxVolQuote, f64)>)> = Vec::new();
    for (tenor, quote, value) in &quotes.entries {
        match grouped.iter_mut().find(|(t, _)| t == tenor) {
            Some((_, held)) => held.push((*quote, *value)),
            None => grouped.push((*tenor, vec![(*quote, *value)])),
        }
    }
    grouped.sort_by_key(|(t, _)| span(*t));
    let mut left_out = Vec::new();
    let mut tenors: Vec<(Period, Vec<(FxVolQuote, f64)>)> = Vec::new();
    for (tenor, held) in grouped {
        let missing: Vec<String> = CORE_VOL_QUOTES
            .iter()
            .filter(|q| !held.iter().any(|(h, _)| h == *q))
            .map(ToString::to_string)
            .collect();
        if missing.is_empty() {
            tenors.push((tenor, held));
        } else {
            left_out.push(format!("{tenor} left out: no {}", missing.join(", ")));
        }
    }
    // The further deltas, each kept only where every kept tenor has both.
    let mut wing_deltas: Vec<u8> = tenors
        .iter()
        .flat_map(|(_, held)| held.iter())
        .filter_map(|(q, _)| match q {
            FxVolQuote::RiskReversal(d) | FxVolQuote::Butterfly(d) if *d != 25 => Some(*d),
            _ => None,
        })
        .collect();
    wing_deltas.sort_unstable();
    wing_deltas.dedup();
    for d in wing_deltas {
        let pair = [FxVolQuote::RiskReversal(d), FxVolQuote::Butterfly(d)];
        let short: Vec<String> = tenors
            .iter()
            .filter(|(_, held)| !pair.iter().all(|q| held.iter().any(|(h, _)| h == q)))
            .map(|(t, _)| t.to_string())
            .collect();
        if !short.is_empty() {
            left_out.push(format!(
                "{d}-delta wings left out: {} lack {d}RR or {d}BF",
                short.join(", ")
            ));
            for (_, held) in &mut tenors {
                held.retain(|(q, _)| !pair.contains(q));
            }
        }
    }
    FxVolAssembly { tenors, left_out }
}

/// The currency a credit curve is quoted and solved in: a name's own, an
/// index's family's — or why there is none.
fn credit_currency(credit: &CreditCurveId) -> Result<Currency, String> {
    use crate::statics::templates::credit::CreditIndexFamily;
    match credit {
        CreditCurveId::Name { currency, .. } => Ok(*currency),
        CreditCurveId::Index(index) => {
            let family = index
                .family
                .parse::<CreditIndexFamily>()
                .map_err(|e| format!("{e}; no standard contract builds its curve"))?;
            let code = family.template().currency;
            code.parse::<Currency>()
                .map_err(|_| format!("the family's currency {code} is not a currency code"))
        }
    }
}

/// A credit tenor as a positive count of whole months.
fn tenor_months(tenor: Period) -> Result<u32, String> {
    tenor
        .in_months()
        .and_then(|m| u32::try_from(m).ok())
        .filter(|m| *m > 0)
        .ok_or_else(|| format!("a tenor is whole months or years, not {tenor}"))
}

/// Refuses a set of credit ladders in which one curve is answered twice, or
/// any ladder states no curve ([`check_credit_ladder`]).
fn check_credit_quotes(data: &MarketData) -> Result<(), SnapshotError> {
    let mut seen: BTreeSet<&CreditCurveId> = BTreeSet::new();
    for quotes in &data.credit {
        let credit = &quotes.credit;
        if !seen.insert(credit) {
            return Err(SnapshotError::Malformed(format!(
                "credit {credit}: the curve is answered twice"
            )));
        }
        check_credit_ladder(quotes)?;
    }
    Ok(())
}

/// Refuses a credit ladder that states no curve: a recovery outside
/// `[0, 1)`, a quote or coupon that is not a number, an upfront or a quoted
/// spread with no running coupon, or tenors that are not whole months or
/// years in strictly increasing order. Run on every ladder a source answers
/// and on every ladder stated to
/// [`MarketContext::with_credit_quotes`], so both refuse the same ladders in
/// the same words.
fn check_credit_ladder(quotes: &CreditQuotes) -> Result<(), SnapshotError> {
    let credit = &quotes.credit;
    let malformed = |detail: String| SnapshotError::Malformed(format!("credit {credit}: {detail}"));
    if !(quotes.recovery >= 0.0 && quotes.recovery < 1.0) {
        return Err(malformed(format!(
            "a recovery is at least 0 and under 1, not {}",
            quotes.recovery
        )));
    }
    if let Some(coupon) = quotes.coupon
        && !coupon.is_finite()
    {
        return Err(malformed(format!(
            "the running coupon {coupon} is not a number"
        )));
    }
    let mut last = 0;
    for (tenor, quote, kind) in &quotes.entries {
        let months = tenor_months(*tenor).map_err(&malformed)?;
        if months <= last {
            return Err(malformed(format!(
                "tenors are strictly increasing, and {tenor} does not follow the one before it"
            )));
        }
        last = months;
        if !quote.is_finite() {
            return Err(malformed(format!(
                "the {tenor} quote {quote} is not a number"
            )));
        }
        let against_coupon = match kind {
            CreditQuoteKind::Spread => None,
            CreditQuoteKind::Quoted => Some("a quoted spread"),
            CreditQuoteKind::Upfront => Some("an upfront"),
        };
        if let Some(what) = against_coupon
            && quotes.coupon.is_none()
        {
            return Err(malformed(format!(
                "the {tenor} quote is {what} and the ladder states no running coupon"
            )));
        }
    }
    Ok(())
}

/// Refuses a conversion between a quoted spread and an upfront whose quote
/// or coupon is not a number, or whose recovery is outside `[0, 1)`.
fn check_conversion(
    credit: &CreditCurveId,
    quote: f64,
    coupon: f64,
    recovery: f64,
) -> Result<(), SnapshotError> {
    let malformed = |detail: String| SnapshotError::Malformed(format!("credit {credit}: {detail}"));
    if !quote.is_finite() {
        return Err(malformed(format!("the quote {quote} is not a number")));
    }
    if !coupon.is_finite() {
        return Err(malformed(format!(
            "the running coupon {coupon} is not a number"
        )));
    }
    if !(0.0..1.0).contains(&recovery) {
        return Err(malformed(format!(
            "a recovery is at least 0 and under 1, not {recovery}"
        )));
    }
    Ok(())
}

/// The value of `instrument` on `market`, for the credit conversions.
fn value_on(
    market: &MarketContext,
    instrument: &crate::instruments::AnyInstrument,
) -> Result<f64, SnapshotError> {
    super::store::npv(market, std::slice::from_ref(instrument)).map_err(SnapshotError::Pricing)
}

/// Refuses the first strip, spot or mark observed after `as_of`.
fn refuse_future_stamps(data: &MarketData, as_of: Date) -> Result<(), SnapshotError> {
    let stamps = data
        .strips
        .iter()
        .map(|s| (s.template.clone(), s.observed))
        .chain(data.fx.iter().map(|s| (s.pair.to_string(), s.observed)))
        // A print is observed on its own date: one dated later is unknown yet.
        .chain(
            data.fixings
                .iter()
                .map(|(series, date, _)| (series.clone(), *date)),
        )
        .chain(
            data.equity_spots
                .iter()
                .map(|m| (format!("equity_spot {}", m.name), m.observed)),
        )
        .chain(
            data.future_prices
                .iter()
                .map(|m| (format!("future_price {}", m.contract), m.observed)),
        )
        .chain(
            data.bond_quotes
                .iter()
                .map(|q| (format!("bond_quote {}", q.id), q.observed)),
        )
        .chain(
            data.credit
                .iter()
                .map(|q| (format!("credit {}", q.credit), q.observed)),
        )
        .chain(
            data.fx_vols
                .iter()
                .map(|q| (format!("fx_vol {}", q.pair), q.observed)),
        );
    for (what, observed) in stamps {
        if observed > as_of {
            return Err(SnapshotError::FromTheFuture {
                what,
                observed,
                as_of,
            });
        }
    }
    Ok(())
}

/// Everything `demand` names that `data` does not carry, sorted.
fn gaps_in(demand: &Demand, data: &MarketData) -> Vec<Gap> {
    let held_spot = |pair: CurrencyPair| {
        data.fx
            .iter()
            .any(|s| s.pair == pair || s.pair == pair.inverse())
    };
    let held_fixing = |series: &str, date: Date| {
        data.fixings
            .iter()
            .any(|(s, d, _)| s == series && *d == date)
    };
    let mut gaps: Vec<Gap> = demand
        .strips
        .iter()
        .filter(|k| held_strip(data, &k.template).is_none())
        .cloned()
        .map(Gap::Strip)
        .chain(
            demand
                .fixings
                .iter()
                .filter(|(s, d)| !held_fixing(s, *d))
                .map(|(series, date)| Gap::Fixing {
                    series: series.clone(),
                    date: *date,
                }),
        )
        .chain(
            demand
                .fx
                .iter()
                .filter(|p| !held_spot(**p))
                .map(|p| Gap::Fx(p.to_string())),
        )
        .chain(demand.unresolved.iter().cloned().map(Gap::Unresolved))
        .chain(
            demand
                .equity_spots
                .iter()
                .filter(|name| !data.equity_spots.iter().any(|m| m.name == **name))
                .cloned()
                .map(Gap::EquitySpot),
        )
        .chain(
            demand
                .future_prices
                .iter()
                .filter(|c| !data.future_prices.iter().any(|m| m.contract == **c))
                .cloned()
                .map(Gap::FuturePrice),
        )
        .chain(
            demand
                .bond_quotes
                .iter()
                .filter(|id| !data.bond_quotes.iter().any(|q| q.id == **id))
                .cloned()
                .map(Gap::BondQuote),
        )
        .chain(
            demand
                .credit
                .iter()
                .filter(|id| held_credit(data, id).is_none())
                .cloned()
                .map(Gap::Credit),
        )
        .chain(
            demand
                .fx_vols
                .iter()
                .filter(|pair| {
                    held_fx_vols(data, **pair)
                        .is_none_or(|quotes| assemble_fx_vols(quotes).tenors.is_empty())
                })
                .map(|pair| Gap::FxVol(pair.to_string())),
        )
        .collect();
    gaps.sort();
    gaps
}

impl MarketContext {
    /// This market with `data`'s spots, fixings and marks joined to those it
    /// holds — a fetched spot replacing a held one on the same pair, either
    /// way round, and a fetched mark replacing a held one on the same key.
    fn with_observed(&self, data: &MarketData) -> Result<MarketContext, SnapshotError> {
        let mut market = self.clone();
        if !data.fx.is_empty() {
            let mut quotes: Vec<(CurrencyPair, f64)> = self
                .fx()
                .parameter_keys()
                .iter()
                .copied()
                .zip(self.fx().parameters().iter().copied())
                .collect();
            for spot in &data.fx {
                quotes.retain(|(p, _)| *p != spot.pair && *p != spot.pair.inverse());
                quotes.push((spot.pair, spot.rate));
            }
            let fx = FxRates::from_quotes(&quotes)
                .map_err(|e| SnapshotError::Malformed(e.to_string()))?;
            market = market.with_fx_rates(fx);
        }
        if !data.fixings.is_empty() {
            // One answer cannot print two numbers for one fixing.
            let answered: Vec<(&str, Date, f64)> = data
                .fixings
                .iter()
                .map(|(s, d, v)| (s.as_str(), *d, *v))
                .collect();
            FixingStore::from_observations(&answered)
                .map_err(|e| SnapshotError::Malformed(e.to_string()))?;
            // Learnt by this fetch, so known on its date: a restatement sits
            // beside the version an earlier date learnt, not in its place.
            market = market.with_fixings_fetched(&data.fixings, self.reference_date());
        }
        // Scalar marks, pinned as the market's own.
        for mark in &data.equity_spots {
            market = market
                .with_equity_spot(mark.name.clone(), mark.price)
                .map_err(|e| SnapshotError::Malformed(format!("equity_spot {}: {e}", mark.name)))?;
        }
        for mark in &data.future_prices {
            market = market
                .with_future_price(mark.contract.clone(), mark.price)
                .map_err(|e| {
                    SnapshotError::Malformed(format!("future_price {}: {e}", mark.contract))
                })?;
        }
        Ok(market)
    }
}

/// Where a market fetches its missing data from: market data, and
/// optionally recipes. Cheap to clone — both are shared.
#[derive(Clone)]
pub struct DataSource {
    market_data: Arc<dyn MarketDataSource>,
    recipes: Option<Arc<dyn RecipeSource>>,
    securities: Option<Arc<dyn super::security_source::SecuritySource>>,
    /// The value the source was built from, where a binding wants it back —
    /// the Python object behind the ports, say. Never read by a fetch.
    origin: Option<Arc<dyn std::any::Any + Send + Sync>>,
}

impl DataSource {
    /// Market data alone; recipes are the caller's and the shipped ones.
    #[must_use]
    pub fn new(market_data: Arc<dyn MarketDataSource>) -> Self {
        DataSource {
            market_data,
            recipes: None,
            securities: None,
            origin: None,
        }
    }

    /// This source remembering `origin`, the value it was built from.
    #[must_use]
    pub fn with_origin(mut self, origin: Arc<dyn std::any::Any + Send + Sync>) -> Self {
        self.origin = Some(origin);
        self
    }

    /// The value this source was built from, where one was recorded.
    #[must_use]
    pub fn origin(&self) -> Option<&(dyn std::any::Any + Send + Sync)> {
        self.origin.as_deref()
    }

    /// This source also serving recipes from `recipes`.
    #[must_use]
    pub fn with_recipes(mut self, recipes: Arc<dyn RecipeSource>) -> Self {
        self.recipes = Some(recipes);
        self
    }

    /// This source also serving security statics from `securities`.
    #[must_use]
    pub fn with_securities(
        mut self,
        securities: Arc<dyn super::security_source::SecuritySource>,
    ) -> Self {
        self.securities = Some(securities);
        self
    }

    /// The security port, where the source serves security statics.
    #[must_use]
    pub fn securities(&self) -> Option<&dyn super::security_source::SecuritySource> {
        self.securities.as_deref()
    }

    /// The market-data port.
    #[must_use]
    pub fn market_data(&self) -> &dyn MarketDataSource {
        self.market_data.as_ref()
    }

    /// The recipe port, where the source serves recipes.
    #[must_use]
    pub fn recipes(&self) -> Option<&dyn RecipeSource> {
        self.recipes.as_deref()
    }
}

impl fmt::Debug for DataSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataSource")
            .field("recipes", &self.recipes.is_some())
            .field("securities", &self.securities.is_some())
            .finish_non_exhaustive()
    }
}

/// A market's data source: none set, offline by choice, or a source.
#[derive(Clone, Debug, Default)]
pub(crate) enum SourceSetting {
    /// No source was set, here or as the process default.
    #[default]
    Unset,
    /// Offline by choice: the market never fetches.
    Offline,
    /// The market fetches from this source.
    Source(DataSource),
}

/// A market's source as it is saved. A source is the caller's own code and
/// has no saved form, so a market fetching from one is saved as **detached**
/// and reads back offline: it values against what it holds and never
/// fetches, until the caller attaches a source again — which a binding
/// does with the source object it saved beside the market.
#[cfg(feature = "serde")]
pub(crate) mod saved_setting {
    use super::SourceSetting;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    enum Saved {
        Unset,
        Offline,
        Detached,
    }

    pub(crate) fn serialize<S: Serializer>(
        setting: &SourceSetting,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match setting {
            SourceSetting::Unset => Saved::Unset,
            SourceSetting::Offline => Saved::Offline,
            SourceSetting::Source(_) => Saved::Detached,
        }
        .serialize(serializer)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<SourceSetting, D::Error> {
        Ok(match Saved::deserialize(deserializer)? {
            Saved::Unset => SourceSetting::Unset,
            Saved::Offline | Saved::Detached => SourceSetting::Offline,
        })
    }
}

impl SourceSetting {
    /// The process default, as a market being built copies it.
    pub(crate) fn from_default() -> Self {
        data_source().map_or(SourceSetting::Unset, SourceSetting::Source)
    }

    /// The source, where there is one.
    pub(crate) fn source(&self) -> Option<&DataSource> {
        match self {
            SourceSetting::Source(source) => Some(source),
            SourceSetting::Unset | SourceSetting::Offline => None,
        }
    }
}

/// The process-wide default source.
fn default_slot() -> &'static std::sync::RwLock<Option<DataSource>> {
    static SLOT: std::sync::OnceLock<std::sync::RwLock<Option<DataSource>>> =
        std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::RwLock::new(None))
}

/// Sets the process-wide default data source — or, with `None`, clears it.
///
/// A market copies the default when it is built
/// ([`MarketContext::undated`], [`MarketContext::new`]); a market built
/// before this call keeps the source it had.
pub fn set_data_source(source: Option<DataSource>) {
    match default_slot().write() {
        Ok(mut slot) => *slot = source,
        Err(poisoned) => *poisoned.into_inner() = source,
    }
}

/// The process-wide default data source, if one is set.
#[must_use]
pub fn data_source() -> Option<DataSource> {
    match default_slot().read() {
        Ok(slot) => slot.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

/// Every discount key the book's trades declare, sorted.
fn discount_keys(book: &Book) -> Result<Vec<CollateralSpec>, PricingError> {
    let mut keys: BTreeSet<CollateralSpec> = BTreeSet::new();
    for trade in book.trades() {
        let factors = trade.risk_factors()?;
        keys.insert(factors.discount.clone());
        for foreign in factors.foreign_discounts() {
            keys.insert(foreign.clone());
        }
        // A credit curve's quotes are solved on its own currency's curve.
        for (_, curve) in factors.curves() {
            if let CurveId::Credit(credit) = &curve
                && let Ok(currency) = credit_currency(credit)
            {
                keys.insert(CollateralSpec::Currency(currency));
            }
        }
    }
    Ok(keys.into_iter().collect())
}

/// The two currencies a product converts between at today's rate: those of
/// its discount key and its foreign discount key, for a product discounting
/// legs in two currencies — an FX forward, swap or option. `None` for any
/// other product.
fn converted_pair(f: &super::context::RiskFactors<'_>) -> Option<(Currency, Currency)> {
    let cashflow =
        |spec: &CollateralSpec| spec.cashflow_ccy().and_then(|c| c.parse::<Currency>().ok());
    Some((cashflow(f.foreign_discount?)?, cashflow(f.discount)?))
}

/// The non-curve inputs a trade declares that no source serves yet. Equity
/// spots and future prices are served, and so are demanded instead; so is the
/// recovery of a credit curve in `demanded`, which its answer carries, and an
/// FX vol surface on a pair with a template (`vol_served`).
fn out_of_scope_inputs(
    f: &super::context::RiskFactors<'_>,
    demanded: &BTreeSet<CreditCurveId>,
    vol_served: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(p) = f.fx_vol
        && !vol_served
    {
        out.push(format!("fx-vol({p})"));
    }
    if let Some(c) = f.swaption_vol {
        out.push(format!("swaption-vol({c})"));
    }
    if let Some(c) = f.bond_yield_vol {
        out.push(format!("bond-yield-vol({c})"));
    }
    if let Some(c) = f.cap_vol {
        out.push(format!("cap-vol({c})"));
    }
    if let Some(c) = f.credit_vol {
        out.push(format!("credit-vol({c})"));
    }
    if let Some(i) = f.yoy_vol {
        out.push(format!("yoy-vol({i})"));
    }
    if let Some(i) = f.cpi_vol {
        out.push(format!("cpi-vol({i})"));
    }
    if let Some(c) = f.future_option_vol {
        out.push(format!("future-option-vol({c})"));
    }
    if let Some(c) = f.equity_vol {
        out.push(format!("equity-vol({c})"));
    }
    if let Some(c) = f.hull_white {
        out.push(format!("hull-white({c})"));
    }
    if f.needs_base_correlation {
        out.push("base-correlation".to_owned());
    }
    if let Some(k) = f.basket_correlation {
        out.push(format!("basket-correlation({k})"));
    }
    if let Some((a, b)) = f.cms_spread_correlation {
        out.push(format!("cms-spread-correlation({a},{b})"));
    }
    if let Some(i) = f.recovery_floor {
        out.push(format!("recovery-floor({i})"));
    }
    if let Some(i) = f.copula_dof {
        out.push(format!("copula-dof({i})"));
    }
    if f.needs_market_recovery
        && let Some(c) = f.credit_entity
        && !demanded.contains(c)
    {
        out.push(format!("recovery({c})"));
    }
    out
}

// --- A market's own fetch ----------------------------------------------------------

/// One market input a source can be asked for, by the `(kind, key)` pair
/// [`MarketContext::contents`] lists it under.
///
/// The kind strings are the ones `contents()` prints — read off
/// `Input::contents` and `MarkId::kind` in `market/store/inputs.rs` and
/// `market/risk.rs`, not invented here:
///
/// | kind           | key as printed                    | example                      |
/// |----------------|-----------------------------------|------------------------------|
/// | `discount`     | the collateral key                | `("discount", "USD")`        |
/// | `projection`   | the index                         | `("projection", "EUR-EURIBOR-3M")` |
/// | `fx`           | the pair, `BASE/QUOTE`            | `("fx", "EUR/USD")`          |
/// | `fixing`       | `SERIES@YYYY-MM-DD`               | `("fixing", "USD-SOFR@2026-10-01")` |
/// | `equity_spot`  | the equity's name                 | `("equity_spot", "ACME")`    |
/// | `future_price` | the contract, `EXCHANGE-ROOT-YYYY-MM` | `("future_price", "CBOT-ZN-2026-12")` |
/// | `security`     | the security's canonical identifier | `("security", "US0000000004")` |
/// | `bond_quote`   | the security's canonical identifier | `("bond_quote", "US0000000004")` |
/// | `credit`       | the credit curve's full identity  | `("credit", "ACME/SeniorUnSec/XR14/USD")` |
/// | `fx_vol`       | the pair, `BASE/QUOTE`            | `("fx_vol", "EUR/USD")`      |
///
/// The `security` and `bond_quote` kinds take an alias as well. A `security`
/// is reference data, asked
/// of the source's security port rather than its market-data port. An
/// `fx_vol` key names a pair helixio registers an FX vol template for; any
/// other pair is refused.
///
/// Every other kind `contents()` prints — `repo`, `security-spread`,
/// `inflation`, the other `*_vol` surfaces, `recovery` and the model marks —
/// is one no source serves yet, and [`MarketKey::parse`] refuses it by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarketKey {
    /// A discount curve, by collateral key.
    Discount(CollateralSpec),
    /// A projection curve, by index.
    Projection(String),
    /// An FX spot, by pair.
    Fx(CurrencyPair),
    /// One published fixing.
    Fixing {
        /// The series.
        series: String,
        /// The fixing date.
        date: Date,
    },
    /// An equity's quoted spot, by name.
    EquitySpot(String),
    /// A listed future's quoted price.
    FuturePrice(ListedFutureId),
    /// A security's static, by identifier.
    Security(String),
    /// A security's quote, by identifier.
    BondQuote(String),
    /// A credit curve, by its full identity.
    Credit(CreditCurveId),
    /// An FX vol surface, by the pair its FX vol template states.
    FxVol(CurrencyPair),
}

impl MarketKey {
    /// The kinds a key may have, as `contents()` spells them.
    pub const KINDS: [&'static str; 10] = [
        "discount",
        "projection",
        "fx",
        "fixing",
        "equity_spot",
        "future_price",
        "security",
        "bond_quote",
        "credit",
        "fx_vol",
    ];

    /// The key `contents()` lists as `(kind, key)`.
    ///
    /// # Errors
    /// [`MarketKeyError::Unsupported`] naming a kind outside
    /// [`KINDS`](Self::KINDS); [`MarketKeyError::Malformed`] where the key is
    /// not one the kind spells.
    pub fn parse(kind: &str, key: &str) -> Result<Self, MarketKeyError> {
        let malformed = |kind: &'static str, reason: String| MarketKeyError::Malformed {
            kind,
            key: key.to_owned(),
            reason,
        };
        let named = |kind: &'static str| {
            if key.trim().is_empty() {
                Err(malformed(kind, "the key is empty".to_owned()))
            } else {
                Ok(key.to_owned())
            }
        };
        match kind {
            "discount" => named("discount").map(|k| {
                // A collateral key parses from any non-empty spelling.
                let spec = k.parse::<CollateralSpec>();
                MarketKey::Discount(spec.unwrap_or_else(|never| match never {}))
            }),
            "projection" => named("projection").map(MarketKey::Projection),
            "fx" => key
                .parse::<CurrencyPair>()
                .map(MarketKey::Fx)
                .map_err(|e| malformed("fx", e.to_string())),
            "fixing" => {
                let (series, date) = key.rsplit_once('@').ok_or_else(|| {
                    malformed("fixing", "a fixing is spelled SERIES@YYYY-MM-DD".to_owned())
                })?;
                if series.is_empty() {
                    return Err(malformed("fixing", "the series is empty".to_owned()));
                }
                let date = date
                    .parse::<Date>()
                    .map_err(|e| malformed("fixing", e.to_string()))?;
                Ok(MarketKey::Fixing {
                    series: series.to_owned(),
                    date,
                })
            }
            "equity_spot" => named("equity_spot").map(MarketKey::EquitySpot),
            "future_price" => key
                .parse::<ListedFutureId>()
                .map(MarketKey::FuturePrice)
                .map_err(|e| malformed("future_price", e.to_string())),
            "security" => named("security").map(MarketKey::Security),
            "bond_quote" => named("bond_quote").map(MarketKey::BondQuote),
            "credit" => key
                .parse::<CreditCurveId>()
                .map(MarketKey::Credit)
                .map_err(|e| malformed("credit", e.to_string())),
            "fx_vol" => {
                let pair = key
                    .parse::<CurrencyPair>()
                    .map_err(|e| malformed("fx_vol", e.to_string()))?;
                let template =
                    crate::statics::templates::fx_vol::for_pair(pair).ok_or_else(|| {
                        malformed(
                            "fx_vol",
                            format!("no FX vol template is registered for {pair}"),
                        )
                    })?;
                Ok(MarketKey::FxVol(template.pair()))
            }
            other => Err(MarketKeyError::Unsupported {
                kind: other.to_owned(),
            }),
        }
    }

    /// The kind `contents()` lists this key under.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            MarketKey::Discount(_) => "discount",
            MarketKey::Projection(_) => "projection",
            MarketKey::Fx(_) => "fx",
            MarketKey::Fixing { .. } => "fixing",
            MarketKey::EquitySpot(_) => "equity_spot",
            MarketKey::FuturePrice(_) => "future_price",
            MarketKey::Security(_) => "security",
            MarketKey::BondQuote(_) => "bond_quote",
            MarketKey::Credit(_) => "credit",
            MarketKey::FxVol(_) => "fx_vol",
        }
    }

    /// The key `contents()` lists it as.
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            MarketKey::Discount(spec) => spec.to_string(),
            MarketKey::Projection(index) => index.clone(),
            MarketKey::Fx(pair) | MarketKey::FxVol(pair) => pair.to_string(),
            MarketKey::Fixing { series, date } => format!("{series}@{date}"),
            MarketKey::EquitySpot(name) => name.clone(),
            MarketKey::FuturePrice(contract) => contract.to_string(),
            MarketKey::Security(id) | MarketKey::BondQuote(id) => id.clone(),
            MarketKey::Credit(credit) => credit.to_string(),
        }
    }
}

/// A `(kind, key)` pair that names no input a source serves.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MarketKeyError {
    /// The kind is not one a source is asked for.
    Unsupported {
        /// The kind as given.
        kind: String,
    },
    /// The key is not one its kind spells.
    Malformed {
        /// The kind.
        kind: &'static str,
        /// The key as given.
        key: String,
        /// Why it was refused.
        reason: String,
    },
}

impl fmt::Display for MarketKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MarketKeyError::Unsupported { kind } => write!(
                f,
                "no source serves the kind {kind:?}; a market fetches {}",
                MarketKey::KINDS.join(", ")
            ),
            MarketKeyError::Malformed { kind, key, reason } => {
                write!(f, "{key:?} is not a {kind} key: {reason}")
            }
        }
    }
}

impl std::error::Error for MarketKeyError {}

impl From<MarketKeyError> for SnapshotError {
    fn from(e: MarketKeyError) -> Self {
        SnapshotError::Key(e)
    }
}

/// Every `(kind, key)` pair as its typed key, or the first refusal.
fn typed_keys<K: AsRef<str>, V: AsRef<str>>(
    keys: &[(K, V)],
) -> Result<Vec<MarketKey>, MarketKeyError> {
    keys.iter()
        .map(|(kind, key)| MarketKey::parse(kind.as_ref(), key.as_ref()))
        .collect()
}

impl MarketContext {
    /// What a source must answer for this market to hold `keys` — each a
    /// `(kind, key)` pair spelled as [`contents`](Self::contents) lists it —
    /// with no book: see [`MarketKey`] for the kinds.
    ///
    /// A key this market already holds is not demanded. A discount or
    /// projection key demands what its recipe names, exactly as a book
    /// reading that curve does; one no recipe builds is listed under
    /// [`Demand::unresolved`]. A `bond_quote` key demands the quote of a
    /// security this market holds, unless it already holds the quote or pins
    /// a spread under the identifier, and is listed as unresolved where it
    /// holds no such security. A `credit` key demands the curve's ladder and
    /// the discount curve of its currency. A `security` key demands nothing
    /// here: statics are filled by [`fetch_keys`](Self::fetch_keys) from the
    /// security port.
    ///
    /// # Errors
    /// [`MarketKeyError`] naming the first kind no source serves, or the
    /// first key its kind does not spell.
    pub fn demand_of<K: AsRef<str>, V: AsRef<str>>(
        &self,
        keys: &[(K, V)],
    ) -> Result<Demand, MarketKeyError> {
        Ok(self.demand_of_typed(&typed_keys(keys)?))
    }

    fn demand_of_typed(&self, keys: &[MarketKey]) -> Demand {
        let mut fold = Fold::default();
        for key in keys {
            match key {
                MarketKey::Discount(spec) => {
                    if self.curve(&CurveId::Discount(spec.clone())).is_none() {
                        let fx = &mut fold.fx;
                        self.demand_key(
                            spec,
                            &mut fold.keys,
                            &mut fold.strips,
                            &mut fold.unresolved,
                            &mut |a, b| self.want_fx(fx, a, b),
                        );
                    }
                }
                MarketKey::Projection(index) => {
                    if self.curve(&CurveId::Projection(index.clone())).is_none() {
                        self.demand_projection(
                            index,
                            &mut fold.keys,
                            &mut fold.strips,
                            &mut fold.unresolved,
                        );
                    }
                }
                MarketKey::Fx(pair) => self.want_fx(&mut fold.fx, pair.base, pair.quote),
                MarketKey::Fixing { series, date } => {
                    if self.try_fixing(series, *date).is_none() {
                        fold.fixings.insert((series.clone(), *date));
                    }
                }
                MarketKey::EquitySpot(name) => {
                    if self.equity_spot(name).is_none() {
                        fold.equity_spots.insert(name.clone());
                    }
                }
                MarketKey::FuturePrice(contract) => {
                    if self.future_price(contract).is_none() {
                        fold.future_prices.insert(contract.clone());
                    }
                }
                // Reference data: a keyed fetch fills it from the security
                // port before it states this demand.
                MarketKey::Security(_) => {}
                MarketKey::BondQuote(id) => {
                    match self.securities().canonical(id).map(str::to_owned) {
                        Some(canonical) => {
                            // Neither a held quote nor a spread pinned by hand.
                            if self.try_bond_quote(&canonical).is_none()
                                && self
                                    .curve(&CurveId::SecuritySpread(canonical.clone()))
                                    .is_none()
                            {
                                fold.bond_quotes.insert(canonical);
                            }
                        }
                        None => {
                            fold.unresolved.insert(Unresolved {
                                curve: CurveId::SecuritySpread(id.clone()),
                                reason: format!("no security is held under {id}"),
                            });
                        }
                    }
                }
                MarketKey::Credit(credit) => {
                    if !self.holds_term(&CurveId::Credit(credit.clone())) {
                        let fx = &mut fold.fx;
                        self.demand_credit(
                            credit,
                            &mut fold.credit,
                            &mut fold.keys,
                            &mut fold.strips,
                            &mut fold.unresolved,
                            &mut |a, b| self.want_fx(fx, a, b),
                        );
                    }
                }
                MarketKey::FxVol(pair) => self.want_fx_vol(&mut fold.fx_vols, *pair, *pair),
            }
        }
        fold.into_demand(self.reference_date(), None)
    }

    /// This market holding the security of every `security` and `bond_quote`
    /// key it does not hold yet, filled from its source's security port —
    /// statics only: the quotes are demanded with everything else.
    fn with_keyed_securities(&self, keys: &[MarketKey]) -> Result<MarketContext, SnapshotError> {
        use super::security_source::SecurityFillError;
        let mut wanted: Vec<&str> = Vec::new();
        for key in keys {
            if let MarketKey::Security(id) | MarketKey::BondQuote(id) = key
                && self.try_security(id).is_none()
                && !wanted.contains(&id.as_str())
            {
                wanted.push(id);
            }
        }
        if wanted.is_empty() {
            return Ok(self.clone());
        }
        match self.data_source().and_then(DataSource::securities) {
            Some(port) => self
                .with_securities_from(&wanted, port, false)
                .map_err(SnapshotError::Securities),
            // No port to ask: every one of them is unanswered.
            None => Err(SnapshotError::Securities(SecurityFillError::Unanswered(
                wanted.into_iter().map(str::to_owned).collect(),
            ))),
        }
    }

    /// This market with everything `book` reads and it lacks fetched from the
    /// [`DataSource`] it carries: the source's recipes where it serves them,
    /// the demand, **one** fetch, and the build — see the
    /// [module notes](self). The receiver is unchanged.
    ///
    /// Where this market already holds everything the book reads, no source
    /// is called and the market comes back as it is. With no source, or
    /// offline, nothing is called and every demanded input is a gap.
    ///
    /// # Errors
    /// [`SnapshotError`] — every gap at once, the source's own failure, a
    /// refused recipe, a stamp from the future, or a curve that did not
    /// solve.
    pub fn fetch(&self, book: &Book) -> Result<MarketContext, SnapshotError> {
        let demand = self.demand(book).map_err(SnapshotError::Pricing)?;
        if !demand.asks() && demand.unresolved.is_empty() {
            return Ok(self.clone());
        }
        let market = match self.data_source().and_then(DataSource::recipes) {
            Some(port) => self.with_recipes_from(book, port)?,
            None => self.clone(),
        };
        let demand = market.demand(book).map_err(SnapshotError::Pricing)?;
        market.answered(&demand)
    }

    /// [`fetch`](Self::fetch) for explicit `keys` rather than a book: each a
    /// `(kind, key)` pair as [`demand_of`](Self::demand_of) takes it. The
    /// security port is asked first, for every `security` key and for the
    /// security of every `bond_quote` key this market does not hold, so a
    /// quote's bond is held before its spread is solved; then a recipe source
    /// is asked about the discount keys named, and the key of each credit
    /// curve's currency; then the demand is stated and
    /// the market-data port called once.
    ///
    /// # Errors
    /// [`SnapshotError::Key`] before any source is called, where a pair names
    /// no input a source serves; [`SnapshotError::Securities`] before the
    /// market-data port is called, naming every identifier the security port
    /// did not answer; otherwise as [`fetch`](Self::fetch).
    pub fn fetch_keys<K: AsRef<str>, V: AsRef<str>>(
        &self,
        keys: &[(K, V)],
    ) -> Result<MarketContext, SnapshotError> {
        let keys = typed_keys(keys)?;
        let market = self.with_keyed_securities(&keys)?;
        let demand = market.demand_of_typed(&keys);
        if !demand.asks() && demand.unresolved.is_empty() {
            return Ok(market);
        }
        let discounts: BTreeSet<CollateralSpec> = keys
            .iter()
            .filter_map(|key| match key {
                MarketKey::Discount(spec) => Some(spec.clone()),
                // A credit curve's quotes are solved on its currency's curve.
                MarketKey::Credit(credit) => {
                    credit_currency(credit).ok().map(CollateralSpec::Currency)
                }
                _ => None,
            })
            .collect();
        let asked = market.recipe_ask_of(discounts.into_iter().collect());
        let with_recipes = match (market.data_source().and_then(DataSource::recipes), asked) {
            (Some(port), Some(ask)) => {
                let specs = port.recipes(&ask)?;
                Some(market.with_source_recipes_answered(&ask, &specs)?)
            }
            _ => None,
        };
        let market = with_recipes.unwrap_or(market);
        let demand = market.demand_of_typed(&keys);
        market.answered(&demand)
    }

    /// This market built from its source's one answer to `demand` — or, with
    /// no source, from nothing, so every demanded input is named as a gap.
    fn answered(&self, demand: &Demand) -> Result<MarketContext, SnapshotError> {
        let (data, asked) = match self.data_source() {
            Some(source) if demand.asks() => {
                (source.market_data().fetch(demand, demand.as_of)?, true)
            }
            _ => (MarketData::default(), false),
        };
        let built = self.with_market_data(demand, &data)?;
        let report = FetchReport::of(demand, &built.canonical_quotes(&data));
        let built = built.with_fetch_report(report);
        // What a source was asked is what a refresh asks again.
        Ok(if asked {
            built.remembering(demand)
        } else {
            built
        })
    }

    /// This market with every input its current snapshot fetched asked of
    /// its [`DataSource`] again and built from the new answer: the union of
    /// what its fetches at this date asked, in **one** call to the
    /// market-data port's [`refresh`](MarketDataSource::refresh). The
    /// receiver is unchanged, as are the snapshots at other dates.
    ///
    /// An input the caller pinned after it was fetched is neither asked nor
    /// replaced, and a fixing read from a pin is not asked. Recipes are not
    /// asked again: each curve is solved with the recipe the snapshot
    /// resolved. A fixing the source now prints differently replaces the
    /// version this date learnt; the versions other dates learnt are kept.
    ///
    /// A bond quote the market-data port leaves out is asked of the security
    /// port's
    /// [`refresh_securities`](super::security_source::SecuritySource::refresh_securities),
    /// where the source has one, and a static answered with it replaces the
    /// one held, keeping its aliases.
    ///
    /// Where the snapshot fetched nothing no source is called and the market
    /// comes back as it is. With no source, or offline, every fetched input
    /// is a gap.
    ///
    /// # Errors
    /// [`SnapshotError`], as [`fetch`](Self::fetch): the source's own
    /// failure, every input it no longer answers at once, a stamp from the
    /// future, or a curve that did not solve.
    pub fn refresh(&self) -> Result<MarketContext, SnapshotError> {
        use super::security_source::SecurityAsk;
        let Some(demand) = self.fetched_demand().filter(Demand::asks) else {
            return Ok(self.clone());
        };
        let source = self.data_source();
        let mut data = match source {
            Some(source) => source.market_data().refresh(&demand, demand.as_of)?,
            None => MarketData::default(),
        };
        let mut market = self.clone();
        let lacking: Vec<String> = {
            let held = self.canonical_quotes(&data);
            demand
                .bond_quotes
                .iter()
                .filter(|id| !held.bond_quotes.iter().any(|q| q.id == **id))
                .cloned()
                .collect()
        };
        if !lacking.is_empty()
            && let Some(port) = source.and_then(DataSource::securities)
        {
            let answer = port.refresh_securities(&SecurityAsk {
                ids: lacking,
                quotes_as_of: Some(demand.as_of),
                names_as_of: Some(demand.as_of),
            })?;
            market = market
                .with_statics_replaced(answer.securities)
                .map_err(SnapshotError::Securities)?;
            data.bond_quotes.extend(answer.bond_quotes);
        }
        let built = market.with_market_data(&demand, &data)?;
        let report = FetchReport::of(&demand, &built.canonical_quotes(&data));
        Ok(built
            .keeping_pins_of(self)
            .with_fetch_report(report)
            .remembering(&demand))
    }
}

// --- A book's fetch ----------------------------------------------------------------

/// What a fetch asked for and got, key by key: a book's
/// ([`Book::last_fetch`](crate::trading::Book::last_fetch)) or a market's
/// ([`MarketContext::last_fetch`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FetchReport {
    /// One row per demanded key: `(family, key, status, reason)`. `family` is
    /// `strip`, `fixing`, `fx`, `unresolved`, `equity_spot`, `future_price`,
    /// `bond_quote`, `credit` or `fx_vol`. `reason` is empty except beside an
    /// `unbound` or a not-answered bond quote of a security fill, where it says
    /// why, and beside an FX vol surface built without some of its answered
    /// tenors or wings, where it names each one left out.
    /// `status` is `unbound` (answered, and not bound — the reason names what
    /// was missing), or `answered`, `missing` (asked for and not returned) or
    /// `absent` (no recipe builds it, so it was never asked for).
    pub rows: Vec<(&'static str, String, &'static str, String)>,
}

impl FetchReport {
    /// The report of `demand` against what `data` returned.
    #[must_use]
    pub fn of(demand: &Demand, data: &MarketData) -> Self {
        let missing: BTreeSet<Gap> = gaps_in(demand, data).into_iter().collect();
        let status = |gap: &Gap| {
            if missing.contains(gap) {
                "missing"
            } else {
                "answered"
            }
        };
        let mut rows = Vec::new();
        let mut row = |family: &'static str, key: String, status: &'static str| {
            rows.push((family, key, status, String::new()));
        };
        for strip in &demand.strips {
            let gap = Gap::Strip(strip.clone());
            row(
                "strip",
                format!("{}:{}", strip.key, strip.template),
                status(&gap),
            );
        }
        for (series, date) in &demand.fixings {
            let gap = Gap::Fixing {
                series: series.clone(),
                date: *date,
            };
            row("fixing", format!("{series}:{date}"), status(&gap));
        }
        for pair in &demand.fx {
            row("fx", pair.to_string(), status(&Gap::Fx(pair.to_string())));
        }
        for unresolved in &demand.unresolved {
            row("unresolved", unresolved.curve.to_string(), "absent");
        }
        for name in &demand.equity_spots {
            let gap = Gap::EquitySpot(name.clone());
            row("equity_spot", name.clone(), status(&gap));
        }
        for contract in &demand.future_prices {
            let gap = Gap::FuturePrice(contract.clone());
            row("future_price", contract.to_string(), status(&gap));
        }
        for id in &demand.bond_quotes {
            let gap = Gap::BondQuote(id.clone());
            row("bond_quote", id.clone(), status(&gap));
        }
        for credit in &demand.credit {
            let gap = Gap::Credit(credit.clone());
            row("credit", credit.to_string(), status(&gap));
        }
        for pair in &demand.fx_vols {
            let gap = Gap::FxVol(pair.to_string());
            // What the build left out of an answered surface, tenor by
            // tenor and wing by wing.
            let reason = held_fx_vols(data, *pair)
                .map_or_default(|quotes| assemble_fx_vols(quotes).left_out.join("; "));
            rows.push(("fx_vol", pair.to_string(), status(&gap), reason));
        }
        FetchReport { rows }
    }

    /// The rows as a table of `family`, `key`, `status` and `reason`.
    #[must_use]
    pub fn records(&self) -> crate::market::frame::Records {
        use crate::market::frame::Column;
        crate::market::frame::Records::new(vec![
            (
                "family",
                Column::Text(self.rows.iter().map(|r| r.0.to_owned()).collect()),
            ),
            (
                "key",
                Column::Text(self.rows.iter().map(|r| r.1.clone()).collect()),
            ),
            (
                "status",
                Column::Text(self.rows.iter().map(|r| r.2.to_owned()).collect()),
            ),
            (
                "reason",
                Column::Text(self.rows.iter().map(|r| r.3.clone()).collect()),
            ),
        ])
    }
}

impl Demand {
    /// Whether the demand asks a source for anything: a strip, a fixing, a
    /// spot, an equity spot, a future price, a bond quote, a credit curve or
    /// an FX vol surface.
    #[must_use]
    pub fn asks(&self) -> bool {
        !(self.strips.is_empty()
            && self.fixings.is_empty()
            && self.fx.is_empty()
            && self.equity_spots.is_empty()
            && self.future_prices.is_empty()
            && self.bond_quotes.is_empty()
            && self.credit.is_empty()
            && self.fx_vols.is_empty())
    }
}
