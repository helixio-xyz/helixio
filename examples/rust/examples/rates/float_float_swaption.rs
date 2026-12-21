//! A swaption on a EURIBOR 6M against 3M basis swap at the 2 November 2026
//! close, in six steps — the Rust twin of
//! `examples/python/rates/float_float_swaption.py`, step for step on the same
//! verbs.
//!
//! What it is: a float-float swaption is the right, on one date, to enter a
//! tenor basis swap: receive EURIBOR 6M plus a fixed spread and pay EURIBOR
//! 3M, or the reverse. The spread written into the swap is the strike. The
//! holder exercises when the market's fair spread for the same swap has moved
//! to his advantage. Banks use it to hedge the basis between the two tenors,
//! which a plain swaption on a fixed rate does not see.
//!
//! Convention: the underlying of EUR-EURIBOR-6M-3M-SWAPTION is the
//! EUR-EURIBOR-6M-3M-BASIS swap, semiannual EURIBOR 6M plus the spread against
//! quarterly EURIBOR 3M flat, both on Act/360 and discounted on €STR. The
//! option is European and settles into the swap with no premium at exercise.
//! It is priced with the Bachelier (normal) formula on the fair spread: the
//! volatility is the annual standard deviation of that spread in decimal
//! (0.0010 is 10bp a year), a term of the trade, and time runs on Act/365F to
//! expiry. Receiving the spread leg is a put on the fair spread; paying it is
//! a call.
//!
//! What it shows:
//!   1. a EUR market marked from the close, with a EURIBOR 6M curve solved on
//!      top of it;
//!   2. the forward basis swap: its fair spread, and worth nothing struck
//!      there;
//!   3. the right to receive the spread leg, and its dates;
//!   4. receiver less payer is the forward swap;
//!   5. with no volatility the option is the swap's value where positive, and
//!      the value rises with volatility;
//!   6. the value by hand: the spread annuity times Bachelier.
//!
//! Limitations: the volatility is one number written on the trade, not read
//! from a surface held on the market. Exercise is European and physical only.
//!
//! Market: `EUR_CLOSE` (made-up €STR OIS and EURIBOR 3M swap closes) from the
//! shared market in `src/lib.rs`. The EURIBOR 6M swap closes, the option's
//! terms and its volatility are made-up data for illustration, not a market
//! record.
//!
//! Python's `calibration.curve(..., discount=)` is `calibrate_with`.
//!
//! Run:  cargo run -p helixio-examples --example rates-float_float_swaption

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, AnyTemplate, Currency, DayCountFraction, MarketContext, OptionKind, Period,
    TenorBasisSwap, bachelier, calibrate_with_on, par_calibration_instruments, template,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: EURIBOR 6M swap closes,
// some 8bp to 11bp above the 3M swaps on the shared sheet.
const EURIBOR_6M_CLOSE: [(&str, f64); 6] = [
    ("1Y", 0.02642),
    ("2Y", 0.02625),
    ("3Y", 0.02648),
    ("5Y", 0.02731),
    ("7Y", 0.02823),
    ("10Y", 0.02957),
];
// Made-up terms: an option expiring Tuesday 2 November 2027 into a five-year
// swap from Thursday 4 November 2027, on 50 million, struck at minus 8bp on
// the 6M leg, with a basis volatility of 15bp a year.
const EXPIRY: Date = date(2027, 11, 2);
const EFFECTIVE: Date = date(2027, 11, 4);
const TERMINATION: Date = date(2032, 11, 4);
const NOTIONAL: f64 = 50e6;
const STRIKE: f64 = -0.0008;
const VOL: f64 = 0.0015;

/// The forward swap: receive EURIBOR 6M plus `spread`, pay EURIBOR 3M.
fn basis_swap(spread: f64) -> Result<AnyInstrument> {
    let AnyTemplate::TenorBasis(basis) = template("EUR-EURIBOR-6M-3M-BASIS")? else {
        unreachable!("a tenor basis template")
    };
    let swap = TenorBasisSwap::from_template(&basis, EFFECTIVE, TERMINATION, NOTIONAL, spread)?;
    Ok(AnyInstrument::from(swap))
}

