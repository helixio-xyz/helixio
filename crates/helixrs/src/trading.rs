//! Trading containers, measures, lenses and scenarios.
//!
//! **Nothing in this layer carries a scalar type parameter.** A `Book` is a
//! `Book`, not a `Book<f64>` and a `Book<Adjoint>`; a `Measure` names a quantity
//! without knowing how it will be differentiated; a `Lens` selects trades by
//! what they are, which is passive data.
//!
//! That is a consequence rather than a rule. Contract terms are passive, so an
//! instrument carries no mode; a container of instruments therefore carries none
//! either, and the mode enters only where the container asks the market for a
//! number. Valuation is a **generic method** on a non-generic type — which is
//! what lets one book be valued, risked and shocked without ever being rebuilt.
//!
//! The analytics layer holds no active-scalar references, and a test asserts the
//! property that makes it so rather than a count.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use jiff::civil::Date;

use crate::core::scalar::Scalar;
use crate::core::solve::{SolveFailure, SolveTolerance, brent_monotone};
use crate::core::vocabulary::impl_vocabulary;
use crate::curves::discount::{CurveError, YieldCurve};
use crate::curves::family::{Curve, ParameterLabel};
use crate::curves::inflation::{Inflation, InflationCurve, ShockedInflation};
use crate::curves::spread::{FlatSpread, PiecewiseSpread};
use crate::curves::survival::{ShockedSurvival, Survival};
use crate::curves::transform::Shocked;
use crate::instruments::AnyInstrument;
use crate::instruments::repo::RepoValuation;
use crate::market::context::{Priceable, PricingError, PricingRiskFactors, RiskFactors};
use crate::market::frame::{Aggregation, Basis, Column, Label, Records, RiskFrame, Scale, Scales};
use crate::market::risk::{AxisSet, RiskAxis, RiskError, RiskVector};
use crate::market::risk::{CurveId, VolSurfaceId};
use crate::market::store::{MarketContext, MarketView, PinnedCurve, risk_with};
use crate::marketdata::fx::{CurrencyPair, FxRates};
use crate::qad::{Adjoint, Tape};
use crate::statics::credit_identity::{CreditCurveId, CreditIndexId};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;

mod financing_pnl;
mod financing_report;
mod financing_risk;
mod lifecycle;
pub use lifecycle::FinancingLifecycle;
mod incremental;
pub mod portfolio;
pub mod presets;
pub use financing_risk::{FinancingMargin, FinancingRisk};
mod risk_blocks;
mod risk_pool;
pub(crate) use incremental::Dependency;
pub use incremental::{BookCache, ScenarioPool};
pub use risk_pool::RiskPool;

pub use portfolio::{Portfolio, PortfolioExplain};
pub use presets::{How, Preset};

/// A booked position: an instrument, how much of it, and what to call it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Trade {
    /// The trade's identifier.
    pub id: String,
    /// What was traded, held by shared handle: an instrument never changes,
    /// so booking it, copying the book and putting the book under a scenario
    /// each cost a handle rather than a copy of its cashflows. Saved as a
    /// handle too, so an instrument booked under several trades is written
    /// once and read back shared.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub instrument: Arc<AnyInstrument>,
    /// How many. Negative is a sold position.
    pub quantity: f64,
    // Financing events travel with the booking, even when an instrument is shared.
    unwinds: Vec<lifecycle::Unwind>,
}

impl Trade {
    fn inherit_trs_funding(&mut self, mode: crate::FundingValuation) {
        if let AnyInstrument::BondTotalReturnSwap(swap) = self.instrument.as_ref()
            && !swap.fully_funded()
            && !swap.funding_valuation_explicit
            && swap.funding_valuation != mode
            && let AnyInstrument::BondTotalReturnSwap(swap) = Arc::make_mut(&mut self.instrument)
        {
            swap.funding_valuation = mode;
        }
    }

    fn inherit_repo_valuation(&mut self, mode: RepoValuation) {
        let repo = match self.instrument.as_ref() {
            AnyInstrument::Repo(r) => r.as_ref(),
            AnyInstrument::OpenRepo(o) => &o.repo,
            AnyInstrument::TriPartyRepo(t) => &t.cash_leg,
            _ => return,
        };
        if repo.valuation_explicit || repo.valuation == mode {
            return;
        }
        // A trade can be shared across books with different conventions.
        let repo = match Arc::make_mut(&mut self.instrument) {
            AnyInstrument::Repo(r) => r.as_mut(),
            AnyInstrument::OpenRepo(o) => &mut o.repo,
            AnyInstrument::TriPartyRepo(t) => &mut t.cash_leg,
            _ => unreachable!("checked repo variant"),
        };
        repo.valuation = mode;
    }

    /// A trade of `quantity` in `instrument`: an instrument the caller owns,
    /// or a handle the trade then shares with whoever else holds it.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        instrument: impl Into<Arc<AnyInstrument>>,
        quantity: f64,
    ) -> Self {
        Self {
            id: id.into(),
            instrument: instrument.into(),
            quantity,
            unwinds: Vec::new(),
        }
    }
}

impl PricingRiskFactors for Trade {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        self.instrument.risk_factors()
    }
}

impl<R: Scalar> Priceable<R> for Trade {
    fn npv(&self, view: &crate::market::context::PricingView<'_, R>) -> Result<R, PricingError> {
        let quantity = self.quantity_at(view.as_of);
        if quantity == 0. && self.has_unwinds() {
            return Ok(R::additive_identity());
        }
        let value = Priceable::npv(&*self.instrument, view)?;
        Ok(if quantity == 1.0 {
            value
        } else {
            value * quantity
        })
    }
    fn par_rate(
        &self,
        view: &crate::market::context::PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        // A par rate is a rate, not an amount: quantity does not scale it.
        Priceable::par_rate(&*self.instrument, view)
    }
    fn par_spread(
        &self,
        view: &crate::market::context::PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        Priceable::par_spread(&*self.instrument, view)
    }
}

/// A collection of trades valued together.
///
/// No scalar type parameter — see the module note. The mode is chosen when a
/// value is asked for, not when the book is built.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Book {
    trades: Vec<Trade>,
    /// Applied when booking repos without a trade-level choice.
    repo_valuation: RepoValuation,
    trs_funding_valuation: crate::FundingValuation,
    /// The currency the book reports in. `None` means the trades' own single
    /// currency — a mixed-currency book must declare one, because amounts in
    /// different currencies do not add.
    reporting: Option<Currency>,
    /// The scale each quantity kind reports in where a measure does not state
    /// its own.
    scales: Scales,
    /// What the book is called and where it sits: a name and five dimensions,
    /// each unset until stated. Read by [`label`](Self::label) and by a
    /// [`Portfolio`]'s slicing and grouping; no valuation reads it.
    meta: BookMeta,
    /// The market the book's verbs value against, at the `as_of` each is
    /// asked for. Not part of equality: two books of the same trades are the
    /// same book whatever they are marked against.
    market: Option<MarketContext>,
    /// What the book's last fetch asked for and got. Not part of equality,
    /// and not saved: a book read back has fetched nothing yet.
    #[cfg_attr(feature = "serde", serde(skip))]
    fetched: crate::market::source::FetchReport,
    /// The market [`market_data_demand`](Self::market_data_demand) moved away from, kept
    /// until [`install_market_data`](Self::install_market_data) settles the fetch: put back on a
    /// refusal, forgotten on success. Not part of equality, and not saved:
    /// a fetch is not in flight across a save.
    #[cfg_attr(feature = "serde", serde(skip))]
    moved_from: Option<MovedFrom>,
    /// Each trade's risk-factor key as a dense id, numbered in order of first
    /// appearance — see [`KeyGroups`]. Worked out on the first valuation
    /// and kept: a trade's declaration is a function of the trade, and the
    /// trades change only through [`with`](Self::with) and
    /// [`extend`](Self::extend), which drop it. Not part of equality, and
    /// not saved.
    #[cfg_attr(feature = "serde", serde(skip))]
    key_groups: std::sync::OnceLock<Option<KeyGroups>>,
}

/// Which trades of a book share a risk-factor key: `of[i]` is trade `i`'s
/// key, numbered in the order the keys first appear in the book, so a pass
/// in booking order meets key `k` for the first time exactly when it has
/// resolved keys `0..k`.
#[derive(Clone, Debug)]
struct KeyGroups {
    of: Vec<u32>,
}

impl KeyGroups {
    /// The keys of `trades`, or `None` if any trade's declaration fails —
    /// the valuation then reports that trade's error itself.
    fn of(trades: &[Trade]) -> Option<Self> {
        let mut firsts: Vec<RiskFactors<'_>> = Vec::new();
        let mut at_key: HashMap<RiskFactors<'_>, usize> = HashMap::new();
        let mut of = Vec::with_capacity(trades.len());
        for trade in trades {
            let factors = trade.risk_factors().ok()?;
            let found = if at_key.is_empty() {
                firsts.iter().position(|f| *f == factors)
            } else {
                at_key.get(&factors).copied()
            };
            let key = if let Some(key) = found {
                key
            } else {
                firsts.push(factors);
                let key = firsts.len() - 1;
                if at_key.is_empty() {
                    if firsts.len() > PROBE_LIMIT {
                        at_key.extend(firsts.iter().cloned().zip(0..));
                    }
                } else {
                    at_key.insert(firsts[key].clone(), key);
                }
                key
            };
            of.push(u32::try_from(key).ok()?);
        }
        Some(Self { of })
    }
}

/// What a fetch in flight moved a book's market away from: a market, or none
/// at all, where `market_data_demand` attached an undated one.
#[derive(Clone, Debug)]
enum MovedFrom {
    Market(Box<MarketContext>),
    Nothing,
}

/// Trades, reporting currency, scales and metadata; the market a book carries
/// and its last fetch are not what the book is.
impl PartialEq for Book {
    fn eq(&self, other: &Self) -> bool {
        self.trades == other.trades
            && self.repo_valuation == other.repo_valuation
            && self.trs_funding_valuation == other.trs_funding_valuation
            && self.reporting == other.reporting
            && self.scales == other.scales
            && self.meta == other.meta
    }
}

/// One of the six things a book says about itself: its name, and the five
/// dimensions a [`Portfolio`] is sliced and grouped by. Each is free text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Dimension {
    /// What the book is called.
    Name,
    /// The portfolio the book belongs to.
    Portfolio,
    /// The desk that trades it.
    Desk,
    /// The business the desk sits in.
    Business,
    /// Where it is traded.
    TradingLocation,
    /// How it is accounted for. A label only: no value or P&L is computed
    /// differently for it.
    AccountingTreatment,
}

impl_vocabulary! {
    Dimension, "book dimension";
    Name                => "name";
    Portfolio           => "portfolio";
    Desk                => "desk";
    Business            => "business";
    TradingLocation     => "trading_location";
    AccountingTreatment => "accounting_treatment";
}

/// A book's name and five dimensions, each unset until stated.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct BookMeta {
    name: Option<String>,
    portfolio: Option<String>,
    desk: Option<String>,
    business: Option<String>,
    trading_location: Option<String>,
    accounting_treatment: Option<String>,
}

impl BookMeta {
    fn field(&self, dimension: Dimension) -> Option<&String> {
        match dimension {
            Dimension::Name => self.name.as_ref(),
            Dimension::Portfolio => self.portfolio.as_ref(),
            Dimension::Desk => self.desk.as_ref(),
            Dimension::Business => self.business.as_ref(),
            Dimension::TradingLocation => self.trading_location.as_ref(),
            Dimension::AccountingTreatment => self.accounting_treatment.as_ref(),
        }
    }

    fn field_mut(&mut self, dimension: Dimension) -> &mut Option<String> {
        match dimension {
            Dimension::Name => &mut self.name,
            Dimension::Portfolio => &mut self.portfolio,
            Dimension::Desk => &mut self.desk,
            Dimension::Business => &mut self.business,
            Dimension::TradingLocation => &mut self.trading_location,
            Dimension::AccountingTreatment => &mut self.accounting_treatment,
        }
    }

    /// The text `dimension` holds, or `None` where it is unset.
    pub(crate) fn get(&self, dimension: Dimension) -> Option<&str> {
        self.field(dimension).map(String::as_str)
    }

    /// `dimension` set to `value`; empty text unsets it.
    pub(crate) fn set(&mut self, dimension: Dimension, value: String) {
        *self.field_mut(dimension) = (!value.is_empty()).then_some(value);
    }

    /// What every one of `books` agrees on: each dimension at the value they
    /// all hold, unset where any two differ or where there are none.
    pub(crate) fn common<'b>(books: impl IntoIterator<Item = &'b Book>) -> Self {
        let mut books = books.into_iter();
        let Some(first) = books.next() else {
            return Self::default();
        };
        let mut shared = first.meta.clone();
        for book in books {
            for dimension in Dimension::MEMBERS {
                if shared.field(*dimension) != book.meta.field(*dimension) {
                    *shared.field_mut(*dimension) = None;
                }
            }
        }
        shared
    }
}

/// How many resolved views `Book::npv` will probe linearly before it builds an
/// index instead.
///
/// A probe walks `(k+1)/2` entries on average, each a cheap comparison, while
/// hashing a whole `RiskFactors` costs a fixed amount more than comparing
/// against a one-entry vector, so the two costs cross at a few dozen keys. Set
/// below the crossing, because the index's cost past it is bounded and the
/// probe's is not.
const PROBE_LIMIT: usize = 32;

/// The fewest trades worth a thread of their own in a passive book valuation.
///
/// Amortize startup over thousands of cheap swap valuations. Smaller books
/// stay on the calling thread until there is work for two full blocks.
const TRADES_PER_WORKER: usize = 4096;

/// Brent halves the bracket at worst; a lognormal bracket of five vols to a
/// 1e-12 step is under fifty halvings.
const IMPLIED_VOL_ITERATION_CAP: usize = 200;

/// What one strategy quotes under: the formula and the market it shares. Two
/// legs belong to one strategy when these are equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StrategyQuote {
    /// FX options on one pair, Black-76 on the parity forward.
    Lognormal(crate::marketdata::fx::CurrencyPair),
    /// Swaptions on one currency's normal surface, Bachelier.
    Normal(Currency),
    /// Swaptions on one currency's lognormal surface, Black-76.
    LognormalRate(Currency),
    /// Caps and floors share one cap surface per currency.
    Cap(Currency, crate::VolConvention),
}

impl StrategyQuote {
    /// The vol bracket the solve searches: relative vols for a lognormal
    /// quote, rate units for a normal one.
    fn bracket(self) -> (f64, f64) {
        match self {
            StrategyQuote::Lognormal(_)
            | StrategyQuote::LognormalRate(_)
            | StrategyQuote::Cap(_, crate::VolConvention::Lognormal) => (1e-6, 5.0),
            StrategyQuote::Normal(_) | StrategyQuote::Cap(_, crate::VolConvention::Normal) => {
                (1e-8, 1.0)
            }
        }
    }
}

impl Book {
    /// An empty book.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A book over `trades`.
    #[must_use]
    pub fn of(trades: Vec<Trade>) -> Self {
        Self {
            trades,
            ..Self::default()
        }
    }

    /// Set the convention for existing and future repos with no explicit
    /// trade choice. Applies consistently to NPV, risk and P&L.
    #[must_use]
    pub fn with_repo_valuation(mut self, mode: RepoValuation) -> Self {
        self.repo_valuation = mode;
        for trade in &mut self.trades {
            trade.inherit_repo_valuation(mode);
        }
        self.key_groups = std::sync::OnceLock::new();
        self
    }

    /// Funding valuation for bond TRS trades with no explicit trade choice.
    #[must_use]
    pub fn with_trs_funding_valuation(mut self, mode: crate::FundingValuation) -> Self {
        self.trs_funding_valuation = mode;
        for trade in &mut self.trades {
            trade.inherit_trs_funding(mode);
        }
        self.key_groups = std::sync::OnceLock::new();
        self
    }

    /// This book reporting in `currency`: every aggregate — value, scenario
    /// value, risk — converts per-trade values into it through the market's
    /// FX spots. Required for a mixed-currency book; harmless on a
    /// single-currency one.
    #[must_use]
    pub fn reporting_in(mut self, currency: Currency) -> Self {
        self.reporting = Some(currency);
        self
    }

    /// This book reporting each quantity kind in `scales` wherever a measure
    /// does not state its own scale — ahead of a preset's default, behind the
    /// measure's. See [`Request::resolve`].
    #[must_use]
    pub fn scaled(mut self, scales: Scales) -> Self {
        self.scales = scales;
        self
    }

    /// This book with `dimension` set to `value`: its name, or one of the five
    /// dimensions a [`Portfolio`] slices and groups by. The text is kept as
    /// given, and empty text leaves the dimension unset. No figure the book
    /// returns reads it, [`Dimension::AccountingTreatment`] included.
    #[must_use]
    pub fn labelled(mut self, dimension: Dimension, value: impl Into<String>) -> Self {
        self.meta.set(dimension, value.into());
        self
    }

    /// What this book holds for `dimension`, or `None` where it was never
    /// stated.
    #[must_use]
    pub fn label(&self, dimension: Dimension) -> Option<&str> {
        self.meta.get(dimension)
    }

