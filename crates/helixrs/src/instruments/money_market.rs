//! The money market: cash lent or borrowed for a term, as a deposit or as a
//! loan.
//!
//! One product, [`MoneyMarket`], with two kinds. The kind says what the trade
//! is called and the direction says which way the cash goes; every feature is
//! the product's, so a deposit and a loan alike take one period or many, a
//! generated or a hand-written schedule, a fixed rate or an index plus a
//! spread, and amortise or not. [`CreditLinkedMoneyMarket`] values the same
//! contract on a credit; [`CallableMoneyMarket`] gives it exercise rights.

use jiff::civil::Date;

use crate::core::vocabulary::impl_vocabulary;

use crate::cashflows::coupons::{AnyCoupon, Direction, FixedRateCoupon, Redemption};
use crate::cashflows::legs::{Leg, LegTerms, fixed_rate_leg, ibor_leg_on_index, overnight_leg};
use crate::market::context::CollateralSpec;
use crate::statics::conventions::AccrualCompounding;
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::indices::{AnyIndex, registry as index_registry};
use crate::statics::money::Currency;
use crate::statics::schedules::Schedule;
use crate::statics::templates::DepositTemplate;
use crate::statics::time::period::Period;

/// What a money-market trade is booked as. The kind changes no feature:
/// either takes any schedule, rate, amortisation and credit. One convention
/// follows it — the principal dated the valuation date. A deposit's is still
/// to be placed, so a deposit done today at the market rate is worth nothing;
/// a loan's has been drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum MoneyMarketKind {
    /// Cash placed with a taker.
    Deposit,
    /// Cash advanced to a borrower.
    Loan,
}

impl_vocabulary! {
    MoneyMarketKind, "money-market kind";
    Deposit => "deposit";
    Loan    => "loan";
}

/// Which way the cash goes: the desk `Lend`s it — a depositor, a lender —
/// or `Borrow`s it — a deposit taker, a borrower.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum MoneyMarketDirection {
    /// The principal is paid at the start and comes back with the interest.
    Lend,
    /// The principal is received at the start and repaid with the interest.
    Borrow,
}

impl_vocabulary! {
    MoneyMarketDirection, "money-market direction";
    Lend   => "lend";
    Borrow => "borrow";
}

impl crate::core::sides::TradeSide for MoneyMarketDirection {
    fn sign(self) -> f64 {
        MoneyMarketDirection::sign(self)
    }

    fn reversed(self) -> Self {
        MoneyMarketDirection::reversed(self)
    }
}

impl MoneyMarketDirection {
    /// `+1` lending, `−1` borrowing: the sign the servicing carries.
    #[must_use]
    pub fn sign(self) -> f64 {
        self.servicing().sign()
    }

    /// The other side of the same trade.
    #[must_use]
    pub fn reversed(self) -> Self {
        match self {
            MoneyMarketDirection::Lend => MoneyMarketDirection::Borrow,
            MoneyMarketDirection::Borrow => MoneyMarketDirection::Lend,
        }
    }

    /// The servicing leg's direction: received by the lender.
    fn servicing(self) -> Direction {
        match self {
            MoneyMarketDirection::Lend => Direction::Receive,
            MoneyMarketDirection::Borrow => Direction::Pay,
        }
    }
}

/// How a money-market trade repays its principal before maturity, when it
/// does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Amortisation {
    /// Equal repayments: over `n` periods, `N/n` at each period's end, so the
    /// outstanding falls in a straight line to zero.
    StraightLine,
    /// Equal payments: interest and repayment together come to the same
    /// amount at each period's end, so the repayment grows as the interest
    /// falls. A fixed rate only — the level is struck at the trade's rate.
    Annuity,
}

impl_vocabulary! {
    Amortisation, "money-market amortisation";
    StraightLine => "straight_line";
    Annuity      => "annuity", ["level_payment"];
}

/// A money-market trade as two legs, one per direction of cash: the drawdown
/// — the principal placed — and the servicing — the interest and the
/// repayment.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MoneyMarket {
    /// Whether the trade is booked as a deposit or as a loan.
    pub kind: MoneyMarketKind,
    /// Whether the desk lends the cash or borrows it.
    pub direction: MoneyMarketDirection,
    /// The trade's currency.
    pub currency: Currency,
    /// The principal placed on the first schedule date.
    pub drawdown: Leg,
    /// The interest on each period and the principal repaid.
    pub servicing: Leg,
    /// The discounting collateral.
    pub collateral: CollateralSpec,
    /// The index the interest floats on, by registry code; `None` for a
    /// fixed rate.
    pub index: Option<String>,
    /// The term index a fixed-rate trade is valued on, by registry code,
    /// where it is the calibration instrument that opens that index's ladder: every flow then
    /// discounts on the index's projection curve, and the trade pins that
    /// curve's forward over its term. `None` values it on the discount curve.
    pub valuation_index: Option<String>,
}

/// The terms of a trade with one fixed coupon paid with the whole principal:
/// the shape the market quotes a simple rate on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimpleTerms {
    /// The date the principal is placed.
    pub start: Date,
    /// The date the principal and the interest return.
    pub maturity: Date,
    /// The principal.
    pub notional: f64,
    /// The simple rate, as a decimal.
    pub rate: f64,
    /// The accrual year fraction over `[start, maturity]`.
    pub year_fraction: f64,
}

