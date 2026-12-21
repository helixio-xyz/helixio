//! Historical financing positions and separately agreed closeout cash.
use super::{AnyInstrument as I, Book, Column, Currency, Date, Records, Trade};

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(super) struct Unwind {
    original_quantity: f64,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    effective: Date,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    settlement: Date,
    currency: Currency,
    notional: f64,
    remaining: f64,
    quantity: f64,
    amount: f64,
    basis: f64,
}

/// An immutable original book plus dated partial and full terminations.
#[derive(Clone)]
pub struct FinancingLifecycle {
    book: Book,
}

impl Book {
    /// Capture current bookings for subsequent historical reconstruction.
    #[must_use]
    pub fn financing_lifecycle(&self) -> FinancingLifecycle {
        FinancingLifecycle { book: self.clone() }
    }
}

fn terms(t: &Trade, day: Date) -> Result<(f64, Currency), &'static str> {
    let currency = t.instrument.currency();
    let (unit, currency, start, end) = match t.instrument.as_ref() {
        I::Repo(r) => (r.cash, currency, r.terms.start, r.terms.end),
        I::OpenRepo(r) => (r.repo.cash, currency, r.repo.terms.start, Date::MAX),
        I::TriPartyRepo(r) => {
            let leg = &r.cash_leg;
            (leg.cash, currency, leg.terms.start, leg.terms.end)
        }
        I::BondTotalReturnSwap(s) => (
            s.notional,
            s.basket.currency(),
            s.reset_schedule[0],
            s.reset_schedule[s.reset_schedule.len() - 1],
        ),
        I::EquityTotalReturnSwap(s) => (
            s.funded_notional(),
            currency,
            s.reset_schedule[0],
            s.reset_schedule[s.reset_schedule.len() - 1],
        ),
        I::BondForward(f) => (f.notional, currency, Date::MIN, f.settlement_date),
        _ => return Err("unwind requires a repo, TRS or bond forward"),
    };
    if day < start || day >= end {
        return Err("unwind effective date is outside the contract term");
    }
    let original = unit.abs() * t.original_quantity().abs();
    if !original.is_finite() || original == 0. {
        return Err("position must have finite nonzero notional");
    }
    Ok((original, currency))
}

impl Trade {
    /// Signed units before any unwinds.
    #[must_use]
    pub fn original_quantity(&self) -> f64 {
        self.unwinds
            .first()
            .map_or(self.quantity, |e| e.original_quantity)
    }

    /// Whether this trade carries financing events.
    #[must_use]
    pub fn has_unwinds(&self) -> bool {
        !self.unwinds.is_empty()
    }

    /// Signed units remaining on the observation date.
    #[must_use]
    pub fn quantity_at(&self, as_of: Date) -> f64 {
        self.unwinds
            .iter()
            .rev()
            .find(|e| e.effective <= as_of)
            .map_or_else(|| self.original_quantity(), |e| e.quantity)
    }

    /// Position through this close, with no later events. None after termination.
    #[must_use]
    pub fn at(&self, as_of: Date) -> Option<Self> {
        let mut snapshot = self.clone();
        snapshot.rewind(as_of).then_some(snapshot)
    }

    fn rewind(&mut self, as_of: Date) -> bool {
        self.quantity = self.quantity_at(as_of);
        self.unwinds.retain(|e| e.effective <= as_of);
        !self.has_unwinds() || self.quantity != 0.
    }

    pub(super) fn unwind_totals(&self, from: Date, to: Date) -> (f64, f64) {
        self.unwinds
            .iter()
            .filter(|e| from < e.effective && e.effective <= to)
            .fold((0., 0.), |(cash, basis), e| {
                (cash + e.amount, basis + e.basis)
            })
    }

    // A closed slice receives payments strictly before its effective date.
    pub(super) fn repo_payments(
        &self,
        from: Date,
        to: Date,
        through: impl Fn(Date) -> Result<f64, super::PricingError>,
    ) -> Result<f64, super::PricingError> {
        let mut qty = self.quantity_at(from);
        let mut cash = 0.;
        for event in self
            .unwinds
            .iter()
            .filter(|e| from < e.effective && e.effective <= to)
        {
            let prior = event.effective.yesterday().unwrap_or(from);
            cash += (qty - event.quantity) * through(prior)?;
            qty = event.quantity;
        }
        Ok(cash + qty * through(to)?)
    }