    /// The catalogued measures this book's trades can answer, in catalogue
    /// order.
    ///
    /// With no market, a preset is listed when some trade declares its axis —
    /// read off the same [`RiskFactors`] a trade declares to be priced — and a
    /// bumped one when some trade reads what it bumps. With a market, a par
    /// preset is dropped when a curve a trade reads on its axis is held
    /// without the ladder that calibrated it, and a vol preset when a surface
    /// a trade reads is not held — the refusals a report would otherwise meet
    /// after paying for the pass.
    ///
    /// # Errors
    /// [`PricingError`] from a trade that cannot state its risk factors.
    #[allow(clippy::too_many_lines)]
    pub fn available_measures_on(
        &self,
        market: Option<&MarketContext>,
    ) -> Result<Vec<&'static Preset>, PricingError> {
        let mut axes = AxisSet::new();
        let mut hull_white = false;
        let mut curves = Vec::new();
        let mut unheld_surfaces = AxisSet::new();
        // A par vega maps SABR nodes onto the grid quotes a fit read: it
        // needs a SABR surface to map, every one of them fitted, and no
        // surface read that has no quotes to map onto.
        let (mut reads_sabr, mut vol_par_blocked) = (false, false);
        for trade in &self.trades {
            let factors = trade.instrument.risk_factors()?;
            axes = axes.union(factors.axes());
            hull_white |= factors.hull_white.is_some();
            curves.extend(factors.curves());
            vol_par_blocked |= factors.future_option_vol.is_some() || factors.equity_vol.is_some();
            if let Some(m) = market {
                let smiles = [
                    factors.swaption_vol.map(|c| m.swaption_smile(c)),
                    factors.cap_vol.map(|c| m.cap_smile(c)),
                ];
                for smile in smiles.into_iter().flatten() {
                    if let Ok(crate::marketdata::rate_vol::RateSmileRef::Sabr(s)) = smile {
                        reads_sabr = true;
                        vol_par_blocked |= !s.is_fitted();
                    }
                }
                if factors.fx_vol.is_some_and(|pair| m.fx_vols(pair).is_err()) {
                    unheld_surfaces = unheld_surfaces.with(RiskAxis::FxVol);
                }
                let rate_vol_unheld = factors
                    .swaption_vol
                    .is_some_and(|c| m.swaption_smile(c).is_err())
                    || factors
                        .bond_yield_vol
                        .is_some_and(|c| m.bond_yield_vols(c).is_err())
                    || factors.cap_vol.is_some_and(|c| m.cap_smile(c).is_err())
                    || factors
                        .future_option_vol
                        .is_some_and(|c| m.future_option_vols(c).is_err());
                if rate_vol_unheld {
                    unheld_surfaces = unheld_surfaces.with(RiskAxis::RateVol);
                }
                if factors
                    .future_price
                    .is_some_and(|c| m.future_price(c).is_none())
                {
                    unheld_surfaces = unheld_surfaces.with(RiskAxis::FuturePrice);
                }
                if factors
                    .equity_vol
                    .is_some_and(|n| m.equity_vols(n).is_err())
                {
                    unheld_surfaces = unheld_surfaces.with(RiskAxis::EquityVol);
                }
                if factors
                    .equity_spots
                    .is_some_and(|names| names.iter().any(|n| m.equity_spot(n).is_none()))
                {
                    unheld_surfaces = unheld_surfaces.with(RiskAxis::Equity);
                }
                if factors
                    .credit_vol
                    .is_some_and(|name| m.credit_vols(name).is_err())
                {
                    unheld_surfaces = unheld_surfaces.with(RiskAxis::CreditVol);
                }
                if factors
                    .yoy_vol
                    .is_some_and(|index| m.yoy_vols(index).is_err())
                    || factors
                        .cpi_vol
                        .is_some_and(|index| m.cpi_vols(index).is_err())
                {
                    unheld_surfaces = unheld_surfaces.with(RiskAxis::InflationVol);
                }
            }
        }
        // A book aggregating across currencies converts through FX spots, so
        // it carries FX risk no single trade declares.
        let currencies: Vec<Currency> = self
            .trades
            .iter()
            .map(|t| t.instrument.currency())
            .collect();
        if currencies
            .iter()
            .any(|c| Some(*c) != self.reporting.or(currencies.first().copied()))
        {
            axes = axes.with(RiskAxis::Fx);
        }
        let unladdered: AxisSet = market.map_or_else(AxisSet::new, |m| {
            let held = held_curves(m);
            curves
                .iter()
                .filter(|(_, id)| held.contains(id) && m.provenance(id).is_none())
                .map(|(axis, _)| *axis)
                .collect()
        });
        Ok(Preset::ALL
            .iter()
            .filter(|p| match p.measure() {
                Measure::Npv => true,
                Measure::Delta { axis, basis, .. } => {
                    let vol_par_unreadable = axis == RiskAxis::RateVol
                        && (vol_par_blocked || (market.is_some() && !reads_sabr));
                    axes.contains(axis)
                        && !(basis == Basis::Par
                            && (unladdered.contains(axis) || vol_par_unreadable))
                        && !unheld_surfaces.contains(axis)
                }
                Measure::Bumped(BumpedKind::MarketVega) => hull_white,
                Measure::Bumped(kind) => axes.contains(kind.axis()),
            })
            .collect())
    }

    /// The currency aggregates report in: the declared one, or the single
    /// currency the trades share. `None` for an empty book.
    ///
    /// # Errors
    /// [`PricingError::MixedCurrencyBook`] if the trades span currencies and
    /// none was declared.
    pub(crate) fn reporting_currency(&self) -> Result<Option<Currency>, PricingError> {
        if let Some(c) = self.reporting {
            return Ok(Some(c));
        }
        let mut currencies = self.trades.iter().map(|t| t.instrument.currency());
        let Some(first) = currencies.next() else {
            return Ok(None);
        };
        for c in currencies {
            if c != first {
                return Err(PricingError::MixedCurrencyBook { first, second: c });
            }
        }
        Ok(Some(first))
    }

    /// Adds a trade.
    #[must_use]
    pub fn with(mut self, mut trade: Trade) -> Self {
        trade.inherit_repo_valuation(self.repo_valuation);
        trade.inherit_trs_funding(self.trs_funding_valuation);
        self.trades.push(trade);
        self.key_groups = std::sync::OnceLock::new();
        self
    }

    /// Books `quantity` of `instrument` under `id` — [`with`](Self::with) on
    /// the trade's three terms, the line a desk writes.
    #[must_use]
    pub fn add(
        self,
        id: impl Into<String>,
        instrument: impl Into<Arc<AnyInstrument>>,
        quantity: f64,
    ) -> Self {
        self.with(Trade::new(id, instrument, quantity))
    }

    /// Books `instrument` under `id` sized to a DV01 of `dv01` — money per
    /// basis point in the reporting currency — rather than by quantity: the
    /// quantity is solved so the position's DV01 on the book's market is
    /// `dv01` in magnitude. A positive target holds the instrument as built,
    /// a negative one holds it short; a swap's side is never changed. The
    /// risk is linear in quantity, so one unit's DV01 sizes it exactly.
    ///
    /// # Errors
    /// [`SizingError::NoMarket`] where the book carries no market;
    /// [`SizingError::ZeroTarget`] for a zero or non-finite target;
    /// [`SizingError::NoRateRisk`] where one unit has no DV01 on the market;
    /// [`SizingError::Risk`] where the risk pass fails.
    pub fn add_by_dv01(
        self,
        id: impl Into<String>,
        instrument: impl Into<Arc<AnyInstrument>>,
        dv01: f64,
    ) -> Result<Self, SizingError> {
        let instrument = instrument.into();
        let quantity = self.quantity_for_dv01(&instrument, dv01)?;
        Ok(self.add(id, instrument, quantity))
    }

    /// The quantity of `instrument` whose DV01 on the book's market is `dv01`
    /// in magnitude: what [`add_by_dv01`](Self::add_by_dv01) books, without
    /// booking it. One unit is risked alone, in a book of that one trade
    /// under this book's reporting currency and scales, so the cost does not
    /// depend on how many trades the book already holds.
    ///
    /// # Errors
    /// As [`add_by_dv01`](Self::add_by_dv01).
    pub fn quantity_for_dv01(
        &self,
        instrument: &Arc<AnyInstrument>,
        dv01: f64,
    ) -> Result<f64, SizingError> {
        if dv01 == 0.0 || !dv01.is_finite() {
            return Err(SizingError::ZeroTarget { target: dv01 });
        }
        let Some(market) = self.market.as_ref() else {
            return Err(SizingError::NoMarket);
        };
        let unit = Book {
            repo_valuation: self.repo_valuation,
            trs_funding_valuation: self.trs_funding_valuation,
            reporting: self.reporting,
            scales: self.scales,
            ..Book::default()
        }
        .add("unit", Arc::clone(instrument), 1.0);
        let per_unit = unit
            .report_on(market, &[presets::DV01])
            .map_err(SizingError::Risk)?
            .iter()
            .map(|row| row.value)
            .sum::<f64>();
        if per_unit == 0.0 || !per_unit.is_finite() {
            return Err(SizingError::NoRateRisk {
                product: instrument.product_kind(),
            });
        }
        Ok(dv01 / per_unit.abs())
    }

    /// This book with every trade of `trades` booked, in order — [`with`](Self::with)
    /// over a list, the form for a book of many trades.
    #[must_use]
    pub fn extend(mut self, trades: impl IntoIterator<Item = Trade>) -> Self {
        let mode = self.repo_valuation;
        self.trades.extend(trades.into_iter().map(|mut trade| {
            trade.inherit_repo_valuation(mode);
            trade.inherit_trs_funding(self.trs_funding_valuation);
            trade
        }));
        self.key_groups = std::sync::OnceLock::new();
        self
    }

    /// The book's present value against `market`.
    ///
    /// The bare verb: it lifts and views the market itself, in the passive
    /// mode, so nothing is recorded. A caller holding a view already values
    /// through [`npv_with`](Self::npv_with).
    ///
    /// # Errors
    /// Whatever resolution or a pricer reports.
    pub fn npv_on(&self, market: &MarketContext) -> Result<f64, PricingError> {
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted)?;
        self.npv_with(&view)
    }

    /// The index in `resolved` of the view for `trade`, whose kept key is
    /// `book_key`, resolving it on the key's first trade. A whole book meets
    /// its keys in the order they are numbered, so a key is its view's index.
    /// A block of a threaded pass can meet one out of that order; from then
    /// on `slots` maps keys to views, seeded with the in-order ones so far.
    fn kept_key_view<'v, R: Scalar>(
        trade: &'v Trade,
        book_key: usize,
        view: &'v MarketView<'_, R>,
        resolved: &mut Vec<crate::market::context::PricingView<'v, R>>,
        slots: &mut Option<Vec<usize>>,
    ) -> Result<usize, PricingError> {
        let named = |e: PricingError| e.in_trade(&trade.id);
        if slots.is_none() && book_key > resolved.len() {
            *slots = Some((0..resolved.len()).collect());
        }
        let Some(slots) = slots else {
            if book_key == resolved.len() {
                let factors = trade.risk_factors().map_err(named)?;
                resolved.push(view.resolve(&factors).map_err(named)?);
            }
            return Ok(book_key);
        };
        if book_key >= slots.len() {
            slots.resize(book_key + 1, usize::MAX);
        }
        if slots[book_key] == usize::MAX {
            let factors = trade.risk_factors().map_err(named)?;
            resolved.push(view.resolve(&factors).map_err(named)?);
            slots[book_key] = resolved.len() - 1;
        }
        Ok(slots[book_key])
    }

    /// `trade`'s resolved view in `resolved`, resolving it if no view there
    /// carries its declaration: a probe while the keys are few, an index once
    /// they pass `PROBE_LIMIT` — the routing for a book whose keys could not
    /// be kept.
    fn resolve_probed<'v>(
        trade: &'v Trade,
        view: &'v MarketView<'_, f64>,
        resolved: &mut Vec<crate::market::context::PricingView<'v, f64>>,
        at_key: &mut HashMap<RiskFactors<'v>, usize>,
    ) -> Result<usize, PricingError> {
        let named = |e: PricingError| e.in_trade(&trade.id);
        let factors = trade.risk_factors().map_err(named)?;
        let found = if at_key.is_empty() {
            resolved.iter().position(|view| view.factors == factors)
        } else {
            at_key.get(&factors).copied()
        };
        if let Some(at) = found {
            return Ok(at);
        }
        resolved.push(view.resolve(&factors).map_err(named)?);
        let at = resolved.len() - 1;
        if at_key.is_empty() {
            if resolved.len() > PROBE_LIMIT {
                at_key.extend(
                    resolved
                        .iter()
                        .enumerate()
                        .map(|(i, view)| (view.factors.clone(), i)),
                );
            }
        } else {
            at_key.insert(factors, at);
        }
        Ok(at)
    }

    /// Each trade's value against `market`, in booking order: `trade`, its
    /// `npv_ccy` and `npv_local` in it, quantity applied, and the P&L
    /// currency `pnl_ccy` — the [`reporting`](Self::reporting_in) one — with
    /// `npv_pnl` converted into it at the market's spot. `npv_pnl` sums to
    /// [`npv_on`](Self::npv_on).
    ///
    /// # Errors
    /// [`PricingError::MixedCurrencyBook`] for a mixed book with no reporting
    /// currency, as [`npv_on`](Self::npv_on); otherwise whatever resolution or
    /// a pricer reports, named by trade.
    pub fn npv_by_trade_on(&self, market: &MarketContext) -> Result<Records, PricingError> {
        let pnl = self.reporting_currency()?;
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted)?;
        let n = self.trades.len();
        let (mut ids, mut ccys, mut local, mut converted) = (
            Vec::with_capacity(n),
            Vec::with_capacity(n),
            Vec::with_capacity(n),
            Vec::with_capacity(n),
        );
        // One resolution per distinct set of risk factors, found as
        // `npv_with` finds it: a probe while the keys are few, an index once
        // they pass `PROBE_LIMIT`.
        let mut resolved: Vec<crate::market::context::PricingView<'_, f64>> = Vec::new();
        let mut at_key: HashMap<RiskFactors<'_>, usize> = HashMap::new();
        let mut rates: Vec<(Currency, Currency, f64)> = Vec::new();
        // The book's kept keys, as `npv_with` routes by them: a key's first
        // trade declares and resolves it, the rest take its view by number.
        let groups = self
            .key_groups
            .get_or_init(|| KeyGroups::of(&self.trades))
            .as_ref();
        for (i, trade) in self.trades.iter().enumerate() {
            let named = |e: PricingError| e.in_trade(&trade.id);
            let at = if let Some(groups) = groups {
                let key = groups.of[i] as usize;
                if key == resolved.len() {
                    let factors = trade.risk_factors().map_err(named)?;
                    resolved.push(view.resolve(&factors).map_err(named)?);
                }
                key
            } else {
                Self::resolve_probed(trade, &view, &mut resolved, &mut at_key)?
            };
            let pv = trade.npv(&resolved[at]).map_err(named)?;
            let currency = trade.instrument.currency();
            // `pnl` is `None` only for an empty book, which has no trade here.
            let pnl = pnl.unwrap_or(currency);
            ids.push(trade.id.clone());
            ccys.push(currency.code().to_owned());
            local.push(pv);
            if currency == pnl {
                converted.push(pv);
                continue;
            }
            // Today's rate per (currency, collateral) pair, read once per
            // pair: it depends on nothing else.
            let collateral =
                crate::market::store::collateral_currency_of(&trade.instrument, currency);
            let known = rates
                .iter()
                .find(|(c, k, _)| *c == currency && *k == collateral)
                .map(|&(_, _, rate)| rate);
            let rate = if let Some(rate) = known {
                rate
            } else {
                let rate =
                    converted_today(market, 1.0, currency, pnl, collateral).map_err(named)?;
                rates.push((currency, collateral, rate));
                rate
            };
            converted.push(pv * rate);
        }
        let pnl = pnl.map_or_else(String::new, |c| c.code().to_owned());
        Ok(Records::new(vec![
            ("trade", Column::Text(ids)),
            ("npv_ccy", Column::Text(ccys)),
            ("npv_local", Column::Number(local)),
            ("pnl_ccy", Column::Text(vec![pnl; n])),
            ("npv_pnl", Column::Number(converted)),
        ]))
    }

    /// The trades, in booking order.
    #[must_use]
    pub fn trades(&self) -> &[Trade] {
        &self.trades
    }

    /// How many trades the book holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.trades.len()
    }

    /// Whether the book holds no trades.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.trades.is_empty()
    }

    /// The book's value in mode `R`, against a market view the caller holds.
    ///
    /// A **generic method on a non-generic type**: this is where the mode
    /// enters, and it enters here only. The `_with` form of [`npv`](Self::npv):
    /// it borrows the caller's view rather than lifting the market itself.
    ///
    /// # Errors
    /// Whatever resolution or a pricer reports.
    pub fn npv_with<R: Scalar>(&self, view: &MarketView<'_, R>) -> Result<R, PricingError> {
        let Some(reporting) = self.reporting_currency()? else {
            return Ok(R::additive_identity());
        };
        let mut total = R::additive_identity();
        let workers = self.workers_for::<R>();
        let keys = self
            .key_groups
            .get_or_init(|| KeyGroups::of(&self.trades))
            .as_ref()
            .map(|groups| groups.of.as_slice());
        if workers == 1 {
            Self::value_trades(&self.trades, keys, view, reporting, |amount| {
                total = total + amount;
            })?;
            return Ok(total);
        }
        // A passive valuation of a large book: the trades are independent, so
        // they are valued in blocks, each thread on a view of its own over the
        // caller's market and lift, and summed here in booking order. The
        // total is the serial fold's, bit for bit, whatever the thread count,
        // and an error is the earliest trade's.
        let (market, lifted) = (view.market(), view.lifted());
        let per_worker = self.trades.len().div_ceil(workers);
        let blocks: Vec<Result<Vec<R>, PricingError>> = std::thread::scope(|scope| {
            let handles: Vec<_> = self
                .trades
                .chunks(per_worker)
                .enumerate()
                .map(|(b, block)| {
                    // The block's own stretch of the book's kept keys.
                    let keys = keys.map(|of| &of[b * per_worker..b * per_worker + block.len()]);
                    scope.spawn(move || {
                        let view = market.view(lifted)?;
                        let mut amounts = Vec::with_capacity(block.len());
                        Self::value_trades(block, keys, &view, reporting, |amount| {
                            amounts.push(amount);
                        })?;
                        Ok(amounts)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .collect()
        });
        for block in blocks {
            for amount in block? {
                total = total + amount;
            }
        }
        Ok(total)
    }

    /// How many threads value this book in mode `R`: one unless the mode is
    /// passive `f64` — a recording mode writes to its own thread's tape, and
    /// a block valued elsewhere would record nothing — and otherwise what the
    /// machine offers, at no more than one per [`TRADES_PER_WORKER`] trades.
    fn workers_for<R: Scalar>(&self) -> usize {
        // Below two full blocks the valuation is always serial. Avoid probing
        // CPU quotas in that path: reading Linux cgroup limits can allocate.
        let blocks = self.trades.len() / TRADES_PER_WORKER;
        if blocks < 2 || std::any::TypeId::of::<R>() != std::any::TypeId::of::<f64>() {
            return 1;
        }
        let offered = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        offered.min(blocks)
    }

    /// Each of `trades`' values in the reporting currency, handed to `take`
    /// in booking order: the body of [`npv_with`](Self::npv_with), which sums
    /// them.
    fn value_trades<R: Scalar>(
        trades: &[Trade],
        keys: Option<&[u32]>,
        view: &MarketView<'_, R>,
        reporting: Currency,
        take: impl FnMut(R),
    ) -> Result<(), PricingError> {
        Self::value_trades_converting::<R, true>(trades, keys, view, reporting, take)
    }

    /// [`value_trades`](Self::value_trades), reading the rate into the
    /// reporting currency once per (currency, collateral) pair where
    /// `SHARED`, and once per converted trade where not: each trade's
    /// conversion is then recorded after its own valuation, as a book
    /// holding that trade alone records it.
    fn value_trades_converting<'a, R: Scalar, const SHARED: bool>(
        trades: &'a [Trade],
        keys: Option<&[u32]>,
        view: &MarketView<'_, R>,
        reporting: Currency,
        mut take: impl FnMut(R),
    ) -> Result<(), PricingError> {
        // Conversion happens inside the lifted mode, so a converted amount's
        // sensitivity to the FX spot lands on the spot's own risk axis.
        let fx = view.fx_view()?;
        // Resolve once per distinct set of risk factors. A linear probe
        // avoids hashing in the common single-key book. Build the index
        // once after PROBE_LIMIT to bound the lookup cost on diverse books.
        // When tuning the limit, vary key count at fixed market size and
        // lift the market outside the timed loop.
        // One column, not two: a resolved view carries the declaration it was
        // resolved for, so the key is a field of the entry rather than a second
        // collection kept in step with it by hand.
        let mut resolved: Vec<crate::market::context::PricingView<'_, R>> = Vec::new();
        // Empty until the ladder crosses `PROBE_LIMIT`, and non-empty for the
        // rest of the pass once it has — which is also how the two regimes are
        // told apart, so no separate flag can disagree with it. A book that
        // never crosses never allocates a table, so the one-key path pays
        // nothing for it.
        let mut at_key: HashMap<RiskFactors<'_>, usize> = HashMap::new();
        // Today's rate into the reporting currency for each (currency,
        // collateral) pair met so far. It is a function of the pair alone, so
        // the first trade's reading serves every later one, and an active
        // mode records the conversion once rather than once per trade.
        let mut rates: Vec<(Currency, Currency, R)> = Vec::new();
        // Each kept key's view in `resolved`, once a block meets keys out of
        // their book order; `None`, and never allocated, while it does not.
        let mut slots: Option<Vec<usize>> = None;
        // A trade's value in the reporting currency: as it stands, or at
        // today's rate for its (currency, collateral) pair.
        let mut convert = |pv: R,
                           currency: Currency,
                           collateral: Option<Currency>|
         -> Result<R, PricingError> {
            let Some(collateral) = collateral else {
                return Ok(pv);
            };
            let known = rates
                .iter()
                .find(|(c, k, _)| SHARED && *c == currency && *k == collateral)
                .map(|&(_, _, rate)| rate);
            let rate = if let Some(rate) = known {
                rate
            } else {
                // Today's rate, each currency under the trade's collateral
                // where the market holds that curve and on its own otherwise,
                // in the mode: the settlement factors' sensitivity lands on
                // their curves' pillars as the quote's lands on its axis.
                let rate = fx.today_rate(CurrencyPair::new(currency, reporting), |ccy, date| {
                    Ok::<R, PricingError>(curve_under(view, ccy, collateral)?.discount(date)?)
                })?;
                if SHARED {
                    rates.push((currency, collateral, rate));
                }
                rate
            };
            Ok(pv * rate)
        };
        let mut batch = crate::market::pricers::CdsBatch::new();
        let mut price = |trade: &'a Trade, pricing: &crate::market::context::PricingView<'_, R>| {
            if SHARED && let AnyInstrument::Cds(cds) = trade.instrument.as_ref() {
                return batch.price(cds, pricing).map(|pv| pv * trade.quantity);
            }
            trade.npv(pricing)
        };
        for (i, trade) in trades.iter().enumerate() {
            // Every per-trade failure is reported against the trade, on the
            // failure path only: `map_err` runs when the `?` would have
            // returned, so a valuation that succeeds does no more work.
            let named = |e: PricingError| e.in_trade(&trade.id);
            // With the book's key groups, a trade whose key is already
            // resolved takes its view by number: its declaration is not built
            // again, nor compared. A new key is resolved here as below, in the
            // same order, so the views and the resolution count are the same.
            if let Some(keys) = keys {
                let key =
                    Self::kept_key_view(trade, keys[i] as usize, view, &mut resolved, &mut slots)?;
                let currency = trade.instrument.currency();
                let collateral = (currency != reporting).then(|| {
                    resolved[key]
                        .factors
                        .discount
                        .collateral_ccy()
                        .and_then(|ccy| ccy.parse().ok())
                        .unwrap_or(currency)
                });
                let pv = price(trade, &resolved[key]).map_err(named)?;
                take(convert(pv, currency, collateral).map_err(named)?);
                continue;
            }
            let factors = trade.risk_factors().map_err(named)?;
            let currency = trade.instrument.currency();
            // Read off the factors already in hand: this is what
            // `collateral_currency_of` derives, without deriving them again.
            let collateral = (currency != reporting).then(|| {
                factors
                    .discount
                    .collateral_ccy()
                    .and_then(|ccy| ccy.parse().ok())
                    .unwrap_or(currency)
            });
            let found = if at_key.is_empty() {
                resolved.iter().position(|view| view.factors == factors)
            } else {
                at_key.get(&factors).copied()
            };
            let at = if let Some(at) = found {
                at
            } else {
                resolved.push(view.resolve(&factors).map_err(named)?);
                let at = resolved.len() - 1;
                if at_key.is_empty() {
                    if resolved.len() > PROBE_LIMIT {
                        // The crossing, once per valuation: everything resolved
                        // so far, indexed in one pass.
                        at_key.extend(
                            resolved
                                .iter()
                                .enumerate()
                                .map(|(i, view)| (view.factors.clone(), i)),
                        );
                    }
                } else {
                    at_key.insert(factors, at);
                }
                at
            };
            let pv = price(trade, &resolved[at]).map_err(named)?;
            take(convert(pv, currency, collateral).map_err(named)?);
        }
        Ok(())
    }

    /// The book's value and its risk vector, from one pass.
    ///
    /// One forward pass, one seed, one reverse sweep, one collection — for the
    /// whole book, however many trades and curves it touches.
    ///
    /// # Errors
    /// [`RiskError`] from the valuation or the read-back.
    ///
    /// # Panics
    /// If another recording is already open on this thread.
    pub fn risk_with(
        &self,
        market: &MarketContext,
        tape: &mut Tape<f64>,
    ) -> Result<(f64, RiskVector), RiskError> {
        risk_with(market, tape, |view: &MarketView<'_, Adjoint<f64>>| {
            self.npv_with(view)
        })
    }

    /// The book's value and its risk vector, with no tape to supply.
    ///
    /// The reverse mode is selected **internally** and the tape is created and
    /// dropped here, so a caller never names one. That is what lets a binding
    /// layer offer risk without depending on the AD backend at all — the Python
    /// crate cannot mention a tape because it cannot reach one.
    ///
    /// The tape is **thread-local and kept warm**: the first risk pass on a
    /// thread grows it, and every later pass on that thread reuses the
    /// buffers — [`Tape::record`] clears the recording and keeps the capacity
    /// — so a steady-state caller allocates no tape memory. The buffers stay
    /// at the largest book ever risked on the thread; that is the cost of
    /// never paying for growth twice. A caller that wants to own the tape
    /// uses [`risk_with`](Self::risk_with).
    ///
    /// **A book of more than 256 trades is risked in blocks.** Past one
    /// block the book is cut into consecutive blocks of that many trades,
    /// each a pass of its own on its own tape, spread over the machine's
    /// cores; the value is every trade's amount folded in booking order and
    /// the vector is the blocks' adjoints added in block order. The value is
    /// the passive value to the bit at any size. The derivatives are a
    /// function of the book and market alone — the same on one thread or
    /// many, on any machine — and agree with [`risk_with`](Self::risk_with)'s
    /// single recording to rounding, not to the bit. A book of one block or
    /// fewer is that single recording exactly. The calling thread's share
    /// runs on its warm tape; each other worker's tape lives for the call.
    ///
    /// # Errors
    /// [`RiskError`] from the valuation or the read-back; where several
    /// trades fail, the earliest in booking order.
    ///
    /// # Panics
    /// If another recording is already open on this thread, including a
    /// re-entrant `risk` from inside a valuation.
    pub fn risk_on(&self, market: &MarketContext) -> Result<(f64, RiskVector), RiskError> {
        if self.trades.len() <= risk_blocks::RISK_BLOCK {
            with_warm_tape(|tape| self.risk_with(market, tape))
        } else {
            self.risk_in_blocks(market, None)
        }
    }

    /// `measures` over this book against `market`, from one risk pass —
    /// [`report`] with no tape to supply, as [`risk`](Self::risk) is to
    /// [`risk_with`](Self::risk_with), and over [`risk_on`](Self::risk_on)'s
    /// pass: split into blocks past one block of trades. A list that asks for no
    /// derivative makes no pass at all.
    ///
    /// # Errors
    /// [`RiskError`] from the valuation or the read-back.
    ///
    /// # Panics
    /// If another recording is already open on this thread.
    pub fn report_on<R: Into<Request> + Copy>(
        &self,
        market: &MarketContext,
        measures: &[R],
    ) -> Result<Vec<Row>, RiskError> {
        report_from(self, market, measures, || self.risk_on(market))
    }

    /// The single flat volatility under which every option in the book, priced
    /// at it by its own formula, sums to `premium` — or, with no premium, to
    /// the book's own value under `market`: the quote a strategy trades at.
    ///
    /// The book is one strategy or it is nothing: every trade an `FxOption` on
    /// one currency pair (Black-76 on the parity forward), or every trade a
    /// surface-engine `EuropeanSwaption` in one currency (Black-76 or Bachelier
    /// by the surface's convention), or caps and floors on one currency cap
    /// surface. For caps, the solver projects the coupons once and retains
    /// the surface day count and displacement across trial volatilities.
    ///
    /// Solved by Brent on the **relative** residual `Σ qᵢ·npvᵢ(σ) / premium − 1`,
    /// so the tolerance is scale-free, over `[1e-6, 5]` for a lognormal quote
    /// and `[1e-8, 1]` in rate units for a normal one.
    ///
    /// # Errors
    /// `UnsupportedForProduct` for an empty book, a mixed one, a Hull-White
    /// swaption or a zero premium; `UnbracketedSolve` when no vol in the
    /// bracket reaches the premium; `SolverUnconverged` if Brent gives up;
    /// otherwise whatever resolution or a pricer reports.
    #[allow(clippy::too_many_lines)]
    pub fn implied_vol_on(
        &self,
        market: &MarketContext,
        premium: Option<f64>,
    ) -> Result<f64, PricingError> {
        let refuse = |entry_point: &'static str| PricingError::UnsupportedForProduct {
            entry_point,
            product: "Book",
        };
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted)?;
        // Each option with its quantity, its resolved view and the formula it
        // quotes under; a straddle stands for its two options.
        let mut legs: Vec<(
            &AnyInstrument,
            f64,
            crate::market::context::PricingView<'_, f64>,
            Vec<crate::market::pricers::Caplet>,
        )> = Vec::new();
        let mut quoted: Option<StrategyQuote> = None;
        let mut live = false;
        for (instrument, quantity) in self.strategy_options() {
            let resolved = view.resolve(&instrument.risk_factors()?)?;
            let mut rows = Vec::new();
            match instrument {
                AnyInstrument::FxOption(o) => {
                    if o.barrier.is_some() {
                        return Err(refuse("implied volatility for a non-monotone FX barrier"));
                    }
                    let fixed = match &o.settlement {
                        crate::Settlement::Cash {
                            index, fixing_date, ..
                        } if o.delivery > resolved.as_of => resolved
                            .fixings
                            .observe_for_pair(
                                index,
                                o.base.code(),
                                o.quote.code(),
                                *fixing_date,
                                resolved.as_of,
                            )?
                            .is_some(),
                        _ => false,
                    };
                    live |= !fixed
                        && o.expiry > resolved.as_of
                        && o.delivery > resolved.as_of
                        && quantity != 0.;
                }
                AnyInstrument::InterestRateCapFloor(cap) => {
                    rows = cap.projected_optionlets(&resolved)?;
                    live |= quantity != 0.
                        && rows.iter().any(|r| r.variance_years > 0. && r.weight != 0.);
                }
                _ => live = true,
            }
            let this = match instrument {
                AnyInstrument::FxOption(o) => StrategyQuote::Lognormal(
                    crate::marketdata::fx::CurrencyPair::new(o.base, o.quote),
                ),
                AnyInstrument::InterestRateCapFloor(cap) => StrategyQuote::Cap(
                    cap.currency,
                    resolved
                        .cap_vol
                        .as_ref()
                        .ok_or_else(|| refuse("implied_vol without cap vols"))?
                        .convention(),
                ),
                AnyInstrument::EuropeanSwaption(s) => {
                    let surface = resolved
                        .swaption_vol
                        .as_ref()
                        .ok_or_else(|| refuse("implied_vol without a swaption vol surface"))?;
                    match surface.convention() {
                        crate::marketdata::rate_vol::VolConvention::Normal => {
                            StrategyQuote::Normal(s.underlying.currency())
                        }
                        crate::marketdata::rate_vol::VolConvention::Lognormal => {
                            StrategyQuote::LognormalRate(s.underlying.currency())
                        }
                    }
                }
                _ => return Err(refuse("implied_vol over a trade that is not an option")),
            };
            match &quoted {
                None => quoted = Some(this),
                Some(first) if *first == this => {}
                Some(_) => return Err(refuse("implied_vol over legs of more than one strategy")),
            }
            legs.push((instrument, quantity, resolved, rows));
        }
        let Some(quote) = quoted else {
            return Err(refuse("implied_vol on an empty book"));
        };
        if !live {
            return Err(refuse("implied volatility requires an unfixed live option"));
        }
        let target = match premium {
            Some(p) => p,
            None => legs
                .iter()
                .try_fold(0.0, |acc, (instrument, quantity, view, _)| {
                    Ok::<_, PricingError>(
                        acc + crate::market::context::Priceable::<f64>::npv(*instrument, view)?
                            * quantity,
                    )
                })?,
        };
        if target == 0.0 {
            return Err(refuse("implied_vol of a zero premium"));
        }
        // Priced flat at `vol`, relative to the premium.
        let at_vol = |vol: f64| -> Result<f64, PricingError> {
            let mut sum = 0.0;
            for (instrument, quantity, view, rows) in &legs {
                let leg = match instrument {
                    AnyInstrument::InterestRateCapFloor(cap) => {
                        cap.flat_optionlets(view, rows, vol)?
                    }
                    AnyInstrument::FxOption(o) => o.npv_at_vol(view, vol)?,
                    AnyInstrument::EuropeanSwaption(s) => s.npv_at_vol(view, vol)?,
                    _ => unreachable!("the homogeneity check admits only options"),
                };
                sum += leg * quantity;
            }
            Ok(sum / target - 1.0)
        };
        let (lo, hi) = quote.bracket();
        let mut failed: Option<PricingError> = None;
        let solved = brent_monotone(
            |vol| match at_vol(vol) {
                Ok(residual) => residual,
                Err(e) => {
                    failed.get_or_insert(e);
                    f64::NAN
                }
            },
            lo,
            hi,
            0.0,
            SolveTolerance::default(),
            IMPLIED_VOL_ITERATION_CAP,
        );
        if let Some(e) = failed {
            return Err(e);
        }
        match solved {
            Ok(solved) => Ok(solved.value),
            Err(SolveFailure::Unbracketed { .. }) => Err(PricingError::UnbracketedSolve { lo, hi }),
            Err(SolveFailure::Unconverged {
                residual,
                iterations,
            }) => Err(PricingError::SolverUnconverged {
                solver: "implied_vol",
                residual,
                iterations,
            }),
        }
    }

    /// Every option the book holds with its quantity, a straddle read as its
    /// two options.
    fn strategy_options(&self) -> Vec<(&AnyInstrument, f64)> {
        self.trades
            .iter()
            .flat_map(|trade| match &*trade.instrument {
                AnyInstrument::Straddle(s) => {
                    vec![(&s.first, trade.quantity), (&s.second, trade.quantity)]
                }
                other => vec![(other, trade.quantity)],
            })
            .collect()
    }

    /// The book restricted to the trades `lens` selects.
    #[must_use]
    pub fn through(&self, lens: &Lens) -> Book {
        Book {
            repo_valuation: self.repo_valuation,
            trs_funding_valuation: self.trs_funding_valuation,
            trades: self
                .trades
                .iter()
                .filter(|t| lens.admits(t))
                .cloned()
                .collect(),
            reporting: self.reporting,
            scales: self.scales,
            meta: self.meta.clone(),
            market: self.market.clone(),
            fetched: crate::market::source::FetchReport::default(),
            moved_from: None,
            key_groups: std::sync::OnceLock::new(),
        }
    }

    // --- The market the book carries -------------------------------------------

    /// This book carrying `market`: the market its verbs value against, at
    /// the `as_of` each is asked for. Attaching does no IO — a snapshot the
    /// market lacks is fetched by [`fetch_market_data`](Self::fetch_market_data),
    /// and no other Rust verb calls a source.
    #[must_use]
    pub fn attach_market(mut self, market: MarketContext) -> Self {
        self.market = Some(market);
        // A fetch in flight was for the market replaced: nothing to put back.
        self.moved_from = None;
        self
    }

    /// The market this book carries, if any.
    #[must_use]
    pub fn market_context(&self) -> Option<&MarketContext> {
        self.market.as_ref()
    }

    /// What the book's last fetch asked for and got.
    #[must_use]
    pub fn last_fetch(&self) -> &crate::market::source::FetchReport {
        &self.fetched
    }

    /// Fetches what this book needs at `as_of` from its market's data source
    /// and keeps it: the market (an undated one where the book carries none)
    /// is moved to `as_of`, and recipes, the demand, **one** fetch and the
    /// build follow. Where the market already holds everything the book reads,
    /// no source is called. On a refusal the book's market is left as it was,
    /// and [`last_fetch`](Self::last_fetch) still says what was asked.
    ///
    /// The one Rust verb that does IO, and so the one taking `&mut self`.
    ///
    /// The market keeps the snapshot of every date it was fetched at, so a
    /// book valued daily for a year holds a year of them; drop the dates no
    /// longer needed with [`MarketContext::without`].
    ///
    /// # Errors
    /// [`SnapshotError`](crate::market::source::SnapshotError) — a refused
    /// recipe, the source's own failure, every gap at once, or a curve that
    /// did not solve.
    pub fn fetch_market_data(
        &mut self,
        as_of: Date,
    ) -> Result<(), crate::market::source::SnapshotError> {
        self.fetch_with_settlements(as_of, &[])
    }

    fn fetch_with_settlements(
        &mut self,
        as_of: Date,
        settlements: &[(String, Date)],
    ) -> Result<(), crate::market::source::SnapshotError> {
        use crate::market::source::SnapshotError;
        // A date that asks nothing — every verb at a date already held —
        // only moves the market there: one copy and one demand, where the
        // halves below would take four of each to reach the same market.
        let base = self.fetch_base(as_of);
        let mut demand = base.demand(self).map_err(SnapshotError::Pricing)?;
        let extras: Vec<_> = settlements
            .iter()
            .filter(|(key, day)| base.try_fixing(key, *day).is_none())
            .cloned()
            .collect();
        if !extras.is_empty() {
            demand.fixings.extend_from_slice(&extras);
            demand.fixings.sort();
            demand.fixings.dedup();
        }
        if !demand.asks() && demand.unresolved.is_empty() {
            self.market = Some(base);
            return Ok(());
        }
        // `market_data_demand` keeps the market moved to `as_of` before anything is
        // fetched; a failure past it puts the market back, so a failed fetch
        // leaves the book's date and dates as they were.
        self.remember_the_move();
        let fetched = self.fetch_moving(as_of, &demand, &extras);
        self.settle(fetched.is_ok());
        fetched
    }

    /// The fetch past [`fetch_market_data`](Self::fetch_market_data)'s fast
    /// path: recipes, the demand, one fetch and the build, the market moved to
    /// `as_of` on the way — the caller restores it on a refusal.
    fn fetch_moving(
        &mut self,
        as_of: Date,
        demand: &crate::market::source::Demand,
        settlements: &[(String, Date)],
    ) -> Result<(), crate::market::source::SnapshotError> {
        use crate::market::source::{FetchReport, MarketData, SnapshotError};
        let source = self
            .market
            .as_ref()
            .and_then(MarketContext::data_source)
            .cloned();
        // A source that fails leaves a report saying what was asked and that
        // none of it came back — never the last date's report.
        let failed = |book: &mut Self, demand: &crate::market::source::Demand, e| {
            book.fetched = FetchReport::of(demand, &MarketData::default());
            SnapshotError::Source(e)
        };
        let recipes = match (self.recipe_ask(as_of)?, source.as_ref()) {
            (Some(ask), Some(source)) => match source.recipes() {
                Some(port) => port.recipes(&ask).map_err(|e| failed(self, demand, e))?,
                None => Vec::new(),
            },
            _ => Vec::new(),
        };
        let mut demand = self.market_data_demand(as_of, &recipes)?;
        if !settlements.is_empty() {
            demand.fixings.extend_from_slice(settlements);
            demand.fixings.sort();
            demand.fixings.dedup();
        }
        let (data, asked) = match source.as_ref() {
            Some(source) if demand.asks() => (
                source
                    .market_data()
                    .fetch(&demand, as_of)
                    .map_err(|e| failed(self, &demand, e))?,
                true,
            ),
            // No source, or nothing to ask: whatever the demand names is a
            // gap, and `install_market_data` names every one.
            _ => (MarketData::default(), false),
        };
        self.install_market_data(&demand, &data)?;
        // What a source was asked is what a refresh asks again.
        if asked && let Some(market) = self.market.take() {
            self.market = Some(market.remembering(&demand));
        }
        Ok(())
    }

    /// Asks the market's data source again for every input the book's market
    /// fetched at `as_of`, and keeps the result: the market moved to `as_of`
    /// and refreshed as [`MarketContext::refresh`] refreshes it. Where the
    /// market fetched nothing at `as_of` no source is called. On a refusal
    /// the book's market is left as it was.
    ///
    /// # Errors
    /// [`SnapshotError`](crate::market::source::SnapshotError), as
    /// [`MarketContext::refresh`].
    pub fn refresh_market_data(
        &mut self,
        as_of: Date,
    ) -> Result<(), crate::market::source::SnapshotError> {
        let refreshed = self.fetch_base(as_of).refresh()?;
        self.fetched = refreshed.last_fetch().clone();
        self.market = Some(refreshed);
        Ok(())
    }

    /// The book's market at `as_of` as a fetch starts from: the market it
    /// carries (an undated one where it carries none), moved to `as_of`.
    fn fetch_base(&self, as_of: Date) -> MarketContext {
        self.market
            .clone()
            .unwrap_or_else(MarketContext::undated)
            .on(as_of)
    }

    /// Whether a valuation at `as_of` needs nothing fetched first: the book
    /// carries a market, and either that market has no data source to ask or
    /// it already stands at `as_of` holding everything the book reads there.
    ///
    /// Reads the book only. Where it is `true`,
    /// [`fetch_market_data`](Self::fetch_market_data) at `as_of` would leave
    /// the book as it is, so a caller holding the book shared may value it
    /// without that call.
    #[must_use]
    pub fn needs_no_fetch(&self, as_of: Date) -> bool {
        let Some(market) = self.market.as_ref() else {
            return false;
        };
        if market.data_source().is_none() {
            return true;
        }
        market.as_of() == Some(as_of)
            && market
                .demand(self)
                .is_ok_and(|demand| !demand.asks() && demand.unresolved.is_empty())
    }

    /// The first half of a fetch: what a recipe source must be asked before
    /// the demand at `as_of` can be stated — or `None` where nothing is to be
    /// asked: the date asks the source for nothing, or every key the book
    /// reads has the caller's own recipe or was already asked at that date.
    ///
    /// # Errors
    /// [`SnapshotError::Pricing`](crate::market::source::SnapshotError::Pricing)
    /// where a trade cannot state what it reads.
    pub fn recipe_ask(
        &self,
        as_of: Date,
    ) -> Result<Option<crate::market::source::RecipeAsk>, crate::market::source::SnapshotError>
    {
        use crate::market::source::SnapshotError;
        let market = self.fetch_base(as_of);
        let demand = market.demand(self).map_err(SnapshotError::Pricing)?;
        if !demand.asks() && demand.unresolved.is_empty() {
            return Ok(None);
        }
        market.recipe_ask(self)
    }

    /// The second half's start: `recipes` — a source's answer to
    /// [`recipe_ask`](Self::recipe_ask) — kept as the source's recipes for
    /// `as_of`, the book's market moved to `as_of`, and that date's demand.
    /// Recipes given where nothing was asked are kept too, and no key is
    /// recorded as asked.
    ///
    /// # Errors
    /// [`SnapshotError::Recipe`](crate::market::source::SnapshotError::Recipe)
    /// naming a recipe the builder refuses; `Pricing` where a trade cannot
    /// state what it reads.
    pub fn market_data_demand(
        &mut self,
        as_of: Date,
        recipes: &[crate::statics::recipes::RecipeSpec],
    ) -> Result<crate::market::source::Demand, crate::market::source::SnapshotError> {
        use crate::market::source::{RecipeAsk, SnapshotError};
        let asked = self.recipe_ask(as_of)?;
        let market = self.fetch_base(as_of);
        let market = match (&asked, recipes.is_empty()) {
            (Some(ask), _) => market.with_source_recipes_answered(ask, recipes)?,
            (None, false) => market.with_source_recipes_answered(
                &RecipeAsk {
                    as_of,
                    keys: Vec::new(),
                },
                recipes,
            )?,
            (None, true) => market,
        };
        let demand = market.demand(self).map_err(SnapshotError::Pricing)?;
        self.remember_the_move();
        self.market = Some(market);
        Ok(demand)
    }

    /// Keeps the market a fetch is about to move away from — the first one,
    /// where a fetch is already in flight.
    fn remember_the_move(&mut self) {
        if self.moved_from.is_none() {
            self.moved_from = Some(match &self.market {
                Some(market) => MovedFrom::Market(Box::new(market.clone())),
                None => MovedFrom::Nothing,
            });
        }
    }

    /// Ends a fetch begun by [`market_data_demand`](Self::market_data_demand): on success the
    /// market it moved away from is forgotten, on a refusal it is put back.
    fn settle(&mut self, succeeded: bool) {
        if let Some(before) = self.moved_from.take()
            && !succeeded
        {
            self.market = match before {
                MovedFrom::Market(market) => Some(*market),
                MovedFrom::Nothing => None,
            };
        }
    }

    /// The last half: `data` — a source's answer to `demand` — built into the
    /// book's market at `demand.as_of` as
    /// [`MarketContext::with_market_data`] builds it, and kept;
    /// [`last_fetch`](Self::last_fetch) written from the two, on a
    /// refusal as well. A demand that asks nothing and names no gap changes
    /// nothing and leaves the last report standing.
    ///
    /// # Errors
    /// [`SnapshotError`](crate::market::source::SnapshotError) — every gap at
    /// once, a stamp from the future, a curve that did not solve — leaving the
    /// market as it was; `Malformed` where `demand` was stated for another
    /// state of the book's market than the one it would be built into.
    pub fn install_market_data(
        &mut self,
        demand: &crate::market::source::Demand,
        data: &crate::market::source::MarketData,
    ) -> Result<(), crate::market::source::SnapshotError> {
        let installed = self.install_on_the_move(demand, data);
        self.settle(installed.is_ok());
        installed
    }

    /// [`install_market_data`](Self::install_market_data)'s body, the market already moved to the
    /// demand's date; `install_market_data` settles the move.
    fn install_on_the_move(
        &mut self,
        demand: &crate::market::source::Demand,
        data: &crate::market::source::MarketData,
    ) -> Result<(), crate::market::source::SnapshotError> {
        use crate::market::source::{FetchReport, SnapshotError};
        let market = self.fetch_base(demand.as_of);
        // A demand from before another fetch moved the market asks less than
        // the market now needs; building it would leave a gap unnamed — an
        // empty one included.
        let current = market.demand(self).map_err(SnapshotError::Pricing)?;
        if !demand_covers(demand, &current) {
            return Err(SnapshotError::Malformed(format!(
                "the demand as of {} was stated for another state of the book's market: \
                 state it again with market_data_demand",
                demand.as_of
            )));
        }
        if !demand.asks() && demand.unresolved.is_empty() {
            self.market = Some(market);
            return Ok(());
        }
        self.fetched = FetchReport::of(demand, &market.canonical_quotes(data));
        let built = market.with_market_data(demand, data)?;
        self.market = Some(built);
        Ok(())
    }

    /// `as_of`, else the date of the market the book carries.
    ///
    /// # Errors
    /// [`PricingError::Undated`] with no date given and none on the market.
    fn date_or_market(&self, as_of: Option<Date>) -> Result<Date, PricingError> {
        as_of
            .or_else(|| self.market.as_ref().and_then(MarketContext::as_of))
            .ok_or(PricingError::Undated)
    }

    /// The book's market at `as_of`, borrowed where it is already there.
    ///
    /// # Errors
    /// [`PricingError::NoSnapshot`] where the book carries no market, or one
    /// holding no snapshot at `as_of`.
    fn market_at(&self, as_of: Date) -> Result<std::borrow::Cow<'_, MarketContext>, PricingError> {
        let market = self
            .market
            .as_ref()
            .ok_or(PricingError::NoSnapshot { as_of })?;
        if market.as_of() == Some(as_of) {
            return Ok(std::borrow::Cow::Borrowed(market));
        }
        if !market.dates().contains(&as_of) {
            return Err(PricingError::NoSnapshot { as_of });
        }
        Ok(std::borrow::Cow::Owned(market.clone().on(as_of)))
    }

    /// The book's present value at `as_of`, against the market it carries.
    ///
    /// # Errors
    /// [`PricingError::NoSnapshot`] where the book's market holds no snapshot
    /// at `as_of` — fetch one with [`fetch_market_data`](Self::fetch_market_data)
    /// — and whatever resolution or a pricer reports.
    pub fn npv(&self, as_of: impl Into<Option<Date>>) -> Result<f64, PricingError> {
        self.npv_on(&*self.market_at(self.date_or_market(as_of.into())?)?)
    }

    /// Each trade's value at `as_of`, in its own currency and in the P&L
    /// currency: [`npv_by_trade_on`](Self::npv_by_trade_on) against the market
    /// the book carries.
    ///
    /// # Errors
    /// As [`npv`](Self::npv) and [`npv_by_trade_on`](Self::npv_by_trade_on).
    pub fn npv_by_trade(&self, as_of: impl Into<Option<Date>>) -> Result<Records, PricingError> {
        self.npv_by_trade_on(&*self.market_at(self.date_or_market(as_of.into())?)?)
    }

    /// The book's value and its risk vector at `as_of`, from one pass.
    ///
    /// # Errors
    /// As [`npv`](Self::npv), and the read-back.
    ///
    /// # Panics
    /// If another recording is already open on this thread.
    pub fn risk(&self, as_of: impl Into<Option<Date>>) -> Result<(f64, RiskVector), RiskError> {
        self.risk_on(&*self.market_at(self.date_or_market(as_of.into())?)?)
    }

    /// The book's value, its risk vector and the market both were read on,
    /// at `as_of`, from one pass: the frame every reading is taken from, owned
    /// so it outlives the book's borrow — what Python's `Book.risk` returns.
    ///
    /// # Errors
    /// As [`risk`](Self::risk).
    ///
    /// # Panics
    /// If another recording is already open on this thread.
    pub fn risk_frame(
        &self,
        as_of: impl Into<Option<Date>>,
    ) -> Result<crate::market::frame::OwnedRiskFrame, RiskError> {
        let market = self.market_at(self.date_or_market(as_of.into())?)?;
        let (npv, risk) = self.risk_on(&market)?;
        Ok(crate::market::frame::OwnedRiskFrame::new(
            risk,
            npv,
            market.into_owned(),
        ))
    }

    /// `measures` over this book at `as_of`, from one risk pass.
    ///
    /// # Errors
    /// As [`risk`](Self::risk); a bumped measure is refused before the pass.
    ///
    /// # Panics
    /// If another recording is already open on this thread.
    pub fn report<R: Into<Request> + Copy>(
        &self,
        measures: &[R],
        as_of: impl Into<Option<Date>>,
    ) -> Result<Vec<Row>, RiskError> {
        self.report_on(
            &*self.market_at(self.date_or_market(as_of.into())?)?,
            measures,
        )
    }

    /// `measures` over each position alone at `as_of`: the rows
    /// [`report`](Self::report) gives a book of that one trade, under a
    /// leading `trade` column carrying its id — one risk pass per position,
    /// in booking order, on the market, reporting currency and scales this
    /// book carries. Two positions booked under one id are two blocks of
    /// rows carrying that id, as [`npv_by_trade`](Self::npv_by_trade) keeps
    /// them apart. A first-order measure's rows sum over the trades to the
    /// book's own.
    ///
    /// # Errors
    /// As [`report`](Self::report), from the first position that refuses.
    ///
    /// # Panics
    /// If another recording is already open on this thread.
    pub fn report_by_trade<R: Into<Request> + Copy>(
        &self,
        measures: &[R],
        as_of: impl Into<Option<Date>>,
    ) -> Result<Records, RiskError> {
        let market = self.market_at(self.date_or_market(as_of.into())?)?;
        let mut ids = Vec::new();
        let mut rows = Vec::new();
        // One recording per block of trades, swept once per trade, where the
        // report takes a derivative and the trades share a currency to report
        // in. Anything it cannot answer, a failure included, is left to the
        // trade-by-trade passes below, which report it themselves.
        let requests: Vec<Request> = measures.iter().map(|m| (*m).into()).collect();
        let derivative = requests.iter().any(|r| !matches!(r.measure, Measure::Npv));
        if derivative
            && in_one_pass(&requests).is_ok()
            && let Ok(Some(reporting)) = self.reporting_currency()
            && let Ok(by_trade) = self.risk_by_trade(&market, reporting, |npv, risk| {
                rows_of(&requests, &self.scales, &market, npv, risk)
            })
        {
            for (trade, own) in self.trades.iter().zip(by_trade) {
                ids.extend(std::iter::repeat_n(trade.id.clone(), own.len()));
                rows.extend(own);
            }
            let mut columns = vec![("trade", Column::Text(ids))];
            columns.extend(report_records(&rows).iter().cloned());
            return Ok(Records::new(columns));
        }
        for trade in &self.trades {
            let own = self
                .alone(trade, self.reporting)
                .report_on(&market, measures)?;
            ids.extend(std::iter::repeat_n(trade.id.clone(), own.len()));
            rows.extend(own);
        }
        let mut columns = vec![("trade", Column::Text(ids))];
        columns.extend(report_records(&rows).iter().cloned());
        Ok(Records::new(columns))
    }

    /// The one flat volatility the book's options reprice to `premium` at,
    /// at `as_of` — see [`implied_vol_on`](Self::implied_vol_on).
    ///
    /// # Errors
    /// As [`implied_vol_on`](Self::implied_vol_on), and a missing snapshot.
    pub fn implied_vol(
        &self,
        premium: Option<f64>,
        as_of: impl Into<Option<Date>>,
    ) -> Result<f64, PricingError> {
        self.implied_vol_on(
            &*self.market_at(self.date_or_market(as_of.into())?)?,
            premium,
        )
    }

    /// The catalogued measures this book can answer, limited to those its
    /// market at `as_of` can supply where it holds a snapshot there. Never
    /// fetches.
    ///
    /// # Errors
    /// [`PricingError`] from a trade that cannot state its risk factors.
    pub fn available_measures(
        &self,
        as_of: impl Into<Option<Date>>,
    ) -> Result<Vec<&'static Preset>, PricingError> {
        let held = self
            .date_or_market(as_of.into())
            .and_then(|as_of| self.market_at(as_of));
        match held {
            Ok(market) => self.available_measures_on(Some(&market)),
            Err(_) => self.available_measures_on(None),
        }
    }

    /// The bumped sensitivity `kind` at `as_of`: one `(key, value)` row per
    /// credit index or entity, as the module function it names computes it.
    ///
    /// # Errors
    /// As the module function, and a missing snapshot.
    pub fn credit_bumps(
        &self,
        kind: Sensitivity,
        bump: f64,
        as_of: impl Into<Option<Date>>,
    ) -> Result<Vec<(String, f64)>, CreditBumpError> {
        let market = self.market_at(self.date_or_market(as_of.into())?)?;
        match kind {
            Sensitivity::Correlation => correlation_sensitivities(self, &market, bump),
            Sensitivity::Recovery => recovery_sensitivities(self, &market, bump),
            Sensitivity::RecoveryQuoteHeld => {
                quote_held_recovery_sensitivities(self, &market, bump)
            }
        }
    }

    /// This book on its market at `as_of` under `scenario`: a new book whose
    /// market is the shocked one, at `as_of`.
    ///
    /// # Errors
    /// [`ScenarioError`] from the shock, and a missing snapshot.
    pub fn under(
        &self,
        scenario: &Scenario,
        as_of: impl Into<Option<Date>>,
    ) -> Result<Book, ScenarioError> {
        let shocked = self
            .market_at(self.date_or_market(as_of.into())?)?
            .under(scenario)?;
        Ok(self.clone().attach_market(shocked))
    }

    /// The step-revaluation explain of this book from its snapshot at
    /// `start` to `end` — see [`explain_pnl`](crate::analytics::pnl::explain_pnl).
    ///
    /// Within one day (`start == end`) the snapshot held is the start,
    /// it is fetched again from the market's source (which answers the latest
    /// it holds), and the new snapshot — kept as the book's — is the end.
    ///
    /// Across days the snapshot held at `start` is the start and the book's
    /// fetch at `end` the end, and two legs come first: the cash the book
    /// was paid after `start` and up to `end`, and the carry — the book on
    /// `start`'s quotes rebuilt at `end`, each print it reads in between
    /// at the forecast `start`'s curves projected, less its value at
    /// `start`. The rest is the same-day ladder from that rolled market.
    /// What no source serves — vols, credit curves, model marks — is not
    /// rolled: the rolled market takes it as `end` holds it, so its
    /// day's move lands in the carry.
    ///
    /// # Errors
    /// [`BookPnlError`].
    pub fn explain_pnl(
        &mut self,
        start: Date,
        end: Date,
        order: &[RiskAxis],
    ) -> Result<crate::analytics::pnl::ExplainReport, BookPnlError> {
        if start != end {
            return self.rolled_across_days(start, end, |book, before, rolled, after| {
                book.explained_across_days(before, rolled, after, order)
            });
        }
        self.refetched(start, end, |book, before, after| {
            crate::analytics::pnl::explain_pnl(book, before, after, order)
        })
    }

    /// This book's explain across days between markets already built: its
    /// own cash paid after `before`'s date and up to `after`'s, then
    /// [`explain_across_days`](crate::analytics::pnl::explain_across_days).
    /// No IO: `rolled` and `after` may be another book's, where they hold
    /// everything this one reads.
    fn explained_across_days(
        &self,
        before: &MarketContext,
        rolled: &MarketContext,
        after: &MarketContext,
        order: &[RiskAxis],
    ) -> Result<crate::analytics::pnl::ExplainReport, BookPnlError> {
        let cash = self.cash_paid(before, after.reference_date(), Some(after))?;
        Ok(crate::analytics::pnl::explain_across_days(
            self, before, rolled, after, cash, order,
        )?)
    }

    /// `attribute` run over the three markets an explain across days reads:
    /// the snapshot held at `start`, that snapshot's quotes rebuilt at
    /// `end`, and this book's fetch at `end`, which becomes the
    /// book's. On any failure the book keeps the market it had.
    fn rolled_across_days<T>(
        &mut self,
        start: Date,
        end: Date,
        attribute: impl FnOnce(
            &Book,
            &MarketContext,
            &MarketContext,
            &MarketContext,
        ) -> Result<T, BookPnlError>,
    ) -> Result<T, BookPnlError> {
        if end < start {
            return Err(BookPnlError::Backward { start, end });
        }
        let before = self.market_at(start)?.into_owned();
        if before.fetched().is_none() {
            return Err(BookPnlError::NothingToRoll { as_of: start });
        }
        let kept = self.market.clone();
        let mut settlements = Vec::new();
        for trade in &self.trades {
            if let AnyInstrument::BondTotalReturnSwap(swap) = trade.instrument.as_ref()
                && swap.requires_settlement_fixings()
            {
                settlements.extend(
                    swap.settlement_fixings(start, end)
                        .into_iter()
                        .filter(|(key, day)| {
                            *day >= start && before.try_fixing(key, *day).is_none()
                        }),
                );
            }
        }
        let result = self
            .fetch_with_settlements(end, &settlements)
            .map_err(BookPnlError::from)
            .and_then(|()| {
                let after = self.market_at(end)?.into_owned();
                let (rolled, _) = self.rolled_to(&before, end, &after, false)?;
                // Settlement-only observations already enter paid cash. Keep them
                // unchanged across the attribution step, which otherwise treats
                // every new series as a projected interest rate.
                let cash_prints: Vec<_> = settlements
                    .iter()
                    .filter(|(key, day)| rolled.try_fixing(key, *day).is_none())
                    .filter_map(|(key, day)| {
                        after
                            .try_fixing(key, *day)
                            .map(|value| (key.clone(), *day, value))
                    })
                    .collect();
                let rolled = rolled.with_fixings_fetched(&cash_prints, end);
                attribute(self, &before, &rolled, &after)
            });
        if result.is_err() {
            self.market = kept;
        }
        result
    }

    /// `before`'s quotes rebuilt at `horizon`, with the prints it set at
    /// their forecast: `held`'s recipes and fixing
    /// history moved to `horizon`, the strips and spots `before` was fetched
    /// from, the prints `before` held, and each print learnt since at the
    /// forecast `before` projected it at. What no source serves is carried
    /// from `held`.
    ///
    /// The explain across days passes its fetched ending market as `held`,
    /// at `horizon` already. The forward-looking carry and roll passes the
    /// forwards-realised market, so nothing is learnt after `before`'s date,
    /// and `only_quoted`: the rebuild asks only for the strips `before` was
    /// built from, as a quote sheet states some of a recipe's segments and
    /// the recipe solves on those alone.
    fn rolled_to(
        &self,
        before: &MarketContext,
        horizon: Date,
        held: &MarketContext,
        only_quoted: bool,
    ) -> Result<(MarketContext, Vec<Print>), BookPnlError> {
        let Some(quotes) = before.fetched() else {
            return Err(BookPnlError::NothingToRoll {
                as_of: before.reference_date(),
            });
        };
        let base = held
            .clone()
            .emptied_at(horizon)
            .without_fixings_fetched_on(horizon);
        let mut demand = base.demand(self)?;
        if only_quoted {
            demand
                .strips
                .retain(|k| quotes.strips.iter().any(|s| s.template == k.template));
        }
        let mut data = quotes.clone();
        let mut forecast = Vec::new();
        let mut needed = demand.fixings.clone();
        if only_quoted {
            // Rolled forward, a dated quote (a meeting window, a futures
            // contract) may have started by the horizon: its calibration instrument reads the
            // prints in between, at today's forecast as the book's do.
            for print in crate::market::source::calibration_instrument_fixings(
                &base, &demand, quotes, horizon,
            ) {
                if !needed.contains(&print) {
                    needed.push(print);
                }
            }
        }
        for (series, date) in &needed {
            if data
                .fixings
                .iter()
                .any(|(s, d, _)| s == series && d == date)
            {
                continue;
            }
            let value = before
                .try_fixing(series, *date)
                .or_else(|| crate::analytics::pnl::forecast_of(before, series, *date).ok())
                // Limitation: a series no projection curve forecasts (an FX
                // fixing) rolls at its print, so its move lands in the carry;
                // upgrade with the FX forward off `before`.
                .or_else(|| held.try_fixing(series, *date));
            if let Some(value) = value {
                data.fixings.push((series.clone(), *date, value));
                forecast.push((series.clone(), *date, value));
            }
        }
        let rolled = base
            .with_market_data(&demand, &data)?
            .carrying_unfetched(held);
        Ok((rolled, forecast))
    }

    /// What the book is paid after `before`'s date and up to `to`, in its
    /// reporting currency at `before`'s spots: each trade's cashflow rows
    /// paying in that window, as `before` projects them, signed by side and
    /// scaled by quantity. A bullet trading ex-dividend has no cashflow
    /// table, and is paid what its holder is owed over the window instead:
    /// see [`ex_div_bullet_cash`].
    fn cash_paid(
        &self,
        before: &MarketContext,
        to: Date,
        close: Option<&MarketContext>,
    ) -> Result<f64, BookPnlError> {
        let Some(reporting) = self.reporting_currency()? else {
            return Ok(0.0);
        };
        let mut cash = 0.0;
        for trade in &self.trades {
            let named = |e: PricingError| e.in_trade(&trade.id);
            // Balance marks and manufactured coupons are not cash payments.
            // An open repo rolls rather than settling its illustrative far leg.
            let from = before.reference_date();
            let owed = match trade.instrument.as_ref() {
                AnyInstrument::SecuritiesLoan(loan) => {
                    Some(loan.cash_through(before, to).map_err(named)? * trade.quantity)
                }
                AnyInstrument::Repo(repo) => Some(
                    trade
                        .repo_payments(from, to, |d| repo.cash_through(before, d, false))
                        .map_err(named)?,
                ),
                AnyInstrument::OpenRepo(open) => Some(
                    trade
                        .repo_payments(from, to, |d| open.repo.cash_through(before, d, true))
                        .map_err(named)?,
                ),
                AnyInstrument::TriPartyRepo(tri) => Some(
                    trade
                        .repo_payments(from, to, |d| tri.cash_leg.cash_through(before, d, false))
                        .map_err(named)?,
                ),
                _ => ex_div_bullet_cash(&trade.instrument, from, to)
                    .map(|cash| cash * trade.quantity),
            };
            if let Some(owed) = owed {
                let currency = trade.instrument.currency();
                let collateral =
                    crate::market::store::collateral_currency_of(&trade.instrument, currency);
                cash += converted_today(before, owed, currency, reporting, collateral)
                    .map_err(named)?;
                continue;
            }
            let records = settlement_records(&trade.instrument, before, close);
            let table = match records {
                Ok(table) => table,
                // Limitation: a product with no cashflow table (an option, a
                // future) pays no cash here, so an exercise or expiry inside
                // the window lands in the carry; upgrade with a settlement
                // flow per product.
                Err(PricingError::UnsupportedForProduct { .. }) => continue,
                Err(e) => return Err(named(e).into()),
            };
            let (
                Some(Column::Date(paid)),
                Some(Column::Number(amounts)),
                Some(Column::Text(sides)),
                Some(Column::Text(currencies)),
            ) = (
                table.column("payment_date"),
                table.column("amount"),
                table.column("direction"),
                table.column("currency"),
            )
            else {
                continue;
            };
            for (((paid, amount), side), currency) in
                paid.iter().zip(amounts).zip(sides).zip(currencies)
            {
                if paid.is_none_or(|paid| paid > to) || amount.is_nan() {
                    continue;
                }
                // Upfront remains in TRS PV through its opening date.
                if let AnyInstrument::BondTotalReturnSwap(swap) = trade.instrument.as_ref()
                    && paid == &Some(to)
                    && to == swap.reset_schedule[0]
                {
                    continue;
                }
                let sign = if side == "pay" { -1.0 } else { 1.0 };
                let currency: Currency = currency.parse().map_err(|_| {
                    named(PricingError::MalformedDeclaration {
                        product: trade.instrument.product_name(),
                        detail: format!("a cashflow row's currency {currency} is not one"),
                    })
                })?;
                let collateral = crate::market::store::collateral_currency_of(
                    &trade.instrument,
                    trade.instrument.currency(),
                );
                cash += converted_today(
                    before,
                    sign * amount * trade.quantity_at(paid.unwrap_or(to)),
                    currency,
                    reporting,
                    collateral,
                )
                .map_err(named)?;
            }
        }
        Ok(cash)
    }

    /// The book's carry and roll from its market's date to `horizon`, on
    /// that market alone: no fetch, no data source.
    ///
    /// Two markets at the horizon are built from today's:
    /// - **forwards realised** — every rate curve read forward from the
    ///   horizon, so each forward is the one today's curves imply;
    /// - **static curve** — today's quotes rebuilt unchanged at the horizon,
    ///   as [`explain_pnl`](Self::explain_pnl) builds its carry leg's market,
    ///   each print in between at today's forecast.
    ///
    /// `cash` is what the book is paid after today and up to the horizon,
    /// and for a bond trading ex-dividend also a coupon it has gone ex by
    /// the horizon and pays after it, which its value there no longer holds;
    /// `carry` is its value on the forwards-realised market less its value
    /// today; `roll` is its value on the static curve less that on the
    /// forwards-realised one; `total` is the three summed. A bullet bond
    /// carries at constant yield instead: its carry is its value at the
    /// horizon at today's yield less its value today, and its roll the
    /// static curve's value less that. A cash bond's
    /// carry is net of funding its value over the window at `repo(CCY)`
    /// where the market holds one, else at the currency's discount curve
    /// plus `repo_spread` (simple, ACT/365 fixed), which the report lists as
    /// assumed. Credit and inflation curves, vols, marks, FX spots and bond
    /// spreads are held at today's values and listed as held.
    ///
    /// # Errors
    /// [`BookPnlError::HorizonNotAfter`] for a horizon on or before the
    /// market's date; [`BookPnlError::NothingToRoll`] where the market holds
    /// no quotes to rebuild — it was neither fetched nor built from a quote
    /// sheet; otherwise whatever pricing or the risk pass refuses.
    pub fn carry_roll(
        &self,
        horizon: Horizon,
        repo_spread: f64,
    ) -> Result<CarryRollReport, BookPnlError> {
        let markets = self.carry_roll_markets(horizon)?;
        self.carry_roll_on(&markets, repo_spread)
    }

    /// [`carry_roll`](Self::carry_roll) one trade at a time, in book order,
    /// on the same two horizon markets, as one table: a leading `trade`
    /// column, then each trade's `leg`, `value` and `bp` rows, its `bp` over
    /// its own DV01. The values sum across trades to the book's.
    ///
    /// # Errors
    /// As [`carry_roll`](Self::carry_roll).
    pub fn carry_roll_by_trade(
        &self,
        horizon: Horizon,
        repo_spread: f64,
    ) -> Result<Records, BookPnlError> {
        let markets = self.carry_roll_markets(horizon)?;
        let reporting = self.reporting_currency()?;
        let (mut ids, mut legs, mut values, mut bps) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for trade in &self.trades {
            let own = self
                .alone(trade, reporting)
                .carry_roll_on(&markets, repo_spread)?;
            for (leg, value) in &own.legs {
                ids.push(trade.id.clone());
                legs.push(leg.label().to_owned());
                values.push(*value);
                bps.push(own.bp(*leg).unwrap_or(f64::NAN));
            }
        }
        Ok(Records::new(vec![
            ("trade", Column::Text(ids)),
            ("leg", Column::Text(legs)),
            ("value", Column::Number(values)),
            ("bp", Column::Number(bps)),
        ]))
    }

    /// A book of `trade` alone, reporting in `reporting` on this book's
    /// scales, for a verb that values one trade against a market it is
    /// handed. It holds no market and none of the other trades: built from
    /// the one trade rather than cut down from a copy of the whole book,
    /// which would copy every trade and the attached market once per trade.
    fn alone(&self, trade: &Trade, reporting: Option<Currency>) -> Book {
        Book {
            trades: vec![trade.clone()],
            repo_valuation: self.repo_valuation,
            trs_funding_valuation: self.trs_funding_valuation,
            reporting,
            scales: self.scales,
            meta: BookMeta::default(),
            market: None,
            fetched: crate::market::source::FetchReport::default(),
            moved_from: None,
            key_groups: std::sync::OnceLock::new(),
        }
    }

    /// Today's market and the two horizon markets a carry and roll reads.
    fn carry_roll_markets(&self, horizon: Horizon) -> Result<HorizonMarkets, BookPnlError> {
        let as_of = self.date_or_market(None)?;
        let at = horizon.from(as_of);
        if at <= as_of {
            return Err(BookPnlError::HorizonNotAfter { as_of, horizon: at });
        }
        let today = self.market_at(as_of)?.into_owned();
        let (realised, held) = today
            .forwards_realised(at)
            .map_err(|e| BookPnlError::Pricing(PricingError::from(e)))?;
        let (static_curve, forecast) = self.rolled_to(&today, at, &realised, true)?;
        let realised = realised.with_fixings_fetched(&forecast, at);
        Ok(HorizonMarkets {
            today,
            realised,
            static_curve,
            held,
        })
    }

    /// The carry and roll of this book on `markets`.
    fn carry_roll_on(
        &self,
        markets: &HorizonMarkets,
        repo_spread: f64,
    ) -> Result<CarryRollReport, BookPnlError> {
        let HorizonMarkets {
            today,
            realised,
            static_curve,
            held,
        } = markets;
        let as_of = today.reference_date();
        let horizon = realised.reference_date();
        let now = self.npv_on(today)?;
        let on_realised = self.npv_on(realised)?;
        let on_static = self.npv_on(static_curve)?;
        let cash = self.cash_paid(today, horizon, None)?;
        let (funding, mut assumed) = self.funding_cost(today, horizon, repo_spread)?;
        // A bullet bond carries at its yield, not on forwards realised: its
        // value at the horizon is read at today's yield, and that reading
        // stands in for its forwards-realised one in both carry and roll.
        let (realised_bonds, yield_held_bonds, unheld) =
            self.yield_held(today, realised, horizon)?;
        assumed.extend(unheld);
        let carried = on_realised - realised_bonds + yield_held_bonds;
        let carry = carried - now - funding;
        let roll = on_static - carried;
        let dv01 = self
            .report_on(today, &[presets::DV01])
            .map_err(BookPnlError::Risk)?
            .iter()
            .map(|row| row.value)
            .sum::<f64>();
        Ok(CarryRollReport {
            as_of,
            horizon,
            currency: self.reporting_currency()?,
            dv01,
            legs: vec![
                (CarryRollLeg::Cash, cash),
                (CarryRollLeg::Carry, carry),
                (CarryRollLeg::Roll, roll),
                (CarryRollLeg::Total, cash + carry + roll),
            ],
            held: held.clone(),
            assumed,
        })
    }

    /// For this book's cash bonds: their value on the forwards-realised
    /// market, their value at the horizon at today's yield, and a note for
    /// each bond with no yield reading, which keeps its forwards-realised
    /// carry. A bullet's yield is the one its value on `today`'s market
    /// implies, settling today, on its own convention; its value at the
    /// horizon is its dirty price there at that yield — the coupons paid in
    /// between are the cash leg. Both values are in the reporting currency
    /// at today's spots.
    fn yield_held(
        &self,
        today: &MarketContext,
        realised: &MarketContext,
        horizon: Date,
    ) -> Result<(f64, f64, Vec<String>), BookPnlError> {
        use crate::statics::calc_methods::YieldQuoteConvention;
        use crate::statics::securities::PriceBasis;
        let reporting = self.reporting_currency()?;
        let as_of = today.reference_date();
        let (mut on_realised, mut at_yield, mut unheld) = (0.0, 0.0, Vec::new());
        for trade in &self.trades {
            if !is_cash_bond(&trade.instrument) {
                continue;
            }
            let named = |e: PricingError| e.in_trade(&trade.id);
            let bullet = match &*trade.instrument {
                AnyInstrument::Callable(c) if c.schedule.is_empty() => &c.bond,
                other => {
                    unheld.push(format!(
                        "carry of {} on forwards realised: a {} has no yield reading",
                        trade.id,
                        other.product_name()
                    ));
                    continue;
                }
            };
            let currency = trade.instrument.currency();
            let mut one = self.alone(trade, reporting);
            on_realised += one.npv_on(realised).map_err(named)?;
            one.reporting = Some(currency);
            let own = one.npv_on(today).map_err(named)?;
            let units = trade.quantity * bullet.face / 100.0;
            if units == 0.0 {
                continue;
            }
            let dirty = own / units;
            let y = bullet
                .yield_(
                    dirty,
                    as_of,
                    PriceBasis::Dirty,
                    YieldQuoteConvention::Default,
                    None,
                )
                .map_err(|e| {
                    named(PricingError::MalformedDeclaration {
                        product: trade.instrument.product_name(),
                        detail: format!(
                            "its yield at a dirty price of {dirty} is not solvable: {e}"
                        ),
                    })
                })?;
            let then = bullet.price(
                y,
                horizon,
                PriceBasis::Dirty,
                YieldQuoteConvention::Default,
                None,
            ) * units;
            at_yield += match reporting {
                Some(to) => converted_today(today, then, currency, to, currency).map_err(named)?,
                None => then,
            };
        }
        Ok((on_realised, at_yield, unheld))
    }

    /// What funding this book's cash bonds costs from `today`'s date to
    /// `horizon`, in its reporting currency, and the funding assumed where
    /// the market holds no repo curve for a bond's currency. A bond worth
    /// `pv` today, financed at a discount factor `P` to the horizon, costs
    /// `pv · (1/P − 1)`.
    fn funding_cost(
        &self,
        today: &MarketContext,
        horizon: Date,
        repo_spread: f64,
    ) -> Result<(f64, Vec<String>), BookPnlError> {
        let reporting = self.reporting_currency()?;
        let as_of = today.reference_date();
        let tau = DayCountFraction::Act365Fixed.year_fraction(as_of, horizon);
        let mut cost = 0.0;
        let mut assumed: Vec<String> = Vec::new();
        for trade in &self.trades {
            if !is_cash_bond(&trade.instrument) {
                continue;
            }
            let currency = trade.instrument.currency();
            let code = currency.to_string();
            let financed = if today.holds_term(&CurveId::Repo(code.clone())) {
                today.repo_discount(&code, horizon)?
            } else {
                let base = today.discount_factor(currency, currency, horizon)?;
                let label = format!(
                    "repo({code}) = discount({code}) + {}bp flat",
                    format_bp(repo_spread)
                );
                if !assumed.contains(&label) {
                    assumed.push(label);
                }
                1.0 / (1.0 / base + repo_spread * tau)
            };
            let one = self.alone(trade, reporting);
            let pv = one.npv_on(today).map_err(|e| e.in_trade(&trade.id))?;
            cost += pv * (1.0 / financed - 1.0);
        }
        Ok((cost, assumed))
    }

    /// The predicted explain from `start` to `end`, on the terms of
    /// [`explain_pnl`](Self::explain_pnl).
    ///
    /// # Errors
    /// [`BookPnlError`].
    pub fn predicted_pnl(
        &mut self,
        start: Date,
        end: Date,
    ) -> Result<crate::analytics::pnl::PredictedPnl, BookPnlError> {
        self.refetched(start, end, crate::analytics::pnl::predicted_pnl)
    }

    /// The reset P&L from `start` to `end`, on the terms of
    /// [`explain_pnl`](Self::explain_pnl).
    ///
    /// # Errors
    /// [`BookPnlError`].
    pub fn reset_pnl(
        &mut self,
        start: Date,
        end: Date,
    ) -> Result<crate::analytics::pnl::ResetPnl, BookPnlError> {
        self.refetched(start, end, crate::analytics::pnl::reset_pnl)
    }

    /// `attribute` run over the held snapshot at `start` and a fresh fetch
    /// of the same date, which becomes the book's. The fetch asks again for
    /// every print the day's earlier fetch learnt, so a fixing restated
    /// during the day reaches the reset leg rather than being attributed to
    /// the curves. What the source does not serve — vols, credit curves,
    /// model marks — is carried from the held snapshot, so the fetch leaves
    /// it where it was. On any failure the book keeps the market it had.
    fn refetched<T>(
        &mut self,
        start: Date,
        end: Date,
        attribute: impl FnOnce(
            &Book,
            &MarketContext,
            &MarketContext,
        ) -> Result<T, crate::analytics::pnl::PnlError>,
    ) -> Result<T, BookPnlError> {
        if start != end {
            return Err(BookPnlError::AcrossDays { start, end });
        }
        let before = self.market_at(start)?.into_owned();
        let kept = self.market.replace(
            before
                .clone()
                .without(start)
                .without_fixings_fetched_on(start),
        );
        let result = self
            .fetch_market_data(start)
            .map_err(BookPnlError::from)
            .and_then(|()| {
                if let Some(fetched) = self.market.take() {
                    self.market = Some(fetched.carrying_unfetched(&before));
                }
                let after = self.market_at(start)?.into_owned();
                Ok(attribute(self, &before, &after)?)
            });
        if result.is_err() {
            self.market = kept;
        }
        result
    }
}

