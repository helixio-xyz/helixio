//! Non-deliverable swaps in won and rupees at the 2 November 2026 close, in
//! six steps — the Rust twin of `examples/python/rates/non_deliverable_swaps.py`,
//! step for step on the same verbs.
//!
//! What it is: where a currency cannot be freely moved offshore, its swaps
//! trade non-deliverable. The coupons are computed in the local currency, but
//! every payment is converted at an FX fixing and settled in dollars. A
//! non-deliverable swap (NDS) is the local interest rate swap settled that
//! way, here won fixed against the 3M CD rate. A non-deliverable
//! cross-currency swap (NDCCS) exchanges a local fixed leg against a SOFR
//! leg, the local leg settling in dollars the same way, here rupees against
//! dollars. Offshore desks use them to take or hedge local rate exposure
//! without holding the currency.
//!
//! Convention: `KRW-CD-NDS` spot is one Seoul business day after the trade
//! date; quarterly coupons, Act/365F, the fixed leg against 3M CD; each
//! payment converted at the USD/KRW fixing two business days before it.
//! `INR-USD-NDCCS` is a semi-annual INR fixed leg, Act/365F, against SOFR on
//! the dollar notional; the INR coupons and final redemption converted at the
//! USD/INR fixing; the agreed `fx_rate` is dollars per rupee. Both value in
//! dollars: they discount on the USD curve and read the local currency's
//! offshore curve, its discount under dollar collateral, marked from NDF
//! outrights.
//!
//! What it shows:
//!   1. the offshore market: dollars, the spots, and each NDF-implied curve;
//!   2. the CD projection solved from NDS par rates, each calibration instrument repriced;
//!   3. a 4Y NDS between the quotes: what it reads, its par rate, the payer
//!      as the receiver's mirror;
//!   4. every won flow names its FX fixing and settles in dollars;
//!   5. the rupee NDCCS: its par rate, its value in dollars, leg by leg;
//!   6. an agreed FX rate quoted the wrong way round is refused.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) and `USD_SOFR_PRINTS`
//! (synthetic) from the shared market in `src/lib.rs`, plus the won and
//! rupee spots, NDF outrights, KOFR and CD NDS quotes held in this file.
//!
//! Run:  cargo run -p helixio-examples --example rates-non_deliverable_swaps

use helixrs::Result;
use jiff::civil::{Date, date};
use std::collections::BTreeSet;

use helixio_examples::{
    MARKET_DATE, Sheet, Spots, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, fx_rates, quote_sheet,
};
use helixrs::statics::templates::xccy::XccySwapTemplate;
use helixrs::{
    AnyInstrument, AnyTemplate, CollateralSpec, CrossCurrencySwap, Currency, MarketContext, Period,
    Records, market_data_needs, template,
};

// Made-up data for illustration, not a market record: spots, NDF outrights
// (local units per dollar), KOFR OIS and 3M CD NDS par rates.
const SPOTS: Spots = &[("USD", "KRW", 1412.5), ("USD", "INR", 88.10)];
const KRW_NDF: Sheet = &[
    ("KRW-USD-NDF", "1M", 1410.8),
    ("KRW-USD-NDF", "3M", 1407.2),
    ("KRW-USD-NDF", "6M", 1402.0),
    ("KRW-USD-NDF", "1Y", 1393.5),
    ("KRW-USD-NDF", "2Y", 1377.0),
];
const INR_NDF: Sheet = &[
    ("INR-USD-NDF", "1M", 88.32),
    ("INR-USD-NDF", "3M", 88.74),
    ("INR-USD-NDF", "6M", 89.41),
    ("INR-USD-NDF", "1Y", 90.68),
    ("INR-USD-NDF", "2Y", 93.15),
    ("INR-USD-NDF", "3Y", 95.70),
];
const KOFR_OIS: Sheet = &[
    ("KRW-KOFR-OIS", "1Y", 0.0248),
    ("KRW-KOFR-OIS", "2Y", 0.0253),
    ("KRW-KOFR-OIS", "5Y", 0.0266),
];
const CD_NDS: Sheet = &[
    ("KRW-CD-NDS", "2Y", 0.0281),
    ("KRW-CD-NDS", "3Y", 0.0284),
    ("KRW-CD-NDS", "5Y", 0.0289),
    ("KRW-CD-NDS", "10Y", 0.0296),
];

const KRW_NOTIONAL: f64 = 20e9;
const START: Date = date(2026, 11, 4);
const END: Date = date(2028, 11, 4);
const INR_NOTIONAL: f64 = 1_321.5e6;

fn cd(tenor: &str) -> f64 {
    CD_NDS
        .iter()
        .find(|(_, l, _)| *l == tenor)
        .map(|(_, _, q)| *q)
        .expect("quoted")
}

