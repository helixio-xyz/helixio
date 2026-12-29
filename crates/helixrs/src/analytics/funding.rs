//! Funding of perpetual futures: the rate, and what a position pays.
//!
//! The rules come from the caller as a [`FundingPolicy`], and so do the
//! observations. Nothing here names a venue or holds its settings.
//!
//! # Contracts
//!
//! [`accrue_funding`] and [`periodic_funding`] take any perpetual: linear,
//! inverse or quanto, as a [`PerpetualLedger`](crate::PerpetualLedger) does.
//! An inverse one is charged on its size over the price, in its underlying; a
//! quanto one pays in its settlement asset at its fixed rate.
//!
//! # Rates
//!
//! Every rate is a decimal per hour. A venue that quotes a rate for eight hours
//! is divided by eight first. A positive rate is paid by a long position to a
//! short one.
//!
//! # Two ways to pay
//!
//! Funding that accrues while a position is held, and is paid at times that may
//! be irregular, is [`accrue_funding`]. Funding paid at set times on the size
//! held at that moment, whatever was held before, is [`periodic_funding`].
//!
//! # Windows
//!
//! A window includes its start and excludes its end, as in
//! [`explain_intraday_pnl`](crate::explain_intraday_pnl). What has accrued and
//! is not yet paid at the end is reported, and opens the next window, so
//! consecutive windows pay each amount once.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use jiff::{SignedDuration, Timestamp};

use crate::analytics::intraday::{
    FundingPayment, IntradayPnlError, PositionActivity, PositionContract,
};
use crate::market::frame::{Column, Records};

const HOUR_SECONDS: f64 = 3_600.0;

/// How a funding rate follows from a premium.
///
/// `interest_bound` is the clamp some venues call dampening: near a zero
/// premium the rate stays at the interest part.
///
/// With `p` the premium divided by `convergence_hours`, the hourly rate is `p`
/// plus `interest_rate − p` held within `interest_bound` of zero, then held
/// between `min_rate` and `max_rate`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FundingPolicy {
    /// The hours over which a premium is paid away.
    pub convergence_hours: f64,
    /// The interest part of the rate, per hour.
    pub interest_rate: f64,
    /// The furthest the interest part may move the rate from the premium part,
    /// per hour, either way.
    pub interest_bound: f64,
    /// The lowest rate, per hour, where there is one.
    pub min_rate: Option<f64>,
    /// The highest rate, per hour, where there is one.
    pub max_rate: Option<f64>,
}

/// A funding rate in force from its time until the next one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FundingRate {
    /// When it takes effect.
    pub time: Timestamp,
    /// The rate per hour, positive when a long position pays.
    pub hourly_rate: f64,
    /// The price of the underlying that turns a size into the amount the rate
    /// is charged on.
    pub price: f64,
}

/// A running total of funding per unit of the underlying, or of the quote asset
/// for an inverse perpetual.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FundingIndex {
    /// When it was read.
    pub time: Timestamp,
    /// The total per unit of the underlying in the quote asset, rising when a
    /// long position pays; for an inverse perpetual, per unit of the quote asset.
    /// A quanto's payment is this times its conversion rate. Only differences
    /// are read.
    pub value: f64,
}

/// What funding accrues from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FundingSource<'a> {
    /// Rates, each in force until the next.
    Rates {
        /// The rates, in any order. One is needed at or before the first time
        /// a size is held.
        rates: &'a [FundingRate],
        /// The longest a rate may stay in force.
        max_age: SignedDuration,
    },
    /// Levels of a running total, in any order. One is needed at each time the
    /// size changes, funding is paid or the window starts or ends, wherever a
    /// size is held on either side.
    Index(&'a [FundingIndex]),
}

/// Funding accrued on one size over part of a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FundingSegment {
    /// When it starts.
    pub start: Timestamp,
    /// When it ends.
    pub end: Timestamp,
    /// The signed size held.
    pub quantity: f64,
    /// The rate in force, unless an index was given.
    pub rate: Option<FundingRate>,
    /// Funding per unit of the underlying, or of the quote asset for an inverse
    /// perpetual, positive when a long position pays.
    pub index_change: f64,
    /// The amount in the settlement asset, positive when received.
    pub amount: f64,
}

