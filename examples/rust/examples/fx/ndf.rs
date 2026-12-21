//! A USD/INR non-deliverable forward at the 2 November 2026 close — the Rust
//! twin of `examples/python/fx/ndf.py`, step for step on the same verbs.
//!
//! What it is: an FX forward that never exchanges the restricted currency. On
//! the fixing date the published USD/INR reference rate is compared with the
//! contract rate, and the difference on the notional is paid in dollars two
//! business days later.
//!
//! Convention: the EMTA terms come from the `INR-USD-NDF` template: spot T+2
//! on the joint Mumbai and New York calendar, value the tenor from spot, the
//! fixing two Mumbai business days before value on the RBI reference rate
//! (`FX-USDINR`). The dollar buyer receives N x (1 - K / fixing) dollars. No
//! rupee changes hands, so the rupee side discounts on the offshore curve
//! (rupees under dollar collateral, marked from the NDF outrights), not the
//! onshore MIBOR curve.
//!
//! What it shows: 1. the NDF market; 2. a three-month NDF drafted from its
//! template; 3. the offshore forward prices it, the onshore one is another
//! number; 4. at the quoted outright it is worth nothing, short = −long; 5. a
//! seasoned NDF past its fixing needs the print and then has no spot risk.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The rupee curves, outrights, spot and the RBI print are
//! made-up data for illustration, not a market record; so are the trade terms.
//!
//! Run:  cargo run -p helixio-examples --example fx-ndf