    /// Effective unwinds on this booking only.
    ///
    /// Lifecycle events are a work in progress and are subject to change.
    #[must_use]
    pub fn events(&self, as_of: Date) -> Records {
        report(std::slice::from_ref(self), as_of)
    }

    /// Close a positive amount, or the entire remaining position if omitted.
    /// Both USD inputs are signed totals for this slice only.
    ///
    /// # Errors
    /// Rejects unsupported products, invalid dates, amounts and over-closes.
    pub fn unwind(
        &self,
        effective: Date,
        settlement: Date,
        notional: Option<f64>,
        settlement_usd: f64,
        cost_basis_usd: f64,
    ) -> Result<Self, &'static str> {
        if settlement < effective {
            return Err("settlement precedes the effective date");
        }
        if !(settlement_usd - cost_basis_usd).is_finite() {
            return Err("settlement, cost basis and realized P&L must be finite");
        }
        let (original, currency) = terms(self, effective)?;
        let previous = self.unwinds.last();
        if previous.is_some_and(|e| e.effective > effective) {
            return Err("unwinds must be in effective date order per trade");
        }
        let outstanding = previous.map_or(original, |e| e.remaining);
        if outstanding == 0. {
            return Err("trade is already fully unwound");
        }
        let requested = notional.unwrap_or(outstanding);
        let tolerance = 8. * f64::EPSILON * outstanding;
        if !requested.is_finite() || requested <= 0. || requested - outstanding > tolerance {
            return Err("unwind notional must be positive and cannot exceed outstanding notional");
        }
        let full = (outstanding - requested).abs() <= tolerance;
        let amount = if full { outstanding } else { requested };
        let remaining = outstanding - amount;
        let quantity = self.original_quantity() * (remaining / original);
        if remaining == outstanding || (remaining != 0. && quantity == 0.) {
            return Err("unwind is below position precision");
        }
        let mut next = self.clone();
        next.quantity = quantity;
        next.unwinds.push(Unwind {
            original_quantity: self.original_quantity(),
            effective,
            settlement,
            currency,
            notional: amount,
            remaining,
            quantity,
            amount: settlement_usd,
            basis: cost_basis_usd,
        });
        Ok(next)
    }
}

impl FinancingLifecycle {
    /// Apply an unwind to the uniquely identified booking.
    ///
    /// # Errors
    /// Rejects missing or ambiguous IDs and invalid trade events.
    pub fn unwind(
        &self,
        trade: &str,
        effective: Date,
        settlement: Date,
        notional: Option<f64>,
        settlement_usd: f64,
        cost_basis_usd: f64,
    ) -> Result<Self, &'static str> {
        let mut next = self.clone();
        let mut matches = next.book.trades.iter_mut().filter(|t| t.id == trade);
        let t = matches.next().ok_or("unknown trade ID")?;
        if matches.next().is_some() {
            return Err("ambiguous trade ID");
        }
        *t = t.unwind(
            effective,
            settlement,
            notional,
            settlement_usd,
            cost_basis_usd,
        )?;
        Ok(next)
    }

    /// Rebuild live quantities at the close, leaving cash on the event ledger.
    #[must_use]
    pub fn book_at(&self, as_of: Date) -> Book {
        let mut book = self.book.clone();
        book.trades.retain_mut(|t| t.rewind(as_of));
        book.key_groups.take();
        book.fetched = crate::market::source::FetchReport::default();
        book.moved_from = None;
        book.market = book.market.map(|m| m.on(as_of));
        book
    }

    /// Effective events in date order. Realized P&L is agreed settlement
    /// less allocated basis. Cash moves from pending to settled on its due date.
    ///
    /// Lifecycle events are a work in progress and are subject to change.
    #[must_use]
    pub fn events(&self, as_of: Date) -> Records {
        report(&self.book.trades, as_of)
    }
}

