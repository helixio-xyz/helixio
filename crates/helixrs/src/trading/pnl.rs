//! P&L between two dates, and carry and roll to a horizon: the legs, the
//! markets rebuilt for them, and the cash a book is paid on the way.
//! [`settlement`](super::settlement) says what each product pays.

use std::fmt;

use jiff::civil::Date;

use crate::core::vocabulary::impl_vocabulary;
use crate::instruments::AnyInstrument;
use crate::market::context::PricingError;
use crate::market::frame::{Column, Records};
use crate::market::risk::{CurveId, RiskAxis, RiskError};
use crate::market::store::MarketContext;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;

use super::{Book, BookMeta, NO_DV01, Trade, converted_today, presets, settlement};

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

impl Book {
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
    /// An option expiring in the window is paid its exercise value on the
    /// published fixing, or on `end`'s market where it expires that day; an
    /// option into a swap or a bond is paid what the delivered position is
    /// worth, so book that position from the next day.
    ///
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
    pub(super) fn explained_across_days(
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
    pub(super) fn rolled_across_days<T>(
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
            settlements.extend(
                settlement::prints(&trade.instrument, start, end)
                    .into_iter()
                    .filter(|(key, day)| *day >= start && before.try_fixing(key, *day).is_none()),
            );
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
    /// the recipe solves on those alone. Its hand-pinned spots, marks, credit
    /// curves, FX vols and bond spreads are carried from `held`, so they are
    /// not asked for either: only what neither holds is a gap.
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
        let mut base = held
            .clone()
            .emptied_at(horizon)
            .without_fixings_fetched_on(horizon);
        if only_quoted {
            // In place before the build, which marks a cross curve over them.
            base = base.with_fx_rates(held.fx().clone());
        }
        let mut demand = base.demand(self)?;
        let mut data = quotes.clone();
        if only_quoted {
            demand
                .strips
                .retain(|k| quotes.strips.iter().any(|s| s.template == k.template));
            demand.without_held_by(held);
            data.without_overridden_on(before);
        }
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
    /// reporting currency at `before`'s spots: each trade's payments in that
    /// window, signed by side and scaled by quantity. [`settlement`] says
    /// what each product pays. `close` is the market at `to` where it is
    /// known, and settles what `before` can only forecast.
    ///
    /// # Errors
    /// [`BookPnlError`] naming the trade, for a payment that cannot be
    /// projected or a settlement the two markets do not determine.
    pub(super) fn cash_paid(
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
                _ => None,
            };
            let currency = trade.instrument.currency();
            let collateral =
                crate::market::store::collateral_currency_of(&trade.instrument, currency);
            if let Some(owed) = owed {
                cash += converted_today(before, owed, currency, reporting, collateral)
                    .map_err(named)?;
                continue;
            }
            for payment in
                settlement::payments(&trade.instrument, before, to, close).map_err(named)?
            {
                // Upfront remains in TRS PV through its opening date.
                if let AnyInstrument::BondTotalReturnSwap(swap) = trade.instrument.as_ref()
                    && payment.date == to
                    && to == swap.reset_schedule[0]
                {
                    continue;
                }
                cash += converted_today(
                    before,
                    payment.amount * trade.quantity_at(payment.date),
                    payment.currency,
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
    /// `cash` is what the book is paid after today and up to the horizon —
    /// with no default and no early exercise, as each value is struck, and
    /// an option expiring by then paid its exercise value at today's spot or
    /// forward —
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
        // Every trade's values and DV01 from whole-book passes. Where one
        // refuses, each trade is valued alone and reports its own failure.
        let together = self.carry_values(&markets).ok().zip(
            reporting.and_then(|reporting| self.dv01_by_trade(&markets.today, reporting).ok()),
        );
        for (i, trade) in self.trades.iter().enumerate() {
            let alone = self.alone(trade, reporting);
            let own = match &together {
                Some((values, dv01)) => {
                    alone.carry_roll_from(&markets, repo_spread, &values.at(i), || Ok(dv01[i]))?
                }
                None => alone.carry_roll_on(&markets, repo_spread)?,
            };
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
    pub(super) fn alone(&self, trade: &Trade, reporting: Option<Currency>) -> Book {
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
        self.carry_roll_from(markets, repo_spread, &self.carry_values(markets)?, || {
            Ok(self
                .report_on(&markets.today, &[presets::DV01])
                .map_err(BookPnlError::Risk)?
                .iter()
                .map(|row| row.value)
                .sum())
        })
    }

    /// Each trade's value on each of the three markets.
    fn carry_values(&self, markets: &HorizonMarkets) -> Result<CarryValues, PricingError> {
        Ok(CarryValues {
            today: self.amounts_on(&markets.today)?,
            realised: self.amounts_on(&markets.realised)?,
            static_curve: self.amounts_on(&markets.static_curve)?,
        })
    }

    /// Each trade's own DV01 in `reporting` on `market`.
    fn dv01_by_trade(
        &self,
        market: &MarketContext,
        reporting: Currency,
    ) -> Result<Vec<f64>, RiskError> {
        self.risk_by_trade(market, reporting, |npv, risk| {
            let rows = super::rows_of(&[presets::DV01.into()], &self.scales, market, npv, risk)?;
            Ok(rows.iter().map(|row| row.value).sum())
        })
    }

    /// The carry and roll of this book on `markets`, from its trades'
    /// `values` there and its `dv01` today.
    fn carry_roll_from(
        &self,
        markets: &HorizonMarkets,
        repo_spread: f64,
        values: &CarryValues,
        dv01: impl FnOnce() -> Result<f64, BookPnlError>,
    ) -> Result<CarryRollReport, BookPnlError> {
        let HorizonMarkets {
            today,
            realised,
            static_curve: _,
            held,
        } = markets;
        let as_of = today.reference_date();
        let horizon = realised.reference_date();
        // Folded from zero in booking order, as a book's value is.
        let folded = |amounts: &[f64]| amounts.iter().fold(0.0, |total, amount| total + amount);
        let now = folded(&values.today);
        let on_realised = folded(&values.realised);
        let on_static = folded(&values.static_curve);
        let cash = self.cash_paid(today, horizon, None)?;
        let (funding, mut assumed) =
            self.funding_cost(today, &values.today, horizon, repo_spread)?;
        // A bullet bond carries at its yield, not on forwards realised: its
        // value at the horizon is read at today's yield, and that reading
        // stands in for its forwards-realised one in both carry and roll.
        let (realised_bonds, yield_held_bonds, unheld) = self.yield_held(today, values, horizon)?;
        assumed.extend(unheld);
        let carried = on_realised - realised_bonds + yield_held_bonds;
        let carry = carried - now - funding;
        let roll = on_static - carried;
        let dv01 = dv01()?;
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
        values: &CarryValues,
        horizon: Date,
    ) -> Result<(f64, f64, Vec<String>), BookPnlError> {
        use crate::statics::calc_methods::YieldQuoteConvention;
        use crate::statics::securities::PriceBasis;
        let reporting = self.reporting_currency()?;
        let as_of = today.reference_date();
        let (mut on_realised, mut at_yield, mut unheld) = (0.0, 0.0, Vec::new());
        for (i, trade) in self.trades.iter().enumerate() {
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
            on_realised += values.realised[i];
            let own = if reporting == Some(currency) {
                values.today[i]
            } else {
                self.alone(trade, Some(currency))
                    .npv_on(today)
                    .map_err(named)?
            };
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
        values: &[f64],
        horizon: Date,
        repo_spread: f64,
    ) -> Result<(f64, Vec<String>), BookPnlError> {
        let as_of = today.reference_date();
        let tau = DayCountFraction::Act365Fixed.year_fraction(as_of, horizon);
        let mut cost = 0.0;
        let mut assumed: Vec<String> = Vec::new();
        // One reading per currency: the horizon and the spread are the same
        // for every bond.
        let mut financing: Vec<(Currency, f64)> = Vec::new();
        for (trade, pv) in self.trades.iter().zip(values) {
            if !is_cash_bond(&trade.instrument) {
                continue;
            }
            let currency = trade.instrument.currency();
            if let Some((_, financed)) = financing.iter().find(|(c, _)| *c == currency) {
                cost += pv * (1.0 / financed - 1.0);
                continue;
            }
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
            financing.push((currency, financed));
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
    pub(super) fn refetched<T>(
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

/// Each trade's value in the book's reporting currency, in booking order, on
/// the three markets a carry and roll reads.
struct CarryValues {
    today: Vec<f64>,
    realised: Vec<f64>,
    static_curve: Vec<f64>,
}

impl CarryValues {
    /// The values of the trade at `i` alone.
    fn at(&self, i: usize) -> CarryValues {
        CarryValues {
            today: vec![self.today[i]],
            realised: vec![self.realised[i]],
            static_curve: vec![self.static_curve[i]],
        }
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

#[cfg(test)]
mod trs_settlement_tests {
    use super::*;
    use crate::{
        BondTotalReturnSwap, Curve, DayCountFraction, FixedRateBond, Frequency, FundingValuation,
    };
    use std::sync::Arc;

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
    use std::sync::Arc;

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
