//! Every NDCCS row, and a non-deliverable cross-currency swap built on one:
//! its reference leg settling in USD — coupons on EMTA-ISDA MP8's period-end
//! timeline, the final exchange at its own fixing, an opted-in initial
//! exchange at the deal rate — valued, quoted and tabled in USD.
//!
//! The tests cover the rows and their sourcing, then the product.

use crate::common::d;
use std::sync::Arc;

use helixrs::cashflows::coupons::AnyCoupon;
use helixrs::cashflows::legs::Conversion;
use helixrs::instruments::Product;
use helixrs::statics::calendars::center;
use helixrs::statics::conventions::BusinessDayConvention;
use helixrs::statics::templates::nds::FxSource;
use helixrs::statics::templates::registry::lookup;
use helixrs::statics::templates::xccy::{
    Deliverability, FixingAnchor, NotionalExchange, XccyLegSide, XccySwapTemplate,
};
use helixrs::{
    AnyInstrument, AnyTemplate, CollateralSpec, CrossCurrencyError, CrossCurrencySwap,
    CurrencyPair, Curve, DayCountFraction, FixingStore, FxRates, MarketContext, PiecewiseDiscount,
    YieldCurve,
};
use jiff::civil::Date;

fn valuation() -> Date {
    d(2026, 10, 6)
}
fn effective() -> Date {
    d(2026, 10, 8)
}
fn termination() -> Date {
    d(2028, 10, 8)
}

fn template(code: &str) -> XccySwapTemplate {
    match lookup(code) {
        Some(AnyTemplate::Xccy(t)) => t,
        _ => panic!("{code} is not a cross-currency template"),
    }
}

/// `notional` of the quoted leg's currency at `fx_rate` other-leg units per
/// quoted unit, the quoted leg at `rate`.
fn swap_on(t: &XccySwapTemplate, notional: f64, fx_rate: f64, rate: f64) -> CrossCurrencySwap {
    CrossCurrencySwap::from_template(t, effective(), termination(), notional, fx_rate, rate)
        .expect("builds")
}

fn flat(as_of: Date, z: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2036, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(as_of, date);
            (date, (-z * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(as_of, &pillars).expect("flat"),
    ))
}

/// USD discounting and SOFR, the local currency under USD collateral, the
/// local index (when there is one), the USD/local spot and any fixings.
fn market(
    as_of: Date,
    local: &str,
    index: Option<&str>,
    spot: f64,
    fixings: &[(&str, Date, f64)],
) -> MarketContext {
    let usd: helixrs::Currency = "USD".parse().expect("usd");
    let loc: helixrs::Currency = local.parse().expect("local");
    let mut m = MarketContext::new(as_of)
        .with_discount(CollateralSpec::Currency(usd), flat(as_of, 0.042))
        .with_discount(CollateralSpec::under_csa(loc, usd), flat(as_of, 0.061))
        .with_projection("USD-SOFR", flat(as_of, 0.042))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(usd, loc), spot)]).expect("quotes"),
        );
    if let Some(index) = index {
        m = m.with_projection(index, flat(as_of, 0.105));
    }
    if !fixings.is_empty() {
        m = m.with_fixings(FixingStore::from_observations(fixings).expect("fixings"));
    }
    m
}

fn npv(swap: &CrossCurrencySwap, m: &MarketContext) -> f64 {
    AnyInstrument::CrossCurrency(Box::new(swap.clone()))
        .npv(m)
        .expect("prices")
}

fn accruing(leg: &helixrs::cashflows::legs::Leg) -> Vec<&AnyCoupon> {
    leg.coupons()
        .iter()
        .filter(|c| !matches!(c, AnyCoupon::Redemption(_)))
        .collect()
}

// --- the rows -------------------------------------------------------------------

