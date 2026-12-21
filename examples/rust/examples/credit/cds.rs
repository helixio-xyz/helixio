//! A single-name credit default swap, marked from par spreads, in eight steps —
//! the Rust twin of `examples/python/credit/cds.py`, step for step on the same
//! verbs.
//!
//! What it is: a credit default swap (CDS) is insurance on a company's debt.
//! The protection buyer pays a running coupon on the notional every quarter; if
//! the reference entity suffers a credit event before maturity, the seller
//! pays the loss on the notional, notional x (1 - recovery), and the coupons
//! stop. A credit desk marks each name from the par spreads dealers quote,
//! then values and risks its contracts on that mark.
//!
//! Convention: the standard North American contract. Every contract pays a
//! fixed coupon, 100bp or 500bp, quarterly on the 20th of March, June,
//! September and December, accruing Act/360; maturities roll to the next 20
//! June or 20 December. The gap between the fixed coupon and the par spread
//! changes hands upfront, three business days after the trade. A new contract
//! pays a full first coupon and is handed back the accrual from the last
//! coupon date (the rebate). Protection runs from the day after the trade. A
//! name's credit is keyed ENTITY / SENIORITY / DOC CLAUSE / CURRENCY, so each
//! tier of an issuer is a curve of its own.
//!
//! What it shows: 1. the rates curve the credit sits on; 2. a survival curve
//! solved from par spreads, every quote priced back; 3. a standard five-year
//! contract at the 100bp coupon, and its upfront; 4. the cashflows behind the
//! value; 5. buyer and seller are mirrors, and a contract at par is worth
//! nothing; 6. the premium accrued to default; 7. another tier reads another
//! curve; 8. CS01 against a bump, and the par-spread ladder.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The name's par spreads and recoveries are made-up data for
//! illustration, not a market record; the reference entity is fictional.
//!
//! Run:  cargo run -p helixio-examples --example credit-cds

use helixrs::Result;
use jiff::civil::Date;
use std::sync::Arc;

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::trading::presets::{CS01, PAR_CS01_LADDER, RECOVERY01};
use helixrs::{
    AccrualOnDefault, AnyInstrument, Book, CalibratedSurvival, CalibrationInstrument, CdsTemplate,
    CreditCurveId, CreditDefaultSwap, Currency, DayCountFraction, MarketContext, Scenario,
    Survival, calibrate_survival_on, cds_standard, report_records,
};

// Made-up data for illustration, not a market record. A fictional freight
// company, Northwind Freight, quoted on its senior unsecured debt under the XR14
// clause, in USD: par spreads by tenor in years, and the 40% recovery the
// dealers' quotes assume for senior unsecured debt.
const NAME: &str = "NORTHWIND";
const SENIOR: &str = "NORTHWIND/SeniorUnSec/XR14/USD";
const SUBORDINATED: &str = "NORTHWIND/SubTier2/XR14/USD";
const PAR_SPREADS: [(u32, f64); 5] = [
    (1, 0.0045),
    (3, 0.0072),
    (5, 0.0098),
    (7, 0.0114),
    (10, 0.0127),
];
const RECOVERY: f64 = 0.40;
const SUB_RECOVERY: f64 = 0.20;
const NOTIONAL: f64 = 10_000_000.0;
const COUPON: f64 = 0.0100;

/// The standard contract on Northwind's senior debt.
fn contract(
    template: &CdsTemplate,
    usd: Currency,
    years: u32,
    notional: f64,
    coupon: f64,
) -> CreditDefaultSwap {
    CreditDefaultSwap::standard(template, MARKET_DATE, NAME, usd, years, notional)
        .with_coupon(coupon)
        .build()
        .expect("a standard contract")
}

// --- 1. Mark the rates curve ---------------------------------------------------
// A CDS is a credit contract, but its cashflows still need discounting: the
// premium coupons and the default payment are dollars at future dates. The
// market discounts them on the USD SOFR OIS curve, the curve for cash
// collateralised in USD, as a cleared or CSA-backed CDS is.
fn mark_the_rates(usd: Currency) -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &market.contents()[..2]);
    Ok(market)
}

