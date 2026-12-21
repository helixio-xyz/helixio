//! A US CPI zero-coupon inflation swap, priced from breakeven quotes — the Rust
//! twin of `examples/python/inflation/zero_coupon_inflation_swap.py`, step for
//! step on the same verbs.
//!
//! What it is: the simplest inflation trade: at maturity one side pays the
//! growth of the consumer price index over the life, the other pays a fixed
//! rate compounded over the same life. The fixed rate that makes the swap worth
//! nothing is the market's breakeven inflation for that maturity, which is how
//! the market is quoted: a strip of breakevens by maturity, from which a desk
//! solves the index curve it prices everything else on.
//!
//! Convention: US CPI-U, non-seasonally adjusted, the index TIPS and USD
//! inflation swaps reference. Both index dates are observed three months back,
//! with the reference level for a day interpolated linearly between the two
//! monthly prints around it (the TIPS convention). The fixed side accrues
//! (1 + K)^tau - 1 with tau on ACT/365F. Both amounts settle at maturity and are
//! discounted on the SOFR curve, the USD collateral curve.
//!
//! What it shows:
//!   1. one USD market from the SOFR close and the published CPI history;
//!   2. one zero-coupon swap per breakeven quote, each paired with the month
//!      its maturity observes;
//!   3. the CPI curve solved from them, every quote repricing to nothing;
//!   4. a trade off the quotes: its par rate is the breakeven, and struck at
//!      par it is worth nothing;
//!   5. its two rows: the fixed amount is the compounded rate, the indexed
//!      amount the CPI growth from a base the published prints fix;
//!   6. payer and receiver mirror each other, and a higher breakeven is worth
//!      more to the side receiving inflation.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) and `US_CPI_U` (synthetic)
//! from the shared market in `src/lib.rs`.
//! The breakeven quotes and trade terms below are made up for illustration, not
//! a market record.
//!
//! Run:  cargo run -p helixio-examples --example inflation-zero_coupon_inflation_swap

use helixio_examples::{MARKET_DATE, US_CPI_U, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AccrualCompounding, AnyInstrument, CalibrationInstrument, Currency, DayCountFraction,
    FixingKey, FixingStore, Inflation, InflationCurve, LevelInterpolation, MarketContext,
    ZeroCouponInflationSwap, calibrate_inflation_on, lagged_observation,
};
use jiff::civil::{Date, date};

const INDEX: &str = "US-CPI-U";
const LAG_MONTHS: u32 = 3;
// Made-up data for illustration, not a market record: zero-coupon breakevens
// by maturity in years, each swap starting at the close.
const BREAKEVENS: [(i16, f64); 6] = [
    (1, 0.0262),
    (2, 0.0255),
    (3, 0.0249),
    (5, 0.0244),
    (7, 0.0243),
    (10, 0.0245),
];
// Made-up trade terms: 50 million for five years, paying 2.50% fixed against
// CPI growth, maturing Monday 3 November 2031.
const NOTIONAL: f64 = 50_000_000.0;
const TRADE_RATE: f64 = 0.0250;
const TRADE_MATURITY: Date = date(2031, 11, 3);

fn zero_coupon(maturity: Date, rate: f64, notional: f64, receiver: bool) -> AnyInstrument {
    let mut swap = ZeroCouponInflationSwap::new(
        Currency::USD,
        INDEX,
        MARKET_DATE,
        maturity,
        notional,
        rate,
        LAG_MONTHS,
    )
    .accruing(
        DayCountFraction::Act365Fixed,
        AccrualCompounding::Compounded,
    );
    if receiver {
        swap = swap.with_receives(helixrs::InflationReceives::Fixed);
    }
    AnyInstrument::from(swap)
}

/// The published CPI-U levels as prints of the index.
fn cpi_prints() -> Result<FixingStore> {
    let prints: Vec<_> = US_CPI_U
        .iter()
        .map(|(month, level)| (FixingKey::Typed(INDEX.to_owned()), *month, *level))
        .collect();
    Ok(FixingStore::from_observations_checked(&prints)?)
}