/// The right to enter that swap at `strike`, receiving the spread leg when
/// `receive_spread`.
fn swaption(vol: f64, receive_spread: bool, strike: f64) -> Result<AnyInstrument> {
    let option = template("EUR-EURIBOR-6M-3M-SWAPTION")?.float_float_swaption(
        EXPIRY,
        EFFECTIVE,
        TERMINATION,
        NOTIONAL,
        strike,
        vol,
        receive_spread,
    )?;
    Ok(AnyInstrument::from(option))
}

// --- 1. Mark the EUR market, with a EURIBOR 6M curve ---------------------------
// The EUR recipe builds the €STR discount curve and the EURIBOR 3M projection
// curve from the close. It builds no 6M curve, so that one is solved by hand:
// one calibration instrument per 6M swap quote, discounted on the recipe's €STR curve, then
// filed as the EURIBOR 6M projection. The basis swap reads all three.
fn mark_the_market() -> Result<MarketContext> {
    let close = MARKET_DATE;
    let base =
        MarketContext::new(close).with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?;
    let tenors = EURIBOR_6M_CLOSE
        .iter()
        .map(|(tenor, _)| tenor.parse::<Period>())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let quotes: Vec<f64> = EURIBOR_6M_CLOSE.iter().map(|(_, quote)| *quote).collect();
    let calibration_instruments =
        par_calibration_instruments("EUR-EURIBOR-6M-IRS", close, &tenors, &quotes, 1.0)?;
    let (estr, _) = base
        .curve(&"discount(EUR)".parse()?)
        .expect("the recipe built the EUR discount curve");
    let six_month = calibrate_with_on(
        &helixrs::MarketContext::new(close),
        &calibration_instruments,
        &*estr,
        &helixrs::CalibrationOptions::default(),
    )?;
    let market = base.with_projection("EUR-EURIBOR-6M", six_month.curve_value());
    let contents = market.contents();
    println!("market holds: {contents:?}");
    assert!(contents.contains(&("projection", "EUR-EURIBOR-6M".to_owned())));
    Ok(market)
}

// --- 2. The forward basis swap -------------------------------------------------
// EURIBOR 6M sets above EURIBOR 3M compounded, since a six-month loan to a
// bank carries more credit and liquidity risk than two three-month ones. So
// the spread that makes the swap fair is negative on the 6M leg: the 6M
// receiver gives some of the pickup back. Struck at the fair spread the swap
// is worth nothing; struck at minus 8bp the receiver keeps about 2bp a year.
fn forward_basis_swap(market: &MarketContext) -> Result<(f64, f64)> {
    let struck = basis_swap(STRIKE)?;
    let fair = struck.par_spread(market)?;
    let forward_value = struck.npv(market)?;
    println!(
        "fair spread {:.4}bp; struck at {:.1}bp the swap is worth {forward_value:.2}",
        fair * 1e4,
        STRIKE * 1e4
    );
    assert!(fair < 0.0, "the 6M leg gives up spread");
    assert!(
        basis_swap(fair)?.npv(market)?.abs() < 1e-6,
        "struck at the fair spread it is worth nothing"
    );
    assert!(
        forward_value > 0.0,
        "receiving more than the fair spread is worth something"
    );
    Ok((fair, forward_value))
}

// --- 3. Book the right to receive the spread leg -------------------------------
// The option expires two TARGET days before the swap starts, the day its first
// EURIBOR fixings are set. It is worth more than the swap it delivers: the
// holder can walk away if the fair spread has risen above the strike by then.
fn book(market: &MarketContext, forward_value: f64) -> Result<f64> {
    let receiver = swaption(VOL, true, STRIKE)?;
    let dates = receiver.contract_dates();
    let value = receiver.npv(market)?;
    println!(
        "expiry {}  effective {}  termination {}",
        dates[0].1, dates[1].1, dates[2].1
    );
    println!(
        "right to receive 6M {:+.1}bp at {:.0}bp vol: {value:.2}",
        STRIKE * 1e4,
        VOL * 1e4
    );
    assert_eq!(
        (dates[0].1, dates[1].1, dates[2].1),
        (EXPIRY, EFFECTIVE, TERMINATION)
    );
    assert!(
        value > forward_value && forward_value > 0.0,
        "the right is worth more than the obligation"
    );
    Ok(value)
}

