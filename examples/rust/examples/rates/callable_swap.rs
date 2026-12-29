//! A cancellable SOFR swap on the Hull-White lattice, in six steps — the Rust
//! twin of `examples/python/rates/callable_swap.py`, step for step on the same
//! verbs.
//!
//! What it is: a callable (cancellable) swap is a swap one side may terminate,
//! at no cost, on a set of dates. Corporates pay fixed on one to hedge a loan
//! they may prepay; issuers receive fixed on one to swap a callable bond back
//! to floating, so the swap dies when the bond is called. Cancelling a swap is
//! entering the reversed swap from that date, so the cancellation right is a
//! Bermudan swaption on the same dates, struck at the swap's own fixed rate.
//!
//! Convention: the swap is USD-SOFR-OIS: annual fixed on Act/360 against
//! compounded SOFR, spot two New York business days after trade. This one is
//! six years, non-call two: cancellable on notice two business days before
//! each anniversary from the second to the fifth. The right has no quoted vol
//! of its own, so it is priced as a Bermudan on the one-factor Hull-White
//! lattice the market carries.
//!
//! What it shows:
//!  1. a USD market marked from the close, with Hull-White pinned;
//!  2. the holder's right: paying fixed, the swap plus a bought receiver
//!     Bermudan, rebuilt by hand;
//!  3. the counterparty's right: the swap less a sold payer Bermudan;
//!  4. a right is never worth less than nothing, to either side;
//!  5. striking the cancellable at zero cost: the payer pays above the plain
//!     swap's par rate for the right to walk away;
//!  6. more short-rate vol makes the holder's right worth more.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The Hull-White parameters below are made-up data for
//! illustration, not a market record or a calibration; so are the trade terms.
//!
//! Run:  cargo run -p helixio-examples --example rates-callable_swap

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, BermudanSwaption, CallableBy, CallableSwap, Currency, MarketContext,
    OvernightIndexedSwap, Side, SwaptionUnderlying, Termination, template,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: Hull-White one-factor
// parameters (mean reversion, short-rate vol).
const HW_MEAN_REVERSION: f64 = 0.03;
const HW_SIGMA: f64 = 0.0095;

const NOTIONAL: f64 = 40e6;
const RATE: f64 = 0.0385;
/// Non-call two: notice two business days before the 2nd to 5th anniversaries
/// of the swap's 4 November 2026 start.
const CANCEL_DATES: [Date; 4] = [
    date(2028, 11, 2),
    date(2029, 11, 1),
    date(2030, 10, 31),
    date(2031, 10, 31),
];

fn cancel_dates() -> Vec<Date> {
    CANCEL_DATES.to_vec()
}

/// A six-year SOFR swap from spot at `rate`.
fn swap(side: Side, rate: f64) -> Result<OvernightIndexedSwap> {
    let AnyInstrument::Ois(swap) = template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("6Y".parse::<Termination>()?)?
        .with_notional(NOTIONAL)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()?
    else {
        unreachable!("a SOFR swap is an overnight indexed swap")
    };
    Ok(swap)
}

/// The payer swap at `rate`, cancellable on the cancel dates by `by`.
fn callable_payer(by: CallableBy, rate: f64) -> Result<AnyInstrument> {
    let underlying = SwaptionUnderlying::Ois(swap(Side::Payer, rate)?);
    Ok(AnyInstrument::from(CallableSwap::new(
        underlying,
        cancel_dates(),
        by,
    )?))
}

/// The cancellation right as a Bermudan on the same swap and dates, struck at
/// the swap's own rate.
fn right(kind: Side) -> Result<AnyInstrument> {
    let side = if kind == Side::Payer {
        Side::Payer
    } else {
        Side::Receiver
    };
    let underlying = SwaptionUnderlying::Ois(swap(side, RATE)?);
    let option = BermudanSwaption::new(underlying, cancel_dates(), RATE, kind)?;
    Ok(AnyInstrument::from(option))
}

// --- 1. Mark the market and pin the model --------------------------------------
// The SOFR curve values the swap; Hull-White values the right to cancel it. A
// real desk calibrates the model to the co-terminal European swaptions that
// hedge this right; here the parameters are simply pinned.
fn mark_the_market() -> Result<(MarketContext, f64)> {
    let usd = Currency::USD;
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_hull_white(usd, HW_MEAN_REVERSION, HW_SIGMA);
    let payer = AnyInstrument::Ois(swap(Side::Payer, RATE)?);
    let plain = payer.npv(&market)?;
    println!(
        "six-year payer at {:.2}%: {plain:.2} (par {:.5}%)",
        RATE * 100.0,
        payer.par_rate(&market)? * 100.0
    );
    Ok((market, plain))
}

