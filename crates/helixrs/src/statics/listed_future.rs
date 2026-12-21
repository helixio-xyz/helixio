//! The listed futures contract identity — what a quoted futures price and a
//! futures option vol surface are keyed by (pure reference data).
//!
//! A listed future is one exchange's contract for one delivery month: the
//! CBOT 10-year note for December 2026, the Eurex Bund for March 2027. The
//! exchange's own **root** names the contract (`ZN`, `FGBL`, `R`) and the
//! **delivery month** picks the listing, so two venues' contracts on the same
//! bond market, or two months of one contract, never share a key.
//!
//! # One spelling
//!
//! `EXCHANGE-ROOT-YYYY-MM` — `CBOT-ZN-2026-12`, `EUREX-FGBL-2027-03`,
//! `ICE-R-2026-12`. [`FromStr`](std::str::FromStr) is the inverse of
//! [`Display`](fmt::Display). The root is upper-case letters and digits only,
//! so the separator cannot occur inside it.

use std::fmt;

use crate::core::vocabulary::{VocabularyParseError, impl_vocabulary};

/// The exchange a listed future trades on. Closed, and open to a venue when a
/// contract needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FuturesExchange {
    /// The Chicago Board of Trade — the US Treasury futures complex.
    Cbot,
    /// The Chicago Mercantile Exchange.
    Cme,
    /// Eurex — the euro government bond futures.
    Eurex,
    /// ICE Futures Europe — the gilt futures.
    Ice,
}

impl_vocabulary! {
    FuturesExchange, "futures exchange";
    Cbot  => "CBOT";
    Cme   => "CME";
    Eurex => "EUREX";
    Ice   => "ICE";
}

/// How an option on a future settles its premium — the contract axis that
/// decides discounting and whether early exercise is worth anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PremiumStyle {
    /// Futures-style: no premium is paid up front and the option is marked to
    /// market daily, as the future is (Eurex, ICE). Valued undiscounted, and
    /// early exercise adds nothing.
    FuturesStyle,
    /// Paid in full when the option is bought (CBOT). Valued discounted to
    /// expiry, and an American option carries an early-exercise premium.
    Paid,
}

impl_vocabulary! {
    PremiumStyle, "premium style";
    FuturesStyle => "futures_style";
    Paid         => "paid";
}

/// When an option may be exercised: at expiry, on any day to it, or on a
/// schedule of dates. One vocabulary for every optional product; each
/// product refuses the styles it cannot price, naming those it can.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ExerciseStyle {
    /// At expiry only.
    European,
    /// On any business day up to expiry — every listed bond futures option.
    American,
    /// On a schedule of dates alone — a callable bond's call dates.
    Bermudan,
}

impl_vocabulary! {
    ExerciseStyle, "exercise style";
    European => "european";
    American => "american";
    Bermudan => "bermudan";
}

/// A product asked for an exercise style it cannot price.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsupportedExercise {
    /// The product asked.
    pub product: &'static str,
    /// The style it was asked for.
    pub style: ExerciseStyle,
    /// The styles it prices.
    pub supported: &'static [ExerciseStyle],
}

impl std::fmt::Display for UnsupportedExercise {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let supported: Vec<&str> = self.supported.iter().map(|s| s.code()).collect();
        write!(
            f,
            "{} has no {} exercise; supported styles: {}",
            self.product,
            self.style.code(),
            supported.join(", ")
        )
    }
}

impl std::error::Error for UnsupportedExercise {}

impl ExerciseStyle {
    /// This style, where `product` prices it.
    ///
    /// # Errors
    /// [`UnsupportedExercise`] naming the styles `product` does price.
    pub fn supported_by(
        self,
        product: &'static str,
        supported: &'static [ExerciseStyle],
    ) -> Result<Self, UnsupportedExercise> {
        if supported.contains(&self) {
            Ok(self)
        } else {
            Err(UnsupportedExercise {
                product,
                style: self,
                supported,
            })
        }
    }
}

/// A listed futures contract: an exchange's contract root and its delivery
/// month.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ListedFutureId {
    exchange: FuturesExchange,
    root: String,
    year: i32,
    month: u32,
}

impl ListedFutureId {
    /// The contract `root` on `exchange` delivering in `year`-`month`.
    ///
    /// # Errors
    /// [`ListedFutureIdError::Root`] for a root that is empty or holds anything
    /// but upper-case ASCII letters and digits, [`ListedFutureIdError::Year`]
    /// for a year outside 1000–9999, [`ListedFutureIdError::Month`] for a month
    /// outside 1–12.
    pub fn new(
        exchange: FuturesExchange,
        root: impl Into<String>,
        year: i32,
        month: u32,
    ) -> Result<Self, ListedFutureIdError> {
        let root = root.into();
        if root.is_empty()
            || !root
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        {
            return Err(ListedFutureIdError::Root(root));
        }
        if !(1000..=9999).contains(&year) {
            return Err(ListedFutureIdError::Year(year.to_string()));
        }
        if !(1..=12).contains(&month) {
            return Err(ListedFutureIdError::Month(month.to_string()));
        }
        Ok(Self {
            exchange,
            root,
            year,
            month,
        })
    }