impl MoneyMarket {
    fn redemption(currency: Currency, date: Date, amount: f64) -> AnyCoupon {
        AnyCoupon::Redemption(Redemption {
            payment_date: date,
            payment_ordinal: crate::dates::ordinal(date),
            amount,
            currency,
        })
    }

    fn assembled(
        kind: MoneyMarketKind,
        direction: MoneyMarketDirection,
        currency: Currency,
        notional: f64,
        start: Date,
        servicing: Vec<AnyCoupon>,
    ) -> Self {
        let services = direction.servicing();
        MoneyMarket {
            kind,
            direction,
            currency,
            drawdown: Leg::new(
                vec![Self::redemption(currency, start, notional)],
                services.flipped(),
            ),
            servicing: Leg::new(servicing, services),
            collateral: CollateralSpec::Currency(currency),
            index: None,
            valuation_index: None,
        }
    }

    /// `notional` placed over `schedule` at `fixed_rate` on `day_count`: each
    /// period's interest paid on its accrual end and the principal on the
    /// last date. The schedule is the caller's — generated or written out
    /// date by date — so one period or many are the same call.
    ///
    /// # Panics
    /// If `schedule` has fewer than two dates.
    #[must_use]
    pub fn fixed(
        kind: MoneyMarketKind,
        direction: MoneyMarketDirection,
        currency: Currency,
        schedule: &Schedule,
        day_count: DayCountFraction,
        notional: f64,
        fixed_rate: f64,
    ) -> Self {
        let start = schedule.dates[0];
        let end = *schedule.dates.last().expect("a schedule has dates");
        let terms = LegTerms {
            notional,
            day_count,
            currency,
            direction: direction.servicing(),
            payment: crate::cashflows::legs::PaymentRule::none(),
        };
        let mut servicing = fixed_rate_leg(schedule, &terms, fixed_rate)
            .coupons()
            .to_vec();
        servicing.push(Self::redemption(currency, end, notional));
        Self::assembled(kind, direction, currency, notional, start, servicing)
    }