/// Whether `given` asks for everything `current` does.
fn demand_covers(
    given: &crate::market::source::Demand,
    current: &crate::market::source::Demand,
) -> bool {
    current.strips.iter().all(|s| given.strips.contains(s))
        && current.fixings.iter().all(|f| given.fixings.contains(f))
        && current.fx.iter().all(|p| given.fx.contains(p))
        && current
            .equity_spots
            .iter()
            .all(|n| given.equity_spots.contains(n))
        && current
            .future_prices
            .iter()
            .all(|c| given.future_prices.contains(c))
        && current
            .bond_quotes
            .iter()
            .all(|id| given.bond_quotes.contains(id))
        && current.credit.iter().all(|c| given.credit.contains(c))
}

/// A bumped sensitivity a book computes outside its one risk pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sensitivity {
    /// Each credit index's base correlation, bumped in parallel.
    Correlation,
    /// Each entity's market recovery, survival curve held.
    Recovery,
    /// Each entity's market recovery, CDS quotes held.
    RecoveryQuoteHeld,
}

impl_vocabulary! {
    Sensitivity, "sensitivity";
    Correlation       => "correlation";
    Recovery          => "recovery";
    RecoveryQuoteHeld => "recovery_quote_held";
}

/// A book's P&L that could not be produced.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum BookPnlError {
    /// The two dates differ, for a P&L that is only taken within one day:
    /// the prediction and the reset P&L. [`Book::explain_pnl`] takes the cash
    /// and carry/roll legs across days.
    AcrossDays {
        /// The starting date.
        start: Date,
        /// The ending date.
        end: Date,
    },
    /// The ending date is before the starting one.
    Backward {
        /// The starting date.
        start: Date,
        /// The ending date.
        end: Date,
    },
    /// The snapshot at the starting date was not fetched, so there are no
    /// quotes to rebuild at the ending date for the carry leg.
    NothingToRoll {
        /// The starting date.
        as_of: Date,
    },
    /// A carry and roll's horizon is on or before the market's date.
    HorizonNotAfter {
        /// The market's date.
        as_of: Date,
        /// The horizon asked for, as a date.
        horizon: Date,
    },
    /// A valuation or a market read the attribution needs failed.
    Pricing(PricingError),
    /// The fetch of the ending snapshot failed.
    Snapshot(crate::market::source::SnapshotError),
    /// The attribution itself failed.
    Pnl(crate::analytics::pnl::PnlError),
    /// The risk pass a carry and roll reads its DV01 from failed.
    Risk(RiskError),
}

