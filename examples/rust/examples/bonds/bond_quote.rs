//! A bond's closing quote held on the market: the price is the input, the
//! spread is derived — the Rust twin of `examples/python/bonds/bond_quote.py`,
//! step for step on the same verbs.
//!
//! What it is: a desk marking a corporate bond at the 2 November 2026 close.
//! The market holds the bond's reference data under its identifier and the
//! clean price it closed at; the security spread a valuation reads is not
//! typed in, it is solved from that price. A bond that names its identifier
//! as its spread key then values to the quote, and keeps doing so when the
//! curve moves.
//!
//! Convention: a quote is tagged with what it measures: a clean or a dirty
//! price per 100 of face, a yield, or a spread. A price is taken at the
//! bond's settlement date, which here is the close itself, so the cash per
//! 100 is the clean price plus the coupon accrued to the close. The spread is
//! the z-spread: one continuously compounded spread over the swap curve at
//! which the discounted flows equal that cash. It is pinned flat under the
//! security's canonical identifier, whichever of its identifiers the quote
//! came under.
//!
//! What it shows:
//!   1. the swap curve from the close;
//!   2. the bond's reference data, held by identifier;
//!   3. the clean quote as a market input, and the spread it derives;
//!   4. the bond values to its quote;
//!   5. a quote that arrives under an alias lands on the same security;
//!   6. a spread key that is not the identifier gets no quote.
//!
//! Market: `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared
//! market in `src/lib.rs`. The bond, its identifiers and its quote are
//! made-up data for illustration, not a market record: a fictional logistics
//! issuer.
//!
//! Run:  cargo run -p helixio-examples --example bonds-bond_quote

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::statics::securities::{BondMeasure, CouponType};
use helixrs::{
    AnyInstrument, BondStatic, Book, CallableBond, CollateralSpec, Currency, DayCountFraction,
    FixedRateBond, Frequency, MarketContext, PriceBasis, z_spread,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: a 4.85% semiannual
// bond of a fictional issuer, "Harborline Logistics", maturing 1 March 2032,
// under a made-up identifier and a made-up ticker, closing at 99.60 clean.
const ISIN: &str = "US0000HARB32";
const TICKER: &str = "HARBORLINE 4.85 03/01/32";
const ISSUE: Date = date(2026, 3, 1);
const MATURITY: Date = date(2032, 3, 1);
const COUPON: f64 = 0.0485;
const QUOTE: f64 = 99.60;

/// The bond's terms as reference data, with its ticker as an alias.
fn spec() -> BondStatic {
    BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: ISIN.into(),
        currency: helixrs::Currency::USD,
        coupon_rate: COUPON,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: ISSUE,
        maturity: MATURITY,
    })
    .with_aliases([TICKER])
}

/// The bond as a trade books it, reading the spread pinned under `key`.
fn keyed_by(bond: &FixedRateBond, key: &str) -> AnyInstrument {
    AnyInstrument::from(CallableBond::new(bond.clone(), Vec::new()).spread_by(key))
}

// --- 1. The swap curve from the close ----------------------------------------
// The curve the spread is measured over: the SOFR OIS curve the USD recipe
// marks from the close. A price cannot be turned into a spread without it, so
// it is on the market before the quote is.
fn the_curve() -> Result<MarketContext> {
    let usd = CollateralSpec::from(Currency::USD);
    let curves = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    assert!(curves.has(helixrs::MarketKind::Discount, "USD"));
    Ok(curves)
}

// --- 2. The bond's reference data, held by identifier ------------------------
// The market holds the bond's terms under its identifier, with its ticker as
// an alias. This is reference data: it carries no price, and the bond is
// built from it rather than typed out a second time.
fn reference_data(curves: MarketContext) -> Result<(MarketContext, FixedRateBond)> {
    let market = curves.with_securities([spec()])?;
    let bond = market.security(ISIN)?.to_bond()?;
    println!("held under           {ISIN}, also known as {TICKER}");
    assert_eq!(market.security(TICKER)?, market.security(ISIN)?);
    Ok((market, bond))
}