    /// `notional` placed over the one period `[start, maturity]` at the
    /// simple `rate`: the principal out at the start, the principal and the
    /// interest back at maturity.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn over(
        kind: MoneyMarketKind,
        direction: MoneyMarketDirection,
        currency: Currency,
        start: Date,
        maturity: Date,
        day_count: DayCountFraction,
        notional: f64,
        rate: f64,
    ) -> Self {
        let interest = AnyCoupon::Fixed(FixedRateCoupon {
            accrual_start: start,
            accrual_end: maturity,
            payment_date: maturity,
            notional,
            fixed_rate: rate,
            day_count,
            accrual: day_count.year_fraction(start, maturity),
            payment_ordinal: crate::dates::ordinal(maturity),
            currency,
        });
        let servicing = vec![interest, Self::redemption(currency, maturity, notional)];
        Self::assembled(kind, direction, currency, notional, start, servicing)
    }

    /// A one-period trade from a deposit template: the currency and day
    /// count are the template's, and the maturity is `start` advanced by
    /// `tenor` on the template's calendar under its business-day convention.
    ///
    /// A caller who already knows the exact maturity — a market pillar quoted
    /// to a date rather than to a tenor — builds through [`over`](Self::over)
    /// with the template's conventions instead, so no convention silently
    /// moves a date the caller gave.
    #[must_use]
    pub fn from_template(
        template: &DepositTemplate,
        kind: MoneyMarketKind,
        direction: MoneyMarketDirection,
        start: Date,
        tenor: Period,
        notional: f64,
        rate: f64,
    ) -> Self {
        let maturity =
            template
                .calendar
                .advance(start, tenor, template.business_day_convention, false);
        Self::over(
            kind,
            direction,
            crate::instruments::rates::index_currency(&template.currency),
            start,
            maturity,
            template.day_count,
            notional,
            rate,
        )
    }

    /// `notional` placed over `schedule` at the index `index_code` (a
    /// registry code, term or overnight) plus `spread`: a term index
    /// projected as the IBOR leg does, an overnight one compounded as the OIS
    /// leg does.
    ///
    /// # Errors
    /// An index the registry does not know, or one that is not a rate.
    ///
    /// # Panics
    /// If `schedule` has fewer than two dates.
    #[allow(clippy::too_many_arguments)]
    pub fn floating(
        kind: MoneyMarketKind,
        direction: MoneyMarketDirection,
        currency: Currency,
        schedule: &Schedule,
        day_count: DayCountFraction,
        notional: f64,
        index_code: &str,
        spread: f64,
    ) -> Result<Self, MoneyMarketError> {
        let mut trade = Self::fixed(
            kind, direction, currency, schedule, day_count, notional, 0.0,
        );
        let terms = LegTerms {
            notional,
            day_count,
            currency,
            direction: trade.servicing.direction(),
            payment: crate::cashflows::legs::PaymentRule::none(),
        };
        let interest = match index_registry::lookup(index_code) {
            Some(AnyIndex::Ibor(ibor)) => ibor_leg_on_index(schedule, &terms, &ibor, 1.0, spread),
            Some(AnyIndex::Overnight(on)) => overnight_leg(
                schedule,
                &terms,
                index_code,
                1.0,
                spread,
                on.fixing_calendar.as_ref(),
                on.day_count,
                AccrualCompounding::Compounded,
            ),
            Some(_) => return Err(MoneyMarketError::NotARateIndex(index_code.to_owned())),
            None => return Err(MoneyMarketError::UnknownIndex(index_code.to_owned())),
        };
        let mut servicing = interest.coupons().to_vec();
        servicing.extend(
            trade
                .servicing
                .coupons()
                .iter()
                .filter(|c| matches!(c, AnyCoupon::Redemption(_)))
                .cloned(),
        );
        trade.servicing = Leg::new(servicing, trade.servicing.direction());
        trade.index = Some(index_code.to_string());
        Ok(trade)
    }

    /// This fixed-rate trade valued on the term `index` (a registry code):
    /// on that index's projection curve rather than its discount curve.
    #[must_use]
    pub fn valued_on_index(mut self, index: impl Into<String>) -> Self {
        self.valuation_index = Some(index.into());
        self
    }

    /// The other side of this trade: the same legs, each turned round.
    #[must_use]
    pub fn reversed(mut self) -> Self {
        self.direction = self.direction.reversed();
        self.drawdown = Leg::new(
            self.drawdown.coupons().to_vec(),
            self.drawdown.direction().flipped(),
        );
        self.servicing = Leg::new(
            self.servicing.coupons().to_vec(),
            self.servicing.direction().flipped(),
        );
        self
    }

    /// This trade restruck at `rate`: every fixed coupon's rate replaced.
    #[must_use]
    pub fn with_rate(&self, rate: f64) -> Self {
        self.restruck(|c| {
            if let AnyCoupon::Fixed(f) = c {
                f.fixed_rate = rate;
            }
        })
    }

    /// This trade restruck at `spread`: every floating coupon's spread
    /// replaced.
    #[must_use]
    pub fn with_spread(&self, spread: f64) -> Self {
        self.restruck(|c| match c {
            AnyCoupon::Ibor(f) => f.spread = spread,
            AnyCoupon::Overnight(f) => f.spread = spread,
            _ => {}
        })
    }

    fn restruck(&self, mut edit: impl FnMut(&mut AnyCoupon)) -> Self {
        let mut coupons = self.servicing.coupons().to_vec();
        coupons.iter_mut().for_each(&mut edit);
        Self {
            servicing: Leg::new(coupons, self.servicing.direction()),
            ..self.clone()
        }
    }

    /// The fixed rate, where the interest is fixed: the first fixed coupon's.
    #[must_use]
    pub fn rate(&self) -> Option<f64> {
        self.servicing.coupons().iter().find_map(|c| match c {
            AnyCoupon::Fixed(f) => Some(f.fixed_rate),
            _ => None,
        })
    }

    /// The one-coupon terms, where the trade is one fixed coupon paid with
    /// the whole principal; `None` for any other shape.
    #[must_use]
    pub fn simple(&self) -> Option<SimpleTerms> {
        let [AnyCoupon::Fixed(f), AnyCoupon::Redemption(r)] = self.servicing.coupons() else {
            return None;
        };
        let start = self.start();
        (f.accrual_start == start && f.payment_date == r.payment_date).then(|| SimpleTerms {
            start,
            maturity: r.payment_date,
            notional: r.amount,
            rate: f.fixed_rate,
            year_fraction: f.day_count.year_fraction(f.accrual_start, f.accrual_end),
        })
    }

    /// The principal first placed, before any later drawing.
    #[must_use]
    pub fn notional(&self) -> f64 {
        self.drawdown
            .coupons()
            .iter()
            .map(|c| match c {
                AnyCoupon::Redemption(r) => r.amount,
                _ => 0.0,
            })
            .sum()
    }

    /// The principal still owed on `date`: the drawdown less every repayment,
    /// and plus every further drawing, paid on or before it.
    #[must_use]
    pub fn outstanding(&self, date: Date) -> f64 {
        let repaid: f64 = self
            .servicing
            .coupons()
            .iter()
            .map(|c| match c {
                AnyCoupon::Redemption(r) if r.payment_date <= date => r.amount,
                _ => 0.0,
            })
            .sum();
        self.notional() - repaid
    }

    /// The drawdown date.
    #[must_use]
    pub fn start(&self) -> Date {
        self.drawdown.coupons()[0].payment_date()
    }

    /// The last servicing payment date.
    #[must_use]
    pub fn maturity(&self) -> Date {
        self.servicing
            .coupons()
            .iter()
            .map(AnyCoupon::payment_date)
            .max()
            .unwrap_or_else(|| self.start())
    }

    /// This trade amortising under `profile`.
    ///
    /// # Errors
    /// An annuity on a floating trade: its level payment is struck at a
    /// fixed rate.
    pub fn amortising(self, profile: Amortisation) -> Result<Self, MoneyMarketError> {
        match profile {
            Amortisation::StraightLine => Ok(self.amortising_straight_line()),
            Amortisation::Annuity => self.amortising_as_annuity(),
        }
    }

    /// This trade amortising as an annuity ([`Amortisation::Annuity`]): one
    /// level payment `A` at each period's end, the interest on what is
    /// outstanding and the rest repaid, so the balance runs
    /// `B₀ = N`, `Bᵢ₊₁ = Bᵢ·(1 + r·τᵢ) − A` to zero. With uneven periods the
    /// level is `A = N / Σᵢ Πⱼ≤ᵢ (1 + r·τⱼ)⁻¹`.
    ///
    /// The balances are struck at the trade's rate and are then the
    /// contract's: [`with_rate`](Self::with_rate) reprices the interest on
    /// them and does not move them.
    ///
    /// # Errors
    /// A floating trade, or one with no interest period.
    pub fn amortising_as_annuity(self) -> Result<Self, MoneyMarketError> {
        if self.index.is_some() {
            return Err(MoneyMarketError::AnnuityOnFloating);
        }
        let growth: Vec<f64> = self
            .servicing
            .coupons()
            .iter()
            .filter_map(|c| match c {
                AnyCoupon::Fixed(f) => Some(1.0 + f.fixed_rate * f.accrual),
                _ => None,
            })
            .collect();
        if growth.is_empty() {
            return Err(MoneyMarketError::AnnuityWithoutInterest);
        }
        let notional = self.notional();
        let mut discount = 1.0;
        let mut annuity = 0.0;
        for g in &growth {
            discount /= g;
            annuity += discount;
        }
        let level = notional / annuity;
        let mut balances = Vec::with_capacity(growth.len());
        let mut balance = notional;
        for g in &growth {
            balances.push(balance);
            balance = balance * g - level;
        }
        Ok(self.on_balances(&balances))
    }

    /// This trade on a stated profile: `outstanding[k]` is the principal
    /// owed in interest period `k`, as a fraction of the principal first
    /// placed. What falls away between one period and the next is repaid at
    /// the period's end, what is added is drawn then, and the last period's
    /// balance is repaid at maturity. Falling, it is a sculpted, balloon or
    /// interest-only-then-amortising trade; rising, an accreting one, drawn
    /// in stages or with its interest capitalised; and it may do both.
    ///
    /// # Errors
    /// Unless there is exactly one entry per interest period, the first is
    /// `1.0`, and every entry is finite and positive.
    pub fn with_outstanding(self, outstanding: &[f64]) -> Result<Self, MoneyMarketError> {
        let periods = self
            .servicing
            .coupons()
            .iter()
            .filter(|c| !matches!(c, AnyCoupon::Redemption(_)))
            .count();
        if outstanding.len() != periods {
            return Err(MoneyMarketError::ProfileLength {
                entries: outstanding.len(),
                periods,
            });
        }
        if outstanding.first().is_some_and(|&first| first != 1.0) {
            return Err(MoneyMarketError::ProfileStart);
        }
        if let Some(bad) = outstanding.iter().find(|f| !(f.is_finite() && **f > 0.0)) {
            return Err(MoneyMarketError::ProfileEntry(*bad));
        }
        let notional = self.notional();
        let balances: Vec<f64> = outstanding.iter().map(|f| f * notional).collect();
        Ok(self.on_balances(&balances))
    }

    /// The servicing rebuilt on `balances`, one per interest period: each
    /// period's interest on its balance, and the fall to the next balance —
    /// to nothing after the last — repaid at the period's end. A rise is a
    /// further drawing: a repayment of a negative amount on the same date.
    fn on_balances(mut self, balances: &[f64]) -> Self {
        let mut rebuilt = Vec::with_capacity(2 * balances.len());
        let mut period = 0;
        for coupon in self.servicing.coupons() {
            let mut coupon = coupon.clone();
            match &mut coupon {
                AnyCoupon::Fixed(c) => c.notional = balances[period],
                AnyCoupon::Ibor(c) => c.notional = balances[period],
                AnyCoupon::Overnight(c) => c.notional = balances[period],
                _ => continue,
            }
            let date = coupon.payment_date();
            let repaid = balances[period] - balances.get(period + 1).copied().unwrap_or(0.0);
            rebuilt.push(coupon);
            if repaid != 0.0 {
                rebuilt.push(Self::redemption(self.currency, date, repaid));
            }
            period += 1;
        }
        self.servicing = Leg::new(rebuilt, self.servicing.direction());
        self
    }

    /// This trade amortising to zero in a straight line
    /// ([`Amortisation::StraightLine`]): over `n` periods, period `i`'s interest
    /// accrues on `N − i·N/n`, and `N/n` is repaid at each period's end.
    #[must_use]
    pub fn amortising_straight_line(mut self) -> Self {
        let interest = |c: &AnyCoupon| {
            matches!(
                c,
                AnyCoupon::Fixed(_) | AnyCoupon::Ibor(_) | AnyCoupon::Overnight(_)
            )
        };
        let notional = self.notional();
        let periods = self
            .servicing
            .coupons()
            .iter()
            .filter(|c| interest(c))
            .count();
        #[allow(clippy::cast_precision_loss)] // a schedule has far fewer than 2^52 periods
        let step = notional / periods as f64;
        let mut amortised = Vec::with_capacity(2 * periods);
        let mut outstanding = notional;
        for coupon in self.servicing.coupons() {
            let mut coupon = coupon.clone();
            match &mut coupon {
                AnyCoupon::Fixed(c) => c.notional = outstanding,
                AnyCoupon::Ibor(c) => c.notional = outstanding,
                AnyCoupon::Overnight(c) => c.notional = outstanding,
                _ => continue,
            }
            let date = coupon.payment_date();
            amortised.push(coupon);
            amortised.push(Self::redemption(self.currency, date, step));
            outstanding -= step;
        }
        self.servicing = Leg::new(amortised, self.servicing.direction());
        self
    }

    /// The interest accrued on `date` in the period containing it, on that
    /// period's outstanding: nothing on a period's first day.
    #[must_use]
    pub fn accrued(&self, date: Date) -> f64 {
        self.servicing
            .coupons()
            .iter()
            .find_map(|c| match c {
                AnyCoupon::Fixed(f) if f.accrual_start <= date && date < f.accrual_end => Some(
                    f.notional * f.fixed_rate * f.day_count.year_fraction(f.accrual_start, date),
                ),
                _ => None,
            })
            .unwrap_or(0.0)
    }

    /// This trade valued on `credit`: the borrower's, or the deposit
    /// taker's, whichever side books it.
    ///
    /// # Errors
    /// A trade valued on a term index: it is a curve calibration instrument, with no
    /// counterparty.
    pub fn credit_linked(
        self,
        credit: CreditCurveId,
    ) -> Result<CreditLinkedMoneyMarket, MoneyMarketError> {
        CreditLinkedMoneyMarket::new(self, credit)
    }
}

