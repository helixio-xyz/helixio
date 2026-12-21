//! The illustrative market at the close of Monday 2 November 2026 —
//! the Rust twin of `examples/python/market/__init__.py`.
//!
//! The Python module is the source; the examples gate parses this file and
//! holds it to the same names and the same values. All quotes, overnight fixings
//! and price index levels are synthetic. A published fixing is one available
//! at the simulated close.
//!
//! Python hands its dictionaries to `MarketContext` as they stand; Rust needs
//! one conversion per shape, so the three below are the only code here.

use helixrs::{CurrencyPair, FixingKey, FixingStore, FxRates, QuoteSheet, Result};
use jiff::civil::{Date, date};

/// A quote sheet as `(template, locator, rate)` rows, in sheet order.
pub type Sheet = &'static [(&'static str, &'static str, f64)];
/// Overnight prints as `(index, date, rate)`.
pub type Prints = &'static [(&'static str, Date, f64)];
/// Index levels as `(month, level)`, the first of the month they measure.
pub type Levels = &'static [(Date, f64)];
/// Spot FX as `(base, quote, rate)`.
pub type Spots = &'static [(&'static str, &'static str, f64)];

/// The sheets, concatenated in order, as one `QuoteSheet` for `with_recipe_quotes`.
///
/// # Errors
/// A locator that is no tenor, contract code or date.
pub fn quote_sheet(sheets: &[Sheet]) -> Result<QuoteSheet> {
    Ok(QuoteSheet::from_rows(
        sheets.iter().flat_map(|rows| rows.iter().copied()),
    )?)
}

/// The prints, checked against the index registry as Python's `with_fixings`
/// checks them, so a mistyped index is refused in both.
///
/// # Errors
/// An index the registry does not know.
pub fn fixings(prints: &[Prints]) -> Result<FixingStore> {
    let observations: Vec<_> = prints
        .iter()
        .flat_map(|rows| rows.iter())
        .map(|(index, day, rate)| (FixingKey::Typed((*index).to_owned()), *day, *rate))
        .collect();
    Ok(FixingStore::from_observations_checked(&observations)?)
}

/// The spots as `FxRates`, for `with_fx_rates`.
///
/// # Errors
/// A currency code that is not ISO 4217.
pub fn fx_rates(spots: Spots) -> Result<FxRates> {
    let quotes = spots
        .iter()
        .map(|(base, quote, rate)| Ok((CurrencyPair::new(base.parse()?, quote.parse()?), *rate)))
        .collect::<Result<Vec<_>>>()?;
    Ok(FxRates::from_quotes(&quotes)?)
}

/// The close: Monday 2 November 2026, a business day in New York, the euro
/// area (TARGET) and London.
pub const MARKET_DATE: Date = date(2026, 11, 2);

/// The two parties a booked trade may name. Both are fictional.
pub const PARTIES: [&str; 2] = ["Helixio Demo Bank", "Example Counterparty Bank"];

// --- Simulated fixings --------------------------------------------------------
// An overnight rate is published the next business morning, so at the 2
// November close a desk holds the prints up to Friday 30 October, not 2
// November's own. Rates are decimals: 3.95% is 0.0395.

/// Illustrative SOFR fixings, rising by one basis point per observation.
pub const USD_SOFR_PRINTS: Prints = &[
    ("USD-SOFR", date(2026, 10, 19), 0.0386),
    ("USD-SOFR", date(2026, 10, 20), 0.0387),
    ("USD-SOFR", date(2026, 10, 21), 0.0388),
    ("USD-SOFR", date(2026, 10, 22), 0.0389),
    ("USD-SOFR", date(2026, 10, 23), 0.039),
    ("USD-SOFR", date(2026, 10, 26), 0.0391),
    ("USD-SOFR", date(2026, 10, 27), 0.0392),
    ("USD-SOFR", date(2026, 10, 28), 0.0393),
    ("USD-SOFR", date(2026, 10, 29), 0.0394),
    ("USD-SOFR", date(2026, 10, 30), 0.0395),
];

