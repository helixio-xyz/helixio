//! A spot-against-one-year EUR/USD FX swap at the 2 November 2026 close — the
//! Rust twin of `examples/python/fx/fx_swap.py`, step for step on the same
//! verbs.
//!
//! What it is: two opposite exchanges of the same pair, a near leg (here on
//! the spot date) and a far leg (here one year later). Buying euros near and
//! selling them far is lending dollars and borrowing euros for a year, fully
//! collateralised by the currencies themselves: the instrument treasuries and
//! banks fund with.
//!
//! Convention: quoted in swap points, the far outright less the near in pips
//! (1e-4 dollars per euro). The near leg is struck at the market and the far
//! leg at near plus points, so the price lives in the points, and by covered
//! interest parity the points are the interest differential. "Buy/sell" names
//! the near leg first. Each leg discounts on its own currency's overnight
//! curve.
//!
//! What it shows: 1. one statement to a market; 2. the near and far outrights
//! and the points; 3. the swap as a loan, its implied euro rate the curve's;
//! 4. an off-market swap is worth its two forwards; 5. at the market it is
//! worth nothing, the other side −; 6. its spot risk nearly cancels, rate risk
//! is left.
//!
//! Market: `USD_SOFR_CLOSE`, `EUR_CLOSE` (made-up par closes) and `FX_SPOTS`
//! (made-up spots) from the shared market in `src/lib.rs`. Trade terms are
//! made up for illustration.
//!
//! Run:  cargo run -p helixio-examples --example fx-fx_swap