fn text<'r>(rows: &'r Records, name: &str) -> &'r [String] {
    rows[name].text().expect("a text column")
}

/// The rupee NDCCS at `fx_rate` dollars per rupee, receiving `fixed_rate`.
fn ndccs(terms: &XccySwapTemplate, fx_rate: f64, fixed_rate: f64) -> Result<AnyInstrument> {
    let swap =
        CrossCurrencySwap::from_template(terms, START, END, INR_NOTIONAL, fx_rate, fixed_rate)?;
    Ok(AnyInstrument::from(swap))
}

// --- 1. The offshore market ---------------------------------------------------
// Dollars from the SOFR close. Each local currency's offshore curve comes from
// its NDF outrights: an NDF settles in dollars, so its outright against the
// spot is the ratio of the local and dollar discount factors, and the recipe
// solves the local discount curve under dollar collateral ("KRW-CSA-USD")
// that makes every outright reprice.
fn offshore() -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_fx_rates(fx_rates(SPOTS)?)
        .with_recipe_quotes(
            "KRW-CSA-USD".parse::<CollateralSpec>()?,
            &quote_sheet(&[KRW_NDF])?,
        )?
        .with_recipe_quotes(
            "INR-CSA-USD".parse::<CollateralSpec>()?,
            &quote_sheet(&[INR_NDF])?,
        )?;
    let contents = market.contents();
    let curves: Vec<_> = contents.iter().filter(|(r, _)| *r != "fixing").collect();
    println!("offshore: {curves:?}");
    for key in ["KRW-CSA-USD", "INR-CSA-USD"] {
        assert!(contents.iter().any(|(r, k)| *r == "discount" && k == key));
    }
    Ok(market)
}

// --- 2. The CD projection from NDS par rates ----------------------------------
// The KRW recipe marks KOFR from its OIS quotes and, from the NDS quotes, the
// 3M CD projection: each NDS calibration instrument is solved against the dollar curve and the
// offshore won curve already held, which is why the offshore market is built
// first. Every calibration instrument reprices.
fn cd_projection(nds_template: &AnyTemplate, market: &MarketContext) -> Result<MarketContext> {
    let won = market
        .clone()
        .with_recipe_quotes(Currency::KRW, &quote_sheet(&[KOFR_OIS, CD_NDS])?)?;
    assert!(
        won.contents()
            .iter()
            .any(|(r, k)| *r == "projection" && k == "KRW-CD-3M")
    );
    for (_, tenor, quote) in CD_NDS {
        let calibration_instrument =
            nds_template.nds(MARKET_DATE, tenor.parse()?, KRW_NOTIONAL, *quote, false)?;
        let par = calibration_instrument.par_rate(&won)?;
        println!(
            "{tenor:>3} NDS: quoted {:.4}%, par {:.6}%",
            quote * 100.0,
            par * 100.0
        );
        assert!((par - quote).abs() < 1e-9);
    }
    Ok(won)
}

// --- 3. A 4Y NDS between the quotes -------------------------------------------
// Four years sits between the 3Y and 5Y calibration instruments, so its par rate does too. It
// reads the dollar discount curve (every payment is in dollars), the CD
// projection, and the offshore won curve (to carry won amounts to their
// fixing dates). The holder receives fixed by default; paying fixed is the
// mirror.
fn four_year(nds_template: &AnyTemplate, won: &MarketContext) -> Result<AnyInstrument> {
    let four: Period = "4Y".parse()?;
    let today = MARKET_DATE;
    let nds = nds_template.nds(today, four, KRW_NOTIONAL, 0.0285, false)?;
    let payer = nds_template.nds(today, four, KRW_NOTIONAL, 0.0285, true)?;
    let needs = market_data_needs(&nds)?.needs();
    let par = nds.par_rate(won)?;
    let at_par = nds_template.nds(today, four, KRW_NOTIONAL, par, false)?;
    println!("4Y NDS reads: {needs:?}");
    println!(
        "4Y par {:.6}%; receive 2.85%: {:.2} USD; pay: {:.2} USD",
        par * 100.0,
        nds.npv(won)?,
        payer.npv(won)?
    );
    let expected = [
        ("discount", "USD"),
        ("projection", "KRW-CD-3M"),
        ("foreign_discount", "KRW-CSA-USD"),
    ];
    assert!(
        needs
            .iter()
            .map(|(r, k)| (r.as_str(), k.as_str()))
            .eq(expected)
    );
    assert!(cd("3Y") < par && par < cd("5Y"));
    assert!(at_par.npv(won)?.abs() < 1e-6);
    assert_eq!(payer.npv(won)?, -nds.npv(won)?);
    Ok(nds)
}