/// Illustrative €STR fixings, falling by one basis point per observation.
pub const EUR_ESTR_PRINTS: Prints = &[
    ("EUR-ESTR", date(2026, 10, 19), 0.0255),
    ("EUR-ESTR", date(2026, 10, 20), 0.0254),
    ("EUR-ESTR", date(2026, 10, 21), 0.0253),
    ("EUR-ESTR", date(2026, 10, 22), 0.0252),
    ("EUR-ESTR", date(2026, 10, 23), 0.0251),
    ("EUR-ESTR", date(2026, 10, 26), 0.025),
    ("EUR-ESTR", date(2026, 10, 27), 0.0249),
    ("EUR-ESTR", date(2026, 10, 28), 0.0248),
    ("EUR-ESTR", date(2026, 10, 29), 0.0247),
    ("EUR-ESTR", date(2026, 10, 30), 0.0246),
];

/// Illustrative SONIA fixings, alternating between two levels.
pub const GBP_SONIA_PRINTS: Prints = &[
    ("GBP-SONIA", date(2026, 10, 19), 0.037),
    ("GBP-SONIA", date(2026, 10, 20), 0.0371),
    ("GBP-SONIA", date(2026, 10, 21), 0.037),
    ("GBP-SONIA", date(2026, 10, 22), 0.0371),
    ("GBP-SONIA", date(2026, 10, 23), 0.037),
    ("GBP-SONIA", date(2026, 10, 26), 0.0371),
    ("GBP-SONIA", date(2026, 10, 27), 0.037),
    ("GBP-SONIA", date(2026, 10, 28), 0.0371),
    ("GBP-SONIA", date(2026, 10, 29), 0.037),
    ("GBP-SONIA", date(2026, 10, 30), 0.0371),
];

/// Illustrative US CPI-U levels. The series skips October 2025 to exercise a gap.
pub const US_CPI_U: Levels = &[
    (date(2025, 7, 1), 324.0),
    (date(2025, 8, 1), 324.75),
    (date(2025, 9, 1), 325.5),
    (date(2025, 11, 1), 327.0),
    (date(2025, 12, 1), 327.75),
    (date(2026, 1, 1), 328.5),
    (date(2026, 2, 1), 329.25),
    (date(2026, 3, 1), 330.0),
    (date(2026, 4, 1), 330.75),
    (date(2026, 5, 1), 331.5),
    (date(2026, 6, 1), 332.25),
    (date(2026, 7, 1), 333.0),
    (date(2026, 8, 1), 333.75),
    (date(2026, 9, 1), 334.5),
];

/// Illustrative euro-area HICP excluding tobacco, rising by 0.4 points a month.
pub const EUR_HICPXT: Levels = &[
    (date(2026, 1, 1), 100.0),
    (date(2026, 2, 1), 100.4),
    (date(2026, 3, 1), 100.8),
    (date(2026, 4, 1), 101.2),
    (date(2026, 5, 1), 101.6),
    (date(2026, 6, 1), 102.0),
    (date(2026, 7, 1), 102.4),
    (date(2026, 8, 1), 102.8),
    (date(2026, 9, 1), 103.2),
];

// --- Illustrative quotes -----------------------

/// USD SOFR OIS par rates by tenor: the swaps that both discount USD cash
/// collateralised in USD and project SOFR. Inverted to two years (the market
/// expects cuts), then rising.
pub const USD_SOFR_CLOSE: Sheet = &[
    ("USD-SOFR-OIS", "1M", 0.03948),
    ("USD-SOFR-OIS", "3M", 0.03921),
    ("USD-SOFR-OIS", "6M", 0.03874),
    ("USD-SOFR-OIS", "1Y", 0.03812),
    ("USD-SOFR-OIS", "2Y", 0.03745),
    ("USD-SOFR-OIS", "3Y", 0.03731),
    ("USD-SOFR-OIS", "5Y", 0.03768),
    ("USD-SOFR-OIS", "7Y", 0.03842),
    ("USD-SOFR-OIS", "10Y", 0.03951),
    ("USD-SOFR-OIS", "15Y", 0.04083),
    ("USD-SOFR-OIS", "20Y", 0.04137),
    ("USD-SOFR-OIS", "30Y", 0.04052),
];