#[test]
fn every_row_settles_in_usd_on_its_ndf_template() {
    for (code, em, ndf, quoted) in [
        ("CLP-USD-NDCCS", "CLP", "CLP-USD-NDF", "CLP"),
        ("COP-USD-NDCCS", "COP", "COP-USD-NDF", "COP"),
        ("ARS-USD-NDCCS", "ARS", "ARS-USD-NDF", "ARS"),
        ("PEN-USD-NDCCS", "PEN", "PEN-USD-NDF", "PEN"),
        ("INR-USD-NDCCS", "INR", "INR-USD-NDF", "INR"),
        ("USD-BRL-ZERO", "BRL", "BRL-USD-NDF", "USD"),
    ] {
        let t = template(code);
        let Deliverability::NonDeliverable { settlement, .. } = &t.deliverability else {
            panic!("{code} is non-deliverable")
        };
        assert_eq!(settlement, "USD", "{code}");
        // The EM leg carries the source; the USD leg pays deliverably.
        let em_side = t.side_in(em).expect("an EM leg");
        let fx = t.leg(em_side).fx.as_ref().expect("the EM leg converts");
        assert_eq!(fx.source, FxSource::Ndf(ndf), "{code}");
        assert_eq!(fx.source.terms().settlement.code(), "USD", "{code}");
        let usd_side = t.side_in("USD").expect("a USD leg");
        assert!(t.leg(usd_side).fx.is_none(), "{code}");
        assert_eq!(t.leg(t.quoted_spread_leg).currency, quoted, "{code}");
        assert_eq!(t.notional_exchange, NotionalExchange::AtEnd, "{code}");
    }
    // The five coupon-paying rows quote the EM fixed leg against SOFR flat.
    for code in [
        "CLP-USD-NDCCS",
        "COP-USD-NDCCS",
        "ARS-USD-NDCCS",
        "PEN-USD-NDCCS",
        "INR-USD-NDCCS",
    ] {
        let t = template(code);
        assert_eq!(t.quoted_spread_leg, XccyLegSide::Leg1, "{code}");
        assert_eq!(t.leg2.index_code, "USD-SOFR", "{code}");
        assert_eq!(t.leg2.day_count, DayCountFraction::Act360, "{code}");
        assert_eq!(t.leg2.frequency, t.leg1.frequency, "{code}");
        assert!(matches!(
            t.deliverability,
            Deliverability::NonDeliverable {
                coupon_anchor: FixingAnchor::PeriodEnd,
                ..
            }
        ));
    }
}

#[test]
fn the_sofr_leg_follows_mp8() {
    let swap = swap_on(&template("CLP-USD-NDCCS"), 9.5e9, 1.0 / 950.0, 0.06);
    let calendar = center("CLSA,USNY");
    let usd = &swap.pay;
    assert_eq!(usd.currency.code(), "USD");
    assert_eq!(usd.index.as_deref(), Some("USD-SOFR"));
    for coupon in accruing(&usd.coupons) {
        let end = coupon.accrual_end().expect("an accrual");
        assert_eq!(coupon.payment_date(), calendar.add_business_days(end, 2));
    }
    let exchanges = usd.coupons.exchanges();
    assert_eq!(exchanges.len(), 1, "a final exchange alone");
    assert_eq!(
        exchanges[0].0,
        calendar.adjust(termination(), BusinessDayConvention::ModifiedFollowing)
    );
}

#[test]
fn an_em_coupon_fixes_before_its_period_end() {
    let swap = swap_on(&template("CLP-USD-NDCCS"), 9.5e9, 1.0 / 950.0, 0.06);
    let clp = &swap.recv.coupons;
    let nd = clp.non_deliverable().expect("CLP settles in USD");
    assert_eq!(nd.fx_index, "FX-USDCLP".into());
    let calendar = center("CLSA,USNY");
    let before = |date| {
        let anchored = calendar.adjust(date, BusinessDayConvention::Preceding);
        calendar.add_business_days(anchored, -2)
    };
    assert_eq!(nd.conversions.len(), clp.coupons().len());
    for (coupon, how) in clp.coupons().iter().zip(&nd.conversions) {
        let Conversion::Fixing { fixing, value } = *how else {
            panic!("no agreed rate without an initial exchange")
        };
        if let AnyCoupon::Redemption(r) = coupon {
            // The final exchange fixes two days before it pays, on it.
            assert_eq!((fixing, value), (before(r.payment_date), r.payment_date));
        } else {
            let end = coupon.accrual_end().expect("an accrual");
            assert_eq!((fixing, value), (before(end), end));
            assert_eq!(coupon.payment_date(), calendar.add_business_days(end, 2));
        }
    }
}