/// A money-market trade valued on a credit: the servicing — what the
/// borrower, or the deposit taker, has promised — survival-weighted, with
/// recovery on the principal still outstanding. The drawdown stays risk-free.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CreditLinkedMoneyMarket {
    /// The deposit or loan.
    pub money_market: MoneyMarket,
    /// The credit its servicing is valued on.
    pub credit: CreditCurveId,
}

impl CreditLinkedMoneyMarket {
    /// `money_market` valued on `credit`.
    ///
    /// # Errors
    /// A trade valued on a term index: it is a curve calibration instrument, with no
    /// counterparty.
    pub fn new(money_market: MoneyMarket, credit: CreditCurveId) -> Result<Self, MoneyMarketError> {
        if money_market.valuation_index.is_some() {
            return Err(MoneyMarketError::CreditOnTermIndex);
        }
        Ok(Self {
            money_market,
            credit,
        })
    }

    /// This trade restruck at `rate`, on the same credit.
    #[must_use]
    pub fn with_rate(&self, rate: f64) -> Self {
        Self {
            money_market: self.money_market.with_rate(rate),
            credit: self.credit.clone(),
        }
    }

    /// This trade restruck at `spread`, on the same credit.
    #[must_use]
    pub fn with_spread(&self, spread: f64) -> Self {
        Self {
            money_market: self.money_market.with_spread(spread),
            credit: self.credit.clone(),
        }
    }
}

