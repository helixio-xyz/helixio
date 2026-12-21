//! A catastrophe bond at the 2 November 2026 close: coupons and principal at
//! risk to one event — the Rust twin of
//! `examples/python/bonds/catastrophe_bond.py`, step for step on the same
//! verbs.
//!
//! What it is: a catastrophe bond pays a high fixed coupon and returns its
//! principal unless a named event (a hurricane, an earthquake) strikes before
//! maturity. If it does, part of the principal is written down and every later
//! payment is made on the smaller amount. An insurer sponsors the note to pass
//! disaster risk to investors, who take it because it has little to do with
//! rates or credit.
//!
//! Convention: USD-CATASTROPHE pays quarterly coupons on Act/360, valued per
//! 100 of face. The event arrives as a Poisson process with one constant
//! annual intensity, measured on Act/365F from the later of the close and the
//! issue date. Only the first event counts: it writes every remaining payment,
//! coupons and principal alike, down by the loss fraction. A payment due after
//! t years is therefore expected to pay 1 - L (1 - exp(-lambda t)) of its
//! amount, and the value is those expected payments discounted on the SOFR
//! curve.
//!
//! What it shows:
//!   1. a USD market marked from the close;
//!   2. a three-year catastrophe bond and its dates;
//!   3. with no event risk, or no loss, the note is the plain fixed-rate bond;
//!   4. the value by hand: each payment, its expected fraction, its discount
//!      factor;
//!   5. frequency and severity: the value falls as the intensity rises, a
//!      certain event leaves 1 - L of the plain bond, and the expected loss is
//!      proportional to the loss fraction.
//!
//! Limitations: the event is one constant intensity with one fixed loss
//! fraction: there is no seasonality, no attachment and exhaustion layer, and
//! no second event. The note is untriggered at the close and carries no issuer
//! credit risk. It writes no cashflow records, so step 4 takes the payments
//! from the plain bond.
//!
//! Market: `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared
//! market in `src/lib.rs`. The note, its intensity and its loss fraction are
//! made-up data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example bonds-catastrophe_bond

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, CollateralSpec, Currency, DayCountFraction, FixedRateBond, Frequency,
    MarketContext, template,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: a three-year 9.00% note
// issued at the close, exposed to an event expected about once in 33 years
// (intensity 3% a year) that would write 60% of what remains off.
const ISSUE: Date = MARKET_DATE;
const MATURITY: Date = date(2029, 11, 2);
const COUPON: f64 = 0.09;
const INTENSITY: f64 = 0.03;
const LOSS: f64 = 0.6;

/// The 9.00% note under an event of `intensity` a year writing off `loss`.
fn cat_bond(intensity: f64, loss: f64) -> Result<AnyInstrument> {
    let note = template("USD-CATASTROPHE")?
        .catastrophe_bond(ISSUE, MATURITY, COUPON, 100.0, intensity, loss)?;
    Ok(AnyInstrument::from(note))
}

// --- 1. Mark the USD market ----------------------------------------------------
// The note pays dollars, so its expected payments are discounted on the SOFR
// curve the USD recipe builds from the close. The event itself is not market
// data: its intensity and loss are terms of the trade, set by the modelling
// agent's analysis when the note is issued.
fn mark_the_market() -> Result<MarketContext> {
    let usd = CollateralSpec::from(Currency::USD);
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let contents = market.contents();
    println!("market holds: {contents:?}");
    assert!(contents.contains(&("discount", "USD".to_owned())));
    Ok(market)
}

// --- 2. Book the catastrophe bond ----------------------------------------------
// The template supplies the quarterly Act/360 coupon schedule; the trade
// supplies the dates, the coupon and the event terms. The value is per 100 of
// face. A 9% coupon on a curve near 3.8% prices well above par even after the
// expected loss: the coupon is the investor's pay for standing in the way of
// the event.
fn book(market: &MarketContext) -> Result<f64> {
    let bond = cat_bond(INTENSITY, LOSS)?;
    let dates = bond.contract_dates();
    let value = bond.npv(market)?;
    println!("issue {}  maturity {}", dates[0].1, dates[1].1);
    println!(
        "catastrophe bond at {:.2}% intensity, {:.0}% loss: {value:.6}",
        INTENSITY * 100.0,
        LOSS * 100.0
    );
    assert_eq!((dates[0].1, dates[1].1), (ISSUE, MATURITY));
    assert!(value > 0.0);
    Ok(value)
}

