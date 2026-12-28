//! One error for a whole program.
//!
//! Every function in the crate returns the error of its own domain, which a
//! caller that handles the failure matches on. A caller that only reports it
//! — a `main`, a test, a script — wants one type its `?` works across, and
//! [`Error`] is that type: every error the crate defines converts into it.
//!
//! ```
//! use helixrs::statics::calendars::WeekendsOnly;
//! use helixrs::{Currency, Curve, DayCountFraction, Frequency, MarketContext, Schedule};
//! use helixrs::{calibrate_hull_white_joint, CalibrationError, Error};
//!
//! /// A schedule, a curve, a market reading and a calibration, under one `?`.
//! fn run() -> helixrs::Result<f64> {
//!     let today = helixrs::dates::from_ymd(2026, 1, 5).expect("a real date");
//!     let end = helixrs::dates::from_ymd(2031, 1, 5).expect("a real date");
//!     let schedule = Schedule::builder(today, end, Frequency::Annual, &WeekendsOnly).build()?; // ScheduleError
//!     assert_eq!(schedule.dates.len(), 6);
//!     let curve = Curve::flat(today, 0.04, DayCountFraction::Act365Fixed)?; // CurveError
//!     let market = MarketContext::new(today).with_discount(Currency::USD, curve);
//!     market.discount(&Currency::USD.into())?; // PricingError
//!     "ACT/365.FIXED".parse::<DayCountFraction>()?; // VocabularyParseError
//!     let fit = calibrate_hull_white_joint(&market, Currency::USD, Currency::USD, &[])?;
//!     Ok(fit.mean_reversion)
//! }
//!
//! // The strip was empty, and the cause is still there to match on.
//! assert!(matches!(run(), Err(Error::Calibration(CalibrationError::EmptyStrip))));
//! ```

use std::fmt;

/// The boxed form of an error grouped under a domain variant.
type Cause = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Any error this crate reports, by domain.
///
/// The domains a caller most often tells apart carry their error as it is, so
/// `Error::Pricing(PricingError::MissingCurve { .. })` matches. The others
/// carry it boxed, under the domain it belongs to; [`source`] gives it back,
/// and `downcast_ref` names its type.
///
/// [`source`]: std::error::Error::source
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// A valuation refused: a missing input, an unsupported entry point.
    Pricing(crate::market::context::PricingError),
    /// A sensitivity could not be taken.
    Risk(crate::market::risk::RiskError),
    /// A calibration did not solve, or was given what it cannot solve.
    Calibration(crate::calibration::CalibrationError),
    /// A curve could not be built or read.
    Curve(crate::curves::discount::CurveError),
    /// A schedule could not be generated.
    Schedule(crate::statics::schedules::ScheduleError),
    /// A spelling outside a vocabulary.
    Vocabulary(crate::core::vocabulary::VocabularyParseError),
    /// Market data was absent or malformed.
    MarketData(crate::marketdata::MarketDataError),
    /// An FpML document could not be read.
    Fpml(crate::fpml::FpmlError),
    /// Saved state could not be written or read back.
    #[cfg(feature = "serde")]
    Persist(crate::persist::PersistError),
    /// A product, a leg or a cash flow could not be constructed from its terms.
    Product(Cause),
    /// Reference data refused: a calendar, a template, an identifier, a
    /// convention.
    Reference(Cause),
    /// A market object refused: a surface, a source, a snapshot, a bond
    /// reading.
    Market(Cause),
    /// A model or a fit refused.
    Model(Cause),
    /// A book-level verb refused: a P&L, a scenario, a sizing.
    Book(Cause),
}

/// `Result` with the crate's [`Error`]: what a program's `main` returns.
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    /// The cause's own message; the domain is the variant.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Pricing(e) => e.fmt(f),
            Error::Risk(e) => e.fmt(f),
            Error::Calibration(e) => e.fmt(f),
            Error::Curve(e) => e.fmt(f),
            Error::Schedule(e) => e.fmt(f),
            Error::Vocabulary(e) => e.fmt(f),
            Error::MarketData(e) => e.fmt(f),
            Error::Fpml(e) => e.fmt(f),
            #[cfg(feature = "serde")]
            Error::Persist(e) => e.fmt(f),
            Error::Product(e)
            | Error::Reference(e)
            | Error::Market(e)
            | Error::Model(e)
            | Error::Book(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    /// The domain error this one carries.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(match self {
            Error::Pricing(e) => e,
            Error::Risk(e) => e,
            Error::Calibration(e) => e,
            Error::Curve(e) => e,
            Error::Schedule(e) => e,
            Error::Vocabulary(e) => e,
            Error::MarketData(e) => e,
            Error::Fpml(e) => e,
            #[cfg(feature = "serde")]
            Error::Persist(e) => e,
            Error::Product(e)
            | Error::Reference(e)
            | Error::Market(e)
            | Error::Model(e)
            | Error::Book(e) => e.as_ref(),
        })
    }
}