/// A money-market trade with exercise rights: the borrower may prepay it
/// (a [`Call`](crate::instruments::bonds::CallKind::Call)) or the lender
/// demand it back (a [`Put`](crate::instruments::bonds::CallKind::Put)) on
/// each entry's date, at the entry's price per 100 of the principal then
/// outstanding — plus the interest accrued, for a clean price. A floating
/// trade exercises on its interest dates alone, where nothing has accrued.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CallableMoneyMarket {
    /// The deposit or loan.
    pub money_market: MoneyMarket,
    /// The credit its servicing is valued on, when it is credit-linked.
    pub credit: Option<CreditCurveId>,
    /// The exercise entries.
    pub schedule: Vec<crate::instruments::bonds::Callability>,
    /// Whether each entry's right runs from its date to the next entry's.
    pub american: bool,
}

impl CallableMoneyMarket {
    /// `money_market` with `schedule`'s rights, exercised on their dates
    /// alone.
    ///
    /// # Errors
    /// A make-whole entry, an entry not after the drawdown or after
    /// maturity, or on a floating trade an entry inside an interest period.
    pub fn new(
        money_market: MoneyMarket,
        schedule: Vec<crate::instruments::bonds::Callability>,
    ) -> Result<Self, MoneyMarketError> {
        let (start, maturity) = (money_market.start(), money_market.maturity());
        let boundary = |date: Date| {
            date == maturity
                || money_market.servicing.coupons().iter().any(|c| match c {
                    AnyCoupon::Ibor(f) => f.accrual_start == date,
                    AnyCoupon::Overnight(f) => f.accrual_start == date,
                    _ => false,
                })
        };
        for entry in &schedule {
            if entry.price.is_make_whole() {
                return Err(MoneyMarketError::MakeWhole);
            }
            if entry.date <= start || entry.date > maturity {
                return Err(MoneyMarketError::ExerciseOutsideLife {
                    date: entry.date,
                    start,
                    maturity,
                });
            }
            if money_market.index.is_some() && !boundary(entry.date) {
                return Err(MoneyMarketError::ExerciseInsidePeriod(entry.date));
            }
        }
        Ok(Self {
            money_market,
            credit: None,
            schedule,
            american: false,
        })
    }

    /// This trade valued on `credit`, as [`CreditLinkedMoneyMarket`] is.
    #[must_use]
    pub fn credit_linked(mut self, credit: CreditCurveId) -> Self {
        self.credit = Some(credit);
        self
    }

    /// Each entry's right runs from its date to the slice before the next
    /// entry's (a floating trade's is then refused at valuation), as [`CallableBond::with_american_exercise`](crate::instruments::bonds::CallableBond::with_american_exercise).
    #[must_use]
    pub fn with_american_exercise(mut self) -> Self {
        self.american = true;
        self
    }