impl fmt::Display for BookPnlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BookPnlError::AcrossDays { start, end } => write!(
                f,
                "a P&L from {start} to {end} crosses days: only explain_pnl takes the cash \
                 leg (flows paid between the dates) and the carry/roll leg (time passing \
                 with the quotes held); predict or read resets within one day"
            ),
            BookPnlError::Backward { start, end } => write!(
                f,
                "a P&L from {start} to {end} runs backward: the ending date is before the \
                 starting one"
            ),
            BookPnlError::NothingToRoll { as_of } => write!(
                f,
                "the market at {as_of} holds no quotes to rebuild at a later date for \
                 the carry/roll leg: it was neither fetched nor built from a quote \
                 sheet; fetch it with fetch_market_data or build it with \
                 with_recipe_quotes"
            ),
            BookPnlError::HorizonNotAfter { as_of, horizon } => write!(
                f,
                "a carry and roll's horizon {horizon} must be after the market's date \
                 {as_of}"
            ),
            BookPnlError::Pricing(e) => write!(f, "{e}"),
            BookPnlError::Snapshot(e) => write!(f, "{e}"),
            BookPnlError::Pnl(e) => write!(f, "{e}"),
            BookPnlError::Risk(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BookPnlError {
    /// The failure a wrapping variant carries: its message is already this
    /// error's, so the source is what lets a caller reach the class and the
    /// chain underneath it.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BookPnlError::Pricing(e) => Some(e),
            BookPnlError::Snapshot(e) => Some(e),
            BookPnlError::Pnl(e) => Some(e),
            BookPnlError::Risk(e) => Some(e),
            _ => None,
        }
    }
}

impl From<RiskError> for BookPnlError {
    fn from(e: RiskError) -> Self {
        BookPnlError::Risk(e)
    }
}

impl From<PricingError> for BookPnlError {
    fn from(e: PricingError) -> Self {
        BookPnlError::Pricing(e)
    }
}

impl From<crate::market::source::SnapshotError> for BookPnlError {
    fn from(e: crate::market::source::SnapshotError) -> Self {
        BookPnlError::Snapshot(e)
    }
}

impl From<crate::analytics::pnl::PnlError> for BookPnlError {
    fn from(e: crate::analytics::pnl::PnlError) -> Self {
        BookPnlError::Pnl(e)
    }
}

/// Runs `f` on this thread's warm tape: created on the first call, kept at
/// the largest capacity it ever reached, cleared on every recording.
fn with_warm_tape<T>(f: impl FnOnce(&mut Tape<f64>) -> T) -> T {
    thread_local! {
        static TAPE: std::cell::RefCell<Tape<f64>> =
            std::cell::RefCell::new(Tape::<f64>::empty());
    }
    TAPE.with(|tape| f(&mut tape.borrow_mut()))
}

/// A selection over a book. Passive data — it asks what a trade *is*, never what
/// it is worth, so applying one needs no market and no mode.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Lens {
    /// Every trade.
    All,
    /// Trades in one currency.
    Currency(Currency),
    /// Trades of one product family, by the aggregate's own name.
    Product(crate::ProductKind),
    /// Trades whose identifier starts with a prefix — the desk or book code.
    IdPrefix(String),
    /// Trades admitted by both.
    And(Box<Lens>, Box<Lens>),
    /// Trades admitted by either.
    Or(Box<Lens>, Box<Lens>),
    /// Trades the inner lens rejects.
    Not(Box<Lens>),
}

impl Lens {
    /// The product lens for a name resolved at runtime — one of
    /// [`AnyInstrument::PRODUCT_NAMES`] — or `None` for a name no arm has.
    #[must_use]
    pub fn product(name: &str) -> Option<Lens> {
        name.parse().ok().map(Lens::Product)
    }

    /// Whether `trade` is admitted.
    #[must_use]
    pub fn admits(&self, trade: &Trade) -> bool {
        match self {
            Lens::All => true,
            Lens::Currency(c) => trade.instrument.currency() == *c,
            Lens::Product(kind) => trade.instrument.product_kind() == *kind,
            Lens::IdPrefix(p) => trade.id.starts_with(p.as_str()),
            Lens::And(a, b) => a.admits(trade) && b.admits(trade),
            Lens::Or(a, b) => a.admits(trade) || b.admits(trade),
            Lens::Not(a) => !a.admits(trade),
        }
    }

    /// This lens and `other`.
    #[must_use]
    pub fn and(self, other: Lens) -> Lens {
        Lens::And(Box::new(self), Box::new(other))
    }

    /// This lens or `other`.
    #[must_use]
    pub fn or(self, other: Lens) -> Lens {
        Lens::Or(Box::new(self), Box::new(other))
    }

    /// The complement of this lens.
    ///
    /// Named `excluding` rather than `not` so it cannot be mistaken for the
    /// standard negation operator, which this is not: it builds a lens rather
    /// than inverting a boolean.
    #[must_use]
    pub fn excluding(self) -> Lens {
        Lens::Not(Box::new(self))
    }
}

/// `a & b`: the trades both admit, as [`Lens::and`].
impl std::ops::BitAnd for Lens {
    type Output = Lens;

    fn bitand(self, other: Lens) -> Lens {
        self.and(other)
    }
}

/// `a | b`: the trades either admits, as [`Lens::or`].
impl std::ops::BitOr for Lens {
    type Output = Lens;

    fn bitor(self, other: Lens) -> Lens {
        self.or(other)
    }
}

/// `!a`: the trades the lens rejects, as [`Lens::excluding`].
impl std::ops::Not for Lens {
    type Output = Lens;

    fn not(self) -> Lens {
        self.excluding()
    }
}

/// A quantity a report asks for. Names a number; says nothing about how it is
/// computed, which is what keeps it mode-free.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Measure {
    /// Present value.
    Npv,
    /// A first-order sensitivity on one risk axis, read against a **basis**,
    /// collapsed by an **aggregation**, and reported in a **scale**.
    ///
    /// The variant carries the sensitivity's *order*; the axis carries what it
    /// is a sensitivity to, the basis carries whose quote it is expressed
    /// against, the aggregation carries how many rows it comes back as, and the
    /// scale carries the unit each row is in. A vega is therefore a `Delta` on
    /// a vol axis rather than a variant of its own, and a par DV01 is a `Delta`
    /// at [`Basis::Par`] rather than a measure of its own.
    Delta {
        /// What the sensitivity is to.
        axis: RiskAxis,
        /// Whose quote it is expressed against.
        basis: Basis,
        /// How it is collapsed for reporting.
        aggregation: Aggregation,
        /// The unit, where the caller stated one. `None` leaves it to the
        /// book's [`Scales`], then to the preset it was asked through, then to
        /// [`Scale::Unit`] — see [`Request`].
        scale: Option<Scale>,
    },
    /// A sensitivity no single risk pass produces. Named so that the catalogue
    /// lists it beside its risk-pass sibling; [`report`] refuses it, naming the
    /// method that computes it.
    Bumped(BumpedKind),
}

/// A sensitivity computed outside the one risk pass a report takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BumpedKind {
    /// A central-difference parallel shift of each base-correlation skew.
    Correlation,
    /// A central-difference recovery bump, the survival curve held.
    Recovery,
    /// A central-difference recovery bump, the CDS quotes held.
    QuoteHeldRecovery,
    /// Vega per quoted swaption, through a Hull-White fit.
    MarketVega,
}

impl BumpedKind {
    /// The `Book` call that computes it, on both surfaces: a
    /// [`credit_bumps`](Book::credit_bumps) kind, or `market_vega`.
    #[must_use]
    pub fn method(self) -> &'static str {
        match self {
            BumpedKind::Correlation => "credit_bumps(\"correlation\")",
            BumpedKind::Recovery => "credit_bumps(\"recovery\")",
            BumpedKind::QuoteHeldRecovery => "credit_bumps(\"recovery-quote-held\")",
            BumpedKind::MarketVega => "market_vega",
        }
    }

    /// The axis whose market inputs it moves.
    #[must_use]
    pub fn axis(self) -> RiskAxis {
        match self {
            BumpedKind::Correlation => RiskAxis::Correlation,
            BumpedKind::Recovery | BumpedKind::QuoteHeldRecovery => RiskAxis::Recovery,
            BumpedKind::MarketVega => RiskAxis::RateVol,
        }
    }
}

