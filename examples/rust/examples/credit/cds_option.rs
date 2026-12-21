//! An option on a credit default swap, payer and receiver, in seven steps —
//! the Rust twin of `examples/python/credit/cds_option.py`, step for step on
//! the same verbs.
//!
//! What it is: a CDS option (a credit swaption) is the right, on an expiry
//! date, to enter a CDS at a strike spread. A payer is the right to buy
//! protection at the strike (it pays off when the name widens); a receiver,
//! the right to sell it (it pays off when the name tightens).
//!
//! Convention: Black's formula on the forward spread, the underlying the
//! standard CDS that starts on expiry, its forward risky annuity the
//! numeraire. A single-name option knocks out on a default before expiry; the
//! front-end protection style settles that default as the payer's protection
//! instead. The vol is the market's credit vol for the name by expiry; the
//! underlying pays the standard 100bp coupon quarterly, Act/360.
//!
//! What it shows: 1. the rates curve; 2. the name's survival curve and credit
//! vol; 3. the underlying and its forward spread; 4. payer and receiver, tied
//! by put-call parity; 5. long and short, and the strike; 6. knockout against
//! front-end protection; 7. vega: the ladder adds to the total, and agrees
//! with a bump.
//!
//! Limitations: partial in this release. The credit vol is by expiry per
//! name, with no strike dimension; an index option is the Index style and is
//! not shown here.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The name's hazard, recovery and credit vols are made-up data
//! for illustration, not a market record; the reference entity is fictional.
//!
//! Run:  cargo run -p helixio-examples --example credit-cds_option

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::{CREDIT_VEGA, CREDIT_VEGA_LADDER};
use helixrs::{
    AnyInstrument, Book, CdsOptionStyle, CreditCurveId, CreditDefaultSwap, CreditDefaultSwapOption,
    CreditVolSurface, Currency, DayCountFraction, FlatHazard, MarketContext, Side, Survival,
    cds_option_value, cds_standard, report_records,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record. A fictional airline,
// Kestrel Air, on a flat 2.2% hazard with 40% recovery (about 130bp of par
// spread), and its credit vol by expiry in years: a downward-sloping term
// structure, as short-dated credit vol usually trades above long.
const NAME: &str = "KESTREL";
const KESTREL: &str = "KESTREL/SeniorUnSec/XR14/USD";
const HAZARD: f64 = 0.022;
const RECOVERY: f64 = 0.40;
const CREDIT_VOLS: [(f64, f64); 3] = [(0.25, 0.52), (0.5, 0.48), (1.0, 0.44)];
const EXPIRY: Date = date(2027, 3, 22);
const STRIKE: f64 = 0.0150;
const NOTIONAL: f64 = 20_000_000.0;

/// The rates with Kestrel's curve and the credit vols `vols` beside it.
fn with_name(rates: &MarketContext, vols: &[(f64, f64)]) -> Result<MarketContext> {
    let kestrel: CreditCurveId = KESTREL.parse()?;
    let curve = Survival::FlatHazard(FlatHazard::new(
        MARKET_DATE,
        HAZARD,
        DayCountFraction::Act365Fixed,
    )?);
    Ok(rates
        .clone()
        .with_credit_curve(kestrel.clone(), curve, Some(RECOVERY))
        .with_credit_vols(kestrel, CreditVolSurface::new(vols)?))
}

/// An option on `underlying` at `strike`.
fn option(
    underlying: &CreditDefaultSwap,
    strike: f64,
    kind: Side,
    short: bool,
    style: CdsOptionStyle,
) -> Result<AnyInstrument> {
    let option =
        CreditDefaultSwapOption::new(underlying.clone(), EXPIRY, strike, kind, short, style)?;
    Ok(AnyInstrument::from(option))
}

/// Years from the close to `day`, Act/365F.
fn years_to(day: Date) -> f64 {
    f64::from((day - MARKET_DATE).get_days()) / 365.0
}

// --- 1. Mark the rates curve ---------------------------------------------------
// Option premium and underlying both discount on USD SOFR OIS.
fn mark_the_rates(usd: Currency) -> Result<MarketContext> {
    let rates = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &rates.contents()[..2]);
    Ok(rates)
}