// --- 3. No event, no loss ------------------------------------------------------
// Take the event away (zero intensity), or let it cost nothing (zero loss), and
// what is left is a plain quarterly fixed-rate bond on the same curve. The
// difference between that bond and the note is the expected loss: what the
// event risk takes out of the price.
fn no_event_no_loss(market: &MarketContext, value: f64) -> Result<(FixedRateBond, f64)> {
    let plain = FixedRateBond::bullet(
        Currency::new("USD")?,
        ISSUE,
        MATURITY,
        COUPON,
        Frequency::Quarterly,
        DayCountFraction::Act360,
        100.0,
    )?;
    let riskless = plain.instrument().npv(market)?;
    let expected_loss = riskless - value;
    println!("plain bond {riskless:.6}; expected loss {expected_loss:.6}");
    assert!(
        (cat_bond(0.0, LOSS)?.npv(market)? - riskless).abs() < 1e-9,
        "no event: the plain bond"
    );
    assert!(
        (cat_bond(INTENSITY, 0.0)?.npv(market)? - riskless).abs() < 1e-9,
        "no loss: the plain bond"
    );
    assert!(expected_loss > 0.0, "event risk costs value");
    Ok((plain, riskless))
}

// --- 4. The value by hand ------------------------------------------------------
// No event by time t has probability exp(-lambda t). A payment due then is paid
// in full with that probability and at 1 - L otherwise, so it is expected to
// pay 1 - L (1 - exp(-lambda t)) of its amount. Sum each expected payment times
// its discount factor.
fn by_hand(plain: &FixedRateBond, market: &MarketContext, value: f64) -> Result<()> {
    let usd: Currency = Currency::USD;
    let close = MARKET_DATE;
    let flows = plain.flows(close, None);
    let paid_on = flows["payment_date"].dates().expect("dates");
    let amounts = flows["amount"].numbers().expect("numbers");
    let mut by_hand = 0.0;
    for (paid, amount) in paid_on.iter().zip(amounts) {
        let paid = paid.expect("every flow has a payment date");
        let years = DayCountFraction::Act365Fixed.year_fraction(close, paid);
        let remaining = 1.0 - LOSS * (1.0 - (-INTENSITY * years).exp());
        by_hand += amount * remaining * market.discount_factor(usd, usd, paid)?;
    }
    println!(
        "{} payments by hand {by_hand:.6}; the note {value:.6}",
        amounts.len()
    );
    assert!(
        (by_hand - value).abs() < 1e-9,
        "the note is its expected payments, discounted"
    );
    Ok(())
}

// --- 5. Frequency and severity -------------------------------------------------
// A more frequent event is likelier to have struck before each payment, so the
// value falls as the intensity rises. Its floor is an event that is certain to
// strike at once: every payment is then made on 1 - L of face, and the note is
// that fraction of the plain bond. The loss fraction scales the expected loss
// in proportion, so a total write-off loses 1 / L times as much as this note.
fn frequency_and_severity(market: &MarketContext, value: f64, riskless: f64) -> Result<()> {
    let ladder = [0.0, 0.01, 0.03, 0.10, 0.30]
        .iter()
        .map(|&lam| Ok(cat_bond(lam, LOSS)?.npv(market)?))
        .collect::<Result<Vec<f64>>>()?;
    println!("value at 0%, 1%, 3%, 10%, 30% intensity: {ladder:.4?}");
    assert!(
        ladder.windows(2).all(|w| w[0] > w[1]),
        "value falls as the intensity rises"
    );
    let certain = cat_bond(1000.0, LOSS)?.npv(market)?;
    println!(
        "a certain event {certain:.6}; (1 - L) x plain bond {:.6}",
        (1.0 - LOSS) * riskless
    );
    assert!((certain - (1.0 - LOSS) * riskless).abs() < 1e-9);
    let total_loss = riskless - cat_bond(INTENSITY, 1.0)?.npv(market)?;
    println!("expected loss at a total write-off {total_loss:.6}");
    assert!(
        ((riskless - value) - LOSS * total_loss).abs() < 1e-9,
        "expected loss is proportional to L"
    );
    Ok(())
}

fn main() -> Result<()> {
    let market = mark_the_market()?;
    let value = book(&market)?;
    let (plain, riskless) = no_event_no_loss(&market, value)?;
    by_hand(&plain, &market, value)?;
    frequency_and_severity(&market, value, riskless)
}