impl Measure {
    /// Every measure that is a member rather than a built value: the present
    /// value. A sensitivity is built by [`sensitivity`](Self::sensitivity).
    pub fn members() -> &'static [Self] {
        &[Measure::Npv]
    }

    /// The measure a grammar spelling names: `str::parse` under the name
    /// every vocabulary reads it by.
    ///
    /// # Errors
    /// A spelling the grammar does not read.
    pub fn parse(spelling: &str) -> Result<Self, <Self as std::str::FromStr>::Err> {
        spelling.parse()
    }

    /// A first-order sensitivity with every part stated: what the grammar
    /// spells `delta:<axis>:<basis>:<aggregation>[:<scale>]`.
    #[must_use]
    pub fn sensitivity(
        axis: RiskAxis,
        basis: Basis,
        aggregation: Aggregation,
        scale: Option<Scale>,
    ) -> Self {
        Measure::Delta {
            axis,
            basis,
            aggregation,
            scale,
        }
    }

    /// This measure read per basis point: the same rows, each × 1e-4.
    #[must_use]
    pub fn per_basis_point(self) -> Self {
        self.at(Scale::Bp)
    }

    /// The axis's exposure at the curve-node basis, as one number — the reading
    /// a bare `delta:<axis>` names.
    #[must_use]
    pub fn delta(axis: RiskAxis) -> Self {
        Measure::Delta {
            axis,
            basis: Basis::Zero,
            aggregation: Aggregation::Total,
            scale: None,
        }
    }

    /// The axis's exposure attributed to the instruments that calibrated it —
    /// one row per calibration instrument of each contributing curve's ladder.
    #[must_use]
    pub fn par_ladder(axis: RiskAxis) -> Self {
        Measure::Delta {
            axis,
            basis: Basis::Par,
            aggregation: Aggregation::Ladder,
            scale: None,
        }
    }

    /// This measure reported in `scale`. A value and a bumped measure carry no
    /// scale and are returned as they are.
    #[must_use]
    pub fn at(self, scale: Scale) -> Self {
        match self {
            Measure::Delta {
                axis,
                basis,
                aggregation,
                ..
            } => Measure::Delta {
                axis,
                basis,
                aggregation,
                scale: Some(scale),
            },
            other => other,
        }
    }

    /// This measure with no stated scale — the point in measure space, which
    /// is what names it.
    #[must_use]
    pub fn unscaled(self) -> Self {
        match self {
            Measure::Delta {
                axis,
                basis,
                aggregation,
                ..
            } => Measure::Delta {
                axis,
                basis,
                aggregation,
                scale: None,
            },
            other => other,
        }
    }

    /// The scale the caller stated, if any.
    #[must_use]
    pub fn scale(self) -> Option<Scale> {
        match self {
            Measure::Delta { scale, .. } => scale,
            Measure::Npv | Measure::Bumped(_) => None,
        }
    }

    /// The axis the measure reads, or `None` for a value.
    #[must_use]
    pub fn axis(self) -> Option<RiskAxis> {
        match self {
            Measure::Npv => None,
            Measure::Delta { axis, .. } => Some(axis),
            Measure::Bumped(kind) => Some(kind.axis()),
        }
    }

    /// The preset naming this measure's point, disregarding its scale.
    #[must_use]
    pub fn preset(self) -> Option<&'static Preset> {
        let point = self.unscaled();
        Preset::ALL.iter().find(|p| p.measure() == point)
    }

    /// What a report row is keyed by: the preset's name where the measure is a
    /// preset, and its unscaled spelling otherwise. Unscaled, because a row
    /// states its scale in a column of its own — so rescaling a preset does
    /// not rename it.
    #[must_use]
    pub fn name(self) -> String {
        self.preset()
            .map_or_else(|| self.unscaled().to_string(), |p| p.name().to_owned())
    }
}

/// The one spelling of a measure: `npv`, `delta:<axis>` in the axis's own
/// spelling with its basis, aggregation and stated scale, or a bumped measure's
/// catalogue name — what a caller writes.
impl std::fmt::Display for Measure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Measure::Npv => f.write_str("npv"),
            // Each segment is written only where it departs from the default,
            // so the shortest spelling is the commonest one and a measure at
            // its defaults spells itself without the trailing segments.
            Measure::Delta {
                axis,
                basis,
                aggregation,
                scale,
            } => {
                write!(f, "delta:{axis}")?;
                if *basis != Basis::Zero || *aggregation != Aggregation::Total {
                    write!(f, ":{basis}")?;
                }
                if *aggregation != Aggregation::Total {
                    write!(f, ":{aggregation}")?;
                }
                if let Some(scale) = scale {
                    write!(f, ":{scale}")?;
                }
                Ok(())
            }
            Measure::Bumped(kind) => f.write_str(
                Preset::ALL
                    .iter()
                    .find(|p| p.measure() == Measure::Bumped(*kind))
                    .map_or_else(|| kind.method(), Preset::name),
            ),
        }
    }
}

/// A spelling that names no measure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeasureParseError(pub String);

impl std::fmt::Display for MeasureParseError {
    /// Every accepted set is read from its vocabulary's declaration, so the
    /// message cannot advertise a spelling the parser refuses.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is not a measure; accepted: npv, a preset in {}, or \
             delta:<axis>[:<basis>[:<aggregation>]][:<scale>] for an axis in {}, a basis in {}, \
             an aggregation in {}, and a scale in {} or x<factor>",
            self.0,
            Preset::ACCEPTED.join(", "),
            RiskAxis::ACCEPTED.join(", "),
            Basis::ACCEPTED.join(", "),
            Aggregation::ACCEPTED.join(", "),
            Scale::ACCEPTED.join(", "),
        )
    }
}

impl std::error::Error for MeasureParseError {}

/// The inverse of [`Display`](std::fmt::Display), and a preset's name besides.
impl std::str::FromStr for Measure {
    type Err = MeasureParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("npv") {
            return Ok(Measure::Npv);
        }
        // Case folds here as in every segment below: `DELTA:rate` is `delta:rate`.
        let rest = s
            .get(..6)
            .filter(|prefix| prefix.eq_ignore_ascii_case("delta:"))
            .map(|_| &s[6..]);
        let Some(rest) = rest else {
            return s
                .parse::<Preset>()
                .map(|p| p.measure())
                .map_err(|_| MeasureParseError(s.to_owned()));
        };
        let mut segments: Vec<&str> = rest.split(':').collect();
        // The scale is the last segment when present, whatever was omitted
        // before it: `delta:rate:bp` and `delta:rate:par:ladder:bp` both end in
        // one. No scale spelling is a basis or an aggregation, so taking it
        // first leaves the grammar below unchanged.
        let scale = match segments.last() {
            // `recognize`, not `parse`: a last segment that is no scale
            // (`ladder`) must not build an error only to drop it.
            Some(last) if segments.len() > 1 => Scale::recognize(last).inspect(|_| {
                segments.pop();
            }),
            _ => None,
        };
        let mut parts = segments.into_iter();
        let axis: RiskAxis = parts
            .next()
            .and_then(|a| a.parse().ok())
            .ok_or_else(|| MeasureParseError(s.to_owned()))?;
        // Omitted trailing parts take the default reading, so `delta:rate`
        // is a complete spelling.
        let basis = match parts.next() {
            None => Basis::Zero,
            Some(b) => b.parse().map_err(|_| MeasureParseError(s.to_owned()))?,
        };
        let aggregation = match parts.next() {
            None => Aggregation::Total,
            Some(a) => a.parse().map_err(|_| MeasureParseError(s.to_owned()))?,
        };
        if parts.next().is_some() {
            return Err(MeasureParseError(s.to_owned()));
        }
        Ok(Measure::Delta {
            axis,
            basis,
            aggregation,
            scale,
        })
    }
}

/// A measure as a report is asked for it: the measure, and the default scale of
/// the preset it was asked through, if it was.
///
/// The default follows the **route**, not the point. `PAR_LADDER` asked by name
/// reports per basis point; the same point spelled `delta:rate:par:ladder`
/// reports per unit — a spelling alone never silently changes the number it
/// names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Request {
    /// What is measured.
    pub measure: Measure,
    /// The scale the preset it was asked through defaults to.
    pub preset_default: Option<Scale>,
}

impl Request {
    /// The scale the row is reported in: the measure's own, then `scales`' for
    /// the axis's kind, then the preset's default, then [`Scale::Unit`].
    #[must_use]
    pub fn resolve(&self, scales: &Scales) -> Scale {
        self.measure
            .scale()
            .or_else(|| {
                self.measure
                    .axis()
                    .and_then(|axis| scales.get(axis.quantity_kind()))
            })
            .or(self.preset_default)
            .unwrap_or_default()
    }
}

impl From<Measure> for Request {
    fn from(measure: Measure) -> Self {
        Request {
            measure,
            preset_default: None,
        }
    }
}

impl From<Preset> for Request {
    fn from(preset: Preset) -> Self {
        Request {
            measure: preset.measure(),
            preset_default: Some(preset.default_scale()),
        }
    }
}

impl From<&Preset> for Request {
    fn from(preset: &Preset) -> Self {
        Request::from(*preset)
    }
}

/// A preset's name asks through the preset; anything else is a measure's
/// spelling.
impl std::str::FromStr for Request {
    type Err = MeasureParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.parse::<Preset>() {
            Ok(preset) => Ok(preset.into()),
            Err(_) => s.parse::<Measure>().map(Request::from),
        }
    }
}

/// The P&L of a unit parallel move of `axis`'s **quote**, from the risk
/// vector a pass already produced.
///
/// The chain rule over the entries belonging to `axis`: each is weighted by
/// `∂p/∂q`, the move a unit quote move makes in the parameter the ladder
/// differentiated. A discount or projection curve stores **log discount
/// factors** and a survival curve `ln S`, so a unit parallel move of the
/// quote they are read in — a zero rate, a hazard — sends the pillar at `τ`
/// years by `−τ`. Every other lifted input already is its own quote — a repo
/// quote, a spread pillar, an inflation level, an FX spot, a vol node — and
/// is weighted by one.
///
/// A derivative, not a bump: the result is per unit quote, so `× 1e-4` is the
/// per-basis-point figure. It agrees with the same move applied as a
/// [`Scenario`] to the second order that separates a derivative from a finite
/// difference.
///
/// The arithmetic itself lives on [`RiskFrame`], which owns this reading and
/// the par one together so the two cannot drift: a par ladder that did not sum
/// to its own zero total would be two answers to one question.
#[must_use]
pub fn quote_delta(risk: &RiskVector, market: &MarketContext, axis: RiskAxis) -> f64 {
    RiskFrame::new(risk, 0.0, market)
        .read(axis, Basis::Zero, Aggregation::Total, Scale::Unit)
        .map_or(0.0, |rows| rows.first().map_or(0.0, |(_, v)| *v))
}

/// One report row.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// What was measured, as it was asked for.
    pub measure: Measure,
    /// Which of the measure's rows this is: [`Label::Whole`] where the measure
    /// produces one number, and the curve, bucket or ladder point otherwise.
    pub label: Label,
    /// The number.
    pub value: f64,
    /// The unit `value` is in, resolved — never left unstated, so a row cannot
    /// be read in the wrong one.
    pub scale: Scale,
}

/// Evaluates `measures` over `book` against `market`, from **one** risk pass.
///
/// Every delta comes out of the same sweep as the value: asking for six axes
/// costs one pass, not six, because the sweep produces the whole vector and each
/// measure is a reduction over it.
///
/// A list that asks for no derivative costs no pass: the value is the
/// passive valuation's, the same number to the bit, and `tape` is not
/// touched. The pass, where one is made, is the single recording on `tape`
/// whatever the book's size; [`Book::report_on`] is the form that splits a
/// large book into blocks.
///
/// # Errors
/// [`RiskError`] from the valuation or the read-back.
///
/// # Panics
/// If another recording is already open on this thread.
pub fn report<R: Into<Request> + Copy>(
    book: &Book,
    market: &MarketContext,
    tape: &mut Tape<f64>,
    measures: &[R],
) -> Result<Vec<Row>, RiskError> {
    report_from(book, market, measures, || book.risk_with(market, tape))
}

/// Refuses a list holding a bumped measure, which no single risk pass answers.
fn in_one_pass(requests: &[Request]) -> Result<(), RiskError> {
    for request in requests {
        if let Measure::Bumped(kind) = request.measure {
            return Err(RiskError::NotInOnePass {
                measure: request.measure.preset().map_or("bumped", Preset::name),
                method: kind.method(),
            });
        }
    }
    Ok(())
}

/// [`report`] over whichever risk pass `risk` makes, called at most once and
/// not at all where no measure asked for is a derivative: a report of values
/// alone is the passive valuation, the same number without a recording.
fn report_from<R: Into<Request> + Copy>(
    book: &Book,
    market: &MarketContext,
    measures: &[R],
    risk: impl FnOnce() -> Result<(f64, RiskVector), RiskError>,
) -> Result<Vec<Row>, RiskError> {
    let requests: Vec<Request> = measures.iter().map(|m| (*m).into()).collect();
    // Refused before the pass: a report is one pass, and a list that cannot be
    // one should not pay for it first.
    in_one_pass(&requests)?;
    if requests.iter().all(|r| matches!(r.measure, Measure::Npv)) {
        let npv = book.npv_on(market)?;
        return Ok(requests
            .iter()
            .map(|request| Row {
                measure: request.measure,
                label: Label::Whole,
                value: npv,
                scale: Scale::Unit,
            })
            .collect());
    }
    let (npv, risk) = risk()?;
    rows_of(&requests, &book.scales, market, npv, &risk)
}

/// The rows `requests` read off one risk pass's value and vector.
fn rows_of(
    requests: &[Request],
    scales: &Scales,
    market: &MarketContext,
    npv: f64,
    risk: &RiskVector,
) -> Result<Vec<Row>, RiskError> {
    let frame = RiskFrame::new(risk, npv, market);
    let mut rows = Vec::with_capacity(requests.len());
    for request in requests {
        let scale = request.resolve(scales);
        match request.measure {
            Measure::Npv => rows.push(Row {
                measure: request.measure,
                label: Label::Whole,
                value: npv,
                scale: Scale::Unit,
            }),
            Measure::Delta {
                axis,
                basis,
                aggregation,
                ..
            } => rows.extend(
                frame
                    .read(axis, basis, aggregation, scale)?
                    .into_iter()
                    .map(|(label, value)| Row {
                        measure: request.measure,
                        label,
                        value,
                        scale,
                    }),
            ),
            Measure::Bumped(_) => unreachable!("refused before the pass"),
        }
    }
    Ok(rows)
}

/// Every curve `market` holds, under every identity it is held by.
fn held_curves(market: &MarketContext) -> Vec<CurveId> {
    let mut held: Vec<CurveId> = market.curves().into_iter().map(|(id, _)| id).collect();
    held.extend(
        market
            .credit_curves()
            .into_iter()
            .map(|(entity, _, _)| CurveId::Credit(entity)),
    );
    held.extend(
        market
            .inflation_curves()
            .into_iter()
            .map(|(index, _)| CurveId::Inflation(index)),
    );
    held
}

/// A report's rows as records: what was measured, which row of it — the
/// measure's own name in lower case where the measure is one number with no
/// rows of its own — the number and its unit, then the curve and pillar date
/// the row was reached under where it was reached under one — empty text and
/// an absent date otherwise. The two come after `scale`, so the first four
/// columns read by position are the same with or without them.
#[must_use]
pub fn report_records(rows: &[Row]) -> Records {
    Records::new(vec![
        (
            "measure",
            Column::Text(rows.iter().map(|r| r.measure.name()).collect()),
        ),
        (
            "label",
            Column::Text(
                rows.iter()
                    .map(|r| match r.label.to_string() {
                        label if label.is_empty() => r.measure.name().to_lowercase(),
                        label => label,
                    })
                    .collect(),
            ),
        ),
        (
            "value",
            Column::Number(rows.iter().map(|r| r.value).collect()),
        ),
        (
            "scale",
            Column::Text(rows.iter().map(|r| r.scale.to_string()).collect()),
        ),
        (
            "curve",
            Column::Text(
                rows.iter()
                    .map(|r| r.label.curve().map_or_default(ToString::to_string))
                    .collect(),
            ),
        ),
        (
            "date",
            Column::Date(rows.iter().map(|r| r.label.date()).collect()),
        ),
    ])
}

/// Why a scenario cannot be applied to a market.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ScenarioError {
    /// The leg selects an input kind no shock transform reaches.
    UnsupportedSelector {
        /// The selector as written.
        selector: String,
    },
    /// The leg names a triangulated discount key, which holds nothing to
    /// move: it is composed from its sources, and moves when they do.
    TriangulatedCurve {
        /// The selector as written.
        selector: String,
        /// The base, numerator and denominator keys it is composed from.
        sources: Vec<String>,
    },
    /// The selected family cannot carry the shape the leg asks for.
    UnsupportedShape {
        /// The selector as written.
        selector: String,
        /// The shape as written.
        shape: &'static str,
    },
    /// An FX leg names a pair the market quotes in neither direction — a
    /// cross it only derives, which cannot move alone without breaking the
    /// triangulation it is derived by.
    UnquotedPair {
        /// The pair as written.
        pair: CurrencyPair,
    },
    /// A vol leg takes a node to zero or below.
    NonPositiveVol {
        /// The selector as written.
        selector: String,
        /// The leg's amount as written: the parallel move, the slope's level,
        /// the bucket's move.
        shift: f64,
    },
    /// The selected input cannot move the way the leg's shift type asks: a
    /// curve relatively, or an FX spot absolutely.
    UnsupportedShiftType {
        /// The selector as written.
        selector: String,
        /// The shift type asked for.
        shift_type: ShiftType,
    },
    /// An FX leg moves a spot by −100% or more.
    NonPositiveSpot {
        /// The selector as written.
        selector: String,
        /// The relative move asked for.
        shift: f64,
    },
    /// A futures price leg names a contract the market quotes no price for.
    UnquotedFuture {
        /// The selector as written.
        selector: String,
    },
    /// A futures price leg takes a price to zero or below.
    NonPositivePrice {
        /// The selector as written.
        selector: String,
        /// The move asked for.
        shift: f64,
    },
    /// A quote leg names a curve pinned with no ladder — a bare curve, a
    /// fitted or jointly solved one, or one re-pinned bare — so it has no
    /// quotes to move. Its hazards move under `credit(ENTITY)`, a rate
    /// curve's zero rates under its own curve id, instead.
    NoQuotes {
        /// The selector as written.
        selector: String,
    },
    /// A curve's ladder does not solve again at the quotes a leg moved it
    /// to, or holds a calibration instrument that cannot be re-struck at a quote.
    Refit {
        /// The selector as written.
        selector: String,
        /// What the calibration refused.
        source: Box<crate::calibration::CalibrationError>,
    },
    /// A tranche model input a leg moved out of its range — a recovery floor
    /// outside `[0, 1)`, a degree of freedom not in `(2, ∞)`.
    CreditModel {
        /// The selector as written.
        selector: String,
        /// What the market refused.
        source: crate::instruments::credit::CreditError,
    },
    /// A shock curve could not be built.
    Curve(CurveError),
    /// The shocked market could not be valued.
    Pricing(PricingError),
}

impl fmt::Display for ScenarioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScenarioError::TriangulatedCurve { selector, sources } => write!(
                f,
                "a scenario cannot shift {selector}: it is a triangulated discount composed \
                 from {}, so shift those and it moves with them",
                sources.join(", ")
            ),
            ScenarioError::UnsupportedSelector { selector } => {
                write!(
                    f,
                    "a scenario cannot shift {selector}: no shock transform reaches it"
                )
            }
            ScenarioError::NonPositiveVol { selector, shift } => write!(
                f,
                "a {shift} move of {selector} takes a vol to zero or below"
            ),
            ScenarioError::UnsupportedShiftType {
                selector,
                shift_type,
            } => write!(
                f,
                "a scenario cannot move {selector} by a {} shift: a curve moves \
                 absolutely in its quote, an FX spot relatively, a vol either way",
                shift_type.code()
            ),
            ScenarioError::UnsupportedShape { selector, shape } => write!(
                f,
                "a scenario cannot apply a {shape} shape to {selector}: its shock is parallel only"
            ),
            ScenarioError::UnquotedPair { pair } => write!(
                f,
                "the market does not quote {pair} in either direction; shock the pairs it is derived from"
            ),
            ScenarioError::NonPositiveSpot { selector, shift } => write!(
                f,
                "a {shift} move of {selector} takes a spot to zero or below"
            ),
            ScenarioError::UnquotedFuture { selector } => write!(
                f,
                "{selector} names a contract the market quotes no price for; pin one with \
                 with_future_price"
            ),
            ScenarioError::NonPositivePrice { selector, shift } => write!(
                f,
                "a move of {shift} in {selector} takes a futures price to zero or below"
            ),
            ScenarioError::NoQuotes { selector } => write!(
                f,
                "{selector} selects a curve pinned with no ladder: it has no quotes to move; \
                 pin a calibrated curve, or move the curve itself (credit(NAME), discount(KEY), \
                 projection(KEY))"
            ),
            ScenarioError::Refit { selector, source } => write!(
                f,
                "the ladder under {selector} does not solve at the moved quotes: {source}"
            ),
            ScenarioError::CreditModel { selector, source } => {
                write!(f, "moving {selector}: {source}")
            }
            ScenarioError::Curve(e) => write!(f, "the shock curve could not be built: {e}"),
            ScenarioError::Pricing(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ScenarioError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ScenarioError::Curve(e) => Some(e),
            ScenarioError::Pricing(e) => Some(e),
            ScenarioError::CreditModel { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<CurveError> for ScenarioError {
    fn from(e: CurveError) -> Self {
        ScenarioError::Curve(e)
    }
}

impl From<PricingError> for ScenarioError {
    fn from(e: PricingError) -> Self {
        ScenarioError::Pricing(e)
    }
}

/// What one leg of a scenario moves.
///
/// Passive data, matched against the market's own identifiers: a selector asks
/// which input, never what it is worth.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Selector {
    /// Every input on one risk axis.
    Axis(RiskAxis),
    /// One identified curve.
    Curve(CurveId),
    /// One quoted FX spot, in the direction written: a relative move `Δ`
    /// takes `base/quote` to `S·(1 + Δ)`. The spot inside an FX-implied
    /// discount curve is held — moving it against that curve's fixed
    /// outrights would be a rate move.
    FxPair(CurrencyPair),
    /// One vol surface: a relative move `Δ` scales every node vol by
    /// `1 + Δ`, keeping the smile's shape and the quoting convention.
    VolSurface(VolSurfaceId),
    /// One FX surface's smile shape, in vol points: its risk reversal
    /// (`fx_rr(BASE/QUOTE)`) or its butterfly (`fx_bf(BASE/QUOTE)`).
    FxSmile {
        /// The surface's pair.
        pair: CurrencyPair,
        /// Which part of the smile moves.
        component: SmileComponent,
    },
    /// One pair of swap indices' market CMS spread correlation
    /// (`cms_spread_correlation(FIRST/SECOND)`), moved absolutely in
    /// correlation units by default — a term structure pillar by pillar at
    /// each pillar's expiry, a flat mark by a parallel move only. The pair is
    /// order-free, as the market keys it.
    CmsSpreadCorrelation {
        /// The first swap-index code, in the market's order.
        first: String,
        /// The second swap-index code.
        second: String,
    },
    /// One credit's CDS quotes (`credit_quotes(IDENTITY)`): the quotes of the
    /// calibration instruments its survival curve was calibrated from — a par spread, or an
    /// upfront on an upfront-quoted calibration instrument — moved absolutely in their own
    /// units by default, and the curve solved again from them in the family
    /// it was solved in. A curve pinned with no ladder has no quotes, and is
    /// refused rather than moved in its hazards.
    CreditQuotes {
        /// The credit, as the market keys its survival curve.
        credit: CreditCurveId,
    },
    /// One rate curve's par quotes (`rate_quotes(CURVE)`, CURVE a rate curve
    /// id such as `discount(USD)` or `projection(USD-SOFR)`): the quotes of
    /// the calibration instruments the curve was calibrated from — a par rate, a basis spread,
    /// a STIR future's futures rate, a bond's price — moved absolutely in
    /// their own units by default, and the curve bootstrapped again from them
    /// in the form it was solved in. A curve pinned with no refit has no
    /// quotes, and is refused rather than moved in its zero rates.
    RateQuotes {
        /// The curve, under the role the market pins it.
        curve: CurveId,
    },
    /// One credit index's tranche model input — its recovery floor
    /// (`recovery_floor(INDEX)`), its double-t factor degrees of freedom
    /// (`factor_dof(INDEX)`) or its idiosyncratic ones
    /// (`idiosyncratic_dof(INDEX)`) — moved by a parallel shift, absolutely
    /// by default, and re-pinned through the market's range check.
    TrancheModel {
        /// The credit-index id, as the market keys the mark.
        index: CreditIndexId,
        /// Which of the index's marks moves.
        input: TrancheInput,
    },
    /// One listed future's quoted price (`future_price(CONTRACT)`), moved by
    /// a parallel shift — absolutely in price points by default, or
    /// relatively. A contract the market quotes no price for is refused.
    FuturePrice(crate::statics::listed_future::ListedFutureId),
}

/// The part of an FX smile a smile-shape leg moves.
///
/// FX options are quoted as an at-the-money vol, a 25-delta risk reversal —
/// the call's vol less the put's — and a 25-delta butterfly — the wings'
/// average less ATM. A node's side is its quote: a call quote is the call
/// wing, a put quote the put wing, and the ATM quote moves with neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SmileComponent {
    /// A move `s` adds `s/2` to the call wing and takes `s/2` off the put wing.
    RiskReversal,
    /// A move `s` adds `s` to both wings.
    Butterfly,
}

/// Which of a credit index's tranche model marks a
/// [`Selector::TrancheModel`] leg moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrancheInput {
    /// The Amraoui–Hitier recovery floor.
    RecoveryFloor,
    /// The double-t factor's degrees of freedom.
    FactorDof,
    /// The double-t names' idiosyncratic degrees of freedom.
    IdiosyncraticDof,
}

impl TrancheInput {
    /// Every input, in spelling order.
    const ALL: [TrancheInput; 3] = [
        TrancheInput::RecoveryFloor,
        TrancheInput::FactorDof,
        TrancheInput::IdiosyncraticDof,
    ];

    /// The selector's prefix: `recovery_floor`, `factor_dof` or
    /// `idiosyncratic_dof`.
    fn prefix(self) -> &'static str {
        match self {
            TrancheInput::RecoveryFloor => "recovery_floor",
            TrancheInput::FactorDof => "factor_dof",
            TrancheInput::IdiosyncraticDof => "idiosyncratic_dof",
        }
    }
}