    /// The exchange.
    #[must_use]
    pub fn exchange(&self) -> FuturesExchange {
        self.exchange
    }

    /// The exchange's contract root.
    #[must_use]
    pub fn root(&self) -> &str {
        &self.root
    }

    /// The delivery year.
    #[must_use]
    pub fn year(&self) -> i32 {
        self.year
    }

    /// The delivery month, 1 to 12.
    #[must_use]
    pub fn month(&self) -> u32 {
        self.month
    }
}

impl fmt::Display for ListedFutureId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}-{}-{:04}-{:02}",
            self.exchange.code(),
            self.root,
            self.year,
            self.month
        )
    }
}

/// The inverse of [`Display`](fmt::Display).
impl std::str::FromStr for ListedFutureId {
    type Err = ListedFutureIdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        let [exchange, root, year, month] = trimmed.split('-').collect::<Vec<_>>()[..] else {
            return Err(ListedFutureIdError::Shape(trimmed.to_owned()));
        };
        let exchange = exchange
            .parse::<FuturesExchange>()
            .map_err(ListedFutureIdError::Exchange)?;
        let year_value = year
            .parse::<i32>()
            .ok()
            .filter(|_| year.len() == 4)
            .ok_or_else(|| ListedFutureIdError::Year(year.to_owned()))?;
        let month_value = month
            .parse::<u32>()
            .ok()
            .filter(|_| month.len() == 2)
            .ok_or_else(|| ListedFutureIdError::Month(month.to_owned()))?;
        Self::new(exchange, root, year_value, month_value)
    }
}

/// A listed future identity that cannot be built or parsed, naming the field.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ListedFutureIdError {
    /// Not `EXCHANGE-ROOT-YYYY-MM`.
    Shape(String),
    /// The exchange is not one the vocabulary knows.
    Exchange(VocabularyParseError),
    /// The root is empty or holds anything but upper-case letters and digits.
    Root(String),
    /// The year is not four digits.
    Year(String),
    /// The month is not two digits from 01 to 12.
    Month(String),
}

impl fmt::Display for ListedFutureIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ListedFutureIdError::Shape(s) => write!(
                f,
                "{s} is not a listed future; accepted: EXCHANGE-ROOT-YYYY-MM, e.g. CBOT-ZN-2026-12"
            ),
            ListedFutureIdError::Exchange(e) => write!(f, "{e}"),
            ListedFutureIdError::Root(r) => write!(
                f,
                "{r:?} is not a futures root; a root is upper-case letters and digits, e.g. ZN or FGBL"
            ),
            ListedFutureIdError::Year(y) => {
                write!(f, "{y} is not a delivery year; the year is four digits")
            }
            ListedFutureIdError::Month(m) => {
                write!(f, "{m} is not a delivery month; the month is 01 to 12")
            }
        }
    }
}

impl std::error::Error for ListedFutureIdError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Exchange(error) => Some(error),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_round_trips_through_its_spelling() {
        let id = ListedFutureId::new(FuturesExchange::Cbot, "ZN", 2026, 12).unwrap();
        assert_eq!(id.to_string(), "CBOT-ZN-2026-12");
        assert_eq!("CBOT-ZN-2026-12".parse::<ListedFutureId>().unwrap(), id);
        let gilt: ListedFutureId = "ICE-R-2027-03".parse().unwrap();
        assert_eq!(gilt.exchange(), FuturesExchange::Ice);
        assert_eq!((gilt.root(), gilt.year(), gilt.month()), ("R", 2027, 3));
    }

    #[test]
    fn a_malformed_spelling_is_refused_by_field() {
        assert!(matches!(
            "CBOT-ZN-2026-13".parse::<ListedFutureId>(),
            Err(ListedFutureIdError::Month(_))
        ));
        assert!(matches!(
            "CBOT-ZN-26-12".parse::<ListedFutureId>(),
            Err(ListedFutureIdError::Year(_))
        ));
        assert!(matches!(
            "NYSE-ZN-2026-12".parse::<ListedFutureId>(),
            Err(ListedFutureIdError::Exchange(_))
        ));
        assert!(matches!(
            "CBOT-zn-2026-12".parse::<ListedFutureId>(),
            Err(ListedFutureIdError::Root(_))
        ));
        assert!(matches!(
            "CBOT-ZN-2026".parse::<ListedFutureId>(),
            Err(ListedFutureIdError::Shape(_))
        ));
        assert!(
            "CBOT-ZN-2026-13"
                .parse::<ListedFutureId>()
                .unwrap_err()
                .to_string()
                .contains("month")
        );
    }
}