// --- 2. Mark the name from par spreads -----------------------------------------
// Dealers quote a name as the par spread for each standard maturity: the
// running coupon at which the contract would be worth nothing. The desk turns
// those quotes into a survival curve, the probability that the name has not
// defaulted by each date, by the market's standard bootstrap (the ISDA model:
// piecewise-flat hazard between the quoted maturities). Each calibration instrument is a standard
// contract struck at its own par spread, so the solved curve must price every
// one of them back to zero. The recovery is part of the mark: the same spreads
// with a different recovery imply a different hazard.
fn mark_the_name(
    template: &CdsTemplate,
    usd: Currency,
    rates: MarketContext,
) -> Result<(MarketContext, CalibratedSurvival)> {
    let close = MARKET_DATE;
    let ladder: Vec<CalibrationInstrument> = PAR_SPREADS
        .iter()
        .map(|&(years, spread)| {
            let calibration_instrument =
                AnyInstrument::Cds(contract(template, usd, years, 1.0, spread));
            let maturity = calibration_instrument.contract_dates()[1].1;
            CalibrationInstrument::par(maturity, calibration_instrument, spread)
        })
        .collect();
    let (discount, _) = rates
        .curve(&"discount(USD)".parse()?)
        .expect("the USD discount curve");
    let solved = calibrate_survival_on(
        &helixrs::MarketContext::new(close).with_fixings(rates.fixings().clone()),
        &ladder,
        &*discount,
        Some(RECOVERY),
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions::default(),
    )?;
    let senior: CreditCurveId = SENIOR.parse()?;
    let market = rates.with_credit_curve(senior.clone(), solved.clone(), Some(RECOVERY));
    for calibration_instrument in &ladder {
        let reprices = calibration_instrument.instrument.par_spread(&market)?;
        println!(
            "  {}  quote {:6.2}bp  reprices at {:6.2}bp",
            calibration_instrument.pillar,
            calibration_instrument.quote * 1e4,
            reprices * 1e4
        );
        assert!(
            (reprices - calibration_instrument.quote).abs() < 1e-10,
            "every quote prices back"
        );
    }
    let (_, recovery) = market.credit_curve(&senior)?;
    assert_eq!(recovery, Some(RECOVERY));
    Ok((market, solved))
}

// --- 3. A standard five-year contract at 100bp ---------------------------------
// The desk buys five years of protection on 10 million at the standard 100bp
// coupon. Its maturity rolls to 20 December 2031; protection starts the day
// after the trade. The name's five-year par spread is 98bp, so the buyer pays
// a little more running coupon than the protection is worth: the contract has
// a small negative value to the buyer, and that value is the upfront the buyer
// is paid at settlement to enter it.
fn five_year(
    template: &CdsTemplate,
    usd: Currency,
    market: &MarketContext,
) -> Result<(AnyInstrument, f64)> {
    let cds = AnyInstrument::Cds(contract(template, usd, 5, NOTIONAL, COUPON));
    let dates = cds.contract_dates();
    let (npv, par) = (cds.npv(market)?, cds.par_spread(market)?);
    // Direct endpoint differences can lose precision near zero.
    let settings = helixrs::IsdaCdsConfig::no_bias_piecewise();
    let comparison = contract(template, usd, 5, NOTIONAL, COUPON).with_cds_config(settings);
    let helixrs::Diagnostics::Cds(parts) = comparison.diagnostics(market)? else {
        unreachable!("a single-name CDS reports CDS diagnostics");
    };
    assert_eq!(parts.cds_config, settings);
    assert!((parts.npv() - comparison.npv(market)?).abs() < 1e-8);
    println!(
        "Configured {settings:?}, PV change {:.4}",
        parts.npv() - npv
    );
    println!("effective {}  maturity {}", dates[0].1, dates[1].1);
    println!(
        "5Y at 100bp: value to the buyer {npv:.2}, par spread {:.2}bp",
        par * 1e4
    );
    assert_eq!((dates[1].1.month(), dates[1].1.day()), (12, 20));
    assert!(
        (par - 0.0098).abs() < 1e-10,
        "the 5Y contract is the 5Y quote"
    );
    assert_eq!(npv < 0.0, par < COUPON, "paying above par costs the buyer");
    Ok((cds, par))
}

