//! `fixings_needed` reports exactly the prints a valuation refuses without.
//!
//! The pricer draws three lines at a reset's date against the valuation date
//! (`FixingsView::observe`): before it the print is required, on it the print
//! is read when published and projected otherwise, after it nothing is read.
//! The report follows the first line only — a same-day reset is not "needed"
//! by anything — and does so in every arm: an overnight strip, a term-index
//! coupon, an overnight future and a cash-settled forward's settlement fixing.

use crate::common::d;
use std::collections::BTreeSet;
use std::sync::Arc;

use helixrs::statics::templates::{AnyTemplate, registry};
use helixrs::{
    AnyInstrument, CollateralSpec, Currency, CurrencyPair, Curve, DayCountFraction, FixingStore,
    FxForward, FxRates, MarketContext, PiecewiseDiscount, RateFuture, ZeroCouponSwap,
    hull_white_mean_reversion_label, hull_white_sigma_label, npv, swap_builder_on_index,
};
use jiff::civil::Date;

fn ccy(code: &str) -> Currency {
    code.parse().expect("a currency")
}

/// A flat continuously-compounded curve referenced at `valuation`.
fn flat(valuation: Date, zero: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [5, 10, 30]
        .into_iter()
        .map(|years| {
            let date = valuation + jiff::Span::new().years(years);
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation, date);
            (date, (-zero * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation, &pillars).expect("a flat curve"),
    ))
}

/// A SOFR swap traded the previous Thursday and effective Monday 28 September
/// 2026, marked at the Thursday 1 October close.
fn sofr_swap_started_this_week() -> AnyInstrument {
    swap_builder_on_index(d(2026, 9, 28), d(2031, 9, 28), "USD-SOFR")
        .expect("a registered index")
        .with_notional(50_000_000.0)
        .with_fixed_rate(0.0466)
        .build()
        .expect("a complete swap")
}

fn usd_market(asof: Date, fixings: FixingStore) -> MarketContext {
    let curve = flat(asof, 0.039);
    MarketContext::new(asof)
        .with_discount(CollateralSpec::Currency(ccy("USD")), curve.clone())
        .with_projection("USD-SOFR", curve)
        .with_fixings(fixings)
}

/// The dates a valuation on `market` refuses without, found by letting it
/// refuse: each `MissingFixing` is published at an arbitrary level and the
/// valuation tried again, until it prices. Any other error fails the test.
fn dates_refused(instrument: &AnyInstrument, market: &MarketContext) -> BTreeSet<(String, Date)> {
    let mut published: Vec<(String, Date, f64)> = Vec::new();
    loop {
        let observations: Vec<(&str, Date, f64)> = published
            .iter()
            .map(|(i, date, v)| (i.as_str(), *date, *v))
            .collect();
        let store = FixingStore::from_observations(&observations).expect("well formed");
        let candidate = market.clone().with_fixings(store);
        match npv(&candidate, std::slice::from_ref(instrument)) {
            Ok(_) => break,
            Err(err) => {
                let (kind, key) = err
                    .missing_input()
                    .unwrap_or_else(|| panic!("a refusal that is not a missing input: {err}"));
                assert_eq!(
                    kind, "fixing",
                    "a missing input that is not a fixing: {key}"
                );
                let (index, date) = key.split_once('@').expect("index@date");
                let date = date.parse::<Date>().expect("an ISO date");
                assert!(
                    !published.iter().any(|(i, dt, _)| i == index && *dt == date),
                    "the valuation asked twice for {key}"
                );
                published.push((index.to_owned(), date, 0.03));
            }
        }
    }
    published
        .into_iter()
        .map(|(i, date, _)| (i, date))
        .collect()
}

fn as_set(rows: Vec<(String, Date)>) -> BTreeSet<(String, Date)> {
    rows.into_iter().collect()
}