// --- 4. Every won flow settles in dollars -------------------------------------
// Each coupon is struck in won and converted at the USD/KRW fixing two
// business days before it is paid. The table carries both dates and the
// settlement currency; the rows' present values, in dollars, sum to the value.
fn settles_in_dollars(nds: &AnyInstrument, won: &MarketContext) -> Result<()> {
    let table = nds.cashflow_records(won)?;
    println!("{table}");
    let currencies: BTreeSet<&str> = text(&table, "currency")
        .iter()
        .map(String::as_str)
        .collect();
    let settles: BTreeSet<&str> = text(&table, "settlement_currency")
        .iter()
        .map(String::as_str)
        .collect();
    let (fixing, paid) = (
        table["fx_fixing_date"].dates().expect("dates"),
        table["payment_date"].dates().expect("dates"),
    );
    assert!(currencies == BTreeSet::from(["KRW"]) && settles == BTreeSet::from(["USD"]));
    assert!(fixing.iter().zip(paid).all(|(f, p)| f.is_some() && f < p));
    assert!(
        (table["pv"].numbers().expect("numbers").iter().sum::<f64>() - nds.npv(won)?).abs() < 1e-6
    );
    Ok(())
}

// --- 5. The rupee NDCCS -------------------------------------------------------
// Receive 6.40% on 1,321.5 million rupees against SOFR on 15 million dollars,
// two years. The agreed rate is dollars per rupee, 1/88.10. On this market
// rupee rates are higher, so the par rate is above 6.40% and receiving 6.40%
// is worth less than nothing. By leg, both legs value in dollars, and the
// rupee coupons and redemption settle in dollars at their fixings.
fn rupee_ndccs(terms: &XccySwapTemplate, market: &MarketContext) -> Result<()> {
    let swap = ndccs(terms, 1.0 / 88.10, 0.0640)?;
    let fair_rate = swap.par_rate(market)?;
    let fair = ndccs(terms, 1.0 / 88.10, fair_rate)?;
    let value = swap.npv(market)?;
    let rows = swap.leg_npvs(market, None)?;
    println!(
        "NDCCS at 6.40%: {value:.2} USD; par {:.5}%; at par {:.6}",
        fair_rate * 100.0,
        fair.npv(market)?
    );
    let (side, ccy, npv_ccy) = (
        text(&rows, "side"),
        text(&rows, "ccy"),
        text(&rows, "npv_ccy"),
    );
    let (local, npv) = (
        rows["npv_local"].numbers().expect("numbers"),
        rows["npv"].numbers().expect("numbers"),
    );
    for i in 0..rows.len() {
        println!(
            "  {:<8} {}  local {:>18.2}  in {} {:>16.2}",
            side[i], ccy[i], local[i], npv_ccy[0], npv[i]
        );
    }
    let records = swap.cashflow_records(market)?;
    let (currency, settles) = (
        text(&records, "currency"),
        text(&records, "settlement_currency"),
    );
    let (fixing, paid) = (
        records["fx_fixing_date"].dates().expect("dates"),
        records["payment_date"].dates().expect("dates"),
    );
    let rupee: Vec<usize> = (0..records.len())
        .filter(|&i| currency[i] == "INR")
        .collect();
    assert!(value < 0.0 && 0.0 < fair_rate - 0.0640);
    assert!(fair.npv(market)?.abs() < 1e-6);
    assert!(npv_ccy.iter().all(|c| c == "USD") && (npv.iter().sum::<f64>() - value).abs() < 1e-6);
    assert!(!rupee.is_empty());
    assert!(
        rupee
            .iter()
            .all(|&i| settles[i] == "USD" && fixing[i].is_some() && fixing[i] < paid[i])
    );
    Ok(())
}

// --- 6. A rate quoted the wrong way round -------------------------------------
// Rupees are quoted per dollar (88.10), but the NDCCS's agreed rate is dollars
// per rupee. Passing the market quote as it reads builds, and the valuation
// refuses it: it is more than ten times off the market's own rate while its
// reciprocal is close, so the error names the fix.
fn inverted(terms: &XccySwapTemplate, market: &MarketContext) -> Result<()> {
    let refused = ndccs(terms, 88.10, 0.0640)?
        .npv(market)
        .expect_err("an inverted agreed rate must be refused");
    println!("refused: {refused}");
    assert!(refused.to_string().contains("1/88.1"));
    Ok(())
}

fn main() -> Result<()> {
    let nds_template = template("KRW-CD-NDS")?;
    let AnyTemplate::Xccy(ndccs_terms) = template("INR-USD-NDCCS")? else {
        unreachable!("INR-USD-NDCCS is a cross-currency template")
    };
    let market = offshore()?;
    let won = cd_projection(&nds_template, &market)?;
    let nds = four_year(&nds_template, &won)?;
    settles_in_dollars(&nds, &won)?;
    rupee_ndccs(&ndccs_terms, &market)?;
    inverted(&ndccs_terms, &market)
}