// --- 4. The cashflows behind the value -----------------------------------------
// The premium leg is one row per quarterly coupon, notional x 100bp x Act/360
// fraction, each discounted and weighted by the chance the name survives to
// pay it. The protection leg is one row per period, the loss given default,
// notional x (1 - recovery), weighted by the chance of default inside it. The
// accrual-on-default row is the premium owed for the part of a period before
// a default; the rebate is the accrual since the last coupon date, handed back
// at settlement because the first coupon is paid in full. The rows' present
// values add up to the contract's value.
fn cashflows(cds: &AnyInstrument, market: &MarketContext) -> Result<()> {
    let table = cds.cashflow_records(market)?;
    println!("{table}");
    let (kinds, taus, rates, amounts, pvs) = (
        table["kind"].text().expect("text"),
        table["year_fraction"].numbers().expect("numbers"),
        table["rate"].numbers().expect("numbers"),
        table["amount"].numbers().expect("numbers"),
        table["pv"].numbers().expect("numbers"),
    );
    for i in 0..table.len() {
        if kinds[i] == "Premium" {
            assert!((amounts[i] - NOTIONAL * rates[i] * taus[i]).abs() < 1e-6);
        }
    }
    assert!(kinds.iter().any(|k| k == "Rebate") && kinds.iter().any(|k| k == "Protection"));
    assert!((pvs.iter().sum::<f64>() - cds.npv(market)?).abs() < 1e-6);
    Ok(())
}

// --- 5. Buyer and seller, and a contract at par --------------------------------
// The seller of protection holds the same contract from the other side, so its
// value is the buyer's with the sign turned. A contract struck at the par
// spread balances its two legs exactly and is worth nothing to either side.
fn both_sides(
    template: &CdsTemplate,
    usd: Currency,
    market: &MarketContext,
    par: f64,
) -> Result<()> {
    let close = MARKET_DATE;
    let buyer = AnyInstrument::Cds(contract(template, usd, 5, NOTIONAL, COUPON)).npv(market)?;
    let seller = AnyInstrument::Cds(
        CreditDefaultSwap::standard(template, close, NAME, usd, 5, NOTIONAL)
            .with_coupon(COUPON)
            .with_side(helixrs::ProtectionSide::Seller)
            .build()
            .expect("a standard contract"),
    )
    .npv(market)?;
    let fair = AnyInstrument::Cds(contract(template, usd, 5, NOTIONAL, par)).npv(market)?;
    println!("seller {seller:.2}  at par {fair:.2e}");
    assert_eq!(seller, -buyer);
    assert!(fair.abs() < 1e-6);
    Ok(())
}

// --- 6. The premium accrued to default -----------------------------------------
// On a default between coupon dates the buyer owes the premium accrued since
// the last one. The standard settles it in proportion to the days accrued; an
// older approximation pays half a period's worth; some bespoke contracts pay
// none. Paying none, the buyer's premium leg is cheapest and its value the
// highest; the halfway rule sits close to the proportional one.
fn accrual_on_default(template: &CdsTemplate, usd: Currency, market: &MarketContext) -> Result<()> {
    let with_rule = |rule: AccrualOnDefault| -> Result<f64> {
        let terms = contract(template, usd, 5, NOTIONAL, COUPON).with_accrual_on_default(rule);
        Ok(AnyInstrument::Cds(terms).npv(market)?)
    };
    let proportional = with_rule(AccrualOnDefault::Proportional)?;
    let halfway = with_rule("halfway".parse()?)?;
    let none = with_rule(AccrualOnDefault::None)?;
    println!(
        "accrual on default: proportional {proportional:.2}  halfway {halfway:.2}  none {none:.2}"
    );
    assert!(none > proportional);
    assert!((halfway - proportional).abs() < (none - proportional) / 10.0);
    Ok(())
}

