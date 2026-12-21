//! A EURIBOR zero-coupon swap at the 2 November 2026 close, in six steps — the
//! Rust twin of `examples/python/rates/zero_coupon_swap.py`, step for step on
//! the same verbs.
//!
//! What it is: a zero-coupon swap (ZCS) exchanges two single payments at
//! maturity: the fixed payer pays a fixed rate compounded over the whole life,
//! the floating payer pays EURIBOR 3M compounded quarter by quarter over the
//! same life. Nothing changes hands in between. Pension funds and insurers use
//! it to hedge a single long-dated liability; on a dealer's book it is the
//! cleanest way to see compounding, because the coupons never leave the trade.
//!
//! Convention: EUR-EURIBOR-3M-ZCS spot is two TARGET business days after the
//! trade date. The fixed side accrues on 1/1, one year fraction per whole year,
//! so the payment is N x ((1 + K)^years - 1). The floating side compounds each
//! quarter's EURIBOR 3M fixing on Act/360, N x (prod(1 + L_i tau_i) - 1), and
//! each quarter fixes two TARGET days before it starts. Both payments fall on
//! the same (adjusted) maturity date and are netted.
//!
//! What it shows:
//!  1. a EUR market marked from the close, with the EURIBOR 3M curve;
//!  2. a seven-year zero-coupon swap, and payer = - receiver;
//!  3. one payment per side: each amount rebuilt from its rates, and the rows'
//!     present values summing to the value;
//!  4. struck at its par rate the swap is worth nothing; above par the payer
//!     loses, and the value falls as the fixed rate rises;
//!  5. the fixed side on its own: compounded against simple accrual, and the
//!     compounded leg is the swap's own fixed payment;
//!  6. a parallel move of the quote sheet: a payer gains when rates rise.
//!
//! Market: `EUR_CLOSE` (made-up €STR OIS and EURIBOR 3M swap closes) from the
//! shared market in `src/lib.rs`. The trade terms are made up for illustration.
//!
//! Run:  cargo run -p helixio-examples --example rates-zero_coupon_swap

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AccrualCompounding, AnyInstrument, AnyTemplate, Currency, Direction, MarketContext, Period,
    QuoteSheet, ZeroCouponSwap, accumulated_fixed_leg_by_period, template,
};

const NOTIONAL: f64 = 25e6;
/// The fixed rate the client asked for, in decimal: 2.65%.
const RATE: f64 = 0.0265;

/// A seven-year EURIBOR zero-coupon swap from spot, paying `rate` fixed unless
/// `receiver`.
fn zcs(rate: f64, receiver: bool) -> Result<AnyInstrument> {
    let AnyTemplate::Zcs(terms) = template("EUR-EURIBOR-3M-ZCS")? else {
        unreachable!("a zero-coupon swap template")
    };
    let swap =
        ZeroCouponSwap::from_template(&terms, MARKET_DATE, "7Y".parse::<Period>()?, NOTIONAL, rate);
    let swap = if receiver {
        swap.with_side(helixrs::Side::Receiver)
    } else {
        swap
    };
    Ok(AnyInstrument::from(swap))
}

// --- 1. Mark the EUR market ----------------------------------------------------
// The EUR recipe builds two curves from the close: €STR OIS discounts every
// EUR cashflow collateralised in EUR cash (and projects €STR), and the EURIBOR
// 3M swaps then calibrate a separate projection curve for EURIBOR 3M, solved
// on top of the €STR discounting. A EURIBOR trade needs both: the projection
// curve sets the floating amounts, the discount curve sets what they are worth.
fn mark_the_market() -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?;
    let contents = market.contents();
    println!("market holds: {contents:?}");
    assert!(contents.contains(&("projection", "EUR-EURIBOR-3M".to_owned())));
    Ok(market)
}

// --- 2. Book a seven-year zero-coupon swap -------------------------------------
// Paying 2.65% compounded for seven years against EURIBOR 3M compounded. The
// template dates the trade (spot, maturity, roll) from the close. Payer and
// receiver are the same contract seen from the two sides, so their values are
// exact negatives of each other.
fn book(market: &MarketContext) -> Result<(AnyInstrument, AnyInstrument, f64)> {
    let (payer, receiver) = (zcs(RATE, false)?, zcs(RATE, true)?);
    let dates = payer.contract_dates();
    let par = payer.par_rate(market)?;
    let npv = payer.npv(market)?;
    println!("effective {}  maturity {}", dates[0].1, dates[1].1);
    println!(
        "par rate {:.5}%   payer at {:.2}%: {npv:.2}",
        par * 100.0,
        RATE * 100.0
    );
    assert_eq!(receiver.npv(market)?, -npv, "payer = - receiver");
    assert_eq!(
        npv > 0.0,
        RATE < par,
        "paying below par is worth something, above par it costs"
    );
    Ok((payer, receiver, par))
}