#[test]
fn an_overnight_strip_started_this_week_reports_each_day_but_today() {
    let swap = sofr_swap_started_this_week();
    let asof = d(2026, 10, 1);
    let reported = swap.fixings_needed(asof);
    assert_eq!(
        reported,
        [d(2026, 9, 28), d(2026, 9, 29), d(2026, 9, 30)]
            .into_iter()
            .map(|date| ("USD-SOFR".to_owned(), date))
            .collect::<Vec<_>>()
    );
    // A store holding exactly those three prints values it; one short refuses
    // naming the day it lacks.
    let prints: Vec<(&str, Date, f64)> = reported
        .iter()
        .map(|(i, date)| (i.as_str(), *date, 0.039))
        .collect();
    let market = usd_market(
        asof,
        FixingStore::from_observations(&prints).expect("well formed"),
    );
    npv(&market, std::slice::from_ref(&swap)).expect("three prints are enough");
    let short = usd_market(
        asof,
        FixingStore::from_observations(&prints[1..]).expect("well formed"),
    );
    let err = npv(&short, std::slice::from_ref(&swap)).expect_err("28 September is required");
    assert_eq!(
        err.missing_input(),
        Some(("fixing", "USD-SOFR@2026-09-28".to_owned()))
    );
}

#[test]
fn a_same_day_reset_is_read_when_published_and_never_required() {
    // Effective today: every observation is dated today or later, so nothing
    // is reported and the swap prices on an empty store — and reading the
    // print once it is out moves the value.
    let today = d(2026, 9, 28);
    let swap = sofr_swap_started_this_week();
    assert!(swap.fixings_needed(today).is_empty());
    let projected = npv(
        &usd_market(today, FixingStore::new()),
        std::slice::from_ref(&swap),
    )
    .expect("today's print is projected");
    let printed = npv(
        &usd_market(
            today,
            FixingStore::from_observations(&[("USD-SOFR", today, 0.25)]).expect("well formed"),
        ),
        std::slice::from_ref(&swap),
    )
    .expect("today's print is read");
    assert_ne!(projected, printed);
}

#[test]
fn a_reset_after_the_valuation_date_is_not_reported() {
    let swap = sofr_swap_started_this_week();
    assert!(swap.fixings_needed(d(2026, 9, 21)).is_empty());
}