impl SmileComponent {
    /// What a move `s` adds to the node `quote` names: nothing at ATM.
    fn at(self, quote: crate::marketdata::fx_vol::DeltaQuote, s: f64) -> f64 {
        if quote.is_atm() {
            return 0.0;
        }
        match self {
            SmileComponent::RiskReversal => {
                if quote.is_call() {
                    s / 2.0
                } else {
                    -s / 2.0
                }
            }
            SmileComponent::Butterfly => s,
        }
    }

    /// The selector's prefix: `fx_rr` or `fx_bf`.
    fn prefix(self) -> &'static str {
        match self {
            SmileComponent::RiskReversal => "fx_rr",
            SmileComponent::Butterfly => "fx_bf",
        }
    }
}

impl Selector {
    /// The selector moving the market's CMS spread correlation for the swap
    /// indices `first` and `second`, in either order.
    #[must_use]
    pub fn cms_spread_correlation(first: &str, second: &str) -> Self {
        let (first, second) = crate::market::cms::correlation_pair(first, second);
        Selector::CmsSpreadCorrelation {
            first: first.to_owned(),
            second: second.to_owned(),
        }
    }

    /// The selector moving `input`, one of the credit index `index`'s
    /// tranche model marks.
    #[must_use]
    pub fn tranche_model(index: CreditIndexId, input: TrancheInput) -> Self {
        Selector::TrancheModel { index, input }
    }

    /// The selector moving the CDS quotes `entity`'s survival curve was
    /// calibrated from, and solving the curve again.
    #[must_use]
    pub fn credit_quotes(credit: CreditCurveId) -> Self {
        Selector::CreditQuotes { credit }
    }

    /// The selector moving the par quotes the rate curve `curve` was
    /// calibrated from, and bootstrapping it again.
    #[must_use]
    pub fn rate_quotes(curve: CurveId) -> Self {
        Selector::RateQuotes { curve }
    }

    /// Whether this selector admits the curve `id` names.
    #[must_use]
    pub fn admits(&self, id: &CurveId) -> bool {
        match self {
            Selector::Axis(axis) => axis_of_curve(id) == *axis,
            Selector::Curve(target) => target == id,
            Selector::FxPair(_)
            | Selector::VolSurface(_)
            | Selector::FxSmile { .. }
            | Selector::CmsSpreadCorrelation { .. }
            | Selector::CreditQuotes { .. }
            | Selector::RateQuotes { .. }
            | Selector::TrancheModel { .. }
            | Selector::FuturePrice(_) => false,
        }
    }

    /// Whether this selector reaches the vol surface `id`.
    fn admits_vol(&self, id: &VolSurfaceId) -> bool {
        match self {
            Selector::Axis(axis) => id.axis() == *axis,
            Selector::VolSurface(target) => target == id,
            Selector::Curve(_)
            | Selector::FxPair(_)
            | Selector::FxSmile { .. }
            | Selector::CmsSpreadCorrelation { .. }
            | Selector::CreditQuotes { .. }
            | Selector::RateQuotes { .. }
            | Selector::TrancheModel { .. }
            | Selector::FuturePrice(_) => false,
        }
    }

    /// Whether this selector reaches vol surfaces at all.
    fn selects_vols(&self) -> bool {
        matches!(
            self,
            Selector::Axis(
                RiskAxis::FxVol | RiskAxis::RateVol | RiskAxis::CreditVol | RiskAxis::InflationVol
            ) | Selector::VolSurface(_)
        )
    }

    /// Which FX spots this selector reaches, if any.
    fn fx_target(&self) -> Option<FxTarget> {
        match self {
            Selector::Axis(RiskAxis::Fx) => Some(FxTarget::Every),
            Selector::FxPair(pair) => Some(FxTarget::Pair(*pair)),
            Selector::Axis(_)
            | Selector::Curve(_)
            | Selector::VolSurface(_)
            | Selector::FxSmile { .. }
            | Selector::CmsSpreadCorrelation { .. }
            | Selector::CreditQuotes { .. }
            | Selector::RateQuotes { .. }
            | Selector::TrancheModel { .. }
            | Selector::FuturePrice(_) => None,
        }
    }

    /// The axes and curves no shock transform reaches.
    fn supported(&self) -> Result<(), ScenarioError> {
        let reachable = match self {
            Selector::Axis(axis) => matches!(
                axis,
                RiskAxis::Rate
                    | RiskAxis::Credit
                    | RiskAxis::Repo
                    | RiskAxis::SecuritySpread
                    | RiskAxis::Inflation
                    | RiskAxis::Fx
                    | RiskAxis::FxVol
                    | RiskAxis::RateVol
                    | RiskAxis::CreditVol
                    | RiskAxis::InflationVol
                    | RiskAxis::FuturePrice
            ),
            Selector::Curve(_)
            | Selector::FxPair(_)
            | Selector::VolSurface(_)
            | Selector::FxSmile { .. }
            | Selector::CmsSpreadCorrelation { .. }
            | Selector::CreditQuotes { .. }
            | Selector::RateQuotes { .. }
            | Selector::TrancheModel { .. }
            | Selector::FuturePrice(_) => true,
        };
        if reachable {
            Ok(())
        } else {
            Err(ScenarioError::UnsupportedSelector {
                selector: self.to_string(),
            })
        }
    }
}

impl fmt::Display for Selector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Selector::Axis(axis) => write!(f, "the {axis} axis"),
            Selector::Curve(id) => write!(f, "{id}"),
            Selector::FxPair(pair) => write!(f, "fx({pair})"),
            Selector::VolSurface(id) => write!(f, "{id}"),
            Selector::FxSmile { pair, component } => write!(f, "{}({pair})", component.prefix()),
            Selector::CmsSpreadCorrelation { first, second } => {
                write!(f, "cms_spread_correlation({first}/{second})")
            }
            Selector::CreditQuotes { credit } => write!(f, "credit_quotes({credit})"),
            Selector::RateQuotes { curve } => write!(f, "rate_quotes({curve})"),
            Selector::TrancheModel { index, input } => write!(f, "{}({index})", input.prefix()),
            Selector::FuturePrice(contract) => write!(f, "future_price({contract})"),
        }
    }
}

/// The FX spots an FX leg reaches.
#[derive(Clone, Copy, Debug, PartialEq)]
enum FxTarget {
    /// Every quoted pair, in its stored direction.
    Every,
    /// One pair, in the direction written.
    Pair(CurrencyPair),
}

/// A spelling that names no selector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectorParseError {
    /// The spelling as given.
    pub spelling: String,
    /// When the shape was a known selector but the key inside refused it —
    /// a credit identity or an index without its version — that key's
    /// reason, so the refusal is the identity parser's and not the shape's.
    pub reason: Option<String>,
}

impl SelectorParseError {
    fn shape(spelling: &str) -> Self {
        Self {
            spelling: spelling.to_owned(),
            reason: None,
        }
    }
    fn because(spelling: &str, reason: impl fmt::Display) -> Self {
        Self {
            spelling: spelling.to_owned(),
            reason: Some(reason.to_string()),
        }
    }
}

impl fmt::Display for SelectorParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} selects nothing; accepted: an axis ({}), discount(KEY), projection(KEY), credit(IDENTITY), repo(KEY), security-spread(KEY), inflation(KEY), fx(BASE/QUOTE), fx_vol(BASE/QUOTE), fx_rr(BASE/QUOTE), fx_bf(BASE/QUOTE), cms_spread_correlation(FIRST/SECOND), credit_quotes(IDENTITY), rate_quotes(CURVE), recovery_floor(INDEX), factor_dof(INDEX), idiosyncratic_dof(INDEX), swaption_vol(CCY), cap_vol(CCY), bond_yield_vol(CCY), credit_vol(IDENTITY), yoy_inflation_vol(INDEX), cpi_inflation_vol(INDEX), future_price(EXCHANGE-ROOT-YYYY-MM), future_option_vol(EXCHANGE-ROOT-YYYY-MM)",
            self.spelling,
            // The axes are the vocabulary's own list, so one added there is
            // named here.
            RiskAxis::members()
                .iter()
                .map(|axis| axis.code())
                .collect::<Vec<_>>()
                .join(", ")
        )?;
        if let Some(reason) = &self.reason {
            write!(f, "; {reason}")?;
        }
        Ok(())
    }
}

impl std::error::Error for SelectorParseError {}

impl From<RiskAxis> for Selector {
    /// Every input on the axis.
    fn from(axis: RiskAxis) -> Self {
        Selector::Axis(axis)
    }
}

impl From<CurveId> for Selector {
    /// The one curve.
    fn from(curve: CurveId) -> Self {
        Selector::Curve(curve)
    }
}

impl From<CurrencyPair> for Selector {
    /// The pair's quoted spot.
    fn from(pair: CurrencyPair) -> Self {
        Selector::FxPair(pair)
    }
}

impl From<VolSurfaceId> for Selector {
    /// The one vol surface.
    fn from(surface: VolSurfaceId) -> Self {
        Selector::VolSurface(surface)
    }
}

impl TryFrom<&str> for Selector {
    type Error = SelectorParseError;

    /// The selector `spelling` names, as [`FromStr`](std::str::FromStr) reads it.
    fn try_from(spelling: &str) -> Result<Self, Self::Error> {
        spelling.parse()
    }
}

/// The inverse of [`Display`](fmt::Display): an axis name, a curve, or
/// `fx(BASE/QUOTE)`.
impl std::str::FromStr for Selector {
    type Err = SelectorParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        // The bare axis name, or the phrase `Display` writes it as.
        let axis_name = trimmed
            .strip_prefix("the ")
            .and_then(|rest| rest.strip_suffix(" axis"))
            .unwrap_or(trimmed);
        if let Ok(axis) = axis_name.parse::<RiskAxis>() {
            return Ok(Selector::Axis(axis));
        }
        if let Some(inner) = trimmed
            .strip_prefix("fx(")
            .or_else(|| trimmed.strip_prefix("FX("))
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return inner
                .parse::<CurrencyPair>()
                .map(Selector::FxPair)
                .map_err(|_| SelectorParseError::shape(trimmed));
        }
        for component in [SmileComponent::RiskReversal, SmileComponent::Butterfly] {
            if let Some(inner) = trimmed
                .strip_prefix(component.prefix())
                .and_then(|rest| rest.strip_prefix('('))
                .and_then(|rest| rest.strip_suffix(')'))
            {
                return inner
                    .parse::<CurrencyPair>()
                    .map(|pair| Selector::FxSmile { pair, component })
                    .map_err(|_| SelectorParseError::shape(trimmed));
            }
        }
        if let Some(inner) = trimmed
            .strip_prefix("cms_spread_correlation(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return match inner.split_once('/') {
                Some((a, b)) if !a.trim().is_empty() && !b.trim().is_empty() => {
                    Ok(Selector::cms_spread_correlation(a.trim(), b.trim()))
                }
                _ => Err(SelectorParseError::shape(trimmed)),
            };
        }
        if let Some(inner) = trimmed
            .strip_prefix("credit_quotes(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return inner
                .trim()
                .parse::<CreditCurveId>()
                .map(Selector::credit_quotes)
                .map_err(|e| SelectorParseError::because(trimmed, e));
        }
        if let Some(inner) = trimmed
            .strip_prefix("rate_quotes(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return match inner.trim().parse::<CurveId>() {
                Ok(
                    curve @ (CurveId::Discount(_)
                    | CurveId::Projection(_)
                    | CurveId::Repo(_)
                    | CurveId::SecuritySpread(_)),
                ) => Ok(Selector::rate_quotes(curve)),
                _ => Err(SelectorParseError::shape(trimmed)),
            };
        }
        for input in TrancheInput::ALL {
            if let Some(inner) = trimmed
                .strip_prefix(input.prefix())
                .and_then(|rest| rest.strip_prefix('('))
                .and_then(|rest| rest.strip_suffix(')'))
            {
                return inner
                    .trim()
                    .parse::<CreditIndexId>()
                    .map(|index| Selector::tranche_model(index, input))
                    .map_err(|e| SelectorParseError::because(trimmed, e));
            }
        }
        if let Some(inner) = trimmed
            .strip_prefix("future_price(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return inner
                .trim()
                .parse::<crate::statics::listed_future::ListedFutureId>()
                .map(Selector::FuturePrice)
                .map_err(|e| SelectorParseError::because(trimmed, e));
        }
        if let Ok(id) = trimmed.parse::<VolSurfaceId>() {
            return Ok(Selector::VolSurface(id));
        }
        trimmed
            .parse::<CurveId>()
            .map(Selector::Curve)
            .map_err(|e| match e.reason {
                Some(reason) => SelectorParseError::because(trimmed, reason),
                None => SelectorParseError::shape(trimmed),
            })
    }
}

/// The risk axis a curve identifier belongs to — the classifier
/// [`axis_of`](crate::market::risk::axis_of) applies to a node, read from the
/// curve alone. Total: every curve belongs to exactly one axis.
pub(crate) fn axis_of_curve(id: &CurveId) -> RiskAxis {
    match id {
        CurveId::Discount(_) | CurveId::Projection(_) => RiskAxis::Rate,
        CurveId::Credit(_) => RiskAxis::Credit,
        CurveId::Repo(_) => RiskAxis::Repo,
        CurveId::SecuritySpread(_) => RiskAxis::SecuritySpread,
        CurveId::Inflation(_) => RiskAxis::Inflation,
    }
}

/// How much a selected quote moves, and with what shape.
///
/// The amount is in the units the input is **quoted** in: a continuously
/// compounded zero rate for a discount, projection, repo or security-spread
/// curve, a hazard for a credit curve. Nothing here is expressed in the
/// parameters a curve happens to store.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Shift {
    /// The same move at every tenor.
    Parallel(f64),
    /// `level + per_year·(τ − pivot_years)`, τ in years from the curve's own
    /// reference date — a steepener or a flattener.
    Slope {
        /// The move at the pivot.
        level: f64,
        /// How much more the move is, per year beyond the pivot.
        per_year: f64,
        /// Where the slope pivots, in years.
        pivot_years: f64,
    },
    /// A move at the pillars inside `[from, to]` and nothing outside — one
    /// bucket of a key-rate ladder.
    Bucket {
        /// The first date the move reaches.
        from: Date,
        /// The last date the move reaches.
        to: Date,
        /// The move inside the window.
        shift: f64,
    },
    /// `shift` at `peak`, falling linearly to nothing at `left` and at `right`
    /// and nothing beyond them; a missing corner holds `shift` flat on its
    /// side. One bucket of a triangular sensitivity ladder.
    Tent {
        /// Where the move starts rising, or `None` to hold it flat before `peak`.
        left: Option<Date>,
        /// Where the move is the whole of `shift`.
        peak: Date,
        /// Where the move has fallen to nothing, or `None` to hold it flat after `peak`.
        right: Option<Date>,
        /// The move at the peak.
        shift: f64,
    },
}

/// The tent's weight at `x`, its corners on the same axis: one at `peak`,
/// linear to zero at each present corner, flat on a side whose corner is absent.
fn tent_weight(x: f64, left: Option<f64>, peak: f64, right: Option<f64>) -> f64 {
    let side = |corner: Option<f64>| match corner {
        None => 1.0,
        Some(c) if (x - c) * (peak - c) <= 0.0 => 0.0,
        Some(c) => (x - c) / (peak - c),
    };
    if x <= peak { side(left) } else { side(right) }
}

/// Whether a leg's amount moves an input relatively, `x·(1 + s)`, or
/// absolutely, `x + s`.
///
/// A leg may leave it unset, and then each input moves in its default way:
/// a curve absolutely in its quote, an FX spot and a vol relatively. Naming
/// it asks for the other where one exists — a vol moved in vol points — and a
/// type an input cannot take is refused rather than invented.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShiftType {
    /// `x·(1 + s)`.
    Relative,
    /// `x + s`, in the input's own units.
    Absolute,
}

impl_vocabulary! {
    ShiftType, "shift type";
    Relative => "relative";
    Absolute => "absolute";
}

impl Shift {
    /// The shape's name, for an error that has to say which one was asked for.
    fn name(self) -> &'static str {
        match self {
            Shift::Parallel(_) => "parallel",
            Shift::Slope { .. } => "slope",
            Shift::Bucket { .. } => "bucket",
            Shift::Tent { .. } => "tent",
        }
    }

    /// The amount a leg is written with: the parallel move, the slope's move
    /// at its pivot, the bucket's move inside its window.
    fn headline(self) -> f64 {
        match self {
            Shift::Parallel(amount) => amount,
            Shift::Slope { level, .. } => level,
            Shift::Bucket { shift, .. } | Shift::Tent { shift, .. } => shift,
        }
    }

    /// The move this shape asks for at a vol node expiring `expiry_years`
    /// after `as_of`, Act/365F: a bucket's dates are measured the same way,
    /// so one rule places a node on every surface.
    fn at_expiry(self, expiry_years: f64, as_of: Date) -> f64 {
        match self {
            Shift::Parallel(amount) => amount,
            Shift::Slope {
                level,
                per_year,
                pivot_years,
            } => per_year.mul_add(expiry_years - pivot_years, level),
            Shift::Bucket { from, to, shift } => {
                let years = |date| DayCountFraction::Act365Fixed.year_fraction(as_of, date);
                if (years(from)..=years(to)).contains(&expiry_years) {
                    shift
                } else {
                    0.0
                }
            }
            Shift::Tent {
                left,
                peak,
                right,
                shift,
            } => {
                let years = |date| DayCountFraction::Act365Fixed.year_fraction(as_of, date);
                shift * tent_weight(expiry_years, left.map(years), years(peak), right.map(years))
            }
        }
    }

    /// The move this shape asks for at `date`, `tau` years from the reference.
    fn at(self, date: Date, tau: f64) -> f64 {
        match self {
            Shift::Parallel(amount) => amount,
            Shift::Slope {
                level,
                per_year,
                pivot_years,
            } => per_year.mul_add(tau - pivot_years, level),
            Shift::Bucket { from, to, shift } => {
                if (from..=to).contains(&date) {
                    shift
                } else {
                    0.0
                }
            }
            Shift::Tent {
                left,
                peak,
                right,
                shift,
            } => {
                // Days from the peak: the tent is linear in time, so any origin will do.
                let day = |d: Date| f64::from((d - peak).get_days());
                shift * tent_weight(day(date), left.map(day), 0.0, right.map(day))
            }
        }
    }
}

/// One leg of a scenario: what it moves, and by how much.
///
/// Named apart from [`Leg`](crate::cashflows::legs::Leg), the compiled strip of
/// coupons a trade pays: the two share nothing but the word, and only one of
/// them is a thing that accrues.
#[derive(Clone, Debug, PartialEq)]
pub struct ScenarioLeg {
    /// Which inputs the leg reaches.
    pub selector: Selector,
    /// The quote-space move.
    pub shift: Shift,
    /// Relative or absolute; `None` keeps the selected input's own
    /// convention.
    pub shift_type: Option<ShiftType>,
}

impl ScenarioLeg {
    /// Refuses a shift type the selected input cannot take: a curve moves
    /// absolutely in its quote, an FX spot relatively, and a vol either way.
    fn check_shift_type(&self) -> Result<(), ScenarioError> {
        let Some(shift_type) = self.shift_type else {
            return Ok(());
        };
        let takes = if self.selector.selects_vols()
            || matches!(
                self.selector,
                Selector::CmsSpreadCorrelation { .. }
                    | Selector::CreditQuotes { .. }
                    | Selector::RateQuotes { .. }
                    | Selector::TrancheModel { .. }
                    | Selector::FuturePrice(_)
                    | Selector::Axis(RiskAxis::FuturePrice)
            ) {
            true
        } else if matches!(self.selector, Selector::FxSmile { .. }) {
            // A risk reversal is quoted in vol points and is often near zero
            // or negative, so a relative move of one has no meaning.
            shift_type == ShiftType::Absolute
        } else if self.selector.fx_target().is_some() {
            shift_type == ShiftType::Relative
        } else {
            shift_type == ShiftType::Absolute
        };
        if takes {
            Ok(())
        } else {
            Err(ScenarioError::UnsupportedShiftType {
                selector: self.selector.to_string(),
                shift_type,
            })
        }
    }
}

/// A named perturbation of the market, written in the units its quotes are
/// made in.
///
/// **Passive data**, and applied by *building a market* rather than mutating
/// one: the stored curves are reference-counted and untouched, and the shocked
/// market wraps them in their family's shock transform. Two scenarios can be
/// applied to one market independently, and neither is visible to the other or
/// to anything else holding the base.
///
/// The shock owns no free parameters — a transform's parts are the curves it
/// reads — so a shocked market lifts to a vector of the **same length in the
/// same order** as its base. That is what lets a risk pass, a report and a P&L
/// attribution run under a scenario and line up with the base row for row.
#[derive(Clone, Debug, PartialEq)]
pub struct Scenario {
    /// What a report keys this scenario's row by, and the label the shock
    /// transforms carry.
    pub label: String,
    /// The legs, applied in order, so two legs on one input compose.
    pub legs: Vec<ScenarioLeg>,
    /// What an FX spot leg holds fixed on an FX-implied curve.
    pub fx_mode: FxMode,
}

/// What an FX spot move holds fixed on the FX-implied discount curves.
///
/// An FX-implied curve derives a currency's discount factors from a spot and
/// forward outrights by covered interest parity; its spot is a free parameter,
/// and the AD FX delta moves it with the outrights held. A scenario can hold
/// either side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FxMode {
    /// The implied curves are left as they are: their rates are held, so the
    /// outrights a trade reads move with the spot. The default.
    #[default]
    RatesHeld,
    /// The implied curves' spots move with the pair and their outrights are
    /// held, so their rates are re-derived by covered interest parity — what
    /// the AD FX delta measures.
    OutrightsHeld,
}

impl MarketContext {
    /// This market under `scenario`: every admitted input wrapped in its
    /// family's shock transform, everything else carried through. The receiver
    /// is untouched, and the result is a market like any other — value, risk,
    /// report and attribution all run against it.
    ///
    /// # Errors
    /// [`ScenarioError`] if a leg names an input kind that has no shock, asks
    /// a family for a shape it cannot carry, or if a shock curve is malformed.
    pub fn under(&self, scenario: &Scenario) -> Result<MarketContext, ScenarioError> {
        scenario.apply(self)
    }
}

