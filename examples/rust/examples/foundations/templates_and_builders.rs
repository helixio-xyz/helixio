//! Templates and builders: from a registry code to a booked trade, in seven
//! steps — the Rust twin of `examples/python/foundations/templates_and_builders.py`.
//!
//! What it is: a template is one market's standing agreement about one
//! instrument (calendar, spot lag, payment lag, day counts, frequencies,
//! index). A desk names it by its registry code and states only what the trade
//! decides. This example walks the registry, opens a builder on the USD SOFR
//! OIS template, drafts trades, strikes one at par, derives a custom template,
//! and books against counterparties whose CSAs pick the discount curve.
//!
//! Convention: USD SOFR OIS spot is two New York business days after the trade
//! date, both legs pay annually with a two-business-day payment lag, both
//! accrue Act/360, and dates roll Modified Following on the SOFR calendar. A
//! trade's collateral decides its discounting: USD cash under a USD CSA
//! discounts on the SOFR curve; EUR cash discounts USD flows on the
//! USD-under-EUR curve, pinned by FX swaps and the €STR/SOFR basis.
//!
//! What it shows:
//! 1. the registry files every template under a unique code, by family;
//! 2. a template's conventions read as a table before anything is booked;
//! 3. a draft starts at the template's spot and runs the stated tenor;
//! 4. a trade struck at par is worth nothing, and payer = -receiver;
//! 5. a draft that lacks its rate, or a code nobody registered, is refused;
//! 6. a custom template overrides one convention and leaves the registered one;
//! 7. a counterparty's CSA chooses the discount curve.
//!
//! Market: `USD_SOFR_CLOSE`, `EUR_CLOSE`, `FX_SPOTS` and `PARTIES` from the
//! shared market in `src/lib.rs`. The USD-under-EUR cross sheet in step 7 is
//! made-up data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example foundations-templates_and_builders

use helixrs::Result;
use jiff::civil::Date;
use std::collections::BTreeMap;

use helixio_examples::{
    EUR_CLOSE, FX_SPOTS, MARKET_DATE, PARTIES, Sheet, USD_SOFR_CLOSE, fx_rates, quote_sheet,
};
use helixrs::template_registry;
use helixrs::{
    AnyInstrument, AnyTemplate, CollateralSpec, Counterparties, Counterparty, CsaSpec, Currency,
    MarketContext, Period, Side, Termination, add_period, spot_effective_date,
    swap_builder_on_overnight_template, template,
};

/// Made-up data for illustration, not a market record: the cross-currency
/// sheet the EUR/USD collateral curve solves from. FX swaps are outright
/// forwards in USD per EUR (spot is 1.1437; USD rates sit above EUR rates, so a
/// euro buys more dollars forward), basis swaps the spread on the EUR leg.
const CROSS: Sheet = &[
    ("EUR-USD-FXSWAP", "3M", 1.1478),
    ("EUR-USD-FXSWAP", "6M", 1.1519),
    ("EUR-USD-FXSWAP", "1Y", 1.1600),
    ("EUR-USD-ESTR-SOFR-BASIS", "2Y", -0.0011),
    ("EUR-USD-ESTR-SOFR-BASIS", "5Y", -0.0013),
    ("EUR-USD-ESTR-SOFR-BASIS", "10Y", -0.0012),
];

/// The (effective, termination) pair a built trade carries.
fn span(trade: &AnyInstrument) -> (Date, Date) {
    let dates = trade.contract_dates();
    (dates[0].1, dates[1].1)
}

/// A spot-starting 5Y on `template`, 60m notional, on `side` at `rate`.
fn five_year(template: &AnyTemplate, side: Side, rate: f64) -> Result<AnyInstrument> {
    Ok(template
        .swap(MARKET_DATE)?
        .with_maturity("5Y".parse::<Termination>()?)?
        .with_notional(60e6)
        .with_side(side)
        .with_fixed_rate(rate)
        .build()?)
}