/// `From` for the errors carried as they are.
macro_rules! carried {
    ($( $(#[$gate:meta])? $variant:ident($ty:ty), )+) => {
        $(
            $(#[$gate])?
            impl From<$ty> for Error {
                fn from(error: $ty) -> Self {
                    Error::$variant(error)
                }
            }
        )+
    };
}

/// An error enum whose every variant is one cause with one fixed message.
macro_rules! refusals {
    ($(#[$meta:meta])* $vis:vis enum $name:ident { $( $variant:ident => $message:literal, )+ }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[non_exhaustive]
        $vis enum $name {
            $( #[doc = concat!("`", $message, "`")] $variant, )+
        }

        impl $name {
            /// Every cause, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// The cause, as the refusal prints it.
            #[must_use]
            pub const fn message(self) -> &'static str {
                match self {
                    $(Self::$variant => $message,)+
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.message())
            }
        }

        impl std::error::Error for $name {}
    };
}
pub(crate) use refusals;

/// A conversion that cannot fail has no error to carry: `?` on one compiles.
impl From<std::convert::Infallible> for Error {
    fn from(never: std::convert::Infallible) -> Self {
        match never {}
    }
}

/// `From` for the errors carried boxed under a domain.
macro_rules! grouped {
    ($variant:ident; $( $(#[$gate:meta])? $ty:ty, )+) => {
        $(
            $(#[$gate])?
            impl From<$ty> for Error {
                fn from(error: $ty) -> Self {
                    Error::$variant(Box::new(error))
                }
            }
        )+
    };
}

mod conversions;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `impl Error for T` under `src/` names a `T` that `conversions.rs` converts.
    /// An error type added without its conversion is named here.
    #[test]
    fn every_error_the_crate_defines_converts() {
        fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).expect("src is readable") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    walk(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && path.file_name().is_some_and(|n| n != "error.rs")
                {
                    let text = std::fs::read_to_string(&path).expect("a source file");
                    for line in text.lines() {
                        let Some(rest) = line.strip_prefix("impl ") else {
                            continue;
                        };
                        if let Some((_, name)) = rest.split_once("Error for ") {
                            let name = name.split([' ', '{']).next().unwrap_or_default();
                            found.push(name.to_owned());
                        }
                    }
                }
            }
        }
        let mut defined = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut defined,
        );
        assert!(
            defined.len() > 100,
            "the scan read the sources: {}",
            defined.len()
        );
        let this = include_str!("error/conversions.rs");
        let conversions = this
            .split_once("\ncarried! {")
            .expect("the conversion lists")
            .1;
        let missing: Vec<&String> = defined
            .iter()
            .filter(|name| {
                !conversions.contains(&format!("::{name},"))
                    && !conversions.contains(&format!("::{name}),"))
            })
            .collect();
        assert!(
            missing.is_empty(),
            "no conversion into Error for {missing:?}"
        );
    }

    #[test]
    fn the_cause_is_the_source_and_the_message() {
        let parse = "nonsense".parse::<crate::Frequency>().unwrap_err();
        let message = parse.to_string();
        let error = Error::from(parse);
        assert!(matches!(error, Error::Vocabulary(_)));
        assert_eq!(error.to_string(), message);
        let source = std::error::Error::source(&error).expect("the cause");
        assert!(source.is::<crate::core::vocabulary::VocabularyParseError>());

        // A grouped error is boxed under its domain and still recoverable.
        let refused = crate::Frequency::try_from(crate::Period::new(5, crate::PeriodUnit::Month))
            .unwrap_err();
        let error = Error::from(refused);
        assert!(matches!(error, Error::Reference(_)));
        let source = std::error::Error::source(&error).expect("the cause");
        assert_eq!(source.downcast_ref::<crate::NoFrequency>(), Some(&refused));
    }

    /// A book P&L that failed on a risk number that failed on a missing
    /// input: each layer's source is the layer beneath, down to the cause.
    #[test]
    fn a_book_pnl_error_chains_down_to_its_cause() {
        use crate::market::context::PricingError;
        use crate::market::risk::RiskError;
        use crate::trading::BookPnlError;

        let cause = PricingError::MissingReferenceData {
            kind: "curve recipe",
            key: "USD".to_owned(),
            remedy: "carry one with with_recipes",
        };
        let message = cause.to_string();
        let error = Error::from(BookPnlError::Risk(RiskError::Pricing(cause)));
        assert!(matches!(error, Error::Book(_)));

        let mut chain = Vec::new();
        let mut next: Option<&(dyn std::error::Error + 'static)> = Some(&error);
        while let Some(layer) = next {
            chain.push(layer);
            next = layer.source();
        }
        assert_eq!(
            chain.len(),
            4,
            "Error, BookPnlError, RiskError, PricingError"
        );
        assert!(chain[1].is::<BookPnlError>());
        assert!(chain[2].is::<RiskError>());
        assert!(chain[3].is::<PricingError>());
        assert_eq!(chain[3].to_string(), message);
    }
}
