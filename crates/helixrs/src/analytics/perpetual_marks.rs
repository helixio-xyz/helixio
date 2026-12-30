//! Impact prices from an order book, and perpetual marks rebuilt from
//! observations.
//!
//! Every book and price series is the caller's. Nothing here reads a venue, and
//! the reference marks used to compare against can be synthetic.
//!
//! # Impact prices
//!
//! [`impact_prices`] averages the fills of a set notional: the impact bid sells
//! that notional into the bids, the impact ask buys it from the asks. A side
//! that cannot fill the whole notional is refused with the amount it holds, so
//! a partial fill is never averaged.
//!
//! # Marks
//!
//! A mark is the spot price plus the time-weighted average of the perpetual's
//! premium, perp less spot, over a window, held within a band around spot.
//! Each observation holds from its time until the next one, and the last holds
//! until the time the mark is read. The window starts at `at - window` and
//! excludes `at`, as the other windows of this crate do. Without `max_gap` an
//! observation holds across a gap, and a window is refused only when no
//! observation is in force at its start. With `max_gap` set, an observation that
//! stood longer than that before the next one, or before the mark time, is
//! refused too.
//!
//! The profile names the perp price its observations hold. The library does not
//! choose one, because the venue's documentation decides it.

use std::fmt;

use jiff::{SignedDuration, Timestamp};

/// The side of a book a fill is taken from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BookSide {
    /// The bids, sold into.
    Bid,
    /// The asks, bought from.
    Ask,
}

impl fmt::Display for BookSide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bid => write!(f, "bid"),
            Self::Ask => write!(f, "ask"),
        }
    }
}

/// A price level of an order book.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BookLevel {
    /// The price per unit of the underlying, in the quote asset.
    pub price: f64,
    /// The size available at the price, in contracts of the underlying.
    pub quantity: f64,
}

/// An order book at one time, in any order within each side.
#[derive(Clone, Debug, PartialEq)]
pub struct OrderBook {
    /// When the book was observed.
    pub time: Timestamp,
    /// The bids.
    pub bids: Vec<BookLevel>,
    /// The asks.
    pub asks: Vec<BookLevel>,
}

/// The notional an impact price is averaged over, with its unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ImpactNotional {
    /// An amount of the quote asset to sell into the bids or buy from the asks.
    ///
    /// Each contract is `multiplier` units of the underlying, as a linear
    /// perpetual's is, so a level is worth `price × quantity × multiplier` of the
    /// quote asset. The average price is per unit of the underlying.
    Quote {
        /// The amount of the quote asset.
        amount: f64,
        /// Units of the underlying per contract.
        multiplier: f64,
    },
    /// A size in contracts of the underlying. The average price is per unit of
    /// the underlying, so no multiplier is needed.
    //
    // Limitation: inverse and quanto contracts, whose quote value does not follow
    // price × quantity × multiplier, are not covered by either variant.
    Contracts(f64),
}

impl ImpactNotional {
    fn amount(self) -> f64 {
        match self {
            Self::Quote { amount, .. } | Self::Contracts(amount) => amount,
        }
    }

    fn unit(self) -> &'static str {
        match self {
            Self::Quote { .. } => "quote",
            Self::Contracts(_) => "contracts",
        }
    }
}

/// The impact prices of one book over one notional.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImpactPrices {
    /// When the book was observed.
    pub time: Timestamp,
    /// The notional averaged over.
    pub notional: ImpactNotional,
    /// The average price to sell the notional into the bids.
    pub impact_bid: f64,
    /// The average price to buy the notional from the asks.
    pub impact_ask: f64,
}

/// A mark profile: how a perpetual's mark is rebuilt from its observations.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkProfile {
    /// The perp price the observations hold, as the caller names it. Reported
    /// back with each mark, and never interpreted.
    pub perp_price: String,
    /// The length of the window the premium is averaged over.
    pub window: SignedDuration,
    /// The lowest mark, as a fraction of spot.
    pub lower_ratio: f64,
    /// The highest mark, as a fraction of spot.
    pub upper_ratio: f64,
    /// The longest an observation may stand before the next one, or before the
    /// mark time for the last. `None` takes the observations as they are, which
    /// suits a series that records changes only.
    pub max_gap: Option<SignedDuration>,
}