use helixio_examples::{EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE, fx_rates, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::{DV01, FX_DELTA};
use helixrs::{
    AnyInstrument, Book, Currency, CurrencyPair, FxForward, FxSwap, MarketContext, report_records,
};
use jiff::civil::{Date, date};

// Made-up trade terms for illustration: buy/sell 50 million euros, spot against
// Thursday 4 November 2027, the far leg struck at 1.1690.
const NOTIONAL: f64 = 50_000_000.0;
const FAR_DATE: Date = date(2027, 11, 4);
const FAR_RATE: f64 = 1.1690;

/// The market and the two currencies it is read in.
struct Desk {
    market: MarketContext,
    eur: Currency,
    usd: Currency,
    today: f64,
}

impl Desk {
    fn df(&self, currency: Currency, on: Date) -> Result<f64> {
        Ok(self.market.discount_factor(currency, currency, on)?)
    }

    /// EUR/USD for value `on` by covered interest parity: S_0 x P_EUR / P_USD.
    fn outright(&self, on: Date) -> Result<f64> {
        Ok(self.today * self.df(self.eur, on)? / self.df(self.usd, on)?)
    }

    fn eurusd(&self, amount: f64, rate: f64, on: Date) -> FxForward {
        FxForward::new(self.eur, self.usd, amount, rate, on)
    }
}

// --- 1. Mark the market --------------------------------------------------------
// A swap reads what each of its forwards reads: the spot and the two
// currencies' discount curves, each from its overnight-swap recipe.
fn mark_the_market() -> Result<(Desk, Date)> {
    let (eur, usd): (Currency, Currency) = (Currency::EUR, Currency::USD);
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(eur, &quote_sheet(&[EUR_CLOSE])?)?
        .with_fx_rates(fx_rates(FX_SPOTS)?);
    let pair = CurrencyPair::new(eur, usd);
    let today = market.fx_rate_today(pair, eur, usd)?;
    let near_date = market.fx_settlement(pair).expect("a dated spot quote");
    println!("near leg on the spot date {near_date}, far leg on {FAR_DATE}");
    Ok((
        Desk {
            market,
            eur,
            usd,
            today,
        },
        near_date,
    ))
}

// --- 2. The swap points --------------------------------------------------------
// The near outright for the spot date is the spot itself: the spot is the
// price for that day. The far outright adds a year of carry, and the points
// are the difference. Dollar rates are above euro rates, so the points are
// positive: euros cost more for later delivery.
fn swap_points(desk: &Desk, near_date: Date) -> Result<(f64, f64)> {
    let far_date = FAR_DATE;
    let (near_rate, far_rate) = (desk.outright(near_date)?, desk.outright(far_date)?);
    let points = (far_rate - near_rate) * 1e4;
    println!("near {near_rate:.6}  far {far_rate:.6}  points {points:+.2}");
    let spot = FX_SPOTS
        .iter()
        .find(|(base, quote, _)| (*base, *quote) == ("EUR", "USD"))
        .map(|(_, _, rate)| *rate)
        .expect("EUR/USD is on the sheet");
    assert!(
        (near_rate - spot).abs() < 1e-12,
        "the near leg on the spot date is the spot"
    );
    assert_eq!(
        far_rate > near_rate,
        desk.df(desk.eur, far_date)? > desk.df(desk.usd, far_date)?,
        "the points carry the rate differential"
    );
    Ok((near_rate, far_rate))
}

// --- 3. The swap as a loan -----------------------------------------------------
// Buying euros near and selling them far is borrowing euros against dollars.
// A treasurer reads the points as an interest rate: the euro rate implied by
// the swap, given the dollar rate over the same year. Covered interest parity
// makes it the euro curve's own simple rate between the two dates, which is
// why an FX swap desk and a money-market desk quote one market.
fn swap_as_a_loan(desk: &Desk, near_date: Date, near_rate: f64, far_rate: f64) -> Result<()> {
    let far_date = FAR_DATE;
    let tau = f64::from((far_date - near_date).get_days()) / 360.0;
    let usd_growth = desk.df(desk.usd, near_date)? / desk.df(desk.usd, far_date)?;
    let implied_eur = (usd_growth * near_rate / far_rate - 1.0) / tau;
    let eur_curve = (desk.df(desk.eur, near_date)? / desk.df(desk.eur, far_date)? - 1.0) / tau;
    println!(
        "euro rate the points imply {:.5}%, the euro curve's {:.5}% (Act/360)",
        implied_eur * 100.0,
        eur_curve * 100.0
    );
    assert!((implied_eur - eur_curve).abs() < 1e-12);
    Ok(())
}

// --- 4. Value an off-market swap -----------------------------------------------
// Buy 50 million euros near at the market, sell them back far at 1.1690. The
// far rate is above the far outright, so selling there is a gain. A swap is no
// more than its two forwards, and its value is theirs added up.
fn off_market(
    desk: &Desk,
    near_date: Date,
    near_rate: f64,
    far_rate: f64,
) -> Result<(FxForward, FxForward, AnyInstrument)> {
    let m = &desk.market;
    let near = desk.eurusd(NOTIONAL, near_rate, near_date);
    let far = desk.eurusd(-NOTIONAL, FAR_RATE, FAR_DATE);
    let swap = AnyInstrument::FxSwap(FxSwap::new(near.clone(), far.clone())?);
    let npv = swap.npv(m)?;
    let legs = AnyInstrument::FxForward(near.clone()).npv(m)?
        + AnyInstrument::FxForward(far.clone()).npv(m)?;
    println!("buy/sell EUR 50m: {npv:.2} USD; its legs {legs:.2}");
    assert!((npv - legs).abs() < 1e-6);
    assert_eq!(
        npv > 0.0,
        FAR_RATE > far_rate,
        "selling far above the outright gains"
    );
    Ok((near, far, swap))
}

// --- 5. At the market ----------------------------------------------------------
// Struck at both outrights, the swap is worth nothing: that is the price a
// dealer shows. The counterparty's sell/buy, every amount turned, holds the
// value with the sign turned.
fn at_the_market(desk: &Desk, near: &FxForward, swap: &AnyInstrument, far_rate: f64) -> Result<()> {
    let m = &desk.market;
    let far_date = FAR_DATE;
    let at_market = AnyInstrument::FxSwap(FxSwap::new(
        near.clone(),
        desk.eurusd(-NOTIONAL, far_rate, far_date),
    )?);
    let mirror = AnyInstrument::FxSwap(FxSwap::new(
        desk.eurusd(-NOTIONAL, near.contract_rate(), near.value_date),
        desk.eurusd(NOTIONAL, FAR_RATE, far_date),
    )?);
    println!(
        "at the market {:.6}; the sell/buy {:.2}",
        at_market.npv(m)?,
        mirror.npv(m)?
    );
    assert!(at_market.npv(m)?.abs() < 1e-6 * NOTIONAL);
    assert!((mirror.npv(m)? + swap.npv(m)?).abs() < 1e-9 * NOTIONAL);
    Ok(())
}

/// The trade's FX delta, booked alone on the market: dollars per unit of EUR/USD.
fn spot_delta(desk: &Desk, trade_id: &str, trade: AnyInstrument) -> Result<f64> {
    let as_of = MARKET_DATE;
    let book = Book::new()
        .add(trade_id, trade, 1.0)
        .attach_market(desk.market.clone());
    let report = report_records(&book.report(&[FX_DELTA, DV01], as_of)?);
    println!("{trade_id}\n{report}");
    let (measures, values) = (
        report["measure"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    Ok((0..report.len())
        .find(|&i| measures[i] == "FX_DELTA")
        .map(|i| values[i])
        .expect("an FX_DELTA row"))
}

// --- 6. Spot risk cancels; rate risk is left -----------------------------------
// The near leg is long euros and the far leg short the same euros, so a move
// in the spot moves both nearly alike: the swap's FX delta is the two legs'
// deltas added, and only the euro discounting between near and far separates
// them. What the swap really carries is the rate differential: DV01, all of it
// in the far leg, since the near leg on the spot date has nothing left to
// discount over.
fn spot_risk(desk: &Desk, near: FxForward, far: FxForward, swap: AnyInstrument) -> Result<()> {
    let delta_near = spot_delta(desk, "NEAR", AnyInstrument::FxForward(near))?;
    let delta_far = spot_delta(desk, "FAR", AnyInstrument::FxForward(far))?;
    let delta_swap = spot_delta(desk, "SWAP", swap)?;
    assert!((delta_swap - (delta_near + delta_far)).abs() < 1e-6 * NOTIONAL);
    assert!(
        delta_swap.abs() < 0.1 * delta_near.abs(),
        "the spot risk nearly cancels"
    );
    Ok(())
}

fn main() -> Result<()> {
    let (desk, near_date) = mark_the_market()?;
    let (near_rate, far_rate) = swap_points(&desk, near_date)?;
    swap_as_a_loan(&desk, near_date, near_rate, far_rate)?;
    let (near, far, swap) = off_market(&desk, near_date, near_rate, far_rate)?;
    at_the_market(&desk, &near, &swap, far_rate)?;
    spot_risk(&desk, near, far, swap)
}
