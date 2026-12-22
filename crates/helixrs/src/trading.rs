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
use crate::curves::discount::YieldCurve;
use crate::curves::family::Curve;
use crate::instruments::AnyInstrument;
use crate::instruments::repo::RepoValuation;
use crate::market::context::{Priceable, PricingError, PricingRiskFactors, RiskFactors};
use crate::market::frame::{Aggregation, Basis, Column, Label, Records, RiskFrame, Scale, Scales};
use crate::market::risk::CurveId;
use crate::market::risk::{AxisSet, RiskAxis, RiskError, RiskVector};
use crate::market::store::{MarketContext, MarketView, risk_with};
use crate::marketdata::fx::CurrencyPair;
use crate::qad::{Adjoint, Tape};
use crate::statics::money::Currency;

mod financing_pnl;
mod financing_report;
mod financing_risk;
mod lifecycle;
pub use lifecycle::FinancingLifecycle;
mod incremental;
mod pnl;
pub mod portfolio;
pub mod presets;
pub use financing_risk::{FinancingMargin, FinancingRisk};
mod risk_blocks;
mod risk_pool;
mod scenario;
mod settlement;
pub(crate) use incremental::Dependency;
pub use incremental::{BookCache, ScenarioPool};
pub use risk_pool::RiskPool;
pub use scenario::{
    FxMode, Scenario, ScenarioError, ScenarioLeg, Selector, SelectorParseError, Shift, ShiftType,
    SmileComponent, TrancheInput, npv_under,
};
pub(crate) use scenario::{axis_of_curve, repin};

pub use pnl::{BookPnlError, CarryRollLeg, CarryRollReport, Horizon, HorizonParseError};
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

/// A DV01 below this, in money per basis point, is no DV01: what a hedged
/// package nets to in floating point.
pub(crate) const NO_DV01: f64 = 1e-6;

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