    /// States the exercise style: `Bermudan` (the default) exercises on the
    /// scheduled dates alone, `American` as
    /// [`with_american_exercise`](Self::with_american_exercise).
    ///
    /// # Errors
    /// [`UnsupportedExercise`](crate::statics::listed_future::UnsupportedExercise)
    /// for `European`: a call schedule is a set of dates, not one expiry.
    pub fn with_exercise(
        mut self,
        style: crate::statics::listed_future::ExerciseStyle,
    ) -> Result<Self, crate::statics::listed_future::UnsupportedExercise> {
        use crate::statics::listed_future::ExerciseStyle;
        let style = style.supported_by(
            "a callable money-market trade",
            &[ExerciseStyle::Bermudan, ExerciseStyle::American],
        )?;
        self.american = style == ExerciseStyle::American;
        Ok(self)
    }

    /// Whether an entry can still exercise after `cut`, before maturity.
    #[must_use]
    pub fn has_exercisable(&self, cut: Date) -> bool {
        let maturity = self.money_market.maturity();
        self.schedule
            .iter()
            .any(|c| c.date > cut && c.date < maturity)
    }

    /// The redemption on `on` under `entry`, in currency.
    #[must_use]
    pub fn strike(&self, entry: &crate::instruments::bonds::Callability, on: Date) -> f64 {
        use crate::instruments::bonds::CallPrice;
        let outstanding = self.money_market.outstanding(on);
        match entry.price {
            CallPrice::Clean(p) => p / 100.0 * outstanding + self.money_market.accrued(on),
            CallPrice::Dirty(p) => p / 100.0 * outstanding,
            CallPrice::MakeWhole { .. } => f64::NAN,
        }
    }
}

impl crate::instruments::Product for CallableMoneyMarket {
    fn currency(&self) -> Currency {
        self.money_market.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        Vec::new()
    }

    fn legs(&self) -> Option<Vec<&Leg>> {
        Some(vec![
            &self.money_market.drawdown,
            &self.money_market.servicing,
        ])
    }

    fn model_nodes(&self, as_of: jiff::civil::Date) -> usize {
        if self.has_exercisable(as_of) {
            crate::instruments::lattice_nodes(as_of, self.money_market.maturity())
        } else {
            0
        }
    }
}

impl crate::instruments::Product for MoneyMarket {
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        self.index
            .is_none()
            .then(|| crate::instruments::AnyInstrument::MoneyMarket(Box::new(self.with_rate(rate))))
    }

    fn currency(&self) -> Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        vec![("start", self.start()), ("maturity", self.maturity())]
    }

    fn legs(&self) -> Option<Vec<&Leg>> {
        Some(vec![&self.drawdown, &self.servicing])
    }

    fn final_payment_date(&self) -> Option<Date> {
        Some(self.maturity())
    }
}

impl crate::instruments::Product for CreditLinkedMoneyMarket {
    fn currency(&self) -> Currency {
        self.money_market.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        self.money_market.contract_dates()
    }

    fn legs(&self) -> Option<Vec<&Leg>> {
        Some(vec![
            &self.money_market.drawdown,
            &self.money_market.servicing,
        ])
    }

    fn final_payment_date(&self) -> Option<Date> {
        Some(self.money_market.maturity())
    }
}

/// Why a money-market trade could not take the terms asked for.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MoneyMarketError {
    /// The floating index is registered, and is not a rate index.
    NotARateIndex(String),
    /// The floating index is not in the registry.
    UnknownIndex(String),
    /// An annuity asked of a floating trade: its level payment is struck at
    /// a fixed rate.
    AnnuityOnFloating,
    /// An annuity asked of a trade with no interest period.
    AnnuityWithoutInterest,
    /// A notional profile without one entry per interest period.
    ProfileLength {
        /// The entries given.
        entries: usize,
        /// The trade's interest periods.
        periods: usize,
    },
    /// A notional profile that does not start at the principal first placed.
    ProfileStart,
    /// A notional profile entry that is not finite and positive.
    ProfileEntry(f64),
    /// Credit asked of a trade valued on a term index.
    CreditOnTermIndex,
    /// A make-whole entry in a call schedule.
    MakeWhole,
    /// An exercise date not after the drawdown, or after maturity.
    ExerciseOutsideLife {
        /// The exercise date.
        date: Date,
        /// The drawdown.
        start: Date,
        /// The maturity.
        maturity: Date,
    },
    /// On a floating trade, an exercise date inside an interest period.
    ExerciseInsidePeriod(Date),
}

impl std::fmt::Display for MoneyMarketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotARateIndex(code) => write!(f, "{code} is not a rate index"),
            Self::UnknownIndex(code) => write!(f, "no index {code} in the registry"),
            Self::AnnuityOnFloating => {
                f.write_str("an annuity is struck at a fixed rate: a floating trade has none")
            }
            Self::AnnuityWithoutInterest => f.write_str("an annuity needs an interest period"),
            Self::ProfileLength { entries, periods } => write!(
                f,
                "a notional profile takes one entry per interest period: {entries} for {periods}"
            ),
            Self::ProfileStart => {
                f.write_str("a notional profile starts at 1.0: the principal first placed")
            }
            Self::ProfileEntry(bad) => write!(
                f,
                "a notional profile is finite and positive throughout: {bad}"
            ),
            Self::CreditOnTermIndex => {
                f.write_str("a money-market trade valued on a term index carries no credit")
            }
            Self::MakeWhole => {
                f.write_str("a callable money-market trade takes no make-whole entry")
            }
            Self::ExerciseOutsideLife {
                date,
                start,
                maturity,
            } => write!(
                f,
                "an exercise on {date} is outside the trade's life ({start}, {maturity}]"
            ),
            Self::ExerciseInsidePeriod(date) => write!(
                f,
                "a floating trade exercises on its interest dates: {date} is inside a period"
            ),
        }
    }
}