#[test]
fn the_market_default_exchanges_once() {
    let swap = swap_on(&template("COP-USD-NDCCS"), 4.0e9, 1.0 / 4_000.0, 0.09);
    for leg in [&swap.recv, &swap.pay] {
        let exchanges = leg.coupons.exchanges();
        assert_eq!(exchanges.len(), 1, "{}", leg.currency);
        assert!(exchanges[0].1 > 0.0, "the notional comes back");
    }
    let cop = &swap.recv.coupons;
    let nd = cop.non_deliverable().expect("COP settles in USD");
    assert_eq!(nd.fx_index, "FX-USDCOP".into());
    let Some(Conversion::Fixing { fixing, value }) = nd.conversions.last().copied() else {
        panic!("the final exchange fixes")
    };
    let pays = cop.exchanges()[0].0;
    assert_eq!(value, pays);
    assert_eq!(fixing, center("COBO,USNY").add_business_days(pays, -2));
}

#[test]
fn an_opted_in_initial_exchange_nets_to_zero() {
    let t = template("COP-USD-NDCCS");
    let with = t.clone().with_initial_exchange(true).expect("switches");
    // 10,000M COP at 4,000 COP per USD: 2.5M USD.
    let swap = swap_on(&with, 1.0e10, 1.0 / 4_000.0, 0.09);
    let cop = &swap.recv.coupons;
    let nd = cop.non_deliverable().expect("COP settles in USD");
    assert_eq!(nd.conversions[0], Conversion::Agreed(4_000.0));
    assert_eq!(cop.exchanges()[0], (effective(), -1.0e10));
    let usd_initial = swap.pay.coupons.exchanges()[0];
    assert!((usd_initial.1 + 2.5e6).abs() < 1e-6);
    // Worth exactly what the swap without them is, at any spot.
    let without = swap_on(&t, 1.0e10, 1.0 / 4_000.0, 0.09);
    for spot in [3_800.0, 4_000.0, 4_300.0] {
        let m = market(valuation(), "COP", None, spot, &[]);
        let (a, b) = (npv(&swap, &m), npv(&without, &m));
        assert!((a - b).abs() < 1e-6, "spot {spot}: {a} vs {b}");
    }
    // An agreed rate is no fixing.
    let needed = AnyInstrument::CrossCurrency(Box::new(swap)).fixings_needed(d(2026, 10, 9));
    assert!(
        needed.iter().all(|(index, _)| index != "FX-USDCOP"),
        "{needed:?}"
    );
}

#[test]
fn a_resetting_ndccs_is_refused() {
    let t = template("CLP-USD-NDCCS").with_resetting_leg(Some(XccyLegSide::Leg2));
    let err = CrossCurrencySwap::from_template(&t, effective(), termination(), 1.0, 1.0, 0.06)
        .expect_err("refused");
    assert_eq!(
        err,
        CrossCurrencyError::ResettingNonDeliverable {
            template: "CLP-USD-NDCCS".to_owned()
        }
    );
    assert!(err.to_string().contains("CLP-USD-NDCCS"));
    // Nor can a resetting template switch its initial exchange.
    assert!(t.with_initial_exchange(true).is_err());
}

#[test]
fn a_ndccs_reports_and_values_in_usd_from_either_side() {
    let swap = swap_on(&template("CLP-USD-NDCCS"), 9.5e9, 1.0 / 950.0, 0.06);
    let m = market(valuation(), "CLP", None, 950.0, &[]);
    let reversed = swap.clone().reversed();
    assert_eq!(swap.currency().code(), "USD");
    assert_eq!(reversed.currency().code(), "USD");
    let (a, b) = (npv(&swap, &m), npv(&reversed, &m));
    assert!((a + b).abs() < 1e-6, "{a} vs {b}");
    assert!(
        a.abs() > 1.0,
        "a 6% CLP coupon against a 6.1% curve is worth something"
    );
}