/// The funding of one position over a window.
#[derive(Clone, Debug, PartialEq)]
pub struct FundingAccrual {
    /// The asset every amount is in.
    pub settlement: String,
    /// What was accrued and unpaid at the start.
    pub opening_accrued: f64,
    /// What accrued, in time order. A time when nothing was held has none.
    pub segments: Vec<FundingSegment>,
    /// What was paid, in time order.
    pub payments: Vec<FundingPayment>,
    /// What is accrued and unpaid at the end: `opening_accrued` plus the
    /// segments less the payments.
    pub closing_accrued: f64,
}

/// Funding that could not be calculated.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum FundingError {
    /// A number that is not finite, or outside what it may be.
    InvalidNumber {
        /// The input refused.
        input: &'static str,
        /// The value given.
        value: f64,
    },
    /// The lowest rate is above the highest.
    CrossedCaps {
        /// The lowest rate given.
        min_rate: f64,
        /// The highest rate given.
        max_rate: f64,
    },
    /// The impact bid is above the impact ask.
    CrossedImpact {
        /// The impact bid given.
        impact_bid: f64,
        /// The impact ask given.
        impact_ask: f64,
    },
    /// The position's own inputs do not agree, or it is not a perpetual.
    Activity(IntradayPnlError),
    /// The greatest age allowed for a rate is negative.
    NegativeRateAge {
        /// The age given.
        max_age: SignedDuration,
    },
    /// Two rates, index levels or settlements carry one time.
    DuplicateTime {
        /// The input repeated.
        input: &'static str,
        /// The time repeated.
        time: Timestamp,
    },
    /// A settlement or a periodic rate is outside the window.
    OutsideWindow {
        /// The time refused.
        time: Timestamp,
    },
    /// A size is held with no rate in force.
    NoRate {
        /// When a rate is first missing.
        at: Timestamp,
    },
    /// A size is held under a rate that has been in force too long.
    StaleRate {
        /// When the rate took effect.
        observed: Timestamp,
        /// When it was still in use.
        at: Timestamp,
    },
    /// An index level is needed at a time that has none.
    NoIndex {
        /// The time.
        at: Timestamp,
    },
}

impl fmt::Display for FundingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidNumber { input, value } => write!(f, "{input} is not valid, got {value}"),
            Self::CrossedCaps { min_rate, max_rate } => {
                write!(f, "min_rate {min_rate} is above max_rate {max_rate}")
            }
            Self::CrossedImpact {
                impact_bid,
                impact_ask,
            } => write!(
                f,
                "impact_bid {impact_bid} is above impact_ask {impact_ask}"
            ),
            Self::Activity(cause) => write!(f, "{cause}"),
            Self::NegativeRateAge { max_age } => {
                write!(f, "max_rate_age must not be negative, got {max_age:#}")
            }
            Self::DuplicateTime { input, time } => write!(f, "two {input} are given at {time}"),
            Self::OutsideWindow { time } => write!(
                f,
                "{time} is outside the window, which includes its start and excludes its end"
            ),
            Self::NoRate { at } => write!(f, "a size is held at {at} with no funding rate"),
            Self::StaleRate { observed, at } => write!(
                f,
                "the funding rate from {observed} is still in use at {at}, longer than \
                 max_rate_age allows"
            ),
            Self::NoIndex { at } => write!(f, "a funding index level is needed at {at}"),
        }
    }
}

impl std::error::Error for FundingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Activity(cause) => Some(cause),
            _ => None,
        }
    }
}

fn number(input: &'static str, value: f64, valid: bool) -> Result<(), FundingError> {
    if value.is_finite() && valid {
        Ok(())
    } else {
        Err(FundingError::InvalidNumber { input, value })
    }
}

impl FundingPolicy {
    /// The hourly rate for `premium`, a decimal of the underlying's price.
    /// Average the premium first where the rules say so.
    ///
    /// # Errors
    ///
    /// [`FundingError`] for a number that is not finite, hours that are not
    /// positive, a negative bound, or caps that cross.
    pub fn hourly_rate(&self, premium: f64) -> Result<f64, FundingError> {
        let hours = self.convergence_hours;
        number("convergence_hours", hours, hours > 0.0)?;
        number("interest_rate", self.interest_rate, true)?;
        number(
            "interest_bound",
            self.interest_bound,
            self.interest_bound >= 0.0,
        )?;
        number("min_rate", self.min_rate.unwrap_or(0.0), true)?;
        number("max_rate", self.max_rate.unwrap_or(0.0), true)?;
        number("premium", premium, true)?;
        if let (Some(min_rate), Some(max_rate)) = (self.min_rate, self.max_rate)
            && min_rate > max_rate
        {
            return Err(FundingError::CrossedCaps { min_rate, max_rate });
        }
        let premium = premium / hours;
        let interest =
            (self.interest_rate - premium).clamp(-self.interest_bound, self.interest_bound);
        Ok((premium + interest)
            .max(self.min_rate.unwrap_or(f64::NEG_INFINITY))
            .min(self.max_rate.unwrap_or(f64::INFINITY)))
    }
}