// --- 3. The clean quote as a market input ------------------------------------
// Binding the quote stores the price and pins the flat spread it implies, in
// one step, so the two cannot disagree. The market lists both: the observed
// quote, and the spread a valuation reads. That spread is the z-spread of the
// quote over the swap curve, and with it pinned there is nothing left to find.
fn the_quote(market: &MarketContext, bond: &FixedRateBond) -> Result<MarketContext> {
    let quoted = market
        .clone()
        .with_bond_quote(ISIN, QUOTE, BondMeasure::CleanPrice)?;
    let (value, measure) = quoted.bond_quote(ISIN)?;
    let z = z_spread(bond, market, QUOTE, PriceBasis::Clean, None)?;
    let residual = z_spread(bond, &quoted, QUOTE, PriceBasis::Clean, Some(ISIN))?;
    println!("quote held           {value:.2} clean");
    println!("spread derived       {:.4} bp", z * 10_000.0);
    println!("residual spread      {:.8} bp", residual.abs() * 10_000.0);
    assert_eq!((value, measure), (QUOTE, BondMeasure::CleanPrice));
    assert!(
        quoted.has(helixrs::MarketKind::BondQuote, ISIN)
            && quoted.has(helixrs::MarketKind::SecuritySpread, ISIN)
    );
    assert!(residual.abs() < 1e-8);
    assert!(z > 0.0, "the issuer pays over the risk-free curve");
    Ok(quoted)
}

// --- 4. The bond values to its quote -----------------------------------------
// A bond reads the spread pinned under the key it declares. Declaring the
// identifier is what ties it to the quote: it values to the clean price plus
// the coupon accrued to settlement, the cash that changes hands per 100.
fn values_to_its_quote(
    quoted: &MarketContext,
    bond: &FixedRateBond,
) -> Result<(AnyInstrument, f64)> {
    let settlement = bond.settlement_date(MARKET_DATE);
    let dirty = QUOTE + bond.accrued(settlement);
    let on_quote = keyed_by(bond, ISIN);
    let priced = on_quote.npv(quoted)?;
    println!("cash per 100         {dirty:.6}");
    println!("value on the market  {priced:.6}");
    assert_eq!(settlement, MARKET_DATE);
    assert!((priced - dirty).abs() < 1e-6);
    Ok((on_quote, priced))
}

// --- 5. A quote under an alias lands on the security -------------------------
// A source may know the bond by its ticker. The quote is resolved through the
// reference data and held under the canonical identifier, so one security
// never holds two quotes and the bond above still finds its spread.
fn under_an_alias(
    market: &MarketContext,
    quoted: &MarketContext,
    on_quote: &AnyInstrument,
    priced: f64,
) -> Result<()> {
    let by_ticker = market
        .clone()
        .with_bond_quote(TICKER, QUOTE, BondMeasure::CleanPrice)?;
    assert_eq!(by_ticker.bond_quote(ISIN)?, quoted.bond_quote(ISIN)?);
    assert!((on_quote.npv(&by_ticker)? - priced).abs() < 1e-9);
    println!(
        "bound by ticker      {:.2} under {ISIN}",
        by_ticker.bond_quote(TICKER)?.0
    );
    Ok(())
}

// --- 6. A spread key that is not the identifier gets no quote ----------------
// The link from a bond to its quote is the key alone. A bond that declares
// its identifier demands that security's quote from a source; one that
// declares any other key is listed as unresolved, naming the key, because no
// quote would ever be pinned where it reads.
fn the_key_is_the_link(
    market: &MarketContext,
    bond: &FixedRateBond,
    on_quote: AnyInstrument,
) -> Result<()> {
    let keyed = market.demand(&Book::of(Vec::new()).add("BOND-1", on_quote, 1.0))?;
    let off_key = keyed_by(bond, "HARBORLINE");
    let unkeyed = market.demand(&Book::of(Vec::new()).add("BOND-1", off_key, 1.0))?;
    let reasons: Vec<&str> = unkeyed
        .unresolved
        .iter()
        .map(|u| u.reason.as_str())
        .collect();
    println!("demanded by its id   {:?}", keyed.bond_quotes);
    println!("under another key    {}", reasons[0]);
    assert_eq!(keyed.bond_quotes, [ISIN.to_owned()]);
    assert!(unkeyed.bond_quotes.is_empty() && reasons[0].contains("HARBORLINE"));
    Ok(())
}

fn main() -> Result<()> {
    let curves = the_curve()?;
    let (market, bond) = reference_data(curves)?;
    let quoted = the_quote(&market, &bond)?;
    let (on_quote, priced) = values_to_its_quote(&quoted, &bond)?;
    under_an_alias(&market, &quoted, &on_quote, priced)?;
    the_key_is_the_link(&market, &bond, on_quote)
}