// --- 1. The template registry --------------------------------------------------
// Every product the library books through a template is filed under a code: a
// currency, an index and a product, "USD-SOFR-OIS". The registry is reference
// data, so it is the same on every date and on every desk; a trade booked on a
// code carries every convention that code stands for. Codes are unique, and a
// code resolves to the family the listing reports.
fn registry() -> Result<()> {
    let listing: Vec<(&str, &str)> = template_registry::codes()
        .into_iter()
        .map(|(_, _, code)| {
            (
                code,
                template_registry::lookup(code)
                    .expect("a listed code")
                    .family(),
            )
        })
        .collect();
    let mut families: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, family) in &listing {
        *families.entry(family).or_default() += 1;
    }
    println!("{} templates in {} families", listing.len(), families.len());
    for (family, count) in &families {
        println!("  {family:<22} {count}");
    }
    let mut codes: Vec<&str> = listing.iter().map(|(code, _)| *code).collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), listing.len(), "every code is unique");
    for code in [
        "USD-SOFR-OIS",
        "EUR-EURIBOR-3M-IRS",
        "USD-SOFR-3M-FUT",
        "USD-EUR-FXSWAP",
    ] {
        let listed = listing.iter().find(|(c, _)| *c == code).expect("listed").1;
        assert_eq!(
            template(code)?.family(),
            listed,
            "{code} resolves to its listed family"
        );
    }
    Ok(())
}

// --- 2. What a template carries ------------------------------------------------
// Before anything is booked, the template states its conventions: the same
// builder that books the swap reads them back as a table. Spot is the first
// accrual day: two New York business days after the trade date, so a Monday
// trade starts on Wednesday. An overnight swap's two legs accrue on the
// index's own day count, so the fixed and the floating legs agree on Act/360,
// and both pay two business days after each period ends, which gives the
// floating leg time to compound the last print of the period.
fn conventions(sofr: &AnyTemplate) -> Result<Date> {
    let AnyTemplate::Ois(ois) = sofr else {
        unreachable!("USD-SOFR-OIS is an overnight template")
    };
    let close = MARKET_DATE;
    let spot = spot_effective_date(
        &ois.calendar,
        close,
        ois.spot_lag,
        ois.business_day_convention,
    );
    let five_years = add_period(spot, "5Y".parse::<Period>()?);
    let terms = swap_builder_on_overnight_template(spot, five_years, "USD-SOFR-OIS")?.conventions();
    for (field, value) in &terms {
        println!("  {field:<24} {value}");
    }
    println!("trade date {close} -> spot {spot}");
    let read = |field: &str| {
        terms
            .iter()
            .find(|(f, _)| *f == field)
            .expect("a field")
            .1
            .clone()
    };
    assert!(
        spot > close && spot.weekday().to_monday_one_offset() <= 5,
        "spot is a later business day"
    );
    assert_eq!(
        read("fixed_day_count"),
        read("float_day_count"),
        "one day count on both legs"
    );
    assert_eq!(read("index"), "USD-SOFR");
    Ok(spot)
}

// --- 3. A draft from the template ----------------------------------------------
// `swap(trade_date)` opens a draft that already holds every convention; each
// `with_*` states one term the trade decides. A spot-starting "5Y" runs from
// spot for five years; a forward tenor "1Y4Y" starts one year after spot and
// runs four, so it ends with the 5Y; a stated termination date ends the swap
// on that date instead. A swap's side is the fixed leg's: a payer pays fixed.
fn drafts(sofr: &AnyTemplate, spot: Date) -> Result<()> {
    let draft = sofr
        .swap(MARKET_DATE)?
        .with_notional(60e6)
        .with_side(Side::Payer);
    let five = span(
        &draft
            .clone()
            .with_maturity("5Y".parse::<Termination>()?)?
            .with_fixed_rate(0.0381)
            .build()?,
    );
    let forward = span(
        &draft
            .clone()
            .with_maturity("1Y4Y".parse::<Termination>()?)?
            .with_fixed_rate(0.0381)
            .build()?,
    );
    let dated = span(
        &draft
            .with_termination(five.1)?
            .with_fixed_rate(0.0381)
            .build()?,
    );
    println!("5Y    {} to {}", five.0, five.1);
    println!("1Y4Y  {} to {}", forward.0, forward.1);
    println!("dated {} to {}", dated.0, dated.1);
    assert_eq!(five.0, spot);
    assert_eq!(forward.0, add_period(spot, "1Y".parse::<Period>()?));
    assert!(forward.1 == five.1 && dated.1 == five.1);
    Ok(())
}