fn report(trades: &[Trade], as_of: Date) -> Records {
    let mut rows: Vec<_> = trades
        .iter()
        .flat_map(|t| {
            t.unwinds
                .iter()
                .filter(move |e| e.effective <= as_of)
                .map(move |e| (&t.id, e))
        })
        .collect();
    rows.sort_by_key(|(_, e)| e.effective);
    let ids = rows.iter().map(|(id, _)| (*id).clone()).collect();
    let rows: Vec<_> = rows.into_iter().map(|(_, e)| e).collect();
    let numbers = |f: &dyn Fn(&Unwind) -> f64| Column::Number(rows.iter().map(|e| f(e)).collect());
    Records::new(vec![
        ("trade", Column::Text(ids)),
        (
            "event",
            Column::Text(
                rows.iter()
                    .map(|e| {
                        if e.remaining == 0. {
                            "full_unwind"
                        } else {
                            "partial_unwind"
                        }
                        .to_owned()
                    })
                    .collect(),
            ),
        ),
        (
            "effective_date",
            Column::Date(rows.iter().map(|e| Some(e.effective)).collect()),
        ),
        (
            "settlement_date",
            Column::Date(rows.iter().map(|e| Some(e.settlement)).collect()),
        ),
        (
            "notional_currency",
            Column::Text(rows.iter().map(|e| e.currency.to_string()).collect()),
        ),
        ("notional", numbers(&|e| e.notional)),
        ("remaining_notional", numbers(&|e| e.remaining)),
        ("remaining_quantity", numbers(&|e| e.quantity)),
        ("settlement_usd", numbers(&|e| e.amount)),
        ("cost_basis_usd", numbers(&|e| e.basis)),
        ("realized_pnl_usd", numbers(&|e| e.amount - e.basis)),
        (
            "pending_usd",
            numbers(&|e| if e.settlement > as_of { e.amount } else { 0. }),
        ),
        (
            "settled_usd",
            numbers(&|e| if e.settlement <= as_of { e.amount } else { 0. }),
        ),
    ])
}

impl Trade {
    /// Price the closed units at the market close, carrying USD PV to settlement.
    ///
    /// # Errors
    /// Rejects invalid unwind terms, missing market data and nonfinite cash.
    pub fn unwind_at_market(
        &self,
        market: &super::MarketContext,
        settlement: Option<Date>,
        notional: Option<f64>,
        cost_basis_usd: f64,
    ) -> Result<Self, String> {
        let day = market.as_of().ok_or("undated market")?;
        let settlement = settlement.unwrap_or(day);
        let next = self.unwind(day, settlement, notional, 0., cost_basis_usd)?;
        let usd = Currency::new("USD").map_err(|e| e.to_string())?;
        let df = if day == settlement {
            1.
        } else {
            market
                .discount_factor(usd, usd, settlement)
                .map_err(|e| e.to_string())?
        };
        let value = self
            .instrument
            .npv_in(market, usd)
            .map_err(|e| e.to_string())?;
        self.unwind(
            day,
            settlement,
            notional,
            (self.quantity - next.quantity) * value / df,
            cost_basis_usd,
        )
        .map_err(String::from)
    }

    /// Extend a term repo while preserving all existing interim payments.
    ///
    /// # Errors
    /// Requires a live term repo and collateral outliving the later end.
    pub fn extend_repo(&self, end: Date) -> Result<Self, String> {
        self.amend_repo(Some(end), None, None, false)
    }

    /// Restate the fixed rate or floating spread for the entire repo.
    ///
    /// # Errors
    /// Requires a live repo and one compatible finite quote.
    pub fn reprice_repo(&self, rate: Option<f64>, spread: Option<f64>) -> Result<Self, String> {
        self.amend_repo(None, rate, spread, false)
    }

    /// Start a successor on the current end date with unchanged cash and collateral.
    ///
    /// # Errors
    /// Rejects invalid dates, mismatched rate conventions and expired collateral.
    pub fn roll_repo(
        &self,
        end: Date,
        rate: Option<f64>,
        spread: Option<f64>,
    ) -> Result<Self, String> {
        self.amend_repo(Some(end), rate, spread, true)
    }