// --- 2. The name and its credit vol ---------------------------------------------
// The survival curve prices the underlying; the credit vol surface is the
// Black vol of the forward spread by option expiry, pinned under the same
// credit identity as the curve, so a desk holding several names keeps one
// surface per name.
fn the_name(rates: &MarketContext) -> Result<(MarketContext, f64)> {
    let market = with_name(rates, &CREDIT_VOLS)?;
    let vols = CreditVolSurface::new(&CREDIT_VOLS)?;
    let t = years_to(EXPIRY);
    println!("credit vol at {t:.3}y: {:.4}", vols.vol(t));
    assert!(
        vols.vol(0.5) < vols.vol(t) && vols.vol(t) < vols.vol(0.25),
        "interpolated between its expiries"
    );
    Ok((market, vols.vol(t)))
}

// --- 3. The underlying and its forward spread -----------------------------------
// The option exercises into the standard five-year CDS traded on the expiry
// date, 22 March 2027: protection from the next day to 20 June 2032, five
// years on from the March roll. Today that contract is a forward-starting CDS;
// its par spread on today's curves is the forward spread the option is struck
// against.
fn the_underlying(usd: Currency, market: &MarketContext) -> Result<(CreditDefaultSwap, f64)> {
    let underlying = CreditDefaultSwap::standard(&cds_standard(), EXPIRY, NAME, usd, 5, NOTIONAL)
        .with_coupon(0.0100)
        .build()
        .expect("a standard contract");
    let wrapped = AnyInstrument::Cds(underlying.clone());
    let forward_par = wrapped.par_spread(market)?;
    println!(
        "underlying {:?}, forward spread {:.2}bp",
        wrapped.contract_dates(),
        forward_par * 1e4
    );
    Ok((underlying, forward_par))
}

// --- 4. Payer and receiver, and put-call parity ---------------------------------
// Struck at 150bp, out of the money for the payer (the forward is about 131bp)
// and in the money for the receiver. Black on the forward spread returns the
// value with the forward and the risky annuity it used; a payer less a receiver
// is a forward CDS struck at the strike, worth annuity x (forward - strike).
fn parity(
    underlying: &CreditDefaultSwap,
    market: &MarketContext,
    vol: f64,
    forward_par: f64,
) -> Result<(f64, f64)> {
    let single = CdsOptionStyle::SingleName;
    let p = option(underlying, STRIKE, Side::Payer, false, single)?.npv(market)?;
    let r = option(underlying, STRIKE, Side::Receiver, false, single)?.npv(market)?;
    let black = cds_option_value(underlying, EXPIRY, STRIKE, vol, Side::Payer, false, market)?;
    let implied = helixrs::cds_option_implied_vol(
        underlying,
        EXPIRY,
        STRIKE,
        black.value,
        Side::Payer,
        market,
    )?;
    assert!((implied - vol).abs() < 1e-8);
    let spot = CreditDefaultSwap::standard(
        &cds_standard(),
        MARKET_DATE,
        NAME,
        underlying.currency,
        5,
        NOTIONAL,
    )
    .with_coupon(0.0100)
    .build()?;
    let jump = helixrs::cds_jump_to_default(&spot, market)?;
    println!("implied volatility {implied:.6}, spot CDS jump {jump:.2}");
    println!(
        "payer {p:.2}  receiver {r:.2}  forward {:.2}bp  annuity {:.0}",
        black.forward * 1e4,
        black.annuity
    );
    assert!(p > 0.0 && r > 0.0);
    assert!(
        (black.value - p).abs() < 1e-6,
        "the product and the formula agree"
    );
    assert!(
        (black.forward - forward_par).abs() < 1e-12,
        "the forward is the underlying's par spread"
    );
    assert!(
        ((p - r) - black.annuity * (black.forward - STRIKE)).abs() < 1e-6,
        "put-call parity"
    );
    Ok((p, r))
}

// --- 5. Long and short, and the strike --------------------------------------------
// The seller of the option holds the buyer's value with the sign turned. A
// higher strike makes protection dearer to exercise into: the payer is worth
// less and the receiver more.
fn strikes(underlying: &CreditDefaultSwap, market: &MarketContext, p: f64) -> Result<()> {
    let single = CdsOptionStyle::SingleName;
    assert_eq!(
        option(underlying, STRIKE, Side::Payer, true, single)?.npv(market)?,
        -p
    );
    let strikes = [0.0110, 0.0130, 0.0150, 0.0170];
    let mut payers = Vec::new();
    let mut receivers = Vec::new();
    for k in strikes {
        payers.push(option(underlying, k, Side::Payer, false, single)?.npv(market)?);
        receivers.push(option(underlying, k, Side::Receiver, false, single)?.npv(market)?);
    }
    for ((k, pay), rec) in strikes.iter().zip(&payers).zip(&receivers) {
        println!(
            "  strike {:5.0}bp  payer {pay:12.2}  receiver {rec:12.2}",
            k * 1e4
        );
    }
    assert!(
        payers.windows(2).all(|w| w[0] > w[1]),
        "a payer falls as the strike rises"
    );
    assert!(
        receivers.windows(2).all(|w| w[0] < w[1]),
        "a receiver rises with it"
    );
    Ok(())
}