/// A perp and spot price observed together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkObservation {
    /// When they were observed.
    pub time: Timestamp,
    /// The perpetual's price, of the kind the profile names.
    pub perp: f64,
    /// The underlying's spot price.
    pub spot: f64,
}

impl MarkObservation {
    fn premium(&self) -> f64 {
        self.perp - self.spot
    }
}

/// The band edge a mark was held at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClampBound {
    /// The lower band edge.
    Lower,
    /// The upper band edge.
    Upper,
}

/// A mark rebuilt at one time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReconstructedMark {
    /// The time the mark is for.
    pub time: Timestamp,
    /// The spot price in force at that time.
    pub spot: f64,
    /// The time-weighted average of perp less spot over the window.
    pub premium: f64,
    /// Spot plus the premium, before the band is applied.
    pub unclamped: f64,
    /// The mark, within the band.
    pub mark: f64,
    /// The band edge the mark was held at, where it was clamped.
    pub clamp: Option<ClampBound>,
}

/// A reference mark and the outcome of rebuilding one at its time.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkComparison {
    /// The reference's time.
    pub time: Timestamp,
    /// The reference mark.
    pub reference: f64,
    /// The rebuilt mark, where one could be built.
    pub mark: Option<ReconstructedMark>,
    /// Why no mark could be built, where none could.
    pub reason: Option<MarkError>,
}

impl MarkComparison {
    /// The rebuilt mark less the reference, where a mark was built.
    #[must_use]
    pub fn difference(&self) -> Option<f64> {
        self.mark.map(|mark| mark.mark - self.reference)
    }
}

/// Impact prices or marks that could not be built.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MarkError {
    /// A number that is not finite, or not positive where it must be.
    InvalidNumber {
        /// The input refused.
        input: &'static str,
        /// The value given.
        value: f64,
    },
    /// The profile cannot be used, for the reason given.
    InvalidProfile {
        /// What is wrong with it.
        reason: &'static str,
    },
    /// The best bid is at or above the best ask.
    CrossedBook {
        /// The highest bid.
        best_bid: f64,
        /// The lowest ask.
        best_ask: f64,
    },
    /// A side of the book holds less than the notional asked for.
    InsufficientDepth {
        /// The side refused.
        side: BookSide,
        /// The notional asked for, with its unit.
        notional: ImpactNotional,
        /// What the side holds, in the notional's unit.
        available: f64,
    },
    /// Two observations carry one time.
    DuplicateTime {
        /// The time repeated.
        time: Timestamp,
    },
    /// No observation is in force at the time asked for.
    NoObservation {
        /// The time asked for.
        at: Timestamp,
    },
    /// No observation is in force at the start of the window.
    InsufficientHistory {
        /// The start of the window.
        window_start: Timestamp,
        /// The earliest observation given, if there is one.
        earliest: Option<Timestamp>,
    },
    /// An observation the mark uses stood longer than `max_gap` before the next
    /// one, or before the mark time for the last.
    Gap {
        /// When the observation was made.
        from: Timestamp,
        /// When it stopped being the price: the next observation, or the mark time.
        to: Timestamp,
        /// The longest gap the profile allows.
        max_gap: SignedDuration,
    },
}

impl fmt::Display for MarkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidNumber { input, value } => write!(f, "{input} is not valid, got {value}"),
            Self::InvalidProfile { reason } => write!(f, "the mark profile is invalid: {reason}"),
            Self::CrossedBook { best_bid, best_ask } => write!(
                f,
                "the book is crossed: the best bid {best_bid} is not below the best ask {best_ask}"
            ),
            Self::InsufficientDepth {
                side,
                notional,
                available,
            } => write!(
                f,
                "the {side} side holds {available} {unit}, short of the {asked} {unit} asked",
                unit = notional.unit(),
                asked = notional.amount(),
            ),
            Self::DuplicateTime { time } => {
                write!(f, "two observations carry the time {time}")
            }
            Self::NoObservation { at } => {
                write!(f, "no observation is in force at {at}")
            }
            Self::Gap { from, to, max_gap } => write!(
                f,
                "no observation between {from} and {to}, a gap longer than {max_gap:#} allowed"
            ),
            Self::InsufficientHistory {
                window_start,
                earliest,
            } => match earliest {
                Some(earliest) => write!(
                    f,
                    "no observation is in force at the window's start {window_start}; the earliest is {earliest}"
                ),
                None => write!(
                    f,
                    "no observation is in force at the window's start {window_start}"
                ),
            },
        }
    }
}