// --- 7. Another tier of the same issuer -----------------------------------------
// Subordinated (Tier 2) debt of the same company defaults at the same moment
// as the senior debt but recovers less, so its protection is worth more. It is
// a separate credit identity with its own curve: a market holding only the
// senior curve refuses the subordinated contract, naming the key it lacks.
fn another_tier(
    template: &CdsTemplate,
    usd: Currency,
    market: &MarketContext,
    solved: &CalibratedSurvival,
    par: f64,
) -> Result<()> {
    let close = MARKET_DATE;
    let sub: CreditCurveId = template
        .reference("NORTHWIND/SubTier2/XR14")?
        .in_currency(usd);
    assert_eq!(sub.to_string(), SUBORDINATED);
    let maturity = contract(template, usd, 5, NOTIONAL, COUPON).maturity();
    let junior = AnyInstrument::Cds(
        CreditDefaultSwap::standard(template, close, sub.clone(), usd, maturity, NOTIONAL)
            .with_coupon(COUPON)
            .build()
            .expect("a standard contract"),
    );
    let refused = junior
        .npv(market)
        .expect_err("a contract on another tier must read its own curve");
    println!("senior curve only: {refused}");
    assert!(refused.to_string().contains(SUBORDINATED));
    // Pinned on the senior's survival curve (one company, one default time) with
    // the lower recovery subordinated holders expect, the subordinated name is
    // wider: the same default probability, a larger loss given default.
    let tiers = market.clone().with_credit_curve(
        sub,
        Arc::new(Survival::Isda(solved.curve.clone())),
        Some(SUB_RECOVERY),
    );
    let junior_par = junior.par_spread(&tiers)?;
    println!(
        "senior 5Y {:.2}bp  subordinated 5Y {:.2}bp",
        par * 1e4,
        junior_par * 1e4
    );
    assert!(junior_par > par);
    Ok(())
}

// --- 8. Credit risk: CS01 and the par-spread ladder ------------------------------
// CS01 is the value change for one basis point more hazard on the name's
// curve: the buyer of protection gains when the name widens. The par ladder
// reads the same risk by the quotes on the sheet: one basis point on each par
// spread, curve rebuilt. A five-year contract's risk sits on the five-year
// quote; quotes past its maturity cannot touch it. Moving the curve by hand
// agrees with CS01 to first order.
fn credit_risk(cds: &AnyInstrument, market: &MarketContext) -> Result<()> {
    let close = MARKET_DATE;
    let maturity = cds.contract_dates()[1].1;
    let book = Book::new()
        .add("NWF-5Y-BUY", cds.clone(), 1.0)
        .attach_market(market.clone());
    let report = report_records(&book.report(&[CS01, PAR_CS01_LADDER, RECOVERY01], close)?);
    println!("{report}");
    let (measures, dates, values) = (
        report["measure"].text().expect("text"),
        report["date"].dates().expect("dates"),
        report["value"].numbers().expect("numbers"),
    );
    let cs01 = (0..report.len())
        .find(|&i| measures[i] == "CS01")
        .map(|i| values[i])
        .expect("a CS01 row");
    let bumped = book.under(
        &Scenario::new("+1bp hazard").shift(
            format!("credit({SENIOR})").parse::<helixrs::Selector>()?,
            0.0001,
        ),
        close,
    )?;
    let pnl = bumped.npv(close)? - book.npv(close)?;
    println!("CS01 {cs01:.2}  against a 1bp hazard bump {pnl:.2}");
    assert!(cs01 > 0.0, "protection gains as the name widens");
    assert!((pnl - cs01).abs() < 0.01 * cs01.abs());
    let ladder: Vec<(Date, f64)> = (0..report.len())
        .filter(|&i| measures[i] == "PAR_CS01_LADDER")
        .map(|i| (dates[i].expect("a quote date"), values[i]))
        .collect();
    let largest = ladder
        .iter()
        .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
        .expect("ladder rows");
    assert_eq!(
        largest.0, maturity,
        "the 5Y quote carries the 5Y contract's risk"
    );
    assert!(
        ladder
            .iter()
            .filter(|(d, _)| *d > maturity)
            .all(|(_, v)| v.abs() < 1e-4),
        "no risk past maturity"
    );
    Ok(())
}

fn main() -> Result<()> {
    let usd: Currency = Currency::USD;
    let template = cds_standard();
    let rates = mark_the_rates(usd)?;
    let (market, solved) = mark_the_name(&template, usd, rates)?;
    let (cds, par) = five_year(&template, usd, &market)?;
    cashflows(&cds, &market)?;
    both_sides(&template, usd, &market, par)?;
    accrual_on_default(&template, usd, &market)?;
    another_tier(&template, usd, &market, &solved, par)?;
    credit_risk(&cds, &market)
}