#[test]
fn the_report_and_the_refusal_agree_for_every_reset_bearing_kind() {
    // --- an overnight swap ------------------------------------------------
    let asof = d(2026, 10, 1);
    let ois = sofr_swap_started_this_week();
    let ois_market = usd_market(asof, FixingStore::new());
    assert_eq!(
        dates_refused(&ois, &ois_market),
        as_set(ois.fixings_needed(asof))
    );

    // --- a term-index swap, two coupons into its life -----------------------
    let eur_asof = d(2026, 8, 3);
    let ibor = swap_builder_on_index(d(2026, 1, 15), d(2028, 1, 15), "EUR-EURIBOR-3M")
        .expect("a registered index")
        .with_notional(1_000_000.0)
        .with_fixed_rate(0.03)
        .build()
        .expect("a complete swap");
    let eur = flat(eur_asof, 0.02);
    let ibor_market = MarketContext::new(eur_asof)
        .with_discount(CollateralSpec::Currency(ccy("EUR")), eur.clone())
        .with_projection("EUR-EURIBOR-3M", eur);
    let needed = ibor.fixings_needed(eur_asof);
    // Two coupons have paid (15 April, 15 July): their January and April
    // resets are not read, so only the current coupon's July reset is needed.
    assert_eq!(needed, vec![("EUR-EURIBOR-3M".to_owned(), d(2026, 7, 13))]);
    assert_eq!(dates_refused(&ibor, &ibor_market), as_set(needed));

    // --- an overnight future in its contract month ----------------------------
    let fut_asof = d(2026, 7, 15);
    let AnyTemplate::Future(t) = registry::lookup("USD-SOFR-1M-FUT").expect("registered") else {
        panic!("a future template")
    };
    let future = AnyInstrument::RateFuture(
        RateFuture::for_contract(&t, 2026, 7, 1.0, 96.0).expect("a listed month"),
    );
    let fut_market = usd_market(fut_asof, FixingStore::new())
        .with_pinned_input(hull_white_mean_reversion_label(ccy("USD")), 0.03)
        .with_pinned_input(hull_white_sigma_label(ccy("USD")), 0.01);
    let needed = future.fixings_needed(fut_asof);
    assert!(!needed.is_empty(), "the contract month has started");
    assert!(
        !needed.iter().any(|(_, date)| *date == fut_asof),
        "the as-of day is read when published, never required"
    );
    assert_eq!(dates_refused(&future, &fut_market), as_set(needed));

    // --- a cash-settled forward whose fixing has passed -------------------------
    let ndf = AnyInstrument::FxForward(
        FxForward::new(ccy("EUR"), ccy("USD"), 1_000_000.0, 1.10, d(2026, 10, 2))
            .cash_settled("FX-EURUSD", d(2026, 9, 30), ccy("USD"))
            .expect("USD is in the pair"),
    );
    let ndf_market = MarketContext::new(asof)
        .with_discount(CollateralSpec::Currency(ccy("USD")), flat(asof, 0.039))
        .with_discount(
            CollateralSpec::under_csa(ccy("EUR"), ccy("USD")),
            flat(asof, 0.02),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(ccy("EUR"), ccy("USD")), 1.165)])
                .expect("well formed"),
        );
    assert_eq!(
        ndf.fixings_needed(asof),
        vec![("FX-EURUSD".to_owned(), d(2026, 9, 30))]
    );
    assert_eq!(
        dates_refused(&ndf, &ndf_market),
        as_set(ndf.fixings_needed(asof))
    );
    // Fixing today: optional, so nothing is reported and nothing refuses.
    let fixes_today = AnyInstrument::FxForward(
        FxForward::new(ccy("EUR"), ccy("USD"), 1_000_000.0, 1.10, d(2026, 10, 5))
            .cash_settled("FX-EURUSD", asof, ccy("USD"))
            .expect("USD is in the pair"),
    );
    assert!(fixes_today.fixings_needed(asof).is_empty());
    assert!(dates_refused(&fixes_today, &ndf_market).is_empty());
}

#[test]
fn a_zero_coupon_leg_keeps_every_past_reset_until_it_pays() {
    // A compounding zero-coupon swap pays once, at maturity, the growth of
    // every reset — so two years in, every reset behind the valuation is still
    // read and required, and the day after the payment none is.
    let AnyTemplate::Zcs(t) = registry::lookup("EUR-EURIBOR-3M-ZCS").expect("registered") else {
        panic!("a zero-coupon template")
    };
    let zcs = AnyInstrument::Zcs(Box::new(ZeroCouponSwap::between(
        &t,
        d(2024, 1, 15),
        d(2029, 1, 15),
        1_000_000.0,
        0.03,
    )));
    let asof = d(2026, 7, 1);
    let eur = flat(asof, 0.02);
    let market = MarketContext::new(asof)
        .with_discount(CollateralSpec::Currency(ccy("EUR")), eur.clone())
        .with_projection("EUR-EURIBOR-3M", eur);
    let past_resets: BTreeSet<(String, Date)> = zcs
        .legs()
        .unwrap_or_default()
        .iter()
        .flat_map(|leg| leg.coupons().iter())
        .filter_map(|c| c.fixing_date().filter(|reset| *reset < asof))
        .map(|reset| ("EUR-EURIBOR-3M".to_owned(), reset))
        .collect();
    assert!(
        past_resets.len() >= 9,
        "{} resets in two and a half years",
        past_resets.len()
    );
    assert_eq!(as_set(zcs.fixings_needed(asof)), past_resets);
    assert_eq!(dates_refused(&zcs, &market), past_resets);

    let after_payment = d(2029, 1, 22);
    assert!(zcs.fixings_needed(after_payment).is_empty());
}
