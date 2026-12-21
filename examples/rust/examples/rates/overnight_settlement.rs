//! How a SOFR swap's floating coupon settles at the 2 November 2026 close:
//! margin and rounding — the Rust twin of
//! `examples/python/rates/overnight_settlement.py`, step for step on the same
//! verbs.
//!
//! What it is: an overnight indexed swap's floating coupon pays SOFR
//! compounded daily over the period. Two contract terms change the rate that
//! is finally paid. A margin (a spread over SOFR) can be added once to the
//! compounded rate or added to every daily rate and compounded with it. And
//! the final rate is often rounded to a stated number of decimal places before
//! the amount is worked out. Both are small, both are in the confirmation, and
//! a booking that gets either wrong pays the wrong cash.
//!
//! Convention: USD-SOFR-OIS pays annually on Act/360, two business days after
//! the period ends; an 18-month swap has a six-month first period. Rates are
//! decimals: a margin of 0.0025 is 25bp, and a rounding precision of 5 keeps
//! five decimal places of the decimal rate, a grid of 0.1bp. "Simple" margin
//! (the default) settles at the compounded SOFR rate plus the margin; "daily"
//! margin compounds SOFR plus the margin day by day. Rounding is applied last,
//! to the rate including the margin.
//!
//! What it shows:
//!   1. a USD market marked from the close;
//!   2. the compounded rate with no margin: it is the rate that settles;
//!   3. a margin added after compounding: the rate moves by exactly the margin
//!      and the value by the margin times the leg's annuity;
//!   4. the same margin compounded daily: it earns interest on itself, so the
//!      effective margin is larger and grows with the period;
//!   5. rounding the settlement rate: it moves by at most half the grid, and
//!      the amount paid is the rounded rate on the notional.
//!
//! Market: `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared
//! market in `src/lib.rs`. The trade terms are made up for illustration.
//!
//! Run:  cargo run -p helixio-examples --example rates-overnight_settlement

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, Currency, MarketContext, OvernightSpreadCompounding, ProductBuilder, Side,
    Termination, template,
};

// Made-up terms: an 18-month payer swap on 40 million at 3.80% fixed, its
// floating leg carrying a 25bp margin.
const NOTIONAL: f64 = 40e6;
const FIXED_RATE: f64 = 0.038;
const MARGIN: f64 = 0.0025;

/// The floating leg's rates and cash, one entry per coupon.
struct Settled {
    /// The rate before rounding.
    raw: Vec<f64>,
    /// The margin's effect on the rate.
    effective: Vec<f64>,
    /// The rate that settles.
    settlement: Vec<f64>,
    amount: Vec<f64>,
    year_fraction: Vec<f64>,
    discount_factor: Vec<f64>,
}

fn settled(swap: &AnyInstrument, market: &MarketContext) -> Result<Settled> {
    let floating = swap.legs().expect("a swap has legs")[1];
    let rates = floating.overnight_rates(market, &Currency::USD.into())?;
    let cash = floating.cashflow_records(market, &Currency::USD.into())?;
    let column = |table: &helixrs::Records, name: &str| -> Vec<f64> {
        table[name].numbers().expect("numbers").to_vec()
    };
    Ok(Settled {
        raw: column(&rates, "raw_rate"),
        effective: column(&rates, "effective_spread"),
        settlement: column(&rates, "settlement_rate"),
        amount: column(&cash, "amount"),
        year_fraction: column(&cash, "year_fraction"),
        discount_factor: column(&cash, "discount_factor"),
    })
}

// --- 1. Mark the USD market ----------------------------------------------------
// One SOFR curve from the close both projects the overnight rates still to be
// published and discounts the dollar payments.
fn mark_the_market() -> Result<(MarketContext, ProductBuilder)> {
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let contents = market.contents();
    println!("market holds: {contents:?}");
    assert!(contents.contains(&("projection", "USD-SOFR".to_owned())));
    let draft = template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("18M".parse::<Termination>()?)?
        .with_notional(NOTIONAL)
        .with_fixed_rate(FIXED_RATE)
        .with_side(Side::Payer);
    Ok((market, draft))
}

// --- 2. The compounded rate with no margin -------------------------------------
// With no margin and no rounding, the rate that settles is SOFR compounded
// over the period, nothing else. The payer pays 3.80% fixed against it; the
// annuity is what one unit of rate on the floating leg is worth, the notional
// times each period's year fraction and discount factor.
fn no_margin(
    draft: &ProductBuilder,
    market: &MarketContext,
) -> Result<(AnyInstrument, Settled, f64)> {
    let plain = draft.build()?;
    let floating = plain.legs().expect("a swap has legs")[1];
    println!(
        "{}",
        floating.overnight_rates(market, &Currency::USD.into())?
    );
    let rates = settled(&plain, market)?;
    let annuity: f64 = rates
        .year_fraction
        .iter()
        .zip(&rates.discount_factor)
        .map(|(tau, df)| NOTIONAL * tau * df)
        .sum();
    println!(
        "plain swap {:.2}; floating annuity {annuity:.2}",
        plain.npv(market)?
    );
    assert!(
        rates.effective == [0.0, 0.0] && rates.settlement == rates.raw,
        "no margin: the compounded rate settles"
    );
    Ok((plain, rates, annuity))
}