// --- 4. Strike at par ----------------------------------------------------------
// The one term the market decides is the fixed rate. `at_par` strikes it so the
// swap is worth nothing on the market it is struck on. The 5Y is on the sheet,
// so the swap struck at par is exactly a curve calibration instrument, and its rate is the
// quote. A receiver at the same rate is the payer's mirror: the two values sum
// to zero on any market.
fn at_par(sofr: &AnyTemplate, market: &MarketContext) -> Result<()> {
    let payer = sofr
        .swap(MARKET_DATE)?
        .with_notional(60e6)
        .with_side(Side::Payer)
        .with_maturity("5Y".parse::<Termination>()?)?
        .at_par(market)?;
    let par = payer.par_rate(market)?;
    let receiver = five_year(sofr, Side::Receiver, par)?;
    println!(
        "5Y payer struck at {:.5}%, worth {:.2}",
        par * 100.0,
        payer.npv(market)?.abs()
    );
    assert!(payer.npv(market)?.abs() < 1e-6);
    let quoted = USD_SOFR_CLOSE
        .iter()
        .find(|(_, t, _)| *t == "5Y")
        .expect("a 5Y quote")
        .2;
    assert!(
        (par - quoted).abs() < 1e-10,
        "par on a quoted tenor is the quote"
    );
    let off = five_year(sofr, Side::Payer, par + 0.0010)?.npv(market)?;
    let mirror = five_year(sofr, Side::Receiver, par + 0.0010)?.npv(market)?;
    println!("10bp over par: payer {off:.2}, receiver {mirror:.2}");
    assert!(off < 0.0, "paying above par costs the payer");
    assert!((off + mirror).abs() < 1e-6, "payer = -receiver");
    assert!(receiver.npv(market)?.abs() < 1e-6);
    Ok(())
}

// --- 5. What a builder refuses -------------------------------------------------
// A draft with no rate and no market to strike it on refuses rather than guess
// a rate, and says how to state one. A code the registry does not hold is
// refused by name, and the refusal lists the codes that do resolve, so a
// mistyped code fails where it is written.
fn refusals(sofr: &AnyTemplate) -> Result<()> {
    let no_rate = sofr
        .swap(MARKET_DATE)?
        .with_maturity("5Y".parse::<Termination>()?)?
        .build()
        .expect_err("a draft with no rate must refuse")
        .to_string();
    println!("no rate: {} ...", &no_rate[..90.min(no_rate.len())]);
    assert!(no_rate.contains("at_par"));
    let Err(refused) = template("USD-SOFR-OISS") else {
        panic!("an unknown code must be refused")
    };
    let unknown = refused.to_string();
    println!("unknown code: {} ...", &unknown[..70.min(unknown.len())]);
    assert!(unknown.contains("USD-SOFR-OISS") && unknown.contains("USD-SOFR-OIS,"));
    Ok(())
}

// --- 6. A custom template ------------------------------------------------------
// Templates are frozen: overriding a convention returns a new template and the
// registered one is unchanged. A bilateral trade that pays on the accrual end
// itself (no payment lag) is the registered SOFR OIS with one term changed:
// its last coupon pays on its accrual end, while the registered template pays
// two business days later. Everything else, dates and accruals, is the same.
fn custom(sofr: &AnyTemplate) -> Result<()> {
    let AnyTemplate::Ois(ois) = sofr else {
        unreachable!("USD-SOFR-OIS is an overnight template")
    };
    let same_day = AnyTemplate::from(ois.clone().with_payment_lag(0));
    let lagged = five_year(sofr, Side::Payer, 0.0381)?;
    let unlagged = five_year(&same_day, Side::Payer, 0.0381)?;
    let last_end = |trade: &AnyInstrument| {
        let legs = trade.legs().expect("a swap has legs");
        let coupons = legs[0].coupons();
        coupons[coupons.len() - 1]
            .accrual_end()
            .expect("an accruing coupon")
    };
    let (lagged_pays, unlagged_pays) = (
        lagged.final_payment_date().expect("a last payment"),
        unlagged.final_payment_date().expect("a last payment"),
    );
    println!("registered pays {lagged_pays}, lag 0 pays {unlagged_pays}");
    assert!(unlagged_pays == last_end(&unlagged) && last_end(&unlagged) == last_end(&lagged));
    assert!(lagged_pays > last_end(&lagged));
    let again = five_year(sofr, Side::Receiver, 0.0381)?;
    assert_eq!(
        again.final_payment_date(),
        Some(lagged_pays),
        "the registered template is untouched"
    );
    Ok(())
}

