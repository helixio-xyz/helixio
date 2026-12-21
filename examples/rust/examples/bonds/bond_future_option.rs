//! An option on the 10-year note future at the 2 November 2026 close — the
//! Rust twin of `examples/python/bonds/bond_future_option.py`, step for step on
//! the same verbs.
//!
//! What it is: a listed option to go long (call) or short (put) one Treasury
//! note future at a strike price. It is how a rates desk buys convexity on the
//! long end without touching the cash bonds: the option's underlying is the
//! future's quoted price, and the option lives and dies on the exchange.
//!
//! Convention: CBOT 10-year note options (template `CBOT-OZN`), one option on
//! one $100,000 future, premium quoted per 100, so one point is $1,000. A
//! month's option expires on the last Friday at least two business days before
//! the last business day of the month before the future's delivery month, and
//! exercises into the quarterly future that month rolls into. CBOT premiums are
//! paid up front, so the value is Black-76 on the futures price discounted to
//! expiry, and the option is American: early exercise is worth a non-negative
//! premium (Barone-Adesi-Whaley). Eurex and ICE margin their option premiums
//! like futures instead: nothing is paid up front, the value is undiscounted,
//! and early exercise adds nothing.
//!
//! What it shows:
//!   1. the market an option reads: the curve, the future's price, its vol;
//!   2. Black-76 on the futures price, discounted to expiry;
//!   3. put-call parity on the future, and the early-exercise premium;
//!   4. a strip of strikes: calls cheapen and puts dearen as the strike rises;
//!   5. the same option futures-style: undiscounted, no early exercise;
//!   6. a position: contracts scale it, selling reverses it.
//!
//! Limitations: `BondFutureOption` is partial. It values off the quoted
//! futures price, so its futures delta does not net with
//! `BondFuturePosition`'s curve delta; there is no smile model (the surface is
//! read sticky-strike); ICE lists no weekly gilt option, so an ICE weekly is a
//! stated expiry; Eurex's weekly future is read as the next monthly option's;
//! and an ICE monthly expiry on a holiday is refused rather than rolled.
//!
//! Market: `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared
//! market in `src/lib.rs`. The March 2027 futures price (112.40) and the flat
//! 5.5% option vol are made-up data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example bonds-bond_future_option

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, BondFutureOption, BondFutureOptionDiagnostics, Currency, ExerciseStyle,
    FutureOptionVolSurface, ListedFutureId, MarketContext, OptionKind, PremiumStyle, VolConvention,
    black76, bond_future_option_diagnostics, bond_future_option_from_template,
};
use jiff::civil::date;

// Made-up data for illustration, not a market record: the March 2027 10-year
// note future at 112.40, a flat 5.5% lognormal price vol on its options, and a
// call struck at 112.50 (a little out of the money).
const CONTRACT: &str = "CBOT-ZN-2027-03";
const FUTURES_PRICE: f64 = 112.40;
const VOL: f64 = 0.055;
const STRIKE: f64 = 112.50;
const POINT: f64 = 1_000.0; // dollars per point per contract

/// The March 2027 option month at `strike`, as the instrument every reading takes.
fn listed(strike: f64, kind: OptionKind) -> Result<AnyInstrument> {
    let option = bond_future_option_from_template("CBOT-OZN", 2027, 3, strike, kind)?;
    Ok(AnyInstrument::from(option))
}

fn print_seen(seen: &BondFutureOptionDiagnostics) {
    for (field, value) in [
        ("futures_price", seen.futures_price),
        ("vol", seen.vol),
        ("time", seen.time),
        ("discount", seen.discount),
        ("european", seen.european),
        ("early_exercise", seen.early_exercise),
    ] {
        println!("{field:16} {value:.6}");
    }
}

// --- 1. The market an option reads -------------------------------------------
// Three things: the SOFR curve (to discount a paid premium from expiry), the
// future's quoted settlement price (the option's underlying, read as it
// trades, not rebuilt from the cheapest-to-deliver), and the option vol
// surface keyed by the same listed contract. The March option month exercises
// into the March future and expires in February.
fn the_market() -> Result<MarketContext> {
    let contract: ListedFutureId = CONTRACT.parse()?;
    let close = MARKET_DATE;
    let market = MarketContext::new(close)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_future_price(contract.clone(), FUTURES_PRICE)?
        .with_future_option_vols(
            contract.clone(),
            FutureOptionVolSurface::flat(close, VOL, VolConvention::Lognormal)?,
        );
    let quoted = market
        .future_price(&contract)
        .expect("the pinned futures price");
    println!("future   {CONTRACT} at {quoted:.4}");
    println!("options  CBOT-OZN March 2027, struck at {STRIKE:.2}");
    assert_eq!(quoted, FUTURES_PRICE);
    Ok(market)
}