/// How far the prices to trade a set amount are from `price`, the
/// underlying's, as a decimal of it. It is positive where the impact bid is
/// above, negative where the impact ask is below, and otherwise zero.
///
/// # Errors
///
/// [`FundingError`] for a price that is not positive and finite, or a bid above
/// the ask.
pub fn funding_premium(impact_bid: f64, impact_ask: f64, price: f64) -> Result<f64, FundingError> {
    number("impact_bid", impact_bid, impact_bid > 0.0)?;
    number("impact_ask", impact_ask, impact_ask > 0.0)?;
    number("price", price, price > 0.0)?;
    if impact_bid > impact_ask {
        return Err(FundingError::CrossedImpact {
            impact_bid,
            impact_ask,
        });
    }
    Ok(((impact_bid - price).max(0.0) - (price - impact_ask).max(0.0)) / price)
}

/// Accrues the funding of `activity` from `start` to `end`, on the size held
/// after each fill and transfer, and pays what has accrued at each of
/// `settlements`.
///
/// `opening_accrued` is what the window before left unpaid, positive when owed
/// to the position. Marks and the activity's own `funding` are not used; put
/// the payments returned there to explain its P&L.
///
/// # Errors
///
/// [`FundingError`] for an invalid input, a contract other than a perpetual, a
/// settlement outside the window, or a rate or index level that is missing or
/// too old while a size is held.
pub fn accrue_funding(
    activity: &PositionActivity,
    source: FundingSource<'_>,
    settlements: &[Timestamp],
    opening_accrued: f64,
    start: Timestamp,
    end: Timestamp,
) -> Result<FundingAccrual, FundingError> {
    let held = Held::read(activity, start, end)?;
    number("opening_accrued", opening_accrued, true)?;
    let book = SourceBook::read(source, held.inverse)?;
    accrue_held(&held, &book, settlements, opening_accrued, start, end)
}

/// Accrues on the sizes `held` from `start` to `end`.
pub(crate) fn accrue_held(
    held: &Held<'_>,
    book: &SourceBook,
    settlements: &[Timestamp],
    opening_accrued: f64,
    start: Timestamp,
    end: Timestamp,
) -> Result<FundingAccrual, FundingError> {
    let mut due = BTreeSet::new();
    for &time in settlements {
        inside(time, start, end)?;
        if !due.insert(time) {
            return Err(FundingError::DuplicateTime {
                input: "settlements",
                time,
            });
        }
    }

    // Every time something changes, in order, ending at the window's end.
    let mut times: Vec<Timestamp> = held.sizes.keys().chain(&due).copied().collect();
    times.extend(book.changes().filter(|time| (start..end).contains(time)));
    times.push(end);
    times.sort_unstable();
    times.dedup();

    let mut report = FundingAccrual {
        settlement: held.settlement.to_owned(),
        opening_accrued,
        segments: Vec::new(),
        payments: Vec::new(),
        closing_accrued: opening_accrued,
    };
    let mut from = start;
    for to in times {
        let quantity = held.at(from);
        if to > from && quantity != 0.0 {
            let (rate, index_change) = book.between(from, to)?;
            let amount = -quantity * held.multiplier * index_change + 0.0;
            report.closing_accrued += amount;
            report.segments.push(FundingSegment {
                start: from,
                end: to,
                quantity,
                rate,
                index_change,
                amount,
            });
        }
        if due.contains(&to) {
            report.payments.push(FundingPayment {
                time: to,
                amount: report.closing_accrued,
            });
            report.closing_accrued = 0.0;
        }
        from = to;
    }
    Ok(report)
}

