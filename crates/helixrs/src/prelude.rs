//! The names a typical program starts from: `use helixrs::prelude::*;`.
//!
//! It holds the names at least a fifth of the paired examples import, the
//! side and convention vocabularies, and the [`TradeSide`] trait whose
//! methods (`sign`, `reversed`) are only callable with it in scope.
//! Everything else stays at the crate root: `helixrs::FixedRateBond`.
//!
//! [`Result`] here is the crate's alias and shadows the standard one, so a
//! `main` returns `helixrs::Result<()>` and uses `?` on every call. Write
//! `std::result::Result<T, E>` where a different error type is meant.
//!
//! ```
//! use helixrs::prelude::*;
//!
//! fn main() -> Result<()> {
//!     let today = jiff::civil::date(2026, 9, 25);
//!     let code = "USD-SOFR-OIS";
//!     let sheet = QuoteSheet::from_rows([
//!         (code, "1Y", 0.040),
//!         (code, "2Y", 0.041),
//!         (code, "5Y", 0.043),
//!         (code, "10Y", 0.044),
//!     ])?;
//!     let market = MarketContext::new(today).with_recipe_quotes(Currency::USD, &sheet)?;
//!     let swap = template(code)?
//!         .swap(today)?
//!         .with_maturity("5Y".parse::<Termination>()?)?
//!         .with_side(Side::Receiver)
//!         .with_fixed_rate(0.045)
//!         .build()?;
//!     assert!(swap.npv(&market)? > 0.0);
//!     Ok(())
//! }
//! ```

pub use crate::{
    AnyInstrument, AnyTemplate, Book, BusinessDayConvention, CollateralSpec, Currency, Curve,
    DayCountFraction, Direction, Error, Frequency, MarketContext, Period, Position, ProtectionSide,
    QuoteSheet, Result, RollConvention, Schedule, Side, StubPeriodType, Termination,
    TotalReturnSide, Trade, TradeSide, YieldCurve, report_records, template,
};