    fn amend_repo(
        &self,
        end: Option<Date>,
        rate: Option<f64>,
        spread: Option<f64>,
        roll: bool,
    ) -> Result<Self, String> {
        use crate::instruments::repo::RepoRate;
        if self.quantity == 0. || (end.is_none() && rate.is_none() && spread.is_none()) {
            return Err("specify new terms for a live repo".into());
        }
        let mut instrument = (*self.instrument).clone();
        let leg = match &mut instrument {
            I::Repo(r) => r.as_mut(),
            I::OpenRepo(o) if end.is_none() => &mut o.repo,
            I::TriPartyRepo(t) => {
                if end.is_some_and(|d| t.allocation.iter().any(|a| a.bond.maturity() <= d)) {
                    return Err("collateral must outlive the extension".into());
                }
                &mut t.cash_leg
            }
            _ => return Err("requires a term repo or repricing an open repo".into()),
        };
        let mut terms = leg.terms.clone();
        if let Some(d) = end {
            if d <= terms.end {
                return Err("new end must be after the current end".into());
            }
            if roll {
                terms.start = terms.end;
            }
            terms.end = d;
        }
        match (&mut terms.rate, rate, spread) {
            (_, None, None) => (),
            (RepoRate::Fixed(r), Some(x), None)
            | (RepoRate::Floating { spread: r, .. }, None, Some(x))
                if x.is_finite() =>
            {
                *r = x;
            }
            _ => return Err("use a finite rate for fixed repo or spread for floating repo".into()),
        }
        *leg = leg.rebuild(terms, leg.cash).map_err(|e| e.to_string())?;
        if roll {
            Ok(Self::new(self.id.clone(), instrument, self.quantity))
        } else {
            Ok(Self {
                instrument: instrument.into(),
                ..self.clone()
            })
        }
    }

    /// Start a successor at an interior reset after settling the old period.
    /// Prices are clean per 100 in basket order, or equity levels for an equity TRS.
    ///
    /// # Errors
    /// Rejects invalid levels, dates, financing terms and incompatible FX resets.
    pub fn reset_trs(
        &self,
        date: Date,
        prices: Vec<f64>,
        fx_rate: Option<f64>,
        haircut: Option<f64>,
        funding_notional: Option<f64>,
        funding_margin: Option<f64>,
    ) -> Result<Self, String> {
        if self.quantity == 0. || self.unwinds.last().is_some_and(|e| e.effective > date) {
            return Err("reset requires a live trade with no later unwind".into());
        }
        if prices
            .iter()
            .chain(fx_rate.iter())
            .chain(funding_notional.iter())
            .any(|p| !p.is_finite() || *p <= 0.)
            || funding_margin.is_some_and(|v| !v.is_finite())
            || (haircut.is_some() && funding_notional.is_some())
        {
            return Err("invalid reset levels or incompatible funding terms".into());
        }
        let mut instrument = (*self.instrument).clone();
        let (dates, n) = match &mut instrument {
            I::BondTotalReturnSwap(s) => (&mut s.reset_schedule, s.basket.constituents.len()),
            I::EquityTotalReturnSwap(s) => (&mut s.reset_schedule, s.names.len()),
            _ => return Err("reset requires a TRS".into()),
        };
        if prices.len() != n {
            return Err("supply one reset price per constituent".into());
        }
        let i = dates
            .binary_search(&date)
            .ok()
            .filter(|i| *i > 0 && i + 1 < dates.len())
            .ok_or("expected an interior scheduled reset")?;
        dates.drain(..i);
        match &mut instrument {
            I::BondTotalReturnSwap(s) => {
                if s.trs_funding == crate::TrsFunding::FullyFunded {
                    return Err("fully funded pass-through has no funding reset".into());
                }
                for (c, p) in s.basket.constituents.iter_mut().zip(prices) {
                    c.initial_price = p;
                }
                match (&mut s.cross_currency, fx_rate) {
                    (Some(fx), Some(r)) => fx.rate = r,
                    (None, None) => (),
                    _ => return Err("supply fx_rate only and always for cross-currency TRS".into()),
                }
                if let Some(v) = funding_margin {
                    s.funding_margin = v;
                }
                if haircut.is_some() || funding_notional.is_some() {
                    s.funding_notional = funding_notional;
                    s.haircut = 0.;
                }
                let h = haircut.or_else(|| s.funding_notional.is_none().then_some(s.haircut));
                **s = (**s)
                    .clone()
                    .with_trs_funding(s.trs_funding, h)
                    .map_err(|e| e.to_string())?;
            }
            I::EquityTotalReturnSwap(s) => {
                if haircut.is_some() || fx_rate.is_some() {
                    return Err("equity reset takes neither haircut nor fx_rate".into());
                }
                s.initial_prices = prices;
                if let Some(v) = funding_margin {
                    s.funding_margin = v;
                }
                if funding_notional.is_some() {
                    s.funding_notional = funding_notional;
                }
            }
            _ => unreachable!(),
        }
        Ok(Self::new(self.id.clone(), instrument, self.quantity))
    }
}
