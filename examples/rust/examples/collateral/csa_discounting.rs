//! A CSA named by the currency it posts, and what it does to a USD swap, in
//! four steps — the Rust twin of `examples/python/collateral/csa_discounting.py`,
//! step for step on the same verbs.
//!
//! What it is: a collateralised swap is discounted at the rate its collateral
//! earns. A credit support annex (CSA) says what collateral a trade posts: a
//! USD swap whose CSA posts USD cash discounts on the SOFR curve; the same swap
//! under a CSA posting EUR cash discounts on the curve for USD flows funded by
//! EUR collateral, keyed USD-CSA-EUR. The draft carries that choice in one
//! field.
//!
//! Convention: a discount key is `{currency}` for the currency's own
//! collateral and `{currency}-CSA-{collateral}` otherwise. The projection of
//! SOFR does not depend on the CSA: only the discounting does. A collateral
//! choice can be stated three ways (by the currency the CSA posts, by a
//! counterparty whose CSA it is, or by the key itself), and whichever is stated
//! last decides.
//!
//! What it shows:
//! 1. the draft names the key it will discount under, and only when it is not
//!    the family default;
//! 2. three ways to state the CSA give one trade, worth the same;
//! 3. a market without the curve names the key it lacks;
//! 4. struck at par under either CSA the trade is worth nothing, and an
//!    off-par trade is its par spread on each CSA's own annuity.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The USD-under-EUR curve is the SOFR curve under a flat zero
//! spread; the spread and the trade terms are made up for illustration, not a
//! market record.
//!
//! Run:  cargo run -p helixio-examples --example collateral-csa_discounting

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::statics::templates::xccy::CsaSpec;
use helixrs::{
    AnyInstrument, AnyTemplate, CollateralSpec, Counterparty, Currency, Curve, DayCountFraction,
    MarketContext, PricingError, ProductBuilder, Termination, template,
};

// Made-up data for illustration, not a market record: USD flows funded by EUR
// collateral discount 12bp below SOFR, and the desk receives 4.20% on a 10Y.
const CROSS_SPREAD: f64 = -0.0012;
const NOTIONAL: f64 = 25e6;
const FIXED: f64 = 0.0420;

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

/// A 10Y SOFR swap drafted from the close.
fn ten_year(sofr: &AnyTemplate) -> Result<ProductBuilder> {
    Ok(sofr
        .swap(MARKET_DATE)?
        .with_maturity("10Y".parse::<Termination>()?)?)
}

// --- 1. The CSA, named by the currency it posts ----------------------------------
// A USD draft under a USD CSA discounts on the USD curve, the family default,
// so its description says nothing about collateral. Under a EUR or GBP CSA it
// discounts on the USD-under-EUR or USD-under-GBP curve, and says so.
fn named_by_currency(sofr: &AnyTemplate) -> Result<ProductBuilder> {
    let draft = ten_year(sofr)?
        .with_notional(NOTIONAL)
        .with_fixed_rate(FIXED);
    for ccy in ["USD", "EUR", "GBP"] {
        println!(
            "under a {ccy} CSA the draft is {}",
            describe(&draft.clone().with_csa(ccy.parse()?))
        );
    }
    assert_eq!(
        under(&draft.clone().with_csa(Currency::USD)),
        "USD",
        "the own-currency CSA is the default"
    );
    assert_eq!(under(&draft.clone().with_csa(Currency::EUR)), "USD-CSA-EUR");
    assert_eq!(under(&draft.clone().with_csa(Currency::GBP)), "USD-CSA-GBP");
    Ok(draft)
}