impl std::error::Error for MarkError {}

fn positive(input: &'static str, value: f64) -> Result<(), MarkError> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(MarkError::InvalidNumber { input, value })
    }
}

/// Averages the fill of `notional` on `levels`, best price first. The levels
/// must already be sorted that way.
fn average_fill(
    levels: &[BookLevel],
    notional: ImpactNotional,
    side: BookSide,
) -> Result<f64, MarkError> {
    let wanted = notional.amount();
    // Summed from +0.0: an empty side must read 0, not -0.
    let available = levels.iter().fold(0.0, |sum, level| {
        sum + match notional {
            ImpactNotional::Quote { multiplier, .. } => level.price * level.quantity * multiplier,
            ImpactNotional::Contracts(_) => level.quantity,
        }
    });
    if available < wanted {
        return Err(MarkError::InsufficientDepth {
            side,
            notional,
            available,
        });
    }
    let mut remaining = wanted;
    let mut quote = 0.0;
    let mut contracts = 0.0;
    for level in levels {
        if remaining <= 0.0 {
            break;
        }
        let (take_quote, take_contracts) = match notional {
            ImpactNotional::Quote { multiplier, .. } => {
                let take = (level.price * level.quantity * multiplier).min(remaining);
                (take, take / (level.price * multiplier))
            }
            ImpactNotional::Contracts(_) => {
                let take = level.quantity.min(remaining);
                (take * level.price, take)
            }
        };
        quote += take_quote;
        contracts += take_contracts;
        remaining -= match notional {
            ImpactNotional::Quote { .. } => take_quote,
            ImpactNotional::Contracts(_) => take_contracts,
        };
    }
    Ok(match notional {
        ImpactNotional::Quote { multiplier, amount } => amount / (contracts * multiplier),
        ImpactNotional::Contracts(_) => quote / wanted,
    })
}

/// The impact bid and ask of `book` over `notional`.
///
/// # Errors
///
/// [`MarkError`] for a price, quantity or notional that is not positive and
/// finite, a crossed book, or a side that cannot fill the notional.
pub fn impact_prices(
    book: &OrderBook,
    notional: ImpactNotional,
) -> Result<ImpactPrices, MarkError> {
    positive("notional", notional.amount())?;
    if let ImpactNotional::Quote { multiplier, .. } = notional {
        positive("multiplier", multiplier)?;
    }
    for level in book.bids.iter().chain(&book.asks) {
        positive("price", level.price)?;
        positive("quantity", level.quantity)?;
    }
    let mut bids = book.bids.clone();
    bids.sort_by(|a, b| b.price.total_cmp(&a.price));
    let mut asks = book.asks.clone();
    asks.sort_by(|a, b| a.price.total_cmp(&b.price));
    if let (Some(best_bid), Some(best_ask)) = (bids.first(), asks.first())
        && best_bid.price >= best_ask.price
    {
        return Err(MarkError::CrossedBook {
            best_bid: best_bid.price,
            best_ask: best_ask.price,
        });
    }
    Ok(ImpactPrices {
        time: book.time,
        notional,
        impact_bid: average_fill(&bids, notional, BookSide::Bid)?,
        impact_ask: average_fill(&asks, notional, BookSide::Ask)?,
    })
}

impl MarkProfile {
    fn validate(&self) -> Result<(), MarkError> {
        if self.perp_price.trim().is_empty() {
            return Err(MarkError::InvalidProfile {
                reason: "perp_price is empty",
            });
        }
        if !self.window.is_positive() {
            return Err(MarkError::InvalidProfile {
                reason: "window is not positive",
            });
        }
        if self.max_gap.is_some_and(|gap| !gap.is_positive()) {
            return Err(MarkError::InvalidProfile {
                reason: "max_gap is not positive",
            });
        }
        positive("lower_ratio", self.lower_ratio)?;
        positive("upper_ratio", self.upper_ratio)?;
        if self.lower_ratio > 1.0 || self.upper_ratio < 1.0 {
            return Err(MarkError::InvalidProfile {
                reason: "the band must contain spot: lower_ratio at most 1, upper_ratio at least 1",
            });
        }
        Ok(())
    }
}