// --- 1. Mark the USD market and its CPI history --------------------------------
// The SOFR curve discounts. The published CPI prints go in as fixings: a swap
// starting today observes August and September 2026, both already published,
// so its base level is history, not a forecast.
fn base_market() -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(cpi_prints()?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let (first, last) = (US_CPI_U[0], US_CPI_U[US_CPI_U.len() - 1]);
    println!(
        "CPI-U history {} .. {}, last {}",
        first.0.strftime("%b %Y"),
        last.0.strftime("%b %Y"),
        last.1
    );
    Ok(market)
}

// --- 2. One swap per quote ------------------------------------------------------
// Each breakeven becomes the instrument it quotes, on a unit notional, paired
// with the date its maturity observes: the curve's pillar sits where the
// index is read, three months before the swap pays, not on the payment date.
fn calibration_instruments(shift: f64) -> Result<Vec<CalibrationInstrument>> {
    BREAKEVENS
        .iter()
        .map(|&(years, breakeven)| {
            let maturity = date(2026 + years, 11, 2);
            let pillar = lagged_observation(maturity, LAG_MONTHS);
            Ok(CalibrationInstrument::par(
                pillar,
                zero_coupon(maturity, breakeven + shift, 1.0, false),
                breakeven + shift,
            ))
        })
        .collect()
}

// --- 3. Solve the CPI curve ----------------------------------------------------
// The solver finds the index level at each pillar that prices its swap to
// zero on the SOFR discount curve, and the curve is filed under the index.
// A calibration is only as good as this: every quote reprices to nothing on
// the market it marked.
fn calibrated(
    base: &MarketContext,
    shift: f64,
) -> Result<(MarketContext, Inflation, Vec<CalibrationInstrument>)> {
    let strip = calibration_instruments(shift)?;
    let (discount, _) = base
        .curve(&"discount(USD)".parse()?)
        .expect("the USD discount curve");
    let solved = calibrate_inflation_on(
        &helixrs::MarketContext::new(MARKET_DATE).with_fixings(cpi_prints()?.clone()),
        &strip,
        &*discount,
        LevelInterpolation::Linear,
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions::default(),
    )?;
    let cpi = Inflation::Piecewise(solved.curve.clone());
    Ok((base.clone().with_inflation_curve(INDEX, solved), cpi, strip))
}

fn solve(base: &MarketContext) -> Result<(MarketContext, Inflation)> {
    let (market, cpi, quoted) = calibrated(base, 0.0)?;
    for calibration_instrument in &quoted {
        println!(
            "  pillar {}  breakeven {:.4}%",
            calibration_instrument.pillar,
            calibration_instrument.quote * 100.0
        );
    }
    let mut levels = Vec::new();
    for calibration_instrument in &quoted {
        let level = cpi
            .view::<f64>()
            .index_level(calibration_instrument.pillar)?;
        let repriced = calibration_instrument.instrument.npv(&market)?;
        println!(
            "  {}  level {level:9.4}  repriced npv {repriced:.1e}",
            calibration_instrument.pillar
        );
        assert!(repriced.abs() < 1e-10);
        levels.push(level);
    }
    assert!(
        levels.windows(2).all(|pair| pair[0] < pair[1]),
        "positive breakevens, a rising index"
    );
    Ok((market, cpi))
}

// --- 4. A trade off the quotes -------------------------------------------------
// Five years from today is a Sunday, so the trade matures on the Monday; one
// day past the quoted five-year swap, its par rate is the five-year breakeven
// to a fraction of a basis point. Paying 2.50% fixed is paying more than the
// market's expected inflation, so receiving CPI against it is worth less than
// nothing; struck at its par rate it is worth nothing.
fn trade_off_the_quotes(market: &MarketContext) -> Result<(AnyInstrument, f64)> {
    let trade = zero_coupon(TRADE_MATURITY, TRADE_RATE, NOTIONAL, false);
    let par = trade.par_rate(market)?;
    let npv = trade.npv(market)?;
    println!(
        "5Y par {:.6}%  npv paying {:.2}%: {npv:.2}",
        par * 100.0,
        TRADE_RATE * 100.0
    );
    let five_year = BREAKEVENS
        .iter()
        .find(|(years, _)| *years == 5)
        .expect("a 5Y quote")
        .1;
    assert!((par - five_year).abs() < 1e-4);
    assert!(npv < 0.0, "paying above the breakeven costs the payer");
    assert!(
        zero_coupon(TRADE_MATURITY, par, NOTIONAL, false)
            .npv(market)?
            .abs()
            < 1e-6
    );
    Ok((trade, npv))
}