// --- USD-BRL-ZERO ---------------------------------------------------------------

#[test]
fn the_brl_leg_compounds_cdi_on_bus252() {
    let swap = swap_on(&template("USD-BRL-ZERO"), 1.0e7, 5.4, 0.055);
    let brl = &swap.pay;
    assert_eq!(brl.index.as_deref(), Some("BRL-CDI"));
    let coupons = accruing(&brl.coupons);
    assert_eq!(coupons.len(), 1);
    let AnyCoupon::Overnight(cdi) = coupons[0] else {
        panic!("a CDI leg compounds overnight")
    };
    assert_eq!(cdi.day_count, DayCountFraction::Bus252);
    // On a flat CDI curve the compounded growth telescopes into the curve's
    // own discount ratio over the life, so the swap is, by hand: the USD
    // fixed coupon and notional, less the BRL coupon and notional converted
    // at the parity forward for their payment date.
    let m = market(valuation(), "BRL", Some("BRL-CDI"), 5.4, &[]);
    let df = |z: f64, date: Date| {
        flat(valuation(), z)
            .view::<f64>()
            .discount(date)
            .expect("df")
    };
    let (start, end) = (
        coupons[0].accrual_start().expect("start"),
        coupons[0].accrual_end().expect("end"),
    );
    let growth = df(0.105, start) / df(0.105, end);
    let pays = cdi.payment_date;
    let brl_notional = 5.4e7;
    // The quote settles at spot: today's rate carries it through the BRL
    // curve under dollar collateral and the dollar curve.
    let (usd_ccy, brl_ccy) = (
        "USD".parse::<helixrs::Currency>().unwrap(),
        "BRL".parse::<helixrs::Currency>().unwrap(),
    );
    let settle = m
        .fx_settlement(helixrs::CurrencyPair::new(usd_ccy, brl_ccy))
        .expect("a dated quote");
    let today = 5.4 * df(0.061, settle) / df(0.042, settle);
    let converted = (brl_notional * (growth - 1.0) + brl_notional) * df(0.061, pays) / today;
    let usd_coupon = accruing(&swap.recv.coupons)[0];
    let usd = 1.0e7 * 0.055 * usd_coupon.year_fraction() * df(0.042, usd_coupon.payment_date())
        + 1.0e7 * df(0.042, swap.recv.coupons.exchanges()[0].0);
    let value = npv(&swap, &m);
    assert!(
        (value - (usd - converted)).abs() < 1e-6 * 1.0e7,
        "{value} vs {}",
        usd - converted
    );
    // It converts at BRL09, two Brazil-and-New-York days before payment.
    let nd = brl.coupons.non_deliverable().expect("BRL settles in USD");
    let Conversion::Fixing { fixing, .. } = nd.conversions[0] else {
        panic!("a fixing")
    };
    assert_eq!(
        fixing,
        center("BRBD,USNY").add_business_days(cdi.payment_date, -2)
    );
}

#[test]
fn the_cupom_cambial_is_the_par_rate() {
    let swap = swap_on(&template("USD-BRL-ZERO"), 1.0e7, 5.4, 0.055);
    let m = market(valuation(), "BRL", Some("BRL-CDI"), 5.4, &[]);
    let any = AnyInstrument::CrossCurrency(Box::new(swap));
    let par = any.par_rate(&m).expect("a par rate");
    let at_par = any.restruck_at_rate(par).expect("restrikes");
    let value = at_par.npv(&m).expect("prices");
    assert!(value.abs() < 1e-6 * 1.0e7, "{value} at par {par}");
}

// --- quoting, fixings, records --------------------------------------------------