// --- 2. Three verbs, one field ---------------------------------------------------
// The market marks the SOFR curve from the close and pins the USD-under-EUR
// curve beside it. The same trade by a CSA's currency, by a counterparty whose
// CSA posts EUR (named by its overnight index, €STR), or by the key itself is
// one trade, worth one value; the own-currency trade reads the other curve. The
// cross curve's discount factors are higher (its rates are lower), so a
// receiver struck above par is worth more under the EUR CSA.
fn one_field(draft: &ProductBuilder) -> Result<(MarketContext, AnyInstrument, AnyInstrument)> {
    let own = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let (sofr_curve, _) = own
        .curve(&"discount(USD)".parse()?)
        .expect("the SOFR curve");
    let cross =
        Curve::clone(&sofr_curve).with_zero_spread(CROSS_SPREAD, DayCountFraction::Act365Fixed)?;
    let market = own.with_discount(
        CollateralSpec::under_csa(Currency::USD, Currency::EUR),
        cross,
    );
    // Example Counterparty Bank, EUR CSA.
    let counterparty = Counterparty::new("EXCB-EUR", CsaSpec::on("EUR-ESTR")?);
    let by_csa = draft.clone().with_csa(Currency::EUR).build()?;
    let by_counterparty = draft.clone().with_counterparty(&counterparty).build()?;
    let by_key = draft
        .clone()
        .with_discount_key("USD-CSA-EUR".parse()?)
        .build()?;
    let plain = draft.clone().build()?;
    for (name, trade) in [
        ("csa", &by_csa),
        ("counterparty", &by_counterparty),
        ("key", &by_key),
        ("own currency", &plain),
    ] {
        println!("  by {name:<13} npv {:>14.2}", trade.npv(&market)?);
    }
    assert_eq!(by_csa.npv(&market)?, by_counterparty.npv(&market)?);
    assert_eq!(by_csa.npv(&market)?, by_key.npv(&market)?);
    let (eur_npv, own_npv) = (by_csa.npv(&market)?, plain.npv(&market)?);
    assert!(
        eur_npv > own_npv && own_npv > 0.0,
        "higher discount factors, more value above par"
    );
    assert_eq!(
        under(
            &draft
                .clone()
                .with_counterparty(&counterparty)
                .with_csa(Currency::USD)
        ),
        "USD",
        "the last stated wins"
    );
    assert_eq!(
        under(
            &draft
                .clone()
                .with_csa(Currency::USD)
                .with_counterparty(&counterparty)
        ),
        "USD-CSA-EUR"
    );
    Ok((market, by_csa, plain))
}

// --- 3. A market without the curve names the key it lacks --------------------------
// A GBP-CSA trade needs USD-CSA-GBP, which this market does not hold. It refuses
// rather than falling back to the SOFR curve, and the refusal names the key, so
// the desk knows exactly which curve to mark.
fn names_the_key(draft: &ProductBuilder, market: &MarketContext) -> Result<()> {
    match draft.clone().with_csa(Currency::GBP).build()?.npv(market) {
        Err(refused @ PricingError::MissingCurve { .. }) => {
            println!("\n{refused}");
            assert!(refused.to_string().contains("USD-CSA-GBP"));
            Ok(())
        }
        other => panic!(
            "a GBP-CSA trade must refuse a market with no USD-under-GBP curve, got {other:?}"
        ),
    }
}

// --- 4. Struck at par under a CSA ----------------------------------------------------
// The par rate is the projected SOFR leg over the fixed annuity, both discounted
// on the CSA's curve. The projection is the same under either CSA and the
// discounting moves both legs together, so the fair rate moves only through
// the weighting of the forwards: a fraction of a basis point. What the CSA
// moves is the value of an off-par trade, which is its par spread times the
// annuity on that CSA's own curve.
fn struck_at_par(
    sofr: &AnyTemplate,
    market: &MarketContext,
    off_par: [&AnyInstrument; 2],
) -> Result<()> {
    let under_eur = ten_year(sofr)?.with_csa(Currency::EUR).at_par(market)?;
    let own_ccy = ten_year(sofr)?.at_par(market)?;
    let (eur_par, own_par) = (under_eur.par_rate(market)?, own_ccy.par_rate(market)?);
    println!(
        "\npar under EUR CSA {:.5}%   own currency {:.5}%",
        eur_par * 100.0,
        own_par * 100.0
    );
    assert!(
        under_eur.npv(market)?.abs() < 1e-6 && own_ccy.npv(market)?.abs() < 1e-6,
        "par is worth nothing"
    );
    assert!((eur_par - own_par).abs() < 1e-4, "within a basis point");
    for trade in off_par {
        let rows = trade.cashflow_records(market)?;
        let (kinds, pvs) = (
            rows["kind"].text().expect("text"),
            rows["pv"].numbers().expect("numbers"),
        );
        let annuity = (0..rows.len())
            .filter(|&i| kinds[i] == "Fixed")
            .map(|i| pvs[i])
            .sum::<f64>()
            / FIXED;
        assert!(
            (trade.npv(market)? - (FIXED - trade.par_rate(market)?) * annuity).abs() < 1e-3,
            "par spread on the annuity"
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    let sofr = template("USD-SOFR-OIS")?;
    let draft = named_by_currency(&sofr)?;
    let (market, by_csa, plain) = one_field(&draft)?;
    names_the_key(&draft, &market)?;
    struck_at_par(&sofr, &market, [&by_csa, &plain])
}