impl Scenario {
    /// A scenario with no legs — the identity, until one is added.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            legs: Vec::new(),
            fx_mode: FxMode::RatesHeld,
        }
    }

    /// This scenario with one more leg. `selector` is a [`Selector`] or
    /// anything that converts into one without failing — a [`RiskAxis`], a
    /// [`CurveId`], a [`CurrencyPair`], a [`VolSurfaceId`]; a spelling is
    /// parsed first (`"projection(USD-SOFR)".parse()?`).
    #[must_use]
    pub fn with(mut self, selector: impl Into<Selector>, shift: Shift) -> Self {
        self.legs.push(ScenarioLeg {
            selector: selector.into(),
            shift,
            shift_type: None,
        });
        self
    }

    /// This scenario with a parallel leg: every input `selector` admits moved
    /// by `amount`, in the units it is quoted in.
    #[must_use]
    pub fn shift(self, selector: impl Into<Selector>, amount: f64) -> Self {
        self.with(selector, Shift::Parallel(amount))
    }

    /// This scenario with a slope leg: `level + per_year·(τ − pivot_years)`,
    /// τ in years from the curve's own reference date.
    #[must_use]
    pub fn slope(
        self,
        selector: impl Into<Selector>,
        level: f64,
        per_year: f64,
        pivot_years: f64,
    ) -> Self {
        self.with(
            selector,
            Shift::Slope {
                level,
                per_year,
                pivot_years,
            },
        )
    }

    /// This scenario with a bucket leg: `amount` at the pillars between
    /// `start` and `end`, nothing elsewhere.
    #[must_use]
    pub fn bucket(
        self,
        selector: impl Into<Selector>,
        start: Date,
        end: Date,
        amount: f64,
    ) -> Self {
        self.with(
            selector,
            Shift::Bucket {
                from: start,
                to: end,
                shift: amount,
            },
        )
    }

    /// This scenario with a tent leg: `amount` at `peak`, linear to nothing at
    /// `left` and `right`; a missing corner holds `amount` flat on its side.
    #[must_use]
    pub fn tent(
        self,
        selector: impl Into<Selector>,
        left: Option<Date>,
        peak: Date,
        right: Option<Date>,
        amount: f64,
    ) -> Self {
        self.with(
            selector,
            Shift::Tent {
                left,
                peak,
                right,
                shift: amount,
            },
        )
    }

    /// This scenario moving FX-implied curves' spots with every FX leg and
    /// holding their outrights ([`FxMode::OutrightsHeld`]), so an FX shock's
    /// P&L is the one the AD FX delta predicts.
    #[must_use]
    pub fn holding_outrights(mut self) -> Self {
        self.fx_mode = FxMode::OutrightsHeld;
        self
    }

    /// This scenario with one more leg, moving its inputs as `shift_type`
    /// says — a vol leg in vol points under [`ShiftType::Absolute`].
    #[must_use]
    pub fn with_shift_type(
        mut self,
        selector: impl Into<Selector>,
        shift: Shift,
        shift_type: ShiftType,
    ) -> Self {
        self.legs.push(ScenarioLeg {
            selector: selector.into(),
            shift,
            shift_type: Some(shift_type),
        });
        self
    }

    /// Every rate curve's zero rate moved by `shift`, reported under `label`.
    ///
    /// Discount **and** projection curves: a rates scenario that moved only
    /// what a book discounts on would report a basis move as a rates move.
    #[must_use]
    pub fn parallel(label: impl Into<String>, shift: f64) -> Self {
        Self::new(label).shift(RiskAxis::Rate, shift)
    }

    /// `market` under this scenario: every admitted input wrapped in its
    /// family's shock transform, everything else carried through.
    ///
    /// # Errors
    /// [`ScenarioError`] if a leg names an input kind that has no shock, asks
    /// a family for a shape it cannot carry, or if a shock curve is malformed.
    fn apply(&self, market: &MarketContext) -> Result<MarketContext, ScenarioError> {
        for leg in &self.legs {
            leg.selector.supported()?;
            leg.check_shift_type()?;
            if let Selector::Curve(id) | Selector::RateQuotes { curve: id } = &leg.selector
                && let Some(sources) = market.discount_ratio_sources(id)
            {
                return Err(ScenarioError::TriangulatedCurve {
                    selector: leg.selector.to_string(),
                    sources: sources.iter().map(ToString::to_string).collect(),
                });
            }
        }
        let mut out = market.clone();
        for leg in &self.legs {
            for (id, curve) in out.curves() {
                if !leg.selector.admits(&id) {
                    continue;
                }
                let shocked = Arc::new(self.shocked_curve(&curve, leg.shift)?);
                out = repin(out, &id, shocked);
            }
            for (entity, curve, recovery) in out.credit_curves() {
                let id = CurveId::Credit(entity.clone());
                if !leg.selector.admits(&id) {
                    continue;
                }
                let Shift::Parallel(amount) = leg.shift else {
                    return Err(ScenarioError::UnsupportedShape {
                        selector: leg.selector.to_string(),
                        shape: leg.shift.name(),
                    });
                };
                let shocked =
                    ShockedSurvival::parallel(curve.as_ref().clone(), amount, self.label.clone());
                out = out.with_credit_curve(entity, Arc::new(Survival::Shocked(shocked)), recovery);
            }
            if let Some(target) = leg.selector.fx_target() {
                let Shift::Parallel(amount) = leg.shift else {
                    return Err(ScenarioError::UnsupportedShape {
                        selector: leg.selector.to_string(),
                        shape: leg.shift.name(),
                    });
                };
                out = shocked_fx(out, &leg.selector, target, amount)?;
                if self.fx_mode == FxMode::OutrightsHeld {
                    out = shocked_fx_implied(out, target, amount)?;
                }
            }
            if leg.selector.selects_vols() {
                out = shocked_vols(out, leg)?;
            }
            if let Selector::FxSmile { pair, component } = leg.selector {
                out = shocked_smile(out, leg, pair, component)?;
            }
            if let Selector::CmsSpreadCorrelation { first, second } = &leg.selector {
                out = shocked_spread_correlation(out, leg, first, second)?;
            }
            if let Selector::CreditQuotes { credit } = &leg.selector {
                out = shocked_credit_quotes(out, leg, credit)?;
            }
            if let Selector::RateQuotes { curve } = &leg.selector {
                out = shocked_rate_quotes(out, leg, curve)?;
            }
            if let Selector::TrancheModel { index, input } = &leg.selector {
                out = shocked_tranche_model(out, leg, index, *input)?;
            }
            match &leg.selector {
                Selector::FuturePrice(contract) => {
                    out = shocked_future_prices(out, leg, Some(contract))?;
                }
                Selector::Axis(RiskAxis::FuturePrice) => {
                    out = shocked_future_prices(out, leg, None)?;
                }
                _ => {}
            }
            for (key, curve) in out.inflation_curves() {
                if !leg.selector.admits(&CurveId::Inflation(key.clone())) {
                    continue;
                }
                let shocked = self.shocked_inflation(&curve, leg.shift)?;
                out = out.with_inflation_curve(key, Arc::new(Inflation::Shocked(shocked)));
            }
        }
        Ok(out)
    }

    /// `curve` under `shift`, a move in its zero inflation rate: parallel as
    /// one level, a dated shape evaluated at the curve's nodes after its base
    /// date and interpolated between them — the rate side's rule.
    fn shocked_inflation(
        &self,
        curve: &Inflation,
        shift: Shift,
    ) -> Result<ShockedInflation, ScenarioError> {
        let base = curve.clone();
        if let Shift::Parallel(amount) = shift {
            return Ok(ShockedInflation::parallel(base, amount, self.label.clone()));
        }
        let anchor = base.base_date();
        let day_count = DayCountFraction::Act365Fixed;
        let reference = base.view::<f64>().reference_date();
        let knots: Vec<(Date, f64)> = base
            .node_dates()
            .iter()
            .copied()
            .filter(|date| *date > anchor)
            .map(|date| {
                (
                    date,
                    shift.at(date, day_count.year_fraction(reference, date)),
                )
            })
            .collect();
        if knots.is_empty() {
            // Nothing projected to hang a shape on: the curve is its anchor.
            return Ok(ShockedInflation::parallel(base, 0.0, self.label.clone()));
        }
        Ok(ShockedInflation::dated(base, &knots, self.label.clone())?)
    }

    /// `curve` under `shift`, as a shock composed onto it.
    ///
    /// A parallel move is a [`FlatSpread`], whose log discount is `−Δ·τ`, so
    /// composing it moves the zero rate by exactly `Δ` at every tenor. A dated
    /// shape is a [`PiecewiseSpread`] over the base's own pillar dates — or a
    /// tenor grid when it has none — interpolating the spread linearly between them.
    fn shocked_curve(&self, curve: &Curve, shift: Shift) -> Result<Curve, ScenarioError> {
        let base = curve.clone();
        let reference = base.view::<f64>().reference_date();
        // A repo spread is a desk's marks, not a discount curve: the shift
        // moves the spreads themselves, and the result stays a spread so the
        // key still composes over its base.
        if let Curve::RepoSpread(spread) = &base {
            let day_count = DayCountFraction::Act365Fixed;
            let moved = spread
                .moved(|date, s| s + shift.at(date, day_count.year_fraction(reference, date)))?;
            return Ok(Curve::RepoSpread(moved));
        }
        let shock = match shift {
            Shift::Parallel(amount) => Curve::FlatSpread(FlatSpread::new(reference, amount)?),
            dated => {
                let day_count = DayCountFraction::Act365Fixed;
                let mut dates: Vec<Date> = base
                    .parameter_labels()
                    .into_iter()
                    .filter_map(|label| match label {
                        ParameterLabel::Pillar(date) | ParameterLabel::Turn(date) => Some(date),
                        ParameterLabel::Meeting(_)
                        | ParameterLabel::Level
                        | ParameterLabel::Spot => None,
                    })
                    .filter(|date| *date > reference)
                    .collect();
                if dates.is_empty() {
                    // A fitted, flat or meeting-dated curve has no dated
                    // pillar to hang the shape on: lay it on a tenor grid, so
                    // the shape still moves the curve instead of vanishing:
                    // 1M to 9M, then yearly to 60Y.
                    dates = [1, 3, 6, 9]
                        .into_iter()
                        .chain((1..=60).map(|years| 12 * years))
                        .filter_map(|m| reference.checked_add(jiff::Span::new().months(m)).ok())
                        .collect();
                }
                // A tent's corners are where its slope changes: sampled there,
                // the linear spread between samples is the tent exactly.
                if let Shift::Tent {
                    left, peak, right, ..
                } = dated
                {
                    dates.extend(
                        [left, Some(peak), right]
                            .into_iter()
                            .flatten()
                            .filter(|date| *date > reference),
                    );
                    dates.sort_unstable();
                    dates.dedup();
                }
                let pillars: Vec<(Date, f64)> = dates
                    .into_iter()
                    .map(|date| {
                        let tau = day_count.year_fraction(reference, date);
                        (date, dated.at(date, tau))
                    })
                    .collect();
                Curve::PiecewiseSpread(PiecewiseSpread::new(reference, &pillars)?)
            }
        };
        Ok(Curve::Shocked(Shocked::new(
            base,
            shock,
            self.label.clone(),
        )))
    }
}

/// `market` with the smile of `pair`'s FX surface moved in vol points: the
/// leg's shape read at each smile's expiry, and applied to each node by its
/// side of ATM as `component` says. A market with no surface for the pair is
/// returned as it is, as a vol-surface selector does.
///
/// # Errors
/// [`ScenarioError::NonPositiveVol`] when the move takes a node to zero or
/// below.
fn shocked_smile(
    market: MarketContext,
    leg: &ScenarioLeg,
    pair: CurrencyPair,
    component: SmileComponent,
) -> Result<MarketContext, ScenarioError> {
    let Ok(surface) = market.fx_vols(pair) else {
        return Ok(market);
    };
    let as_of = market.reference_date();
    let shocked = surface
        .mapped_nodes(|expiry_years, quote, vol| {
            vol + component.at(quote, leg.shift.at_expiry(expiry_years, as_of))
        })
        .ok_or_else(|| ScenarioError::NonPositiveVol {
            selector: leg.selector.to_string(),
            shift: leg.shift.headline(),
        })?;
    Ok(market.with_fx_vols(shocked))
}

/// `market` with `entity`'s survival curve solved again from its CDS quotes
/// moved by `leg`: each calibration instrument's quote moved by the leg's shape at its pillar —
/// `τ` Act/365F from the curve's reference for a slope — absolutely unless
/// the leg asks for a relative move, the ladder solved in its own family
/// against its own discount at the entity's market recovery, and the result
/// re-pinned with its new ladder and refit. A market that does not hold the
/// entity is carried through.
///
/// # Errors
/// [`ScenarioError::NoQuotes`] when the entity's curve carries no ladder;
/// [`ScenarioError::Refit`] when the moved ladder does not solve.
fn shocked_credit_quotes(
    market: MarketContext,
    leg: &ScenarioLeg,
    credit: &CreditCurveId,
) -> Result<MarketContext, ScenarioError> {
    let Some(recovery) = market
        .credit_curves()
        .into_iter()
        .find_map(|(name, _, recovery)| (name == *credit).then_some(recovery))
    else {
        return Ok(market);
    };
    let Some(refit) = market.survival_refit(credit) else {
        return Err(ScenarioError::NoQuotes {
            selector: leg.selector.to_string(),
        });
    };
    let quotes = moved_quotes(leg, refit.reference, refit.calibration_instruments.iter());
    let refused = |source| ScenarioError::Refit {
        selector: leg.selector.to_string(),
        source: Box::new(source),
    };
    let solved = refit
        .requoted(&quotes)
        .and_then(|moved| moved.solve(recovery, market.fixings(), market.fx()))
        .map_err(refused)?;
    Ok(market.with_credit_curve(credit.clone(), solved, recovery))
}

/// Each calibration instrument quote moved by `leg`'s shape at the calibration instrument's pillar — `τ`
/// Act/365F from `reference` for a slope — absolutely unless the leg asks
/// for a relative move.
fn moved_quotes<'a>(
    leg: &ScenarioLeg,
    reference: Date,
    calibration_instruments: impl Iterator<Item = &'a crate::calibration::CalibrationInstrument>,
) -> Vec<f64> {
    let relative = leg.shift_type == Some(ShiftType::Relative);
    let day_count = DayCountFraction::Act365Fixed;
    calibration_instruments
        .map(|calibration_instrument| {
            let s = leg.shift.at(
                calibration_instrument.pillar,
                day_count.year_fraction(reference, calibration_instrument.pillar),
            );
            if relative {
                calibration_instrument.quote * (1.0 + s)
            } else {
                calibration_instrument.quote + s
            }
        })
        .collect()
}

/// `market` with the rate curve `id` bootstrapped again from its par quotes
/// moved by `leg` (see [`moved_quotes`]), in the form its ladder was solved
/// in — over the curves its refit holds — and re-pinned, with its new ladder
/// and refit, under every role that shares the refit: a self-discounting
/// curve pinned as a discount and a projection moves in both. A curve
/// calibrated over the moved one keeps its own curve. A market that does not
/// hold `id` is carried through.
///
/// # Errors
/// [`ScenarioError::NoQuotes`] when the curve carries no refit;
/// [`ScenarioError::Refit`] when a calibration instrument cannot be re-struck or the moved
/// ladder does not solve.
fn shocked_rate_quotes(
    market: MarketContext,
    leg: &ScenarioLeg,
    id: &CurveId,
) -> Result<MarketContext, ScenarioError> {
    if market.curve(id).is_none() {
        return Ok(market);
    }
    // A repo spread's parameters *are* the desk's quotes: move them in place,
    // over the same base, with nothing to re-solve.
    if let CurveId::Repo(key) = id
        && let Some(over) = market.repo_base(key).cloned()
        && let Some((curve, _)) = market.curve(id)
        && let Curve::RepoSpread(spread) = curve.as_ref()
    {
        let relative = leg.shift_type == Some(ShiftType::Relative);
        let day_count = DayCountFraction::Act365Fixed;
        let reference = spread.reference_date();
        let moved = spread
            .moved(|date, s| {
                let x = leg.shift.at(date, day_count.year_fraction(reference, date));
                if relative { s * (1.0 + x) } else { s + x }
            })
            .map_err(ScenarioError::Curve)?;
        return Ok(market.with_repo_spread(key.clone(), Arc::new(Curve::RepoSpread(moved)), over));
    }
    let Some(refit) = market.curve_refit(id).cloned() else {
        return Err(ScenarioError::NoQuotes {
            selector: leg.selector.to_string(),
        });
    };
    let quotes = moved_quotes(leg, refit.reference, refit.calibration_instruments.iter());
    let refused = |source| ScenarioError::Refit {
        selector: leg.selector.to_string(),
        source: Box::new(source),
    };
    let solved = refit
        .requoted(&quotes)
        .and_then(|moved| moved.solve(market.fixings(), market.fx()))
        .map_err(refused)?;
    let pinned = PinnedCurve::from(solved);
    let roles: Vec<CurveId> = market
        .curve_refits()
        .into_iter()
        .filter(|(_, other)| Arc::ptr_eq(other, &refit))
        .map(|(role, _)| role)
        .collect();
    Ok(roles
        .iter()
        .fold(market, |out, role| repin(out, role, pinned.clone())))
}

/// `market` with its CMS spread correlation for the pair moved by `leg` —
/// absolutely unless the leg asks for a relative move — and re-pinned as the
/// parameters it is, so the layout is kept. A term structure moves pillar by
/// pillar, the leg's shape read at each pillar's expiry (the vol rule); a
/// flat mark has no expiry to read a shape at, so it takes a parallel move
/// only. A market without a mark for the pair is carried through, as a vol
/// leg on a surface it does not hold.
///
/// # Errors
/// [`ScenarioError::UnsupportedShape`] for a slope or a bucket on a flat
/// mark, and the store's refusal of a result outside `[-1, 1]`.
fn shocked_spread_correlation(
    market: MarketContext,
    leg: &ScenarioLeg,
    first: &str,
    second: &str,
) -> Result<MarketContext, ScenarioError> {
    let Some(curve) = market.cms_spread_correlation(first, second) else {
        return Ok(market);
    };
    if curve.is_flat() && !matches!(leg.shift, Shift::Parallel(_)) {
        return Err(ScenarioError::UnsupportedShape {
            selector: leg.selector.to_string(),
            shape: leg.shift.name(),
        });
    }
    let as_of = market.reference_date();
    let relative = leg.shift_type == Some(ShiftType::Relative);
    let moved = curve.mapped(|expiry, _strike, rho| {
        let s = leg.shift.at_expiry(expiry.unwrap_or(0.0), as_of);
        if relative { rho * (1.0 + s) } else { rho + s }
    });
    Ok(market.with_cms_spread_correlation(first, second, moved)?)
}

/// A rate smile moved node by node: a grid's vols, or a SABR surface's ATM
/// vols with ρ and ν held. `None` when a node leaves `(0, ∞)`.
fn shocked_rate_smile(
    smile: crate::marketdata::rate_vol::RateSmileRef<'_>,
    moved: impl Fn(f64, f64) -> f64,
) -> Option<crate::marketdata::rate_vol::RateSmile> {
    use crate::marketdata::rate_vol::{RateSmile, RateSmileRef};
    match smile {
        RateSmileRef::Grid(g) => g.mapped(moved).map(RateSmile::Grid),
        RateSmileRef::Sabr(s) => s.mapped(moved).map(RateSmile::Sabr),
    }
}

/// `market` with the quoted futures prices `leg` selects moved by its
/// parallel shift — absolutely in price points unless the leg says
/// relatively — one contract, or every quoted one when `contract` is `None`.
///
/// # Errors
/// [`ScenarioError::UnsupportedShape`] for a slope or a bucket,
/// [`ScenarioError::UnquotedFuture`] for a named contract the market does not
/// quote, and [`ScenarioError::NonPositivePrice`] for a price moved to zero
/// or below.
fn shocked_future_prices(
    market: MarketContext,
    leg: &ScenarioLeg,
    contract: Option<&crate::statics::listed_future::ListedFutureId>,
) -> Result<MarketContext, ScenarioError> {
    let Shift::Parallel(amount) = leg.shift else {
        return Err(ScenarioError::UnsupportedShape {
            selector: leg.selector.to_string(),
            shape: leg.shift.name(),
        });
    };
    let targets: Vec<(crate::statics::listed_future::ListedFutureId, f64)> = match contract {
        Some(c) => match market.future_price(c) {
            Some(price) => vec![(c.clone(), price)],
            None => {
                return Err(ScenarioError::UnquotedFuture {
                    selector: leg.selector.to_string(),
                });
            }
        },
        None => market
            .future_prices()
            .map(|(c, p)| (c.clone(), p))
            .collect(),
    };
    let mut out = market;
    for (c, price) in targets {
        let moved = if leg.shift_type == Some(ShiftType::Relative) {
            price * (1.0 + amount)
        } else {
            price + amount
        };
        out = out
            .with_future_price(c, moved)
            .map_err(|_| ScenarioError::NonPositivePrice {
                selector: leg.selector.to_string(),
                shift: amount,
            })?;
    }
    Ok(out)
}

/// `market` with the credit index `index`'s tranche model mark `input`
/// moved by a parallel `leg` — absolutely unless the leg asks for a relative
/// move — and re-pinned as the parameter it is, so the layout is kept. A
/// market without the mark is carried through, as a vol leg on a surface it
/// does not hold.
///
/// # Errors
/// [`ScenarioError::UnsupportedShape`] for a slope or a bucket, and
/// [`ScenarioError::CreditModel`] for a result outside the mark's range.
fn shocked_tranche_model(
    market: MarketContext,
    leg: &ScenarioLeg,
    index: &CreditIndexId,
    input: TrancheInput,
) -> Result<MarketContext, ScenarioError> {
    let Shift::Parallel(amount) = leg.shift else {
        return Err(ScenarioError::UnsupportedShape {
            selector: leg.selector.to_string(),
            shape: leg.shift.name(),
        });
    };
    let moved = |x: f64| {
        if leg.shift_type == Some(ShiftType::Relative) {
            x * (1.0 + amount)
        } else {
            x + amount
        }
    };
    let refused = |source| ScenarioError::CreditModel {
        selector: leg.selector.to_string(),
        source,
    };
    match input {
        TrancheInput::RecoveryFloor => match market.recovery_floor(index) {
            Some(floor) => market
                .with_recovery_floor(index.clone(), moved(floor))
                .map_err(refused),
            None => Ok(market),
        },
        TrancheInput::FactorDof | TrancheInput::IdiosyncraticDof => {
            match market.copula_dof(index) {
                Some((factor, idiosyncratic)) => {
                    let (factor, idiosyncratic) = if input == TrancheInput::FactorDof {
                        (moved(factor), idiosyncratic)
                    } else {
                        (factor, moved(idiosyncratic))
                    };
                    market
                        .with_copula_dof(index.clone(), factor, idiosyncratic)
                        .map_err(refused)
                }
                None => Ok(market),
            }
        }
    }
}