// --- 5. The two rows -----------------------------------------------------------
// Both sides pay once, at maturity. The fixed amount is notional x ((1 + K)^tau
// - 1); the indexed amount is notional x (I(end) / I(base) - 1). The base is
// 2 November 2026 observed three months back, a day into August, so it falls
// between the published August and September prints.
fn two_rows(
    trade: &AnyInstrument,
    npv: f64,
    market: &MarketContext,
    cpi: &Inflation,
) -> Result<()> {
    let rows = trade.cashflow_records(market)?;
    let kinds = rows["kind"].text().expect("text");
    let sides = rows["direction"].text().expect("text");
    let amounts = rows["amount"].numbers().expect("numbers");
    let pvs = rows["pv"].numbers().expect("numbers");
    for i in 0..rows.len() {
        println!(
            "  {:<8} {:<8} {:14.2}  {:14.2}",
            kinds[i], sides[i], amounts[i], pvs[i]
        );
    }
    let at = |kind: &str| {
        kinds
            .iter()
            .position(|k| k == kind)
            .expect("a row of each kind")
    };
    let (fixed_row, indexed_row) = (at("Fixed"), at("Indexed"));
    let tau = rows["year_fraction"].numbers().expect("numbers")[fixed_row];
    assert!((amounts[fixed_row] - NOTIONAL * ((1.0 + TRADE_RATE).powf(tau) - 1.0)).abs() < 1e-6);
    let growth = rows["rate"].numbers().expect("numbers")[indexed_row];
    let end_level = cpi
        .view::<f64>()
        .index_level(lagged_observation(TRADE_MATURITY, LAG_MONTHS))?;
    let published = |month: Date| {
        US_CPI_U
            .iter()
            .find(|(m, _)| *m == month)
            .map(|(_, level)| *level)
            .expect("a published month")
    };
    let (august, september) = (published(date(2026, 8, 1)), published(date(2026, 9, 1)));
    let base = end_level / (1.0 + growth);
    println!(
        "CPI growth {:.4}%; base about {base:.3}, between {august} and {september}",
        growth * 100.0
    );
    assert!(august < base && base < september);
    assert!((pvs.iter().sum::<f64>() - npv).abs() < 1e-6);
    Ok(())
}

// --- 6. Sides and a move in breakevens -------------------------------------------
// The receiver of fixed holds the other side of the same two flows. And if
// every breakeven rises 5bp, the solved index rises with it: the side that
// receives inflation gains, by about the change in the five-year breakeven
// times the trade's inflation annuity.
fn sides_and_a_move(
    trade: &AnyInstrument,
    npv: f64,
    base: &MarketContext,
    market: &MarketContext,
) -> Result<()> {
    let receiver = zero_coupon(TRADE_MATURITY, TRADE_RATE, NOTIONAL, true);
    assert_eq!(receiver.npv(market)?, -npv);
    let (up_market, _, _) = calibrated(base, 0.0005)?;
    let up = trade.npv(&up_market)?;
    println!(
        "breakevens +5bp: payer {npv:.2} -> {up:.2}  ({:+.2})",
        up - npv
    );
    assert!(up > npv);
    Ok(())
}

fn main() -> Result<()> {
    let base = base_market()?;
    let (market, cpi) = solve(&base)?;
    let (trade, npv) = trade_off_the_quotes(&market)?;
    two_rows(&trade, npv, &market, &cpi)?;
    sides_and_a_move(&trade, npv, &base, &market)
}