#[test]
fn an_inr_ndccs_at_par_is_worth_nothing() {
    let swap = swap_on(&template("INR-USD-NDCCS"), 8.8e8, 1.0 / 88.0, 0.065);
    let m = market(valuation(), "INR", None, 88.0, &[]);
    let any = AnyInstrument::CrossCurrency(Box::new(swap));
    let par = any.par_rate(&m).expect("a par rate");
    let value = any
        .restruck_at_rate(par)
        .expect("restrikes")
        .npv(&m)
        .expect("prices");
    // 1e-6 per unit of USD notional (10M).
    assert!(value.abs() < 1e-6 * 1.0e7, "{value} at par {par}");
    assert!(
        any.par_spread(&m).is_err(),
        "a fixed quoted leg quotes no spread"
    );
}

#[test]
fn seasoned_fixings_are_listed_and_tabled() {
    let swap = swap_on(&template("CLP-USD-NDCCS"), 9.5e9, 1.0 / 950.0, 0.06);
    let nd = swap
        .recv
        .coupons
        .non_deliverable()
        .expect("CLP converts")
        .clone();
    let first = accruing(&swap.recv.coupons)[0];
    let Conversion::Fixing { fixing, .. } = nd.conversions[0] else {
        panic!("a fixing")
    };
    // Between the first coupon's fixing and its payment.
    let as_of = center("CLSA,USNY").add_business_days(fixing, 1);
    assert!(as_of < first.payment_date());
    let any = AnyInstrument::CrossCurrency(Box::new(swap));
    let needed = any.fixings_needed(as_of);
    assert!(
        needed.contains(&("FX-USDCLP".to_owned(), fixing)),
        "{needed:?}"
    );
    // Every past fixing the valuation reads: the FX print and SOFR's.
    let printed: Vec<(&str, Date, f64)> = needed
        .iter()
        .map(|(index, date)| {
            let value = if index == "FX-USDCLP" { 975.0 } else { 0.043 };
            (index.as_str(), *date, value)
        })
        .collect();
    let m = market(as_of, "CLP", None, 950.0, &printed);
    let value = any.npv(&m).expect("prices");
    let table = any.cashflow_records(&m).expect("an NDCCS tables");
    let pv: f64 = table["pv"].numbers().expect("numbers").iter().sum();
    assert!((pv - value).abs() < 1e-6, "{pv} vs {value}");
    // The seasoned coupon converts at the print, not the forward.
    let fx_dates = table["fx_fixing_date"].dates().expect("dates");
    assert!(fx_dates.contains(&Some(fixing)));
    let at_another_print = market(
        as_of,
        "CLP",
        None,
        950.0,
        &printed
            .iter()
            .map(|&(i, date, v)| (i, date, if i == "FX-USDCLP" { 1_000.0 } else { v }))
            .collect::<Vec<_>>(),
    );
    assert!((any.npv(&at_another_print).expect("prices") - value).abs() > 1.0);
}

#[test]
fn a_ndccs_prices_as_its_deliverable_twin_until_something_prints() {
    let t = template("CLP-USD-NDCCS");
    let mut nd = swap_on(&t, 9.5e9, 1.0 / 950.0, 0.06);
    // Move every value date onto its payment date.
    let leg = nd.recv.coupons.clone();
    let mut terms = leg.non_deliverable().expect("converts").clone();
    for (how, pays) in terms.conversions.iter_mut().zip(leg.payment_dates()) {
        if let Conversion::Fixing { value, .. } = how {
            *value = pays;
        }
    }
    let original = nd.clone();
    nd.recv.coupons = leg.with_non_deliverable(terms).expect("still valid");
    let mut deliverable = t.clone();
    deliverable.deliverability = Deliverability::Deliverable;
    let twin = swap_on(&deliverable, 9.5e9, 1.0 / 950.0, 0.06);
    assert_eq!(twin.pay.currency.code(), "USD", "pays USD");
    let m = market(valuation(), "CLP", None, 950.0, &[]);
    // The twin values in CLP, its quoted leg's currency; the NDCCS in USD.
    let (usd, clp) = (
        "USD".parse::<helixrs::Currency>().unwrap(),
        "CLP".parse::<helixrs::Currency>().unwrap(),
    );
    let today = m
        .fx_rate_today(helixrs::CurrencyPair::new(usd, clp), usd, usd)
        .expect("a dated quote over held curves");
    let (a, b) = (npv(&nd, &m), npv(&twin, &m) / today);
    assert!((a - b).abs() < 1e-9 * 1.0e7, "{a} vs {b}");
    // The MP8 value dates are what separates the trade from its twin.
    let mp8 = npv(&original, &m);
    assert!((mp8 - b).abs() > 1e-6, "the value-date offset moves it");
}