/// Funding paid at the time of each of `rates`, for `period_hours`, on the size
/// held just before that time. A fill or transfer at the same time comes after
/// the payment. Nothing is paid where nothing is held.
///
/// # Errors
///
/// [`FundingError`] for an invalid input, a contract other than a perpetual, or
/// a rate outside the window.
pub fn periodic_funding(
    activity: &PositionActivity,
    rates: &[FundingRate],
    period_hours: f64,
    start: Timestamp,
    end: Timestamp,
) -> Result<Vec<FundingPayment>, FundingError> {
    let held = Held::read(activity, start, end)?;
    number("period_hours", period_hours, period_hours > 0.0)?;
    let mut payments = Vec::new();
    for (&time, rate) in &rates_by_time(rates)? {
        inside(time, start, end)?;
        let quantity = held.before(time);
        if quantity != 0.0 {
            let base = if held.inverse {
                1.0 / rate.price
            } else {
                rate.price
            };
            let per_unit = rate.hourly_rate * base * period_hours;
            payments.push(FundingPayment {
                time,
                amount: -quantity * held.multiplier * per_unit + 0.0,
            });
        }
    }
    Ok(payments)
}

fn inside(time: Timestamp, start: Timestamp, end: Timestamp) -> Result<(), FundingError> {
    if (start..end).contains(&time) {
        Ok(())
    } else {
        Err(FundingError::OutsideWindow { time })
    }
}

/// The size of a perpetual through a window.
pub(crate) struct Held<'a> {
    settlement: &'a str,
    multiplier: f64,
    /// Whether funding is charged on the reciprocal of the price.
    inverse: bool,
    opening: f64,
    /// The size after every event at each time one happens.
    sizes: BTreeMap<Timestamp, f64>,
}

impl<'a> Held<'a> {
    /// One size held throughout.
    pub(crate) fn steady(settlement: &'a str, multiplier: f64, quantity: f64) -> Self {
        Self {
            settlement,
            multiplier,
            inverse: false,
            opening: quantity,
            sizes: BTreeMap::new(),
        }
    }

    fn read(
        activity: &'a PositionActivity,
        start: Timestamp,
        end: Timestamp,
    ) -> Result<Self, FundingError> {
        if start >= end {
            return Err(FundingError::Activity(IntradayPnlError::EmptyWindow {
                start,
                end,
            }));
        }
        let refused = |contract| {
            Err(FundingError::Activity(IntradayPnlError::NotForContract {
                label: activity.label.clone(),
                input: "funding",
                contract,
            }))
        };
        let contract = match &activity.contract {
            PositionContract::Perpetual(contract) => contract,
            PositionContract::Spot(_) => return refused("spot"),
            PositionContract::Option(_) => return refused("option"),
        };
        activity.check(start, end).map_err(FundingError::Activity)?;

        let mut changes: BTreeMap<Timestamp, f64> = BTreeMap::new();
        let fills = activity.fills.iter().map(|f| (f.time, f.quantity));
        let transfers = activity.transfers.iter().map(|t| (t.time, t.quantity));
        for (time, quantity) in fills.chain(transfers) {
            *changes.entry(time).or_default() += quantity;
        }
        // A size that is round-off of its own changes is flat.
        let dust = activity.dust();
        let mut size = activity.opening_quantity;
        let sizes = changes
            .into_iter()
            .map(|(time, change)| {
                size += change;
                if size.abs() <= dust {
                    size = 0.0;
                }
                (time, size)
            })
            .collect();
        Ok(Self {
            settlement: contract.settlement(),
            multiplier: contract.funding_multiplier(),
            inverse: contract.is_inverse(),
            opening: activity.opening_quantity,
            sizes,
        })
    }

    /// The size after every event at `time`.
    fn at(&self, time: Timestamp) -> f64 {
        let last = self.sizes.range(..=time).next_back();
        last.map_or(self.opening, |(_, &size)| size)
    }

    /// The size before any event at `time`.
    fn before(&self, time: Timestamp) -> f64 {
        let last = self.sizes.range(..time).next_back();
        last.map_or(self.opening, |(_, &size)| size)
    }
}

/// A source checked and put in time order.
pub(crate) enum SourceBook {
    Rates {
        rates: BTreeMap<Timestamp, FundingRate>,
        max_age: SignedDuration,
        /// Whether a rate is charged on the reciprocal of its price.
        inverse: bool,
    },
    Index(BTreeMap<Timestamp, f64>),
}