impl std::error::Error for MoneyMarketError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_money_market_amortising_in_a_straight_line_steps_its_balance_down() {
        let d = |y, m| crate::dates::from_ymd(y, m, 1).expect("a date");
        let schedule =
            Schedule::from_dates((0..=5).map(|i| d(2022 + i, 1)).collect()).expect("a schedule");
        let loan = MoneyMarket::fixed(
            MoneyMarketKind::Loan,
            MoneyMarketDirection::Borrow,
            "USD".parse().expect("a currency"),
            &schedule,
            DayCountFraction::Thirty360,
            1e6,
            0.05,
        )
        .amortising_straight_line();
        let balances: Vec<f64> = loan
            .servicing
            .coupons()
            .iter()
            .filter_map(|c| match c {
                AnyCoupon::Fixed(f) => Some(f.notional),
                _ => None,
            })
            .collect();
        assert_eq!(balances, vec![1e6, 8e5, 6e5, 4e5, 2e5]);
        let repaid: f64 = loan
            .servicing
            .coupons()
            .iter()
            .filter_map(|c| match c {
                AnyCoupon::Redemption(r) => Some(r.amount),
                _ => None,
            })
            .sum();
        assert!((repaid - 1e6).abs() < 1e-9);
    }

    #[test]
    fn a_floating_money_market_amortising_in_a_straight_line_steps_its_balance_down() {
        let d = |y, m| crate::dates::from_ymd(y, m, 1).expect("a date");
        let schedule = Schedule::from_dates(
            (0..=5_u32)
                .map(|i| d(2026 + (i / 4).cast_signed(), 1 + 3 * (i % 4)))
                .collect(),
        )
        .expect("a schedule");
        let loan = MoneyMarket::floating(
            MoneyMarketKind::Loan,
            MoneyMarketDirection::Lend,
            "EUR".parse().expect("a currency"),
            &schedule,
            DayCountFraction::Act360,
            1e6,
            "EUR-EURIBOR-3M",
            0.015,
        )
        .expect("a term index")
        .amortising_straight_line();
        let balances: Vec<f64> = loan
            .servicing
            .coupons()
            .iter()
            .filter_map(|c| match c {
                AnyCoupon::Ibor(f) => Some(f.notional),
                _ => None,
            })
            .collect();
        assert_eq!(balances, vec![1e6, 8e5, 6e5, 4e5, 2e5]);
        assert!((loan.outstanding(d(2027, 4))).abs() < 1e-9);
        assert!(
            MoneyMarket::floating(
                MoneyMarketKind::Loan,
                MoneyMarketDirection::Lend,
                "EUR".parse().expect("ccy"),
                &schedule,
                DayCountFraction::Act360,
                1e6,
                "NOPE",
                0.0
            )
            .is_err()
        );
    }

    #[test]
    fn a_deposit_and_a_loan_take_the_same_features() {
        let d = |y, m| crate::dates::from_ymd(y, m, 1).expect("a date");
        let usd: Currency = "USD".parse().expect("a currency");
        // A hand-written schedule: three uneven periods.
        let schedule = Schedule::from_dates(vec![d(2026, 1), d(2026, 4), d(2026, 9), d(2027, 3)])
            .expect("a schedule");
        let build = |kind| {
            MoneyMarket::fixed(
                kind,
                MoneyMarketDirection::Lend,
                usd,
                &schedule,
                DayCountFraction::Act360,
                1e6,
                0.04,
            )
            .amortising_straight_line()
        };
        let (deposit, loan) = (
            build(MoneyMarketKind::Deposit),
            build(MoneyMarketKind::Loan),
        );
        assert_eq!(deposit.servicing, loan.servicing);
        assert_eq!(deposit.drawdown, loan.drawdown);
        // Each term is a value, or the spelling that parses to it.
        let spelled = MoneyMarket::fixed(
            "deposit".parse().expect("a kind"),
            "lend".parse().expect("a direction"),
            usd,
            &schedule,
            DayCountFraction::Act360,
            1e6,
            0.04,
        )
        .amortising("straight_line".parse().expect("a profile"))
        .expect("a fixed trade");
        assert_eq!(spelled, deposit);
        assert_eq!(deposit.servicing.coupons().len(), 6);
        assert!(
            deposit.simple().is_none(),
            "many coupons are not the simple shape"
        );

        let one = MoneyMarket::over(
            MoneyMarketKind::Loan,
            MoneyMarketDirection::Borrow,
            usd,
            d(2026, 1),
            d(2026, 4),
            DayCountFraction::Act360,
            1e6,
            0.04,
        );
        let simple = one.simple().expect("one coupon with the principal");
        assert_eq!((simple.start, simple.maturity), (d(2026, 1), d(2026, 4)));
        assert_eq!(one.clone().reversed().direction, MoneyMarketDirection::Lend);
        assert_eq!(one.clone().reversed().reversed(), one);
    }

    fn yearly(rate: f64) -> MoneyMarket {
        let d = |y| Date::new(y, 1, 1).expect("a date");
        let schedule =
            Schedule::from_dates((0..=4).map(|i| d(2026 + i)).collect()).expect("a schedule");
        MoneyMarket::fixed(
            MoneyMarketKind::Loan,
            MoneyMarketDirection::Lend,
            "USD".parse().expect("a currency"),
            &schedule,
            DayCountFraction::Thirty360,
            1e6,
            rate,
        )
    }

    fn payments(trade: &MoneyMarket) -> Vec<f64> {
        let mut by_date: Vec<(Date, f64)> = Vec::new();
        for c in trade.servicing.coupons() {
            let amount = match c {
                AnyCoupon::Fixed(f) => f.notional * f.fixed_rate * f.accrual,
                AnyCoupon::Redemption(r) => r.amount,
                _ => unreachable!("a fixed trade"),
            };
            match by_date.last_mut() {
                Some((date, total)) if *date == c.payment_date() => *total += amount,
                _ => by_date.push((c.payment_date(), amount)),
            }
        }
        by_date.into_iter().map(|(_, total)| total).collect()
    }

    #[test]
    fn an_annuity_pays_the_same_amount_every_period() {
        let trade = yearly(0.06)
            .amortising(Amortisation::Annuity)
            .expect("fixed");
        // Four years at 6% on 30/360: the textbook level payment.
        let level = 1e6 * 0.06 / (1.0 - 1.06_f64.powi(-4));
        for paid in payments(&trade) {
            assert!((paid - level).abs() < 1e-6, "{paid} vs {level}");
        }
        assert!(trade.outstanding(trade.maturity()).abs() < 1e-6);
        // The repayment grows as the interest falls.
        let repaid: Vec<f64> = trade
            .servicing
            .coupons()
            .iter()
            .filter_map(|c| match c {
                AnyCoupon::Redemption(r) => Some(r.amount),
                _ => None,
            })
            .collect();
        assert!(repaid.windows(2).all(|w| w[1] > w[0]), "{repaid:?}");
        // At no interest, level payments are equal repayments.
        let flat = payments(
            &yearly(0.0)
                .amortising(Amortisation::Annuity)
                .expect("fixed"),
        );
        assert_eq!(flat, payments(&yearly(0.0).amortising_straight_line()));
        // A floating trade has no rate to strike the level at.
        let d = |y| Date::new(y, 1, 1).expect("a date");
        let floating = MoneyMarket::floating(
            MoneyMarketKind::Loan,
            MoneyMarketDirection::Lend,
            "USD".parse().expect("a currency"),
            &Schedule::from_dates(vec![d(2026), d(2027), d(2028)]).expect("a schedule"),
            DayCountFraction::Act360,
            1e6,
            "USD-SOFR",
            0.0,
        )
        .expect("an overnight index");
        assert!(floating.amortising(Amortisation::Annuity).is_err());
    }

    #[test]
    fn a_stated_profile_repays_what_falls_away() {
        // Interest only for two years, a quarter repaid, then a balloon.
        let trade = yearly(0.05)
            .with_outstanding(&[1.0, 1.0, 0.75, 0.75])
            .expect("a profile");
        let rows: Vec<(bool, f64)> = trade
            .servicing
            .coupons()
            .iter()
            .map(|c| match c {
                AnyCoupon::Fixed(f) => (false, f.notional),
                AnyCoupon::Redemption(r) => (true, r.amount),
                _ => unreachable!("a fixed trade"),
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (false, 1e6),
                (false, 1e6),
                (true, 2.5e5),
                (false, 7.5e5),
                (false, 7.5e5),
                (true, 7.5e5),
            ]
        );
        // All ones is the bullet; the straight line is its own profile.
        assert_eq!(
            yearly(0.05).with_outstanding(&[1.0; 4]).expect("a bullet"),
            yearly(0.05)
        );
        assert_eq!(
            payments(
                &yearly(0.05)
                    .with_outstanding(&[1.0, 0.75, 0.5, 0.25])
                    .expect("a line")
            ),
            payments(&yearly(0.05).amortising_straight_line())
        );
        for bad in [
            &[1.0, 0.5][..],
            &[0.9, 0.8, 0.7, 0.6],
            &[1.0, 0.5, 0.0, 0.0],
            &[1.0, 1.5, f64::NAN, 1.0],
        ] {
            assert!(yearly(0.05).with_outstanding(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_rising_profile_draws_what_is_added() {
        // Drawn in stages to twice the first drawing, then part repaid.
        let trade = yearly(0.05)
            .with_outstanding(&[1.0, 1.5, 2.0, 1.2])
            .expect("a profile");
        let rows: Vec<(bool, f64)> = trade
            .servicing
            .coupons()
            .iter()
            .map(|c| match c {
                AnyCoupon::Fixed(f) => (false, f.notional),
                AnyCoupon::Redemption(r) => (true, r.amount),
                _ => unreachable!("a fixed trade"),
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (false, 1e6),
                (true, -5e5),
                (false, 1.5e6),
                (true, -5e5),
                (false, 2e6),
                (true, 8e5),
                (false, 1.2e6),
                (true, 1.2e6),
            ]
        );
        // The first drawing is still the notional, and every drawing comes back.
        assert_eq!(trade.notional(), 1e6);
        let dates: Vec<Date> = trade
            .servicing
            .coupons()
            .iter()
            .filter(|c| matches!(c, AnyCoupon::Fixed(_)))
            .map(AnyCoupon::payment_date)
            .collect();
        let owed: Vec<f64> = dates.iter().map(|d| trade.outstanding(*d)).collect();
        assert_eq!(owed, vec![1.5e6, 2e6, 1.2e6, 0.0]);
    }
}