#[test]
fn a_short_notional_converts_its_exchanges_as_a_long_one_does() {
    let t = template("COP-USD-NDCCS");
    let with = t.clone().with_initial_exchange(true).expect("switches");
    let conversions = |notional: f64| {
        swap_on(&with, notional, 1.0 / 4_000.0, 0.09)
            .recv
            .coupons
            .non_deliverable()
            .expect("COP settles in USD")
            .conversions
            .clone()
    };
    let (long, short) = (conversions(1.0e10), conversions(-1.0e10));
    assert_eq!(short, long);
    assert_eq!(short[0], Conversion::Agreed(4_000.0));
    // An at-end swap keeps its final exchange, short or long.
    let end = |notional: f64| {
        swap_on(&t, notional, 1.0 / 4_000.0, 0.09)
            .recv
            .coupons
            .exchanges()
    };
    let (long_end, short_end) = (end(1.0e10), end(-1.0e10));
    assert_eq!(short_end.len(), 1);
    assert_eq!(short_end[0], (long_end[0].0, -long_end[0].1));
}

#[test]
fn a_non_positive_or_non_finite_agreed_rate_is_refused_when_built() {
    let t = template("CLP-USD-NDCCS");
    for fx_rate in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let err =
            CrossCurrencySwap::from_template(&t, effective(), termination(), 9.5e9, fx_rate, 0.06)
                .expect_err("refused");
        assert!(matches!(err, CrossCurrencyError::FxRate { .. }), "{err:?}");
        assert!(err.to_string().contains(&fx_rate.to_string()), "{err}");
    }
}

/// The market quote, CLP per USD, passed where the swap takes USD per CLP:
/// refused when valued, naming the rate, the market's and the reciprocal.
#[test]
fn an_agreed_rate_inverted_against_the_market_is_refused() {
    let m = market(valuation(), "CLP", None, 950.0, &[]);
    let inverted = swap_on(&template("CLP-USD-NDCCS"), 9.5e9, 950.0, 0.06);
    let err = AnyInstrument::CrossCurrency(Box::new(inverted))
        .npv(&m)
        .expect_err("inverted");
    let text = err.to_string();
    assert!(text.contains("950"), "{text}");
    assert!(text.contains("1.052632e-3"), "{text}");
    assert!(text.contains("did you mean 1/950"), "{text}");
    // The right way round prices.
    let right = swap_on(&template("CLP-USD-NDCCS"), 9.5e9, 1.0 / 950.0, 0.06);
    assert!(npv(&right, &m).is_finite());
}

/// Off the market but plausible, and a seasoned trade in a pair that has moved
/// more than tenfold: neither reads as inverted, so both value.
#[test]
fn an_off_market_or_seasoned_agreed_rate_values() {
    let eur = template("EUR-USD-ESTR-SOFR-BASIS");
    let m = market(valuation(), "EUR", Some("EUR-ESTR"), 1.0 / 1.08, &[]);
    assert!(npv(&swap_on(&eur, 1e8, 1.00, 0.0), &m).is_finite());
    // TRY quoted, USD per TRY: agreed at 0.5 against a market of 1/33.
    let lira = template("TRY-USD-CCS");
    let m = market(valuation(), "TRY", None, 33.0, &[]);
    assert!(npv(&swap_on(&lira, 1e8, 0.5, 0.35), &m).is_finite());
}