// --- 6. Knockout against front-end protection ---------------------------------------
// A single-name option dies if the name defaults before expiry. Booked with
// front-end protection, the payer is settled that default instead, as if it
// had bought protection today: the difference is the loss given default times
// the chance of defaulting by expiry, notional x (1 - R) x (1 - Q(T)), paid at
// expiry and discounted. A receiver would never exercise into a defaulted
// name, so its value does not change.
fn front_end_protection(
    usd: Currency,
    underlying: &CreditDefaultSwap,
    market: &MarketContext,
    (p, r): (f64, f64),
) -> Result<()> {
    let fep = CdsOptionStyle::FrontEndProtection;
    let fep_payer = option(underlying, STRIKE, Side::Payer, false, fep)?.npv(market)?;
    let fep_receiver = option(underlying, STRIKE, Side::Receiver, false, fep)?.npv(market)?;
    let default_by_expiry = 1.0 - (-HAZARD * years_to(EXPIRY)).exp(); // a flat hazard on Act/365F
    let early_default = NOTIONAL
        * (1.0 - RECOVERY)
        * default_by_expiry
        * market.discount_factor(usd, usd, EXPIRY)?;
    println!(
        "front-end protection {:.2}, by hand {early_default:.2}",
        fep_payer - p
    );
    assert!(((fep_payer - p) - early_default).abs() < 1e-6);
    assert_eq!(fep_receiver, r);
    Ok(())
}

// --- 7. Vega ----------------------------------------------------------------------
// Credit vega is the value change per vol point. The ladder spreads it over the
// surface's expiries, the two either side of the option's (0.25y and 0.5y),
// and adds up to the total; moving every node of the surface up one point
// agrees with it to first order.
fn vega(
    underlying: &CreditDefaultSwap,
    rates: &MarketContext,
    market: &MarketContext,
    p: f64,
) -> Result<()> {
    let payer = option(
        underlying,
        STRIKE,
        Side::Payer,
        false,
        CdsOptionStyle::SingleName,
    )?;
    let book = Book::new()
        .add("KES-PAYER", payer.clone(), 1.0)
        .attach_market(market.clone());
    let report = report_records(&book.report(&[CREDIT_VEGA, CREDIT_VEGA_LADDER], MARKET_DATE)?);
    println!("{report}");
    let (measures, values) = (
        report["measure"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    let vega = (0..report.len())
        .find(|&i| measures[i] == "CREDIT_VEGA")
        .map(|i| values[i])
        .expect("a vega row");
    let ladder: f64 = (0..report.len())
        .filter(|&i| measures[i] == "CREDIT_VEGA_LADDER")
        .map(|i| values[i])
        .sum();
    let up_vols: Vec<(f64, f64)> = CREDIT_VOLS.iter().map(|&(x, v)| (x, v + 0.01)).collect();
    let bumped = payer.npv(&with_name(rates, &up_vols)?)? - p;
    println!("vega {vega:.2}, ladder sum {ladder:.2}, one vol point by hand {bumped:.2}");
    assert!(
        vega > 0.0,
        "an option is worth more the more the spread can move"
    );
    assert!((ladder - vega).abs() < 1e-6);
    assert!((bumped - vega).abs() < 0.01 * vega);
    Ok(())
}

fn main() -> Result<()> {
    let usd: Currency = Currency::USD;
    let rates = mark_the_rates(usd)?;
    let (market, vol) = the_name(&rates)?;
    let (underlying, forward_par) = the_underlying(usd, &market)?;
    let (p, r) = parity(&underlying, &market, vol, forward_par)?;
    strikes(&underlying, &market, p)?;
    front_end_protection(usd, &underlying, &market, (p, r))?;
    vega(&underlying, &rates, &market, p)
}
