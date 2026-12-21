//! A counterparty's CSA decides which curve discounts a trade, in four steps —
//! the Rust twin of `examples/python/collateral/counterparty_csa.py`, step for
//! step on the same verbs.
//!
//! What it is: a desk books against a counterparty, and the credit support
//! annex (CSA) signed with that counterparty says what collateral its trades
//! post. The collateral earns its own overnight rate, so it decides the
//! discount curve: a USD swap facing a counterparty under a EUR CSA discounts
//! on the USD-under-EUR curve; the same swap under a USD CSA, or booked with no
//! counterparty at all, on the SOFR curve.
//!
//! Convention: a counterparty is an acronym and a CSA, the CSA named by the
//! overnight index its collateral earns (€STR for EUR cash, SOFR for USD cash).
//! A trade discounts under `{currency}` when the CSA posts its own currency and
//! under `{currency}-CSA-{collateral}` otherwise. A counterparty master is
//! reference data the market carries, looked up by acronym.
//!
//! What it shows:
//! 1. what pricing reads off a counterparty: the key a trade discounts under;
//! 2. one draft facing three counterparties, each naming its key;
//! 3. a market without the cross curve refuses by key; with it, each trade is
//!    valued on its own curve and the risk splits by curve;
//! 4. a master the market carries resolves by acronym, moves no value, and the
//!    collateral stated last decides.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) and `PARTIES` (fictional)
//! from the shared market in `src/lib.rs`. The USD-under-EUR curve is the SOFR
//! curve under a flat zero spread; the spread and the trade terms are made up
//! for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example collateral-counterparty_csa

