//! A counterparty's CSA decides a trade's discount key: three USD swaps facing
//! three counterparties declare three keys, a book of them values each on its
//! own curve, and the draft's collateral is the last stated.

use crate::common::{d, usd};
use helixrs::statics::templates::xccy::CsaSpec;
use helixrs::{
    AnyInstrument, Book, CollateralSpec, Counterparties, Counterparty, Currency, Curve,
    MarketContext, PiecewiseDiscount, PricingError, PricingRiskFactors, template,
};
use jiff::civil::Date;

fn valuation() -> Date {
    d(2026, 3, 2)
}

fn flat(zero: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2031, 3, 2), d(2041, 3, 2)]
        .into_iter()
        .map(|date| {
            let tau = f64::from((date - valuation()).get_days()) / 365.0;
            (date, (-zero * tau).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).unwrap())
}

fn megabank() -> Counterparty {
    Counterparty::new("MEGABANK", CsaSpec::on("EUR-ESTR").unwrap())
}

fn acme() -> Counterparty {
    Counterparty::new("ACME", CsaSpec::on("USD-SOFR").unwrap())
}

fn swap(counterparty: Option<&Counterparty>) -> AnyInstrument {
    let draft = template("USD-SOFR-OIS")
        .unwrap()
        .swap(valuation())
        .unwrap()
        .with_fixed_rate(0.03);
    match counterparty {
        Some(c) => draft.with_counterparty(c),
        None => draft,
    }
    .build()
    .unwrap()
}

fn discount_key(instrument: &AnyInstrument) -> String {
    instrument.risk_factors().unwrap().discount.to_string()
}

#[test]
fn three_usd_swaps_three_discount_keys_each_on_its_own_curve() {
    let under_eur = swap(Some(&megabank()));
    let under_usd = swap(Some(&acme()));
    let plain = swap(None);
    assert_eq!(discount_key(&under_eur), "USD-CSA-EUR");
    assert_eq!(discount_key(&under_usd), "USD");
    assert_eq!(discount_key(&plain), "USD");

    // The USD curve alone: the cross-collateralised swap is refused by its key.
    let own = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), flat(0.04))
        .with_projection("USD-SOFR", flat(0.04));
    let refused = under_eur
        .npv(&own)
        .expect_err("no USD-CSA-EUR curve is pinned");
    assert!(
        matches!(refused, PricingError::MissingCurve { .. }),
        "{refused:?}"
    );
    assert!(refused.to_string().contains("USD-CSA-EUR"), "{refused}");

    // With the cross curve pinned, the book values and each swap reads its own.
    let market = own.with_discount(
        CollateralSpec::under_csa(usd(), "EUR".parse().unwrap()),
        flat(0.035),
    );
    let book = Book::new()
        .add("MEGABANK-5Y", under_eur.clone(), 1.0)
        .add("ACME-5Y", under_usd.clone(), 1.0)
        .add("HOUSE-5Y", plain.clone(), 1.0);
    let total = book.npv_on(&market).expect("values");
    let each: f64 = [&under_eur, &under_usd, &plain]
        .iter()
        .map(|i| i.npv(&market).unwrap())
        .sum();
    assert!((total - each).abs() < 1e-9);
    assert_eq!(under_usd.npv(&market).unwrap(), plain.npv(&market).unwrap());
    assert!(
        (under_eur.npv(&market).unwrap() - plain.npv(&market).unwrap()).abs() > 1.0,
        "the EUR-CSA swap discounts on the lower curve"
    );
}

#[test]
fn the_later_statement_wins() {
    let own = CollateralSpec::Currency(usd());
    let base = template("USD-SOFR-OIS")
        .unwrap()
        .swap(valuation())
        .unwrap()
        .with_fixed_rate(0.03);
    let explicit_last = base
        .clone()
        .with_counterparty(&megabank())
        .with_discount_key(own.clone())
        .build()
        .unwrap();
    let counterparty_last = base
        .with_discount_key(own)
        .with_counterparty(&megabank())
        .build()
        .unwrap();
    assert_eq!(discount_key(&explicit_last), "USD");
    assert_eq!(discount_key(&counterparty_last), "USD-CSA-EUR");
}

#[test]
fn a_csa_is_named_by_the_currency_it_posts() {
    let base = template("USD-SOFR-OIS")
        .unwrap()
        .swap(valuation())
        .unwrap()
        .with_fixed_rate(0.03);
    let eur: Currency = "EUR".parse().unwrap();
    let under_eur = base.clone().with_csa(eur).build().unwrap();
    let under_usd = base.clone().with_csa(usd()).build().unwrap();
    assert_eq!(discount_key(&under_eur), "USD-CSA-EUR");
    assert_eq!(discount_key(&under_usd), "USD");
    // The same key a counterparty under that CSA gives, and the same trade.
    assert_eq!(under_eur, swap(Some(&megabank())));
    assert_eq!(
        discount_key(
            &base
                .with_counterparty(&megabank())
                .with_csa(usd())
                .build()
                .unwrap()
        ),
        "USD"
    );
}

#[test]
fn the_draft_reports_its_collateral() {
    let draft = template("USD-SOFR-OIS").unwrap().swap(valuation()).unwrap();
    let term = |b: &helixrs::ProductBuilder| {
        b.terms()
            .into_iter()
            .find(|(n, _)| *n == "collateral")
            .map(|(_, v)| v)
            .unwrap()
    };
    assert_eq!(term(&draft), "USD");
    assert_eq!(
        term(&draft.clone().with_counterparty(&megabank())),
        "USD-CSA-EUR"
    );
}

#[test]
fn a_market_carries_a_master_by_choice() {
    let bare = MarketContext::new(valuation());
    assert!(bare.try_counterparty("ACME").is_none());
    let market = bare
        .clone()
        .with_counterparties(Counterparties::new().with(acme()).with(megabank()));
    assert_eq!(
        market
            .try_counterparty("ACME")
            .unwrap()
            .collateral_currency(),
        "USD"
    );
    assert_eq!(
        market
            .try_counterparty("MEGABANK")
            .unwrap()
            .collateral_for(usd())
            .to_string(),
        "USD-CSA-EUR"
    );
    assert!(market.try_counterparty("NOBODY").is_none());
    // A master is reference data: the two markets compare equal.
    assert_eq!(bare, market);
    // Resolving through the market and handing the value to the draft.
    let facing = market.try_counterparty("MEGABANK").unwrap();
    let instrument = swap(Some(facing));
    assert_eq!(discount_key(&instrument), "USD-CSA-EUR");
}