// --- 7. Counterparties and their CSA -------------------------------------------
// A counterparty is an acronym and a credit support annex, named by the
// overnight index its collateral earns. Facing a party that posts EUR, a USD
// swap discounts on the USD-under-EUR curve: the dollar value of cash funded
// in euros, read from FX swaps and the €STR/SOFR basis. Facing a party that
// posts USD, it discounts on the plain SOFR curve, which is what a trade with
// no counterparty already does. A market can carry the counterparty master,
// so a desk books by acronym; an acronym it does not hold is absent.
fn counterparties(sofr: &AnyTemplate, market: &MarketContext) -> Result<()> {
    let euro_csa = Counterparty::new(PARTIES[1], CsaSpec::new("EUR-ESTR"));
    let dollar_csa = Counterparty::new("Example Pension Fund", CsaSpec::new("USD-SOFR"));
    let usd = Currency::USD;
    println!(
        "{} posts {}: USD discounts on {}",
        PARTIES[1],
        euro_csa.collateral_currency(),
        euro_csa.collateral_for(usd)
    );
    println!(
        "Example Pension Fund posts {}: USD discounts on {}",
        dollar_csa.collateral_currency(),
        dollar_csa.collateral_for(usd)
    );
    let cross = market
        .clone()
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?
        .with_fx_rates(fx_rates(FX_SPOTS)?)
        .with_recipe_quotes(
            &"USD-CSA-EUR".parse::<CollateralSpec>()?,
            &quote_sheet(&[CROSS])?,
        )?
        .with_counterparties(
            Counterparties::new()
                .with(euro_csa.clone())
                .with(dollar_csa.clone()),
        );
    let quoted = sofr
        .swap(MARKET_DATE)?
        .with_maturity("5Y".parse::<Termination>()?)?
        .with_notional(60e6)
        .with_fixed_rate(0.0400);
    let facing_eur = quoted
        .clone()
        .with_counterparty(&euro_csa)
        .build()?
        .npv(&cross)?;
    let facing_usd = quoted
        .clone()
        .with_counterparty(&dollar_csa)
        .build()?
        .npv(&cross)?;
    let house = quoted.clone().build()?.npv(&cross)?;
    println!(
        "receive 4% for 5Y: under EUR CSA {facing_eur:.2}, under USD CSA {facing_usd:.2}, none {house:.2}"
    );
    assert_eq!(euro_csa.collateral_for(usd).to_string(), "USD-CSA-EUR");
    assert_eq!(dollar_csa.collateral_for(usd).to_string(), "USD");
    assert_eq!(facing_usd, house, "a USD CSA is the default discounting");
    assert_ne!(facing_eur, house, "a EUR CSA reads the cross curve");
    assert!(cross.try_counterparty("Nobody").is_none());
    let facing = cross.counterparty(PARTIES[1])?.clone();
    let fair = quoted.with_counterparty(&facing).at_par(&cross)?;
    println!(
        "par facing {}: {:.5}%",
        PARTIES[1],
        fair.par_rate(&cross)? * 100.0
    );
    assert!(
        fair.npv(&cross)?.abs() < 1e-6,
        "par under the CSA's own discounting is worth nothing"
    );
    Ok(())
}

fn main() -> Result<()> {
    let usd = CollateralSpec::from(Currency::USD);
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let sofr = template("USD-SOFR-OIS")?;
    registry()?;
    let spot = conventions(&sofr)?;
    drafts(&sofr, spot)?;
    at_par(&sofr, &market)?;
    refusals(&sofr)?;
    custom(&sofr)?;
    counterparties(&sofr, &market)
}