use helixio_examples::{MARKET_DATE, PARTIES, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::statics::templates::xccy::CsaSpec;
use helixrs::{
    AnyInstrument, AnyTemplate, Book, CollateralSpec, Counterparties, Counterparty, Currency,
    Curve, DayCountFraction, MarketContext, PricingError, ProductBuilder, Termination, template,
};
use jiff::civil::Date;

// Made-up data for illustration, not a market record: USD flows funded by EUR
// collateral discount 20bp below SOFR; every trade receives 4.00% on 7Y.
const CROSS_SPREAD: f64 = -0.0020;
const NOTIONAL: f64 = 40e6;
const FIXED: f64 = 0.0400;

fn today() -> Date {
    MARKET_DATE
}

/// The key a draft will discount under, as its terms report it; Python reads
/// the same key off the draft's description.
fn under(draft: &ProductBuilder) -> String {
    draft
        .terms()
        .into_iter()
        .find(|(name, _)| *name == "collateral")
        .map_or_default(|(_, key)| key)
}

/// What Python's description of a draft carries: its dates, notional, side,
/// rate and the key it discounts under, read off the draft's own rows.
fn describe(draft: &ProductBuilder) -> String {
    let rows: Vec<_> = draft
        .conventions()
        .into_iter()
        .chain(draft.terms())
        .collect();
    let field = |name: &str| {
        rows.iter()
            .find(|(n, _)| *n == name)
            .map_or_default(|(_, v)| v.clone())
    };
    format!(
        "{} → {}, {}, {}, rate {}, under {}",
        field("effective"),
        field("termination"),
        field("notional"),
        field("side"),
        field("fixed_rate"),
        field("collateral")
    )
}

/// A 7Y SOFR swap drafted from the close.
fn seven_year(sofr: &AnyTemplate) -> Result<ProductBuilder> {
    Ok(sofr
        .swap(today())?
        .with_maturity("7Y".parse::<Termination>()?)?)
}

/// A book's value trade by trade, each on `market`.
fn trade_by_trade(book: &Book, market: &MarketContext) -> Result<f64> {
    Ok(book
        .trades()
        .iter()
        .map(|t| Ok(t.instrument.npv(market)? * t.quantity))
        .sum::<std::result::Result<f64, PricingError>>()?)
}

// --- 1. Who the desk faces ---------------------------------------------------------
// Example Counterparty Bank has signed two annexes with the house, booked as two
// acronyms: one posting EUR cash (earning €STR), one posting USD cash (earning
// SOFR). The only thing pricing reads off a counterparty is the key a trade
// will discount under: the trade's own currency where the CSA posts it, the
// currency under the CSA's otherwise.
fn who_the_desk_faces() -> Result<(Counterparty, Counterparty)> {
    let [house, bank] = PARTIES;
    let eur_csa = Counterparty::new("EXCB-EUR", CsaSpec::on("EUR-ESTR")?);
    let usd_csa = Counterparty::new("EXCB-USD", CsaSpec::on("USD-SOFR")?);
    println!("{house} faces {bank} under two annexes:");
    for cp in [&eur_csa, &usd_csa] {
        println!(
            "  {cp:?} posts {}, so a USD trade discounts on {}",
            cp.collateral_currency(),
            cp.collateral_for(Currency::USD)
        );
    }
    assert_eq!(
        eur_csa.collateral_for(Currency::USD).to_string(),
        "USD-CSA-EUR"
    );
    assert_eq!(eur_csa.collateral_for(Currency::EUR).to_string(), "EUR");
    assert_eq!(usd_csa.collateral_for(Currency::USD).to_string(), "USD");
    Ok((eur_csa, usd_csa))
}

// --- 2. One draft, three counterparties ------------------------------------------
// The draft carries the key it will discount under and says so where it is not
// the family's own currency. Facing a USD-CSA counterparty is the default a
// USD swap already has, so that draft reads as a plain one, and so does a
// house trade booked with no counterparty.
fn one_draft(
    sofr: &AnyTemplate,
    eur_csa: &Counterparty,
    usd_csa: &Counterparty,
) -> Result<(ProductBuilder, [AnyInstrument; 3])> {
    let draft = seven_year(sofr)?
        .with_notional(NOTIONAL)
        .with_fixed_rate(FIXED);
    println!(
        "\n draft facing EXCB-EUR: {}",
        describe(&draft.clone().with_counterparty(eur_csa))
    );
    assert_eq!(
        under(&draft.clone().with_counterparty(eur_csa)),
        "USD-CSA-EUR"
    );
    assert_eq!(under(&draft.clone().with_counterparty(usd_csa)), "USD");
    assert_eq!(under(&draft), "USD");
    let facing_eur = draft.clone().with_counterparty(eur_csa).build()?;
    let facing_usd = draft.clone().with_counterparty(usd_csa).build()?;
    let house_trade = draft.clone().build()?;
    Ok((draft, [facing_eur, facing_usd, house_trade]))
}

// --- 3. The market refuses by key, then values each trade on its own curve ---------
// A market holding the SOFR curve alone names the key it lacks and the keys
// the valuation needs; one pin of USD under EUR collateral completes it. The
// cross curve sits below SOFR, its discount factors are higher, so the
// EUR-CSA receiver (struck above par) is worth more. The risk rows split by
// the curve each trade reads: the SOFR curve discounts two trades, the cross
// curve one, and the SOFR projection all three.
fn each_on_its_own_curve(trades: [AnyInstrument; 3]) -> Result<(MarketContext, Book)> {
    let own = MarketContext::new(today())
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let [facing_eur, facing_usd, house_trade] = trades;
    match facing_eur.npv(&own) {
        Err(refused @ PricingError::MissingCurve { .. }) => {
            println!("\nwithout the cross curve: {refused}");
            assert!(refused.to_string().contains("USD-CSA-EUR"));
        }
        other => panic!("a EUR-CSA trade must refuse by key, got {other:?}"),
    }
    let (sofr_curve, _) = own
        .curve(&"discount(USD)".parse()?)
        .expect("the SOFR curve");
    let cross =
        Curve::clone(&sofr_curve).with_zero_spread(CROSS_SPREAD, DayCountFraction::Act365Fixed)?;
    let market = own.with_discount(
        CollateralSpec::under_csa(Currency::USD, Currency::EUR),
        cross,
    );
    let (eur_npv, usd_npv, house_npv) = (
        facing_eur.npv(&market)?,
        facing_usd.npv(&market)?,
        house_trade.npv(&market)?,
    );
    let book = Book::new()
        .add("EXCB-EUR-7Y", facing_eur, 1.0)
        .add("EXCB-USD-7Y", facing_usd, 1.0)
        .add("HOUSE-7Y", house_trade, 1.0);
    for trade in book.trades() {
        println!(
            "  {:<13} npv {:>14.2}",
            trade.id,
            trade.instrument.npv(&market)?
        );
    }
    assert_eq!(usd_npv, house_npv, "a USD CSA is the family default");
    assert!(
        eur_npv > house_npv && house_npv > 0.0,
        "the cross curve's higher factors"
    );
    // The market holds every curve, so nothing is fetched.
    let book = book.attach_market(market.clone());
    assert!((book.npv(today())? - trade_by_trade(&book, &market)?).abs() < 1e-6);
    let (_, risk) = book.risk(today())?;
    let mut curves: Vec<String> = risk
        .entries()
        .iter()
        .filter_map(|e| e.id.curve().map(ToString::to_string))
        .collect();
    curves.sort();
    curves.dedup();
    println!("risk rows by curve: {curves:?}");
    assert_eq!(
        curves,
        [
            "discount(USD)",
            "discount(USD-CSA-EUR)",
            "projection(USD-SOFR)"
        ]
    );
    Ok((market, book))
}

// --- 4. A master the market carries ----------------------------------------------
// A desk resolves counterparties by acronym from a master. The master is
// reference data: attaching it moves no value, and an acronym it does not hold
// is None, not an error, so the caller decides what an unknown name means. A
// trade struck at par facing the resolved counterparty is worth nothing on its
// own curve. The collateral is the last stated, and a CSA named by currency is
// the same field as one named through a counterparty.
fn the_master(
    market: MarketContext,
    book: &Book,
    sofr: &AnyTemplate,
    draft: &ProductBuilder,
    eur_csa: &Counterparty,
    usd_csa: Counterparty,
) -> Result<()> {
    let held =
        market.with_counterparties(Counterparties::new().with(eur_csa.clone()).with(usd_csa));
    let facing = held.counterparty("EXCB-EUR")?;
    assert!(held.try_counterparty("NOBODY").is_none());
    assert_eq!(
        book.npv(today())?,
        trade_by_trade(book, &held)?,
        "the master moves no value"
    );
    let trade = seven_year(sofr)?.with_counterparty(facing).at_par(&held)?;
    println!(
        "\nstruck at par facing {}: {:.4}%, npv {:.1e}",
        facing.acronym(),
        trade.par_rate(&held)? * 100.0,
        trade.npv(&held)?
    );
    assert!(trade.npv(&held)?.abs() < 1e-6);
    assert_eq!(
        under(
            &draft
                .clone()
                .with_counterparty(eur_csa)
                .with_csa(Currency::USD)
        ),
        "USD"
    );
    assert_eq!(
        under(
            &draft
                .clone()
                .with_csa(Currency::USD)
                .with_counterparty(eur_csa)
        ),
        "USD-CSA-EUR"
    );
    assert_eq!(
        under(&draft.clone().with_csa(Currency::EUR)),
        under(&draft.clone().with_counterparty(eur_csa))
    );
    println!("the collateral is the last stated");
    Ok(())
}

fn main() -> Result<()> {
    let sofr = template("USD-SOFR-OIS")?;
    let (eur_csa, usd_csa) = who_the_desk_faces()?;
    let (draft, trades) = one_draft(&sofr, &eur_csa, &usd_csa)?;
    let (market, book) = each_on_its_own_curve(trades)?;
    the_master(market, &book, &sofr, &draft, &eur_csa, usd_csa)
}