/// Sorts the observations by time, after checking each one.
fn ordered(observations: &[MarkObservation]) -> Result<Vec<MarkObservation>, MarkError> {
    for observation in observations {
        positive("perp", observation.perp)?;
        positive("spot", observation.spot)?;
    }
    let mut series = observations.to_vec();
    series.sort_by_key(|observation| observation.time);
    if let Some(pair) = series.windows(2).find(|pair| pair[0].time == pair[1].time) {
        return Err(MarkError::DuplicateTime { time: pair[0].time });
    }
    Ok(series)
}

/// Rebuilds the mark at `at` from `series`, which must be ordered and checked.
fn rebuild(
    series: &[MarkObservation],
    at: Timestamp,
    profile: &MarkProfile,
) -> Result<ReconstructedMark, MarkError> {
    let start = at
        .checked_sub(profile.window)
        .map_err(|_| MarkError::InvalidProfile {
            reason: "the window reaches past the range of timestamps",
        })?;
    let current_index = series
        .iter()
        .rposition(|observation| observation.time <= at)
        .ok_or(MarkError::NoObservation { at })?;
    let opening_index = series
        .iter()
        .rposition(|observation| observation.time <= start)
        .ok_or(MarkError::InsufficientHistory {
            window_start: start,
            earliest: series.first().map(|observation| observation.time),
        })?;
    let current = series[current_index];
    let opening = series[opening_index];
    if let Some(max_gap) = profile.max_gap {
        // Each observation the mark uses, from the one in force at the window's
        // start to the current one, must hold no longer than `max_gap`.
        for index in opening_index..=current_index {
            let from = series[index].time;
            let to = series.get(index + 1).map_or(at, |next| next.time.min(at));
            if to.duration_since(from) > max_gap {
                return Err(MarkError::Gap { from, to, max_gap });
            }
        }
    }
    let mut held = opening;
    let mut since = start;
    let mut weighted = 0.0;
    for observation in series
        .iter()
        .filter(|observation| observation.time > start && observation.time < at)
    {
        weighted += held.premium() * observation.time.duration_since(since).as_secs_f64();
        held = *observation;
        since = observation.time;
    }
    weighted += held.premium() * at.duration_since(since).as_secs_f64();
    let premium = weighted / profile.window.as_secs_f64();
    let spot = current.spot;
    let unclamped = spot + premium;
    let upper = spot * profile.upper_ratio;
    let lower = spot * profile.lower_ratio;
    let (mark, clamp) = if unclamped > upper {
        (upper, Some(ClampBound::Upper))
    } else if unclamped < lower {
        (lower, Some(ClampBound::Lower))
    } else {
        (unclamped, None)
    };
    Ok(ReconstructedMark {
        time: at,
        spot,
        premium,
        unclamped,
        mark,
        clamp,
    })
}

/// The mark at `at`, from the observations in force over its window.
///
/// # Errors
///
/// [`MarkError`] for an invalid profile or observation, duplicate observation
/// times, no observation in force at `at`, none in force at the window's
/// start, or an observation that stood longer than `max_gap` before the next
/// one or before `at`.
pub fn reconstruct_mark(
    observations: &[MarkObservation],
    at: Timestamp,
    profile: &MarkProfile,
) -> Result<ReconstructedMark, MarkError> {
    profile.validate()?;
    rebuild(&ordered(observations)?, at, profile)
}

/// Compares the marks rebuilt at each reference time with the reference mark
/// there. Every reference time gets a row: where no mark can be rebuilt, the
/// row carries the reason instead.
///
/// # Errors
///
/// [`MarkError`] for an invalid profile, observation or reference mark, or
/// duplicate observation times.
pub fn reconcile_marks(
    observations: &[MarkObservation],
    profile: &MarkProfile,
    reference: &[(Timestamp, f64)],
) -> Result<Vec<MarkComparison>, MarkError> {
    profile.validate()?;
    let series = ordered(observations)?;
    for (_, mark) in reference {
        positive("reference", *mark)?;
    }
    Ok(reference
        .iter()
        .map(|&(time, mark)| match rebuild(&series, time, profile) {
            Ok(rebuilt) => MarkComparison {
                time,
                reference: mark,
                mark: Some(rebuilt),
                reason: None,
            },
            Err(reason) => MarkComparison {
                time,
                reference: mark,
                mark: None,
                reason: Some(reason),
            },
        })
        .collect())
}