/// The same USD close read off every segment the USD recipe builds from, short
/// end first: an overnight deposit at the last SOFR print, the 9 December policy
/// meeting, three quarterly SOFR futures (quoted as prices, 100 minus the rate),
/// then swaps. The segments meet without overlapping: the meeting's window runs
/// to the next decision on 28 January, and the first future, MAR27, starts after
/// it, so every quote is a pillar of the curve.
pub const USD_SOFR_LADDER: Sheet = &[
    ("USD-SOFR-DEPO", "1D", 0.0395),
    ("USD-SOFR-MeetingOIS", "2026-12-09", 0.03816),
    ("USD-SOFR-3M-FUT", "MAR27", 96.225),
    ("USD-SOFR-3M-FUT", "JUN27", 96.31),
    ("USD-SOFR-3M-FUT", "SEP27", 96.36),
    ("USD-SOFR-OIS", "2Y", 0.03745),
    ("USD-SOFR-OIS", "3Y", 0.03731),
    ("USD-SOFR-OIS", "5Y", 0.03768),
    ("USD-SOFR-OIS", "10Y", 0.03951),
    ("USD-SOFR-OIS", "30Y", 0.04052),
];

/// EUR close: €STR OIS, which discounts EUR and projects €STR, and EURIBOR 3M
/// swaps, from which the EUR recipe builds the EURIBOR 3M projection curve.
pub const EUR_CLOSE: Sheet = &[
    ("EUR-ESTR-OIS", "1Y", 0.02412),
    ("EUR-ESTR-OIS", "2Y", 0.02385),
    ("EUR-ESTR-OIS", "3Y", 0.02403),
    ("EUR-ESTR-OIS", "5Y", 0.02476),
    ("EUR-ESTR-OIS", "7Y", 0.02561),
    ("EUR-ESTR-OIS", "10Y", 0.02688),
    ("EUR-ESTR-OIS", "15Y", 0.02803),
    ("EUR-ESTR-OIS", "20Y", 0.02842),
    ("EUR-ESTR-OIS", "30Y", 0.02776),
    ("EUR-EURIBOR-3M-IRS", "1Y", 0.02561),
    ("EUR-EURIBOR-3M-IRS", "2Y", 0.02538),
    ("EUR-EURIBOR-3M-IRS", "3Y", 0.02557),
    ("EUR-EURIBOR-3M-IRS", "5Y", 0.02634),
    ("EUR-EURIBOR-3M-IRS", "7Y", 0.02722),
    ("EUR-EURIBOR-3M-IRS", "10Y", 0.02851),
    ("EUR-EURIBOR-3M-IRS", "15Y", 0.02969),
    ("EUR-EURIBOR-3M-IRS", "20Y", 0.03004),
    ("EUR-EURIBOR-3M-IRS", "30Y", 0.02931),
];

/// GBP close: SONIA OIS, which discounts GBP and projects SONIA.
pub const GBP_CLOSE: Sheet = &[
    ("GBP-SONIA-OIS", "1Y", 0.03552),
    ("GBP-SONIA-OIS", "2Y", 0.03418),
    ("GBP-SONIA-OIS", "3Y", 0.03397),
    ("GBP-SONIA-OIS", "5Y", 0.03451),
    ("GBP-SONIA-OIS", "7Y", 0.03538),
    ("GBP-SONIA-OIS", "10Y", 0.03684),
    ("GBP-SONIA-OIS", "15Y", 0.03852),
    ("GBP-SONIA-OIS", "20Y", 0.03907),
    ("GBP-SONIA-OIS", "30Y", 0.03791),
];

/// Spot FX at the close, as `(base, quote, rate)`: `rate` units of `quote` per
/// one `base`.
pub const FX_SPOTS: Spots = &[("EUR", "USD", 1.1437), ("GBP", "USD", 1.3126)];