// --- 3. A margin added after compounding ---------------------------------------
// The simple margin is added once to the compounded rate, so each coupon
// settles exactly 25bp higher. The floating receiver gains the margin on the
// annuity, to the cent.
fn simple_margin(
    draft: &ProductBuilder,
    market: &MarketContext,
    plain: &AnyInstrument,
    flat: &[f64],
    annuity: f64,
) -> Result<(AnyInstrument, Settled)> {
    let simple = draft.clone().with_spread(MARGIN)?.build()?;
    let rates = settled(&simple, market)?;
    let gain = simple.npv(market)? - plain.npv(market)?;
    let percent: Vec<f64> = rates.settlement.iter().map(|r| r * 100.0).collect();
    println!("simple margin: settles at {percent:.6?}; worth {gain:.2} more");
    assert!(
        rates
            .settlement
            .iter()
            .zip(flat)
            .all(|(s, f)| (s - (f + MARGIN)).abs() < 1e-12)
    );
    assert!(
        rates.effective.iter().all(|e| (e - MARGIN).abs() < 1e-12),
        "the effective margin is the stated one"
    );
    assert!(
        (gain - MARGIN * annuity).abs() < 1e-6,
        "value moves by margin x annuity"
    );
    Ok((simple, rates))
}

// --- 4. The same margin compounded daily ---------------------------------------
// Compounded daily, SOFR plus 25bp grows day on day, so the margin earns
// interest on itself and on SOFR's interest. The effective margin comes out
// above 25bp, more so over the one-year period than over the six-month one.
// The floating receiver is better off than under the simple rule.
fn daily_margin(
    draft: &ProductBuilder,
    market: &MarketContext,
    simple: &AnyInstrument,
    flat: &[f64],
) -> Result<()> {
    let with_margin = draft.clone().with_spread(MARGIN)?;
    let daily = with_margin
        .clone()
        .with_spread_compounding(OvernightSpreadCompounding::Daily)?
        .build()?;
    let floating = daily.legs().expect("a swap has legs")[1];
    println!(
        "{}",
        floating.overnight_rates(market, &Currency::USD.into())?
    );
    let rates = settled(&daily, market)?;
    let extra = daily.npv(market)? - simple.npv(market)?;
    let basis_points: Vec<f64> = rates.effective.iter().map(|e| e * 1e4).collect();
    println!("daily margin: effective {basis_points:.4?}; worth {extra:.2} more than simple");
    assert!(
        rates.effective.iter().all(|&e| e > MARGIN),
        "the margin earns interest"
    );
    assert!(
        rates.effective[1] > rates.effective[0],
        "more so over the longer period"
    );
    assert!(
        rates
            .settlement
            .iter()
            .zip(flat)
            .zip(&rates.effective)
            .all(|((s, f), e)| (s - (f + e)).abs() < 1e-12)
    );
    assert!(extra > 0.0);
    let stated = with_margin
        .with_spread_compounding(OvernightSpreadCompounding::Simple)?
        .build()?;
    assert_eq!(stated.npv(market)?, simple.npv(market)?);
    Ok(())
}

// --- 5. Rounding the settlement rate -------------------------------------------
// Rounding to five decimal places snaps the rate to a 0.1bp grid, so it moves
// by at most half of that, 0.05bp; to four places, by at most 0.5bp. The
// amount paid is then the rounded rate on the notional for the period, and the
// value moves by no more than half the grid on the annuity.
fn rounding(
    draft: &ProductBuilder,
    market: &MarketContext,
    simple: &AnyInstrument,
    raw: &[f64],
    annuity: f64,
) -> Result<()> {
    let with_margin = draft.clone().with_spread(MARGIN)?;
    for precision in [5_u8, 4] {
        let rounded = with_margin
            .clone()
            .with_rounding_precision(Some(precision))?
            .build()?;
        let rates = settled(&rounded, market)?;
        let grid = 10.0_f64.powi(-i32::from(precision));
        let half_grid = 0.5 * grid;
        let moved = rounded.npv(market)? - simple.npv(market)?;
        println!(
            "{precision} places: {:.8?} settles at {:.5?}; value moves {moved:.2}",
            rates.raw, rates.settlement
        );
        assert!(rates.raw == raw, "rounding leaves the rate before it alone");
        assert!(
            rates
                .settlement
                .iter()
                .zip(&rates.raw)
                .all(|(a, b)| (a - b).abs() <= half_grid + 1e-12)
        );
        assert!(
            rates
                .settlement
                .iter()
                .all(|a| (a / grid - (a / grid).round()).abs() < 1e-6),
            "on the grid"
        );
        assert!(
            rates
                .amount
                .iter()
                .zip(&rates.settlement)
                .zip(&rates.year_fraction)
                .all(|((amount, rate), tau)| (amount - NOTIONAL * rate * tau).abs() < 1e-6),
            "the rounded rate is what is paid"
        );
        assert!(moved.abs() <= half_grid * annuity + 1e-6);
    }
    let cleared = with_margin.with_rounding_precision(None)?.build()?;
    assert_eq!(cleared.npv(market)?, simple.npv(market)?);
    Ok(())
}

fn main() -> Result<()> {
    let (market, draft) = mark_the_market()?;
    let (plain, flat, annuity) = no_margin(&draft, &market)?;
    let (simple, margined) = simple_margin(&draft, &market, &plain, &flat.raw, annuity)?;
    daily_margin(&draft, &market, &simple, &flat.raw)?;
    rounding(&draft, &market, &simple, &margined.raw, annuity)
}