use helixio_examples::{MARKET_DATE, Prints, Sheet, USD_SOFR_CLOSE, fixings, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, AnyTemplate, Book, Currency, CurrencyPair, FxForward, FxRates, MarketContext,
    Period, Scenario, template,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: USD/INR spot (rupees per
// dollar), the onshore MIBOR OIS curve, the offshore NDF outrights by tenor,
// and the RBI reference rate published on Friday 30 October.
const USD_INR_SPOT: f64 = 88.40;
const INR_ONSHORE: Sheet = &[
    ("INR-MIBOR-OIS", "1Y", 0.0565),
    ("INR-MIBOR-OIS", "2Y", 0.0572),
    ("INR-MIBOR-OIS", "5Y", 0.0590),
];
const INR_OFFSHORE: Sheet = &[
    ("INR-USD-NDF", "1M", 88.58),
    ("INR-USD-NDF", "3M", 88.93),
    ("INR-USD-NDF", "6M", 89.46),
    ("INR-USD-NDF", "1Y", 90.52),
    ("INR-USD-NDF", "2Y", 92.60),
];
const RBI_PRINT: Prints = &[("FX-USDINR", date(2026, 10, 30), 88.31)];

// Made-up trade terms: buy 5 million dollars against rupees three months out
// at 88.70. Three months from the 4 November spot is Thursday 4 February 2027.
const NOTIONAL: f64 = 5_000_000.0;
const CONTRACT_RATE: f64 = 88.70;
const VALUE_DATE: Date = date(2027, 2, 4);

struct Ccys {
    usd: Currency,
    inr: Currency,
}

// --- 1. The NDF market ---------------------------------------------------------
// Dollars from the SOFR close. Rupees twice: onshore, from MIBOR swaps, which
// is the curve a bank in Mumbai funds on; and offshore, under dollar
// collateral (`INR-CSA-USD`), from the NDF outrights, which is the curve an
// offshore dealer's rupee forwards imply. The spot is rupees per dollar.
fn the_ndf_market(c: &Ccys) -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(c.usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(c.inr, &quote_sheet(&[INR_ONSHORE])?)?
        .with_fx_rates(FxRates::from_quotes(&[(
            CurrencyPair::new(c.usd, c.inr),
            USD_INR_SPOT,
        )])?)
        .with_recipe_quotes(
            "INR-CSA-USD".parse::<helixrs::CollateralSpec>()?,
            &quote_sheet(&[INR_OFFSHORE])?,
        )?;
    let held: Vec<String> = market
        .contents()
        .into_iter()
        .filter(|(role, _)| *role == "discount" || *role == "fx")
        .map(|(_, key)| key)
        .collect();
    println!("market holds: {held:?}");
    Ok(market)
}

// --- 2. Draft from the template ------------------------------------------------
// The template carries the EMTA terms, so the desk names only the trade date,
// tenor, notional and rate. Spot is Wednesday 4 November; three months on is
// the value date, and the fixing falls two business days before it. The
// fixing is the one market input the trade will ever need from the past.
fn draft(ndf_template: &AnyTemplate) -> Result<AnyInstrument> {
    let AnyTemplate::Ndf(terms) = ndf_template else {
        unreachable!("INR-USD-NDF is an NDF template")
    };
    let close = MARKET_DATE;
    let ndf = AnyInstrument::FxForward(ndf_template.ndf(
        close,
        "3M".parse::<Period>()?,
        NOTIONAL,
        CONTRACT_RATE,
        false,
    )?);
    let value_date = VALUE_DATE;
    let needed = ndf.fixings_needed(value_date);
    let [(fixing_key, fixing_date)] = needed.as_slice() else {
        panic!("an NDF reads one fixing, not {needed:?}")
    };
    println!(
        "spot {}  fixes {fixing_key} on {fixing_date}  pays {value_date}",
        terms.spot_date(close)
    );
    assert_eq!(fixing_key, "FX-USDINR");
    assert!(terms.spot_date(close) < *fixing_date && *fixing_date < value_date);
    assert!(
        (value_date - *fixing_date).get_days() <= 4,
        "two business days, a weekend at most between"
    );
    Ok(ndf)
}

// --- 3. The offshore forward prices it -----------------------------------------
// Today's rate is the spot carried back from its spot date; the offshore
// forward carries it to the value date through the dollar curve and the
// offshore rupee curve. The NDF pays N x (1 - K / F) dollars on the value
// date, discounted on the dollar curve. The onshore forward, through the MIBOR
// curve, is a different number: the onshore-offshore basis.
fn offshore_prices_it(market: &MarketContext, c: &Ccys, ndf: &AnyInstrument) -> Result<f64> {
    let value_date = VALUE_DATE;
    let pair = CurrencyPair::new(c.usd, c.inr);
    let p_usd = market.discount_factor(c.usd, c.usd, value_date)?;
    let offshore = market.fx_rate_today(pair, c.usd, c.usd)? * p_usd
        / market.discount_factor(c.inr, c.usd, value_date)?;
    let onshore = market.fx_rate_today(pair, c.usd, c.inr)? * p_usd
        / market.discount_factor(c.inr, c.inr, value_date)?;
    let npv = ndf.npv(market)?;
    let by_formula = NOTIONAL * (1.0 - CONTRACT_RATE / offshore) * p_usd;
    println!(
        "offshore {offshore:.4}  onshore {onshore:.4}  basis {:+.4}",
        onshore - offshore
    );
    println!("long USD 5m at {CONTRACT_RATE}: {npv:.2} USD (by formula {by_formula:.2})");
    assert!((npv - by_formula).abs() < 1e-6);
    assert!(
        (offshore - onshore).abs() > 0.01,
        "the onshore forward is another market"
    );
    assert_eq!(
        npv > 0.0,
        offshore > CONTRACT_RATE,
        "the dollar buyer gains when the rupee weakens"
    );
    Ok(offshore)
}

// --- 4. At the quoted outright -------------------------------------------------
// The offshore curve was marked from the outrights, so the offshore forward to
// the three-month value date is the 3M outright on the sheet, and an NDF
// struck there is worth nothing. The seller of the same NDF, short dollars,
// holds the buyer's value with the sign turned.
fn at_the_outright(
    market: &MarketContext,
    ndf_template: &AnyTemplate,
    ndf: &AnyInstrument,
    offshore: f64,
) -> Result<()> {
    let (close, three_months) = (MARKET_DATE, "3M".parse::<Period>()?);
    let quoted = INR_OFFSHORE
        .iter()
        .find(|(_, tenor, _)| *tenor == "3M")
        .map(|(_, _, rate)| *rate)
        .expect("a 3M outright");
    let at_outright =
        AnyInstrument::FxForward(ndf_template.ndf(close, three_months, NOTIONAL, quoted, false)?);
    let short = AnyInstrument::FxForward(ndf_template.ndf(
        close,
        three_months,
        NOTIONAL,
        CONTRACT_RATE,
        true,
    )?);
    println!(
        "at the {quoted} outright {:.6}; the short {:.2}",
        at_outright.npv(market)?,
        short.npv(market)?
    );
    assert!((offshore - quoted).abs() < 1e-6);
    assert!(at_outright.npv(market)?.abs() < 1e-3);
    assert!((short.npv(market)? + ndf.npv(market)?).abs() < 1e-9 * NOTIONAL);
    Ok(())
}

// --- 5. A seasoned NDF after its fixing ----------------------------------------
// A one-month NDF struck at 87.95 fixed on Friday 30 October and pays on
// Tuesday 3 November. Valued without the RBI print it is refused: the trade's
// whole value is that number. With the print, the payoff is pinned at
// N x (1 - K / fixing), and the only thing left to mark is a day of dollar
// discounting: a move in the spot no longer changes it.
fn seasoned_after_fixing(market: &MarketContext, c: &Ccys) -> Result<()> {
    let as_of = MARKET_DATE;
    let (_, fixed_on, print) = RBI_PRINT[0];
    let pays: Date = date(2026, 11, 3);
    let seasoned = AnyInstrument::FxForward(
        FxForward::new(c.usd, c.inr, NOTIONAL, 87.95, pays).cash_settled(
            "FX-USDINR",
            fixed_on,
            c.usd,
        )?,
    );
    let refused = seasoned
        .npv(market)
        .expect_err("an NDF past its fixing must refuse to value without the print");
    println!("without the print: {refused}");
    let fixed = market.clone().with_fixings(fixings(&[RBI_PRINT])?);
    let pinned = seasoned.npv(&fixed)?;
    let by_hand = NOTIONAL * (1.0 - 87.95 / print) * market.discount_factor(c.usd, c.usd, pays)?;
    let book = Book::new()
        .add("SEASONED", seasoned, 1.0)
        .attach_market(fixed);
    let moved = book
        .under(
            &Scenario::new("USD/INR +2%").shift("fx(USD/INR)".parse::<helixrs::Selector>()?, 0.02),
            as_of,
        )?
        .npv(as_of)?;
    println!("fixed at {print}: {pinned:.2} USD (by hand {by_hand:.2}); spot +2%: {moved:.2}");
    assert!((pinned - by_hand).abs() < 1e-6);
    assert_eq!(moved, book.npv(as_of)?, "a fixed NDF has no spot risk left");
    Ok(())
}

fn main() -> Result<()> {
    let c = Ccys {
        usd: Currency::USD,
        inr: Currency::INR,
    };
    let market = the_ndf_market(&c)?;
    let ndf_template = template("INR-USD-NDF")?;
    let ndf = draft(&ndf_template)?;
    let offshore = offshore_prices_it(&market, &c, &ndf)?;
    at_the_outright(&market, &ndf_template, &ndf, offshore)?;
    seasoned_after_fixing(&market, &c)
}