// --- 4. Receiver less payer is the forward swap --------------------------------
// Hold the right to receive the spread leg and sell the right to pay it, at
// one strike. Whatever the fair spread is at expiry, one of the two is
// exercised and the swap is entered: the pair is the forward swap itself, at
// any volatility.
fn parity(market: &MarketContext, value: f64, fair: f64, forward_value: f64) -> Result<()> {
    let payer = swaption(VOL, false, STRIKE)?.npv(market)?;
    let gap = value - payer;
    println!("payer {payer:.2}; receiver - payer {gap:.2}; forward swap {forward_value:.2}");
    assert!(
        (gap - forward_value).abs() < 1e-6,
        "receiver - payer = forward swap"
    );
    let at_fair =
        swaption(VOL, true, fair)?.npv(market)? - swaption(VOL, false, fair)?.npv(market)?;
    assert!(
        at_fair.abs() < 1e-6,
        "struck at the fair spread the two rights are worth the same"
    );
    Ok(())
}

// --- 5. No volatility, then more of it -----------------------------------------
// If the fair spread cannot move, the holder knows today whether he will
// exercise: the receiver is worth the swap's value (it is positive), the
// payer nothing. Volatility adds the chance of a better outcome with the
// downside cut off, so the value rises with it.
fn volatility(market: &MarketContext, forward_value: f64) -> Result<()> {
    let intrinsic = swaption(0.0, true, STRIKE)?.npv(market)?;
    let payer = swaption(0.0, false, STRIKE)?.npv(market)?;
    println!("no volatility: receiver {intrinsic:.2}, payer {payer:.2}");
    assert!((intrinsic - forward_value.max(0.0)).abs() < 1e-6);
    assert_eq!(payer, 0.0);
    let ladder = [0.0, 0.0005, 0.0015, 0.0030]
        .iter()
        .map(|&vol| Ok(swaption(vol, true, STRIKE)?.npv(market)?))
        .collect::<Result<Vec<f64>>>()?;
    println!("receiver at 0bp, 5bp, 15bp, 30bp vol: {ladder:.0?}");
    assert!(
        ladder.windows(2).all(|w| w[0] < w[1]),
        "value rises with volatility"
    );
    Ok(())
}

// --- 6. The value by hand ------------------------------------------------------
// The swap's value is linear in its spread, so one more basis point on the
// spread leg is worth the same at any strike: the spread annuity. The swap is
// then annuity x (strike - fair spread), and the option is annuity x a
// Bachelier put on the fair spread, struck at the strike, over the Act/365F
// time to expiry.
fn by_hand(market: &MarketContext, value: f64, fair: f64, forward_value: f64) -> Result<()> {
    let annuity = (basis_swap(STRIKE + 0.0001)?.npv(market)? - forward_value) / 0.0001;
    let years = DayCountFraction::Act365Fixed.year_fraction(MARKET_DATE, EXPIRY);
    let by_hand = annuity * bachelier(fair, STRIKE, VOL, years, OptionKind::Put);
    println!("annuity {annuity:.2} per unit of spread; {years:.6} years to expiry");
    println!("by hand {by_hand:.2}; the option {value:.2}");
    assert!(
        (annuity * (STRIKE - fair) - forward_value).abs() < 1e-4,
        "swap = annuity x (strike - fair)"
    );
    assert!(
        (by_hand - value).abs() < 1e-4,
        "option = annuity x Bachelier"
    );
    Ok(())
}

fn main() -> Result<()> {
    let market = mark_the_market()?;
    let (fair, forward_value) = forward_basis_swap(&market)?;
    let value = book(&market, forward_value)?;
    parity(&market, value, fair, forward_value)?;
    volatility(&market, forward_value)?;
    by_hand(&market, value, fair, forward_value)
}