// --- 2. The holder's right ---------------------------------------------------------
// Paying fixed, the holder cancels when rates have fallen: the swap is then a
// liability and walking away from it is entering a receiver swap from that
// date. So the right is a receiver Bermudan, bought, and the cancellable swap
// is the plain swap plus it.
fn holders_right(market: &MarketContext, plain: f64) -> Result<f64> {
    let holder = callable_payer(CallableBy::Holder, RATE)?.npv(market)?;
    let holder_by_hand = plain + right(Side::Receiver)?.npv(market)?;
    println!("holder cancellable {holder:.2}   swap + receiver Bermudan {holder_by_hand:.2}");
    assert!(
        (holder - holder_by_hand).abs() < 1e-6,
        "cancellable = swap + bought receiver Bermudan"
    );
    Ok(holder)
}

// --- 3. The counterparty's right ---------------------------------------------------
// Sold to the counterparty, the right is theirs. They receive fixed, so they
// cancel when rates have risen, which is entering a payer swap: the holder is
// short a payer Bermudan.
fn counterpartys_right(market: &MarketContext, plain: f64) -> Result<f64> {
    let sold = callable_payer(CallableBy::Counterparty, RATE)?.npv(market)?;
    let sold_by_hand = plain - right(Side::Payer)?.npv(market)?;
    println!("counterparty cancellable {sold:.2}   swap - payer Bermudan {sold_by_hand:.2}");
    assert!(
        (sold - sold_by_hand).abs() < 1e-6,
        "cancellable = swap - sold payer Bermudan"
    );
    Ok(sold)
}

// --- 4. A right is worth something --------------------------------------------
// Owning the right can only help the owner, so the holder's cancellable is
// worth at least the plain swap and the one sold to the counterparty at most.
fn worth_something(holder: f64, plain: f64, sold: f64) {
    println!(
        "holder's right {:.2}; counterparty's right {:.2}",
        holder - plain,
        plain - sold
    );
    assert!(holder > plain && plain > sold);
}

// --- 5. Strike the cancellable at zero cost ---------------------------------------
// A client who wants the right to cancel pays for it in the fixed rate. The
// zero-cost rate is the one at which the holder's cancellable is worth
// nothing; bisection finds it, since a higher rate always costs a payer.
// It sits above the plain swap's par rate: the gap is the right's running
// premium, in rate.
fn zero_cost(market: &MarketContext) -> Result<()> {
    let par = AnyInstrument::Ois(swap(Side::Payer, RATE)?).par_rate(market)?;
    let (mut low, mut high) = (par, par + 0.0100);
    for _ in 0..40 {
        let mid = f64::midpoint(low, high);
        if callable_payer(CallableBy::Holder, mid)?.npv(market)? > 0.0 {
            low = mid;
        } else {
            high = mid;
        }
    }
    let breakeven = callable_payer(CallableBy::Holder, RATE)?.par_rate(market)?;
    assert!((breakeven - f64::midpoint(low, high)).abs() < 1e-9);
    println!(
        "zero-cost cancellable rate {:.5}%, {:.1}bp over par",
        breakeven * 100.0,
        1e4 * (breakeven - par)
    );
    assert!(
        callable_payer(CallableBy::Holder, breakeven)?
            .npv(market)?
            .abs()
            < 1.0
    );
    assert!(
        breakeven > par,
        "the right to cancel costs a payer extra fixed"
    );
    Ok(())
}

// --- 6. Short-rate vol --------------------------------------------------------------
// The right is an option, so it gains from vol: with a wider Hull-White
// sigma the holder's cancellable is worth more, the plain swap the same.
fn short_rate_vol(market: &MarketContext, holder: f64, plain: f64) -> Result<()> {
    let wider = market
        .clone()
        .with_hull_white(Currency::USD, HW_MEAN_REVERSION, HW_SIGMA + 0.0015);
    let more = callable_payer(CallableBy::Holder, RATE)?.npv(&wider)?;
    println!("sigma +15bp: holder cancellable {holder:.2} -> {more:.2}");
    assert!(more > holder);
    let swap_wider = AnyInstrument::Ois(swap(Side::Payer, RATE)?).npv(&wider)?;
    assert!(
        (swap_wider - plain).abs() < 1e-6,
        "the model does not touch the swap"
    );
    Ok(())
}

// Who cancels, and when? The holder's right goes when rates have fallen, the
// counterparty's when they have risen. Probabilities are undiscounted, under
// the model's risk-neutral measure.
fn who_cancels(market: &MarketContext) -> Result<()> {
    for by in [CallableBy::Holder, CallableBy::Counterparty] {
        let when = callable_payer(by, RATE)?.exercise_probabilities(market, None)?;
        let side = when["exercised_by"].text().expect("a text column");
        let read = |name: &str| when[name].numbers().expect("a number column");
        let first = read("first_exercise_probability");
        for (i, date) in CANCEL_DATES.iter().enumerate() {
            println!("{date} cancelled by {}: {:.6}", side[i], first[i]);
        }
        println!(
            "never cancelled {:.6}",
            read("never_exercised_probability")[0]
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    let (market, plain) = mark_the_market()?;
    let holder = holders_right(&market, plain)?;
    let sold = counterpartys_right(&market, plain)?;
    worth_something(holder, plain, sold);
    zero_cost(&market)?;
    short_rate_vol(&market, holder, plain)?;
    who_cancels(&market)
}