// --- 2. Black-76 on the futures price ----------------------------------------
// A future costs nothing to enter, so its price is already the forward: the
// European value is Black-76 on it with no carry, and because CBOT premiums
// are paid today for a payoff at expiry, it is discounted from expiry on the
// collateral curve. Time runs on ACT/365 Fixed from the close.
fn black_on_the_future(market: &MarketContext) -> Result<(BondFutureOptionDiagnostics, f64)> {
    let seen = bond_future_option_diagnostics(&listed(STRIKE, OptionKind::Call)?, market)?;
    print_seen(&seen);
    let black: f64 = black76(
        seen.futures_price,
        STRIKE,
        seen.vol,
        seen.time,
        OptionKind::Call,
    )?;
    assert_eq!(seen.european, black * seen.discount);
    assert!(0.0 < seen.discount && seen.discount < 1.0);
    assert!(seen.futures_price == FUTURES_PRICE && seen.vol == VOL);
    Ok((seen, black))
}

// --- 3. Put-call parity, and early exercise ----------------------------------
// On a future, long a call and short a put at one strike is a long future
// struck at that strike, paid at expiry: C - P = D (F - K). American exercise
// can only add value, so the early-exercise part is never negative, and the
// booked value per contract is (European + early exercise) x $1,000.
fn parity_and_early_exercise(
    market: &MarketContext,
    seen: &BondFutureOptionDiagnostics,
) -> Result<f64> {
    let other = bond_future_option_diagnostics(&listed(STRIKE, OptionKind::Put)?, market)?;
    let parity = seen.european - other.european;
    let value = listed(STRIKE, OptionKind::Call)?.npv(market)?;
    println!(
        "call - put        {parity:.6}  against D (F - K) {:.6}",
        seen.discount * (FUTURES_PRICE - STRIKE)
    );
    println!(
        "early exercise    {:.6} call, {:.6} put",
        seen.early_exercise, other.early_exercise
    );
    println!("value, 1 contract {value:.2}");
    assert!((parity - seen.discount * (FUTURES_PRICE - STRIKE)).abs() < 1e-12);
    assert!(seen.early_exercise >= 0.0 && other.early_exercise >= 0.0);
    assert!((value - (seen.european + seen.early_exercise) * POINT).abs() < 1e-9);
    Ok(value)
}

// --- 4. A strip of strikes ---------------------------------------------------
// Strikes are listed in quarter points. Across them a call loses value and a
// put gains it, and at every strike parity holds on the European parts: the
// vol and the discount are the same for all of them on a flat surface.
fn strip_of_strikes(market: &MarketContext) -> Result<()> {
    println!("strike     call      put");
    let mut strip = Vec::new();
    for strike in [111.50, 112.00, 112.50, 113.00, 113.50] {
        let c = bond_future_option_diagnostics(&listed(strike, OptionKind::Call)?, market)?;
        let p = bond_future_option_diagnostics(&listed(strike, OptionKind::Put)?, market)?;
        strip.push((c.european, p.european));
        println!("{strike:7.2}  {:7.4}  {:7.4}", c.european, p.european);
        assert!(((c.european - p.european) - c.discount * (FUTURES_PRICE - strike)).abs() < 1e-12);
    }
    assert!(
        strip.windows(2).all(|w| w[0].0 > w[1].0 && w[0].1 < w[1].1),
        "calls cheapen, puts dearen"
    );
    Ok(())
}

// --- 5. The same option, futures-style ----------------------------------------
// Booked like a Eurex or ICE option: the premium is margined daily like the
// future, so nothing is paid up front and nothing is discounted, and since an
// unpaid premium earns no interest there is no reason to exercise early.
fn futures_style(
    market: &MarketContext,
    seen: &BondFutureOptionDiagnostics,
    black: f64,
) -> Result<()> {
    let margined = AnyInstrument::from(BondFutureOption::new(
        CONTRACT.parse()?,
        date(2027, 2, 19),
        STRIKE,
        OptionKind::Call,
        PremiumStyle::FuturesStyle,
        ExerciseStyle::American,
        Currency::new("USD")?,
    )?);
    let style = bond_future_option_diagnostics(&margined, market)?;
    println!(
        "futures-style     discount {:.6}  european {:.6}",
        style.discount, style.european
    );
    assert!(style.discount == 1.0 && style.early_exercise == 0.0);
    assert!(
        (style.european - black).abs() < 1e-12,
        "Black-76, undiscounted"
    );
    assert!(style.european > seen.european);
    Ok(())
}

// --- 6. A position -------------------------------------------------------------
// Ten calls bought: ten times one. Ten sold: the same value with the sign
// reversed.
fn position(market: &MarketContext, value: f64) -> Result<()> {
    let ten = bond_future_option_from_template("CBOT-OZN", 2027, 3, STRIKE, OptionKind::Call)?
        .with_contracts(10.0)?;
    let long = AnyInstrument::from(ten.clone()).npv(market)?;
    let sold = AnyInstrument::from(ten.with_position(helixrs::Position::Short)).npv(market)?;
    println!("10 long           {long:.2}");
    println!("10 short          {sold:.2}");
    assert!((long - 10.0 * value).abs() < 1e-6);
    assert_eq!(sold, -long);
    Ok(())
}

fn main() -> Result<()> {
    let market = the_market()?;
    let (seen, black) = black_on_the_future(&market)?;
    let value = parity_and_early_exercise(&market, &seen)?;
    strip_of_strikes(&market)?;
    futures_style(&market, &seen, black)?;
    position(&market, value)
}