// --- 3. One payment per side -----------------------------------------------------
// The records show the fixed coupon, the quarterly EURIBOR periods that
// compound into the floating payment, and one settlement row per side: the
// only cash that ever moves. The fixed payment is the rate compounded over the
// 1/1 year count; the floating payment is the product of the quarterly
// growth factors less one. Both settle on the maturity date at the same
// discount factor, and the settlement rows' present values are the value.
fn one_payment_per_side(payer: &AnyInstrument, market: &MarketContext) -> Result<f64> {
    let table = payer.cashflow_records(market)?;
    println!("{table}");
    let (kinds, rates, taus, amounts, pvs, paid_on) = (
        table["kind"].text().expect("text"),
        table["rate"].numbers().expect("numbers"),
        table["year_fraction"].numbers().expect("numbers"),
        table["amount"].numbers().expect("numbers"),
        table["pv"].numbers().expect("numbers"),
        table["payment_date"].dates().expect("dates"),
    );
    let settled: Vec<usize> = (0..table.len())
        .filter(|&i| kinds[i] == "Settlement")
        .collect();
    let fixed = kinds
        .iter()
        .position(|k| k == "Fixed")
        .expect("a fixed coupon");
    let years = taus[fixed];
    let mut growth = 1.0;
    for i in 0..table.len() {
        if kinds[i] == "Ibor" {
            growth *= 1.0 + rates[i] * taus[i];
        }
    }
    let (fixed_pay, float_pay) = (amounts[settled[0]], amounts[settled[1]]);
    println!("fixed pays {fixed_pay:.2} over {years:.0} years; EURIBOR pays {float_pay:.2}");
    assert!((fixed_pay - NOTIONAL * ((1.0 + RATE).powf(years) - 1.0)).abs() < 1e-6);
    assert!((float_pay - NOTIONAL * (growth - 1.0)).abs() < 1e-4);
    let maturity = payer.contract_dates()[1].1;
    assert!(paid_on[settled[0]] == Some(maturity) && paid_on[settled[1]] == Some(maturity));
    let total: f64 = settled.iter().map(|&i| pvs[i]).sum();
    assert!(
        (total - payer.npv(market)?).abs() < 1e-6,
        "the rows' present values are the value"
    );
    Ok(fixed_pay)
}

// --- 4. Struck at par -------------------------------------------------------------
// The par rate is the fixed rate whose compounded payment equals the projected
// floating payment, so the swap struck there is worth nothing. A fixed payer
// is short the fixed rate: every basis point more he pays costs him, so the
// value falls as the strike rises, through zero at par.
fn struck_at_par(par: f64, market: &MarketContext) -> Result<()> {
    let at_par = zcs(par, false)?.npv(market)?;
    println!("at par {at_par:.6}");
    assert!(at_par.abs() < 1e-6);
    let ladder = [-0.0050, -0.0010, 0.0, 0.0010, 0.0050]
        .iter()
        .map(|shift| Ok(zcs(par + shift, false)?.npv(market)?))
        .collect::<Result<Vec<f64>>>()?;
    println!("payer value from par - 50bp to par + 50bp: {ladder:.0?}");
    assert!(
        ladder.windows(2).all(|w| w[0] > w[1]),
        "value falls as the fixed rate rises"
    );
    Ok(())
}

// --- 5. The fixed side on its own ----------------------------------------------
// What makes a leg zero-coupon is how it accumulates, not its coupon. On 1/1
// measured year by year the leg counts one year per year, and compounding it
// gives N((1+K)^n - 1): exactly the swap's fixed payment. Simple accrual,
// N K n, pays less, the interest-on-interest a compounded leg earns and a
// simple one does not. The difference is real money a term sheet must name.
fn fixed_side(payer: &AnyInstrument, fixed_pay: f64, market: &MarketContext) -> Result<()> {
    let dates = payer.contract_dates();
    let paid = |how: AccrualCompounding| -> Result<f64> {
        let leg = accumulated_fixed_leg_by_period(
            Currency::EUR,
            dates[0].1,
            dates[1].1,
            "1Y".parse()?,
            NOTIONAL,
            RATE,
            "1/1".parse()?,
            how,
            Direction::Receive,
        )?;
        let records = leg.cashflow_records(market, &Currency::EUR.into())?;
        let kinds = records["kind"].text().expect("text");
        let at = kinds
            .iter()
            .position(|k| k == "Settlement")
            .expect("a settlement row");
        Ok(records["amount"].numbers().expect("numbers")[at])
    };
    let (compounded, simple) = (
        paid(AccrualCompounding::Compounded)?,
        paid(AccrualCompounding::Simple)?,
    );
    println!("compounded leg pays {compounded:.2}; simple pays {simple:.2}");
    assert!(
        (compounded - fixed_pay).abs() < 1e-6,
        "the compounded leg is the swap's fixed side"
    );
    assert!((simple - NOTIONAL * RATE * 7.0).abs() < 1e-6);
    assert!(
        compounded > simple,
        "compounding earns interest on interest"
    );
    Ok(())
}

// --- 6. A parallel move of the quotes ----------------------------------------
// Move every quote on the EUR sheet up 10bp and mark again. The projected
// EURIBOR payment grows while the fixed payment is set, so the payer gains;
// the receiver loses the same. The ZCS's whole risk sits at maturity, which is
// why its rate sensitivity is larger than a coupon swap's of the same tenor.
fn parallel_move(
    payer: &AnyInstrument,
    receiver: &AnyInstrument,
    market: &MarketContext,
) -> Result<()> {
    let shifted = QuoteSheet::from_rows(
        EUR_CLOSE
            .iter()
            .map(|&(t, tenor, q)| (t, tenor, q + 0.0010)),
    )?;
    let up = MarketContext::new(MARKET_DATE).with_recipe_quotes(Currency::EUR, &shifted)?;
    let npv = payer.npv(market)?;
    let pnl = payer.npv(&up)? - npv;
    println!("+10bp on every EUR quote: payer P&L {pnl:.2}");
    assert!(pnl > 0.0, "a payer gains when rates rise");
    assert!(
        ((receiver.npv(&up)? + npv) + pnl).abs() < 1e-6,
        "and the receiver loses the same"
    );
    Ok(())
}

fn main() -> Result<()> {
    let market = mark_the_market()?;
    let (payer, receiver, par) = book(&market)?;
    let fixed_pay = one_payment_per_side(&payer, &market)?;
    struck_at_par(par, &market)?;
    fixed_side(&payer, fixed_pay, &market)?;
    parallel_move(&payer, &receiver, &market)
}