/// `market` with every vol surface `leg` selects moved node by node: the
/// leg's shape read at each node's expiry, applied relatively (the default)
/// or in vol points, every surface re-pinned under its own key.
///
/// # Errors
/// [`ScenarioError::NonPositiveVol`] when the move takes any node to zero or
/// below — up front for a relative parallel move of −100% or more, so the
/// refusal does not depend on which surfaces the market holds.
fn shocked_vols(market: MarketContext, leg: &ScenarioLeg) -> Result<MarketContext, ScenarioError> {
    let refusal = || ScenarioError::NonPositiveVol {
        selector: leg.selector.to_string(),
        shift: leg.shift.headline(),
    };
    let absolute = leg.shift_type == Some(ShiftType::Absolute);
    if let Shift::Parallel(amount) = leg.shift
        && !absolute
        && 1.0 + amount <= 0.0
    {
        return Err(refusal());
    }
    let as_of = market.reference_date();
    let moved = |expiry_years: f64, vol: f64| {
        let s = leg.shift.at_expiry(expiry_years, as_of);
        if absolute { vol + s } else { vol * (1.0 + s) }
    };
    let mut out = market;
    for id in out.vol_surface_ids() {
        if !leg.selector.admits_vol(&id) {
            continue;
        }
        out = match id {
            VolSurfaceId::Fx(pair) => match out.fx_vols(pair) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_fx_vols(shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::Swaption(ccy) => match out.swaption_smile(ccy) {
                Ok(smile) => {
                    let shocked = shocked_rate_smile(smile, moved).ok_or_else(refusal)?;
                    out.with_swaption_vols(ccy, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::Cap(ccy) => match out.cap_smile(ccy) {
                Ok(smile) => {
                    let shocked = shocked_rate_smile(smile, moved).ok_or_else(refusal)?;
                    out.with_cap_vols(ccy, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::BondYield(key) => match out.bond_yield_vols(&key) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_bond_yield_vols(key, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::Credit(name) => match out.credit_vols(&name) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_credit_vols(name, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::Equity(name) => match out.equity_vols(&name) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_equity_vols(&name, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::FutureOption(contract) => match out.future_option_vols(&contract) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_future_option_vols(contract, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::YoyInflation(index) => match out.yoy_vols(&index) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_yoy_vols(&index, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::CpiInflation(index) => match out.cpi_vols(&index) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_cpi_vols(&index, shocked)
                }
                Err(_) => out,
            },
        };
    }
    Ok(out)
}

/// `market` with its quoted FX spots moved by `1 + amount`: every stored pair
/// for the axis, or the one `target` names — inverted where the market
/// stores it the other way round, so the named direction moves by exactly
/// `1 + amount`. Crosses move with the legs they are derived from.
fn shocked_fx(
    market: MarketContext,
    selector: &Selector,
    target: FxTarget,
    amount: f64,
) -> Result<MarketContext, ScenarioError> {
    let factor = 1.0 + amount;
    if factor <= 0.0 {
        return Err(ScenarioError::NonPositiveSpot {
            selector: selector.to_string(),
            shift: amount,
        });
    }
    let fx = market.fx();
    let stored = fx.parameter_keys();
    if let FxTarget::Pair(pair) = target
        && !stored.contains(&pair)
        && !stored.contains(&pair.inverse())
    {
        return Err(ScenarioError::UnquotedPair { pair });
    }
    let quotes: Vec<(CurrencyPair, f64)> = stored
        .iter()
        .zip(fx.parameters())
        .map(|(pair, rate)| {
            let moved = match target {
                FxTarget::Every => rate * factor,
                FxTarget::Pair(t) if t == *pair => rate * factor,
                FxTarget::Pair(t) if t.inverse() == *pair => rate / factor,
                FxTarget::Pair(_) => *rate,
            };
            (*pair, moved)
        })
        .collect();
    let shocked = FxRates::from_quotes(&quotes)
        .map_err(|e| ScenarioError::Pricing(PricingError::MarketData(e)))?;
    Ok(market.with_fx_rates(shocked))
}

/// `market` with every FX-implied curve the FX leg reaches moved to its
/// spot times `1 + amount` — divided, where the curve quotes the pair the
/// other way round — with its outrights held. An axis leg reaches every
/// implied curve; a pair leg the ones stating that pair.
///
/// # Errors
/// [`ScenarioError::Curve`] if a moved spot is refused.
fn shocked_fx_implied(
    market: MarketContext,
    target: FxTarget,
    amount: f64,
) -> Result<MarketContext, ScenarioError> {
    let factor = 1.0 + amount;
    let mut out = market;
    for (id, curve) in out.curves() {
        let Curve::FxImplied(implied) = curve.as_ref() else {
            continue;
        };
        let spot = match (target, implied.pair()) {
            (FxTarget::Every, _) => implied.spot() * factor,
            (FxTarget::Pair(t), Some(p)) if p == t => implied.spot() * factor,
            (FxTarget::Pair(t), Some(p)) if p == t.inverse() => implied.spot() / factor,
            (FxTarget::Pair(_), _) => continue,
        };
        let moved = implied.with_spot(spot).map_err(ScenarioError::Curve)?;
        out = repin(out, &id, Arc::new(Curve::FxImplied(moved)));
    }
    Ok(out)
}

/// `market` with the curve `id` names replaced by `curve`: re-pins `curve`
/// under the role `id` names. A credit or an inflation `id` is not re-pinned
/// here (each has its own builder) and returns `market` unchanged.
///
/// A shocked curve arrives here as a bare `Arc`, which pins with **no**
/// provenance and so clears whatever ladder the unshocked curve was pinned with.
/// That is deliberate and not incidental: the ladder calibrated the original, it
/// does not reprice the shock, and a par measure under a scenario should fail
/// loud rather than flip risk through a Jacobian describing a curve that is no
/// longer there.
pub(crate) fn repin(
    market: MarketContext,
    id: &CurveId,
    curve: impl Into<PinnedCurve>,
) -> MarketContext {
    match id {
        CurveId::Discount(spec) => market.with_discount(spec.clone(), curve),
        CurveId::Projection(key) => market.with_projection(key.clone(), curve),
        // A spread re-pins over the base it was declared over, so a shocked
        // spread still composes; a whole curve re-pins whole.
        CurveId::Repo(key) => match market.repo_base(key).cloned() {
            Some(over) => market.with_repo_spread(key.clone(), curve, over),
            None => market.with_repo_curve(key.clone(), curve),
        },
        CurveId::SecuritySpread(key) => market.with_security_spread(key.clone(), curve),
        // Credit and inflation are different closed sets, re-pinned by their
        // own builders; neither is among the curves a rate walk visits.
        CurveId::Credit(_) | CurveId::Inflation(_) => market,
    }
}

/// Why a credit bump sensitivity could not be taken.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CreditBumpError {
    /// The bump takes a credit index's base correlation outside `[0, 1)`.
    Correlation {
        /// The credit index.
        index: String,
        /// What the curve refused.
        source: crate::marketdata::base_correlation::BaseCorrelationError,
    },
    /// The bump takes an entity's market recovery outside `[0, 1)`.
    Recovery {
        /// The reference entity.
        entity: String,
        /// The bumped recovery refused.
        value: f64,
    },
    /// An entity's survival ladder does not solve again at a bumped
    /// recovery with its quotes held.
    Refit {
        /// The reference entity.
        entity: String,
        /// What the calibration refused.
        source: Box<crate::calibration::CalibrationError>,
    },
    /// Revaluing the book under a bumped market failed.
    Pricing(PricingError),
}

impl fmt::Display for CreditBumpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CreditBumpError::Correlation { index, source } => {
                write!(f, "bumping {index}'s base correlation: {source}")
            }
            CreditBumpError::Recovery { entity, value } => write!(
                f,
                "bumping {entity}'s market recovery to {value} leaves [0, 1)"
            ),
            CreditBumpError::Refit { entity, source } => write!(
                f,
                "re-solving {entity}'s survival curve at a bumped recovery: {source}"
            ),
            CreditBumpError::Pricing(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for CreditBumpError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CreditBumpError::Pricing(e) => Some(e),
            _ => None,
        }
    }
}

impl From<PricingError> for CreditBumpError {
    fn from(e: PricingError) -> Self {
        CreditBumpError::Pricing(e)
    }
}

/// The book's sensitivity to each credit index's base correlation: the
/// central-difference value change `(V(ρ + h) − V(ρ − h))/2` for a parallel
/// shift `h = bump` of every point on that index's skew, everything else
/// held. One row per base-correlation curve the market holds, in store order.
///
/// The AD risk vector carries each point on the
/// [`Correlation`](crate::market::risk::RiskAxis::Correlation) axis; this is
/// the full revaluation under a finite parallel shift, which a skew move of
/// a size that bends the tranche value reads and a first-order ladder does
/// not.
///
/// # Errors
/// [`CreditBumpError::Correlation`] naming the index when a bump leaves
/// `[0, 1)`; [`CreditBumpError::Pricing`] from a revaluation.
pub fn correlation_sensitivities(
    book: &Book,
    market: &MarketContext,
    bump: f64,
) -> Result<Vec<(String, f64)>, CreditBumpError> {
    let mut rows = Vec::new();
    for (index, curve) in market.base_correlations() {
        let shifted = |h: f64| -> Result<MarketContext, CreditBumpError> {
            let moved = curve
                .shifted(h)
                .map_err(|source| CreditBumpError::Correlation {
                    index: index.to_string(),
                    source,
                })?;
            Ok(market
                .clone()
                .with_base_correlation(index.clone(), Arc::new(moved)))
        };
        let (up, down) = (shifted(bump)?, shifted(-bump)?);
        let value = (book.npv_on(&up)? - book.npv_on(&down)?) / 2.0;
        rows.push((index.to_string(), value));
    }
    Ok(rows)
}

/// The book's sensitivity to each entity's market recovery **with its CDS
/// quotes held**: the central difference `(V(R + h) − V(R − h))/2`, the
/// survival curve solved again to the same ladder at each bumped recovery —
/// the counterpart of
/// [`recovery_sensitivities`]' curve-held one. A contract quoted on the
/// ladder itself is then worth what it was; a product off the ladder moves by
/// the recovery and by the hazards the quotes imply under it.
///
/// One row per entity whose curve was pinned from a calibration and carries
/// a market recovery, in store order: a bare curve has no quotes to hold.
///
/// # Errors
/// [`CreditBumpError::Recovery`] naming the entity when a bump leaves
/// `[0, 1)`; [`CreditBumpError::Refit`] naming it when the ladder does not
/// solve at a bumped recovery; [`CreditBumpError::Pricing`] from a
/// revaluation.
pub fn quote_held_recovery_sensitivities(
    book: &Book,
    market: &MarketContext,
    bump: f64,
) -> Result<Vec<(String, f64)>, CreditBumpError> {
    let mut rows = Vec::new();
    for (entity, _, recovery) in market.credit_curves() {
        let (Some(recovery), Some(refit)) = (recovery, market.survival_refit(&entity)) else {
            continue;
        };
        let refit = Arc::clone(refit);
        let shifted = |h: f64| -> Result<MarketContext, CreditBumpError> {
            let value = recovery + h;
            if !(0.0..1.0).contains(&value) {
                return Err(CreditBumpError::Recovery {
                    entity: entity.to_string(),
                    value,
                });
            }
            let solved = refit
                .solve(Some(value), market.fixings(), market.fx())
                .map_err(|source| CreditBumpError::Refit {
                    entity: entity.to_string(),
                    source: Box::new(source),
                })?;
            Ok(market
                .clone()
                .with_credit_curve(entity.clone(), solved, Some(value)))
        };
        let (up, down) = (shifted(bump)?, shifted(-bump)?);
        let value = (book.npv_on(&up)? - book.npv_on(&down)?) / 2.0;
        rows.push((entity.to_string(), value));
    }
    Ok(rows)
}

/// The book's sensitivity to each entity's market recovery: the
/// central-difference value change `(V(R + h) − V(R − h))/2` for `h = bump`,
/// **the survival curve held fixed** — read straight off the protection
/// leg, `−N·P(t_v)∫P dQ` per unit of
/// recovery. One row per entity the market holds a recovery for, in store
/// order; a product carrying a contractual recovery does not move.
///
/// # Errors
/// [`CreditBumpError::Recovery`] naming the entity when a bump leaves
/// `[0, 1)`; [`CreditBumpError::Pricing`] from a revaluation.
pub fn recovery_sensitivities(
    book: &Book,
    market: &MarketContext,
    bump: f64,
) -> Result<Vec<(String, f64)>, CreditBumpError> {
    let mut rows = Vec::new();
    for (entity, curve, recovery) in market.credit_curves() {
        let Some(recovery) = recovery else {
            continue;
        };
        let bumped = |h: f64| -> Result<MarketContext, CreditBumpError> {
            let value = recovery + h;
            if !(0.0..1.0).contains(&value) {
                return Err(CreditBumpError::Recovery {
                    entity: entity.to_string(),
                    value,
                });
            }
            Ok(market
                .clone()
                .with_credit_curve(entity.clone(), Arc::clone(&curve), Some(value)))
        };
        let (up, down) = (bumped(bump)?, bumped(-bump)?);
        let value = (book.npv_on(&up)? - book.npv_on(&down)?) / 2.0;
        rows.push((entity.to_string(), value));
    }
    Ok(rows)
}

/// The book's value under `scenario`, against a market nothing mutates.
///
/// The shorthand for `book.npv_on(&market.under(scenario)?)`
/// — when more than a value is wanted, apply the scenario and use the shocked
/// market like any other.
///
/// # Errors
/// [`ScenarioError`] from building the shocked market or from a pricer.
pub fn npv_under(
    book: &Book,
    market: &MarketContext,
    scenario: &Scenario,
) -> Result<f64, ScenarioError> {
    let shocked = market.under(scenario)?;
    let lifted = shocked.lift::<f64>();
    let view = shocked.view(&lifted)?;
    Ok(book.npv_with(&view)?)
}

/// `value` in `from`, in `to` at today's rate off `market`: the quote
/// carried from its settlement date, each currency under the trade's
/// `collateral` where the market holds that curve and on its own otherwise.
fn converted_today(
    market: &MarketContext,
    value: f64,
    from: Currency,
    to: Currency,
    collateral: Currency,
) -> Result<f64, PricingError> {
    if from == to {
        return Ok(value);
    }
    Ok(value * market.fx_rate_today_under(CurrencyPair::new(from, to), collateral)?)
}

/// `currency`'s discount curve under `collateral` where `view` holds one,
/// else its own — the curve a book carries a translation through.
fn curve_under<'a, R: Scalar>(
    view: &MarketView<'a, R>,
    currency: Currency,
    collateral: Currency,
) -> Result<crate::market::context::ResolvedCurve<'a, R>, PricingError> {
    if currency != collateral {
        let under = CurveId::Discount(crate::CollateralSpec::under_csa(currency, collateral));
        if view.market().holds_term(&under)
            && let Ok(curve) = view.curve(&under)
        {
            return Ok(curve);
        }
    }
    view.curve(&CurveId::Discount(crate::CollateralSpec::Currency(
        currency,
    )))
}

#[cfg(test)]
mod measure_value_tests {
    use super::*;
    use std::str::FromStr;

    /// The refusal lists the axes from the vocabulary, so every axis there
    /// is — the ones added since the list was last written by hand too — is
    /// offered to a caller whose selector selects nothing.
    #[test]
    fn an_unknown_selector_is_refused_naming_every_axis() {
        let text = Selector::from_str("ratez")
            .expect_err("no such selector")
            .to_string();
        for axis in RiskAxis::members() {
            assert!(
                text.contains(&format!("{}, ", axis.code()))
                    || text.contains(&format!("{})", axis.code())),
                "{} is missing from: {text}",
                axis.code()
            );
        }
    }

    #[test]
    fn the_full_constructor_prints_the_grammar_and_parses_back() {
        let m = Measure::sensitivity(
            RiskAxis::Rate,
            Basis::Par,
            Aggregation::Ladder,
            Some(Scale::Bp),
        );
        assert_eq!(m.to_string(), "delta:rate:par:ladder:bp");
        assert_eq!(Measure::from_str(&m.to_string()).unwrap(), m);
        let bare = Measure::sensitivity(RiskAxis::Credit, Basis::Zero, Aggregation::Total, None);
        assert_eq!(bare.to_string(), "delta:credit");
        assert_eq!(bare, Measure::delta(RiskAxis::Credit));
        for axis in RiskAxis::ALL {
            assert_eq!(RiskAxis::from_str(axis.code()).unwrap(), axis);
        }
        for b in [Basis::Zero, Basis::Par] {
            assert_eq!(Basis::from_str(b.code()).unwrap(), b);
        }
        for a in [
            Aggregation::Total,
            Aggregation::Bucketed,
            Aggregation::ByCurve,
            Aggregation::Ladder,
        ] {
            assert_eq!(Aggregation::from_str(a.code()).unwrap(), a);
        }
    }

    /// A scale may end a spelling whatever was omitted before it, and renders
    /// back in the same compact form.
    #[test]
    fn a_scale_ends_a_compact_spelling() {
        let m: Measure = "delta:rate:bp".parse().unwrap();
        assert_eq!(m, Measure::delta(RiskAxis::Rate).per_basis_point());
        assert_eq!(m.to_string(), "delta:rate:bp");
        let natural: Measure = "delta:rate:natural".parse().unwrap();
        assert_eq!(natural.scale(), Some(Scale::Unit));
        assert!(
            "delta:bp".parse::<Measure>().is_err(),
            "a scale is not an axis"
        );
    }
}

/// When a carry and roll ends: a date, or a tenor read forward from the
/// market's date (unadjusted, so `3M` from 2026-11-20 is 2027-02-20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Horizon {
    /// The horizon itself.
    Date(Date),
    /// A tenor from the market's date.
    Tenor(crate::Period),
}

impl Horizon {
    /// The horizon as a date, read from `as_of`.
    #[must_use]
    pub fn from(self, as_of: Date) -> Date {
        match self {
            Horizon::Date(date) => date,
            Horizon::Tenor(tenor) => crate::statics::calendars::add_period(as_of, tenor),
        }
    }
}

/// A horizon spelling that is neither an ISO date nor a tenor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HorizonParseError(pub String);

impl std::fmt::Display for HorizonParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "a horizon is an ISO date (2027-02-19) or a tenor (3M), not {:?}",
            self.0
        )
    }
}

impl std::error::Error for HorizonParseError {}

impl std::str::FromStr for Horizon {
    type Err = HorizonParseError;

    /// An ISO date (`2027-02-19`) or a tenor (`3M`).
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if let Ok(date) = Date::strptime("%Y-%m-%d", text) {
            return Ok(Horizon::Date(date));
        }
        text.parse::<crate::Period>()
            .map(Horizon::Tenor)
            .map_err(|_| HorizonParseError(text.to_owned()))
    }
}

/// A DV01 below this, in money per basis point, is no DV01: what a hedged
/// package nets to in floating point.
pub(crate) const NO_DV01: f64 = 1e-6;

/// One row of a [`CarryRollReport`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CarryRollLeg {
    /// What the book is paid after today and up to the horizon.
    Cash,
    /// The forwards-realised revaluation, net of a cash bond's funding.
    Carry,
    /// The static-curve revaluation less the forwards-realised one.
    Roll,
    /// The three summed.
    Total,
}

impl CarryRollLeg {
    /// The leg's label: `cash`, `carry`, `roll` or `total`, its canonical
    /// [`code`](Self::code).
    #[must_use]
    pub fn label(self) -> &'static str {
        self.code()
    }
}

impl_vocabulary! {
    CarryRollLeg, "carry and roll leg";
    Cash  => "cash";
    Carry => "carry";
    Roll  => "roll";
    Total => "total";
}

/// A book's carry and roll to a horizon: what [`Book::carry_roll`] returns.
#[derive(Clone, Debug, PartialEq)]
pub struct CarryRollReport {
    /// The market's date.
    pub as_of: Date,
    /// The horizon, as a date.
    pub horizon: Date,
    /// The currency every value is in; `None` for an empty book.
    pub currency: Option<Currency>,
    /// The book's DV01 today, money per basis point, signed as the risk
    /// pass reports it: what `bp` divides by, in magnitude.
    pub dv01: f64,
    /// `cash`, `carry`, `roll` and `total`, in that order.
    pub legs: Vec<(CarryRollLeg, f64)>,
    /// The inputs held at today's values at the horizon, by identity.
    pub held: Vec<String>,
    /// The inputs assumed rather than read: a repo curve stood in for by the
    /// discount curve plus a flat spread, one row per currency.
    pub assumed: Vec<String>,
}

impl CarryRollReport {
    /// The money amount of `leg`.
    #[must_use]
    pub fn amount(&self, leg: CarryRollLeg) -> f64 {
        self.legs
            .iter()
            .find(|(l, _)| *l == leg)
            .map_or(0.0, |(_, v)| *v)
    }

    /// `leg` in basis points: its value over the magnitude of the book's
    /// DV01, `None` where the book has no DV01 — none at all, or less than
    /// 1e-6 per bp, as a DV01-matched package nets to: a basis point of
    /// nothing is not a number a desk reads.
    #[must_use]
    pub fn bp(&self, leg: CarryRollLeg) -> Option<f64> {
        (self.dv01.abs() >= NO_DV01).then(|| self.amount(leg) / self.dv01.abs())
    }

    /// The legs as a table of `leg`, `value` and `bp`; `bp` is NaN where the
    /// book has no DV01.
    #[must_use]
    pub fn records(&self) -> Records {
        Records::new(vec![
            (
                "leg",
                Column::Text(
                    self.legs
                        .iter()
                        .map(|(leg, _)| leg.label().to_owned())
                        .collect(),
                ),
            ),
            (
                "value",
                Column::Number(self.legs.iter().map(|(_, v)| *v).collect()),
            ),
            (
                "bp",
                Column::Number(
                    self.legs
                        .iter()
                        .map(|(leg, _)| self.bp(*leg).unwrap_or(f64::NAN))
                        .collect(),
                ),
            ),
        ])
    }
}

/// A fixing print: its series, its date and its value.
type Print = (String, Date, f64);

/// Today's market and the two horizon markets a carry and roll reads, with
/// the inputs held at today's values.
struct HorizonMarkets {
    today: MarketContext,
    realised: MarketContext,
    static_curve: MarketContext,
    held: Vec<String>,
}

/// Whether `instrument` is a cash bond, whose carry is net of its funding.
fn is_cash_bond(instrument: &AnyInstrument) -> bool {
    matches!(
        instrument,
        AnyInstrument::Callable(_)
            | AnyInstrument::ZeroCouponBond(_)
            | AnyInstrument::FloatingRateNote(_)
            | AnyInstrument::InflationLinkedBond(_)
            | AnyInstrument::PaymentInKindBond(_)
    )
}

fn settlement_records(
    instrument: &AnyInstrument,
    before: &MarketContext,
    close: Option<&MarketContext>,
) -> Result<Records, PricingError> {
    // Settlements use full contractual interest even when the book
    // reports only the accrued funding balance at each close.
    let contractual;
    let instrument = match instrument {
        AnyInstrument::BondTotalReturnSwap(swap)
            if swap.funding_valuation == crate::FundingValuation::Accrual =>
        {
            let mut full = swap.clone();
            full.funding_valuation = crate::FundingValuation::Mtm;
            contractual = AnyInstrument::BondTotalReturnSwap(full);
            &contractual
        }
        other => other,
    };
    // Realized resets use published closes when available. Carry and
    // roll remains a forecast conditional on the starting market.
    match instrument {
        AnyInstrument::BondTotalReturnSwap(swap) if close.is_some() && swap.issuers.is_empty() => {
            if let Some(after) = close
                && swap.requires_settlement_fixings()
            {
                for (key, day) in
                    swap.settlement_fixings(before.reference_date(), after.reference_date())
                {
                    if day < before.reference_date() {
                        before.fixing(&key, day)?;
                    } else if before.try_fixing(&key, day).is_none() {
                        after.fixing(&key, day)?;
                    }
                }
            }
            instrument.priced(before, |_, view| {
                crate::market::records::bond_trs_records(swap, view, close)
            })
        }
        _ => instrument.cashflow_records(before),
    }
}

/// What a bullet trading ex-dividend pays the holder of one unit from `from`
/// to `to`, in the bond's currency; `None` for any other instrument, whose
/// cashflow table states it.
///
/// Entitlement, not payment, as a repo counts its window: a coupon and a
/// principal paydown paid after `from` and by `to`, less a coupon the holder
/// forwent by buying ex-dividend at `from`; and a coupon paid after `to` that
/// the bond has gone ex by then, since its value at `to` no longer holds it
/// and the holder is still owed it. That is the cut the bond's own value
/// makes at either date, so value and cash together lose no coupon.
fn ex_div_bullet_cash(instrument: &AnyInstrument, from: Date, to: Date) -> Option<f64> {
    let AnyInstrument::Callable(callable) = instrument else {
        return None;
    };
    let bond = &callable.bond;
    if !callable.schedule.is_empty() || callable.issuer.is_some() || bond.ex_div.is_none() {
        return None;
    }
    let gone_ex_by_end = bond.forgone_coupon_date(to);
    let per_100: f64 = bond
        .accrued_coupons_and_principal_per_100(from)
        .into_iter()
        .map(|(accrual_end, paid, coupon, principal)| {
            if paid <= to {
                coupon + principal
            } else if gone_ex_by_end == Some(accrual_end) {
                coupon
            } else {
                0.0
            }
        })
        .sum();
    Some(per_100 * bond.face / 100.0)
}

/// A spread in basis points as a label prints it: `15`, `2.5`.
fn format_bp(spread: f64) -> String {
    let bp = spread * 1e4;
    let rounded = (bp * 100.0).round() / 100.0;
    if (rounded - rounded.round()).abs() < 1e-9 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded}")
    }
}

/// Why a position could not be sized to a DV01.
#[derive(Debug)]
#[non_exhaustive]
pub enum SizingError {
    /// The book carries no market to measure the DV01 on.
    NoMarket,
    /// The target is zero or not finite.
    ZeroTarget {
        /// The target asked for.
        target: f64,
    },
    /// One unit of the product has no rate DV01 on the market.
    NoRateRisk {
        /// The product.
        product: crate::ProductKind,
    },
    /// The risk pass the DV01 is read from failed.
    Risk(RiskError),
}

impl fmt::Display for SizingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SizingError::NoMarket => write!(
                f,
                "a DV01 target is solved on the book's market, and this book carries none; \
                 attach one first"
            ),
            SizingError::ZeroTarget { target } => write!(
                f,
                "a DV01 target is a non-zero amount per bp (positive long, negative short), \
                 not {target}"
            ),
            SizingError::NoRateRisk { product } => write!(
                f,
                "a {} has no rate DV01 on this market, so it cannot be sized to one",
                product.code()
            ),
            SizingError::Risk(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SizingError {
    /// The risk pass's failure, where that is what refused the sizing.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SizingError::Risk(e) => Some(e),
            _ => None,
        }
    }
}

impl From<RiskError> for SizingError {
    fn from(e: RiskError) -> Self {
        SizingError::Risk(e)
    }
}

#[cfg(test)]
mod trs_settlement_tests {
    use super::*;
    use crate::{
        BondTotalReturnSwap, Curve, DayCountFraction, FixedRateBond, Frequency, FundingValuation,
    };

    #[test]
    fn cross_currency_reset_cash_uses_closing_prints_and_preserves_funding() {
        use crate::{CurrencyPair, FixingStore, FxRates, TrsFunding};
        let date = |day| Date::new(2026, 7, day).unwrap();
        let usd: Currency = "USD".parse().unwrap();
        let eur: Currency = "EUR".parse().unwrap();
        let dc = DayCountFraction::Act365Fixed;
        let bond = FixedRateBond::bullet(
            usd,
            Date::new(2026, 1, 1).unwrap(),
            Date::new(2030, 1, 1).unwrap(),
            0.,
            Frequency::Annual,
            dc,
            100.,
        )
        .unwrap();
        let market = |day| {
            let zero = Arc::new(Curve::flat(date(day), 0., dc).unwrap());
            MarketContext::new(date(day))
                .with_discount(crate::CollateralSpec::from(usd), zero.clone())
                .with_discount(crate::CollateralSpec::from(eur), zero.clone())
                .with_repo_curve("GC", zero)
                .with_fx_rates(
                    FxRates::from_quotes(&[(CurrencyPair::new(eur, usd), 1.25)]).unwrap(),
                )
        };
        let swap =
            BondTotalReturnSwap::new(bond, 1e6, 100., vec![date(2), date(7), date(17)], "GC")
                .unwrap()
                .with_funding_gearing(0.)
                .with_funding_margin(0.036)
                .with_cross_currency(eur, 0.8, None, None)
                .unwrap()
                .with_trs_funding(TrsFunding::PartiallyFunded, Some(0.1))
                .unwrap()
                .with_reset_price_indices(vec!["BOND-A".to_owned()])
                .unwrap()
                .with_required_settlement_fixings()
                .unwrap();
        let prints = FixingStore::from_observations(&[
            ("BOND-A", date(7), 102.),
            ("FX-EURUSD", date(7), 1. / 0.9),
            ("BOND-A", date(17), 105.),
            ("FX-EURUSD", date(17), 1. / 0.85),
        ])
        .unwrap();
        let reset = market(7).with_fixings(prints.clone());
        let end = market(17).with_fixings(prints);
        let floating = swap
            .clone()
            .with_funding_gearing(1.)
            .with_funding_margin(0.001)
            .with_funding_index("EUR-ESTR");
        let opening =
            market(1).with_projection("EUR-ESTR", Arc::new(Curve::flat(date(1), 0., dc).unwrap()));
        let close = end.clone().with_fixings_added(
            &FixingStore::from_observations(&[
                ("EUR-ESTR", date(2), 0.01),
                ("EUR-ESTR", date(7), 0.02),
            ])
            .unwrap(),
        );
        let floating_book = Book::default().add(
            "floating",
            AnyInstrument::BondTotalReturnSwap(Box::new(floating)),
            1.,
        );
        let paid = floating_book
            .cash_paid(&opening, date(17), Some(&close))
            .unwrap();
        // EUR 92,500 return less interest on 720k for five and ten days.
        assert!((paid - 91970.).abs() < 1e-6, "{paid}");
        for mode in [FundingValuation::Mtm, FundingValuation::Accrual] {
            let book = Book::default().with_trs_funding_valuation(mode).add(
                "trs",
                AnyInstrument::BondTotalReturnSwap(Box::new(swap.clone())),
                1.,
            );
            assert!(
                book.cash_paid(&market(3), date(7), Some(&market(7)))
                    .unwrap_err()
                    .to_string()
                    .contains("BOND-A")
            );
            assert!(book.cash_paid(&market(3), date(7), None).is_ok());
            let cash = |m: &MarketContext, close: &MarketContext| {
                book.cash_paid(m, close.reference_date(), Some(close))
                    .unwrap()
            };
            // Funding remains EUR 720k, costing EUR 72 daily.
            assert_eq!(cash(&market(1), &market(2)), 0.);
            assert!((cash(&market(2), &market(3)) + 80000.).abs() < 1e-6);
            let first = 918000. - 800000. - 5. * 72.;
            let last = 892500. - 918000. - 10. * 72. + 80000.;
            assert!((cash(&market(3), &reset) - first).abs() < 1e-6);
            assert!((cash(&reset, &end) - last).abs() < 1e-6);
            assert!((cash(&market(3), &end) - first - last).abs() < 1e-6);
            assert_eq!(cash(&end, &market(18)), 0.);
        }
    }

    #[test]
    fn accrued_funding_settles_the_full_period_once() {
        let start = Date::new(2026, 6, 15).unwrap();
        let close = Date::new(2026, 7, 15).unwrap();
        let end = Date::new(2026, 9, 15).unwrap();
        let usd: Currency = "USD".parse().unwrap();
        let dc = DayCountFraction::Act365Fixed;
        let bond = FixedRateBond::bullet(
            usd,
            Date::new(2026, 1, 1).unwrap(),
            Date::new(2030, 1, 1).unwrap(),
            0.045,
            Frequency::Annual,
            dc,
            100.,
        )
        .unwrap();
        let market = MarketContext::new(close)
            .with_discount(
                crate::CollateralSpec::from(usd),
                Arc::new(Curve::flat(close, 0.04, dc).unwrap()),
            )
            .with_repo_curve("GC", Arc::new(Curve::flat(close, 0.03, dc).unwrap()));
        let trade = BondTotalReturnSwap::new(bond, 1e6, 100., vec![start, end], "GC")
            .unwrap()
            .with_funding_notional(1e6)
            .with_funding_gearing(0.);
        let book = |rate| {
            Book::default()
                .with_trs_funding_valuation(FundingValuation::Accrual)
                .add(
                    "trs",
                    AnyInstrument::BondTotalReturnSwap(Box::new(
                        trade.clone().with_funding_margin(rate),
                    )),
                    1.,
                )
        };
        let funded = book(0.036);
        let unfunded = book(0.);
        let balance = funded.npv_on(&market).unwrap() - unfunded.npv_on(&market).unwrap();
        assert!((balance + 3000.).abs() < 1e-6);
        let paid = funded.cash_paid(&market, end, None).unwrap()
            - unfunded.cash_paid(&market, end, None).unwrap();
        assert!((paid + 9200.).abs() < 1e-6);
    }
}

#[cfg(test)]
mod securities_loan_settlement_tests {
    use super::*;
    use crate::{
        Curve, DayCountFraction, FixedRateBond, Frequency, Repo, RepoRate, RepoSide, RepoTerms,
        SecuritiesLoan,
    };

    #[test]
    fn securities_loan_settles_fees_rebate_and_principal_once() {
        let date = |day| Date::new(2026, 7, day).unwrap();
        let usd: Currency = "USD".parse().unwrap();
        let dc = DayCountFraction::Act365Fixed;
        let bond = FixedRateBond::bullet(
            usd,
            Date::new(2025, 1, 1).unwrap(),
            Date::new(2030, 1, 1).unwrap(),
            0.,
            Frequency::Annual,
            dc,
            100.,
        )
        .unwrap();
        let market = |day| {
            let zero = Arc::new(Curve::flat(date(day), 0., dc).unwrap());
            MarketContext::new(date(day))
                .with_discount(crate::CollateralSpec::from(usd), zero.clone())
                .with_repo_curve("USD", zero)
        };
        for side in [RepoSide::Repo, RepoSide::ReverseRepo] {
            let terms = RepoTerms {
                side,
                currency: usd,
                start: date(2),
                end: date(17),
                rate: RepoRate::Fixed(0.018),
                day_count: DayCountFraction::Act360,
                margin_ratio: 1.,
                margin_basis: crate::statics::securities::PriceBasis::Dirty,
            };
            let repo = Repo::new(terms, bond.clone(), crate::RepoAmount::Nominal(1e6), 100.)
                .unwrap()
                .with_interest_dates(vec![date(7)])
                .unwrap();
            for cash in [false, true] {
                let mut loan = SecuritiesLoan::new(
                    repo.clone(),
                    0.0036,
                    if cash {
                        crate::LoanCollateral::Cash
                    } else {
                        crate::LoanCollateral::Securities
                    },
                )
                .unwrap();
                loan.fee_valuation = crate::FundingValuation::Accrual;
                let book =
                    Book::default().add("loan", AnyInstrument::SecuritiesLoan(Box::new(loan)), 2.);
                // Lender earns 10 a day, pays 50 a day on cash collateral.
                let principal = if cash { 1e6 } else { 0. };
                let daily = if cash { -40. } else { 10. };
                for (from, to, expected) in [
                    (1, 2, 0.),
                    (2, 3, principal),
                    (3, 7, daily * 5.),
                    (7, 17, daily * 10. - principal),
                    (2, 17, daily * 15.),
                    (17, 18, 0.),
                ] {
                    let paid = book.cash_paid(&market(from), date(to), None).unwrap();
                    assert!((paid + 2. * side.sign() * expected).abs() < 1e-7);
                }
            }
        }
    }
}