fn rates_by_time(rates: &[FundingRate]) -> Result<BTreeMap<Timestamp, FundingRate>, FundingError> {
    let mut ordered = BTreeMap::new();
    for rate in rates {
        number("a funding rate", rate.hourly_rate, true)?;
        number("a funding rate's price", rate.price, rate.price > 0.0)?;
        if ordered.insert(rate.time, *rate).is_some() {
            return Err(FundingError::DuplicateTime {
                input: "funding rates",
                time: rate.time,
            });
        }
    }
    Ok(ordered)
}

impl SourceBook {
    pub(crate) fn read(source: FundingSource<'_>, inverse: bool) -> Result<Self, FundingError> {
        match source {
            FundingSource::Rates { max_age, .. } if max_age.is_negative() => {
                Err(FundingError::NegativeRateAge { max_age })
            }
            FundingSource::Rates { rates, max_age } => Ok(Self::Rates {
                rates: rates_by_time(rates)?,
                max_age,
                inverse,
            }),
            FundingSource::Index(levels) => {
                let mut ordered = BTreeMap::new();
                for level in levels {
                    number("a funding index level", level.value, true)?;
                    if ordered.insert(level.time, level.value).is_some() {
                        return Err(FundingError::DuplicateTime {
                            input: "funding index levels",
                            time: level.time,
                        });
                    }
                }
                Ok(Self::Index(ordered))
            }
        }
    }

    /// The times an accrual must be split at. An index carries every change
    /// between two levels already.
    fn changes(&self) -> impl Iterator<Item = Timestamp> {
        let rates = match self {
            Self::Rates { rates, .. } => Some(rates.keys().copied()),
            Self::Index(_) => None,
        };
        rates.into_iter().flatten()
    }

    /// The funding per unit from `from` to `to`, through every change of rate.
    pub(crate) fn over(&self, from: Timestamp, to: Timestamp) -> Result<f64, FundingError> {
        let mut total = 0.0;
        let mut since = from;
        if let Self::Rates { rates, .. } = self {
            for &change in rates.range(from..to).map(|(time, _)| time) {
                if change > since {
                    total += self.between(since, change)?.1;
                    since = change;
                }
            }
        }
        Ok(total + self.between(since, to)?.1)
    }

    /// The rate in force and the funding per unit from `from` to `to`, between
    /// which no rate changes.
    fn between(
        &self,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<(Option<FundingRate>, f64), FundingError> {
        match self {
            Self::Rates {
                rates,
                max_age,
                inverse,
            } => {
                let Some((_, &rate)) = rates.range(..=from).next_back() else {
                    return Err(FundingError::NoRate { at: from });
                };
                if to.duration_since(rate.time) > *max_age {
                    return Err(FundingError::StaleRate {
                        observed: rate.time,
                        at: to,
                    });
                }
                let hours = to.duration_since(from).as_secs_f64() / HOUR_SECONDS;
                let base = if *inverse {
                    1.0 / rate.price
                } else {
                    rate.price
                };
                Ok((Some(rate), rate.hourly_rate * base * hours))
            }
            Self::Index(levels) => {
                let level = |at| levels.get(&at).ok_or(FundingError::NoIndex { at });
                Ok((None, level(to)? - level(from)?))
            }
        }
    }
}

impl FundingAccrual {
    /// The payments summed.
    #[must_use]
    pub fn paid(&self) -> f64 {
        self.payments.iter().map(|p| p.amount).sum::<f64>() + 0.0
    }

    /// One row per segment. Where an index was given, `hourly_rate` and `price`
    /// are `nan`.
    #[must_use]
    pub fn records(&self) -> Records {
        let column = |read: fn(&FundingSegment) -> f64| {
            Column::Number(self.segments.iter().map(read).collect())
        };
        let time = |read: fn(&FundingSegment) -> Timestamp| {
            Column::Text(self.segments.iter().map(|s| read(s).to_string()).collect())
        };
        Records::new(vec![
            ("start", time(|s| s.start)),
            ("end", time(|s| s.end)),
            ("quantity", column(|s| s.quantity)),
            (
                "hourly_rate",
                column(|s| s.rate.map_or(f64::NAN, |r| r.hourly_rate)),
            ),
            ("price", column(|s| s.rate.map_or(f64::NAN, |r| r.price))),
            ("index_change", column(|s| s.index_change)),
            ("amount", column(|s| s.amount)),
        ])
    }
}
