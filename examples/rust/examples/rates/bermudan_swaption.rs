//! A SOFR Bermudan swaption on the Hull-White lattice, in six steps — the Rust
//! twin of `examples/python/rates/bermudan_swaption.py`, step for step on the
//! same verbs.
//!
//! What it is: a Bermudan swaption may be exercised on any one of several
//! dates, each time into the swap's remaining life. The classic desk trade is a
//! "1Y-into-5Y no-call-1": no exercise for a year, then on each anniversary the
//! holder may enter whatever is left of the swap that ends six years from
//! today. It is what an issuer of a callable bond owns, and what a desk hedges
//! when it sells one; the right is worth more than any one European inside it.
//!
//! Convention: the underlying is the USD-SOFR-OIS swap: annual fixed on
//! Act/360 against compounded SOFR, spot two New York business days after the
//! trade date. Exercise is on notice: each exercise date falls two business
//! days before the coupon period it enters. There is no quoted market for
//! Bermudan vol, so the option is priced under a model calibrated elsewhere:
//! here the one-factor Hull-White short rate, rolled back on a trinomial
//! lattice.
//!
//! What it shows:
//!  1. a USD market marked from the close, with Hull-White pinned; and the
//!     refusal to price without it;
//!  2. each added exercise date adds value, for a payer and a receiver;
//!  3. the Bermudan is worth at least the dearest co-terminal European in it;
//!  4. with one exercise date it is the European: the lattice agrees with the
//!     closed form, and payer - receiver is the forward swap;
//!  5. a strike ladder: a higher strike cheapens the payer;
//!  6. more short-rate vol makes the right worth more.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The Hull-White parameters below are made-up data for
//! illustration, not a market record or a calibration; so are the trade terms.
//!
//! Run:  cargo run -p helixio-examples --example rates-bermudan_swaption

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, BermudanSwaption, Currency, EuropeanSwaption, MarketContext,
    OvernightIndexedSwap, PricingRiskFactors, Side, SwaptionEngine, SwaptionUnderlying,
    Termination, template,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: Hull-White one-factor
// parameters (mean reversion, short-rate vol).
const HW_MEAN_REVERSION: f64 = 0.03;
const HW_SIGMA: f64 = 0.0095;

const NOTIONAL: f64 = 30e6;
const STRIKE: f64 = 0.0390;
/// Notice dates: two business days before each annual period of the 1Y5Y swap
/// starts (the swap runs 4 November 2027 to 4 November 2032).
const EXERCISES: [Date; 5] = [
    date(2027, 11, 2),
    date(2028, 11, 2),
    date(2029, 11, 1),
    date(2030, 10, 31),
    date(2031, 10, 31),
];
/// The European on each exercise date enters what is left of the swap.
const CO_TERMINAL: [&str; 5] = ["1Y5Y", "2Y4Y", "3Y3Y", "4Y2Y", "5Y1Y"];

fn exercises() -> Vec<Date> {
    EXERCISES.to_vec()
}

/// A forward-starting SOFR swap, e.g. "1Y5Y": starting in a year, five long.
fn swap(maturity: &str, side: Side, rate: f64) -> Result<OvernightIndexedSwap> {
    let AnyInstrument::Ois(swap) = template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity(maturity.parse::<Termination>()?)?
        .with_notional(NOTIONAL)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()?
    else {
        unreachable!("a SOFR swap is an overnight indexed swap")
    };
    Ok(swap)
}

fn bermudan(dates: &[Date], kind: Side, strike: f64) -> Result<AnyInstrument> {
    let underlying = SwaptionUnderlying::Ois(swap("1Y5Y", kind, strike)?);
    let option = BermudanSwaption::new(underlying, dates.to_vec(), strike, kind)?;
    Ok(AnyInstrument::from(option))
}

/// The SOFR curve alone, without a model.
fn curve_only() -> Result<MarketContext> {
    Ok(MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?)
}

// --- 1. Mark the market and pin the model --------------------------------------
// The SOFR curve sets the forwards; Hull-White sets how they may move. The
// model's mean reversion pulls the short rate back toward the curve, so later
// exercise dates see less extra variance than a random walk would give; its
// sigma is the short rate's normal vol. A Bermudan has no closed form, so
// without the model the market has nothing to price it with and says so.
fn mark_the_market() -> Result<MarketContext> {
    let curve_only = curve_only()?;
    let refused = bermudan(&exercises(), Side::Payer, STRIKE)?
        .npv(&curve_only)
        .expect_err("a Bermudan needs its model pinned");
    println!("without the model: {refused}");
    Ok(curve_only.with_hull_white(Currency::USD, HW_MEAN_REVERSION, HW_SIGMA))
}

// --- 2. Each exercise date adds value -------------------------------------------
// A holder with more dates to choose from can always ignore the extra ones, so
// the right can only grow with them, for the right to pay fixed and the right
// to receive it alike. No right is worth less than nothing.
fn exercise_rights(market: &MarketContext) -> Result<(Vec<f64>, Vec<f64>)> {
    let dates = exercises();
    let (mut payers, mut receivers) = (Vec::new(), Vec::new());
    for n in 1..=dates.len() {
        payers.push(bermudan(&dates[..n], Side::Payer, STRIKE)?.npv(market)?);
        receivers.push(bermudan(&dates[..n], Side::Receiver, STRIKE)?.npv(market)?);
        println!(
            "  {n} exercise s: payer {:>12.2}  receiver {:>12.2}",
            payers[n - 1],
            receivers[n - 1]
        );
    }
    assert!(
        payers.windows(2).all(|w| w[0] <= w[1]),
        "more dates, more value (payer)"
    );
    assert!(
        receivers.windows(2).all(|w| w[0] <= w[1]),
        "more dates, more value (receiver)"
    );
    assert!(payers[0] >= 0.0 && receivers[0] >= 0.0);
    Ok((payers, receivers))
}

// --- 3. At least the dearest European inside it ---------------------------------
// On each exercise date the holder could have bought instead the European into
// the swap left from that date: the 1Y5Y, the 2Y4Y, and so on, all ending
// together ("co-terminal"). The Bermudan holds every one of those choices at
// once, so it is worth at least the dearest. The excess is the switch option:
// waiting to see which date is best. A desk calibrating Hull-White to a
// Bermudan's hedges fits exactly these co-terminal Europeans.
fn co_terminal(market: &MarketContext, bermudan: f64) -> Result<Vec<f64>> {
    let mut europeans = Vec::new();
    for (maturity, expiry) in CO_TERMINAL.iter().zip(exercises()) {
        let underlying = SwaptionUnderlying::Ois(swap(maturity, Side::Payer, STRIKE)?);
        let option = EuropeanSwaption::new(underlying, expiry, STRIKE, Side::Payer)?
            .with_engine(SwaptionEngine::HullWhite);
        let value = AnyInstrument::from(option).npv(market)?;
        println!("  European {maturity}: {value:>12.2}");
        europeans.push(value);
    }
    let dearest = europeans.iter().copied().fold(f64::MIN, f64::max);
    println!("Bermudan {bermudan:.2} against the dearest European {dearest:.2}");
    assert!(
        bermudan >= dearest,
        "a Bermudan is worth at least each European in it"
    );
    Ok(europeans)
}

// --- 4. With one date, the European --------------------------------------------
// A one-date Bermudan is a European. Under Hull-White the European has an exact
// price (Jamshidian), and the lattice is a discretisation of the same model,
// so the two agree to within the grid. With one date the right to pay less
// the right to receive is the forward swap itself: parity, again to the grid.
fn one_date(market: &MarketContext, payer: f64, receiver: f64, european: f64) -> Result<()> {
    let forward = AnyInstrument::Ois(swap("1Y5Y", Side::Payer, STRIKE)?).npv(market)?;
    let lattice_parity = payer - receiver;
    println!("one date: lattice {payer:.2}  closed form {european:.2}");
    println!("payer - receiver {lattice_parity:.2}  forward swap {forward:.2}");
    assert!(
        (payer - european).abs() < 1e-4 * NOTIONAL,
        "the lattice is the model's European"
    );
    assert!(
        (lattice_parity - forward).abs() < 1e-5 * NOTIONAL,
        "parity to the lattice's grid"
    );
    Ok(())
}

// --- 5. The strike ladder --------------------------------------------------------
// A higher strike means paying more fixed on exercise, on every date at once:
// the payer Bermudan cheapens.
fn strike_ladder(market: &MarketContext) -> Result<()> {
    let ladder = [0.0340, 0.0390, 0.0440]
        .iter()
        .map(|&k| Ok(bermudan(&exercises(), Side::Payer, k)?.npv(market)?))
        .collect::<Result<Vec<f64>>>()?;
    println!("payer Bermudan at 3.40% / 3.90% / 4.40%: {ladder:.0?}");
    assert!(ladder[0] > ladder[1] && ladder[1] > ladder[2]);
    Ok(())
}

// --- 6. Short-rate vol is the option's vega -------------------------------------
// More short-rate vol spreads the rates the lattice reaches on each exercise
// date, and an option holder is long that spread. Here the Hull-White sigma is
// raised by 15bp; the desk's real exposure is to the European vols the sigma
// was calibrated to, which this move stands in for.
fn short_rate_vol(base: f64) -> Result<()> {
    let wider = curve_only()?.with_hull_white(Currency::USD, HW_MEAN_REVERSION, HW_SIGMA + 0.0015);
    let more = bermudan(&exercises(), Side::Payer, STRIKE)?.npv(&wider)?;
    println!(
        "sigma {HW_SIGMA:.4} -> {:.4}: Bermudan {base:.2} -> {more:.2}",
        HW_SIGMA + 0.0015
    );
    assert!(more > base, "more vol, more option");
    Ok(())
}

fn bermudan_gaussian(market: &MarketContext, payer: &BermudanSwaption) -> Result<f64> {
    let lift = market.lift::<f64>();
    let view = market.view(&lift)?;
    let gaussian = payer.gaussian_npv(&view.resolve(&payer.risk_factors()?)?, 256)?;
    Ok(gaussian)
}

// When is the payer first exercised? Probabilities are undiscounted, under the
// model's risk-neutral measure: not a forecast. Each date takes its share of
// what is still unexercised, and what no date takes is never exercised.
fn exercise_timing(market: &MarketContext) -> Result<()> {
    let payer = bermudan(&exercises(), Side::Payer, STRIKE)?;
    let when = payer.exercise_probabilities(market, Some(300))?;
    let read = |name: &str| when[name].numbers().expect("a number column");
    let first = read("first_exercise_probability");
    let given = read("conditional_probability");
    let digital = read("digital_value");
    for (i, date) in exercises().iter().enumerate() {
        println!(
            "{date} first {:.6} given alive {:.6} digital {:.6}",
            first[i], given[i], digital[i]
        );
    }
    let never = read("never_exercised_probability")[0];
    println!("never exercised {never:.6}");
    assert!((first.iter().sum::<f64>() + never - 1.0).abs() < 1e-10);
    // A payer exercises above one critical short rate on each date.
    let edges = payer.exercise_boundaries(market, Some(300))?;
    let region = edges["region"].text().expect("a text column");
    let lower = edges["lower_rate"].numbers().expect("a number column");
    for (i, date) in exercises().iter().enumerate() {
        println!("{date} {} {:.6}", region[i], lower[i]);
    }
    Ok(())
}

fn main() -> Result<()> {
    let market = mark_the_market()?;
    let (payers, receivers) = exercise_rights(&market)?;
    let all_dates = payers[payers.len() - 1];
    let europeans = co_terminal(&market, all_dates)?;
    one_date(&market, payers[0], receivers[0], europeans[0])?;
    strike_ladder(&market)?;
    short_rate_vol(all_dates)?;
    let AnyInstrument::BermudanSwaption(payer) = bermudan(&exercises(), Side::Payer, STRIKE)?
    else {
        unreachable!()
    };
    let AnyInstrument::BermudanSwaption(receiver) = bermudan(&exercises(), Side::Receiver, STRIKE)?
    else {
        unreachable!()
    };
    let tree = helixrs::BermudanPortfolio::new(&market, &[&payer, &receiver], Some(300))?;
    let gaussian = bermudan_gaussian(&market, &payer)?;
    let prices = tree.prices();
    let regions = tree.exercise_regions(0).expect("payer");
    println!(
        "Shared tree {:.2} {:.2}, Gaussian {:.2}",
        prices[0], prices[1], gaussian
    );
    for region in regions {
        for (low, high) in region.intervals {
            println!("{} payer exercise from {low:.6} to {high:.6}", region.date);
        }
    }
    exercise_timing(&market)?;
    println!(
        "Paid resets {:?}",
        helixrs::ratchet_rates(0.03, 0.005, 0.003, &[0.09, -0.02, 0.033])?
    );
    let model = helixrs::Gaussian2::new(0.03, 0.20, 0.010, 0.006, -0.4)?;
    let (value, se) = model.bermudan_lsm(&market, &payer, 16384, 42)?;
    println!("Two-factor payer {value:.2}, standard error {se:.2}");
    let curve = helixrs::Curve::flat(MARKET_DATE, 0.03, helixrs::DayCountFraction::Act365Fixed)?;
    let periods = [
        (1., 1_000_000., 0.03, None),
        (1., 800_000., 0.035, Some(0.)),
        (1., 600_000., 0.035, None),
    ];
    let (value, se) = model.ratchet_swap(
        &curve.view::<f64>(),
        &exercises()[..4],
        &periods,
        (0.03, 0.005, 0.004),
        helixrs::CallableBy::Holder,
        16384,
        42,
    )?;
    println!("Cancellable ratchet {value:.2}, standard error {se:.2}");
    Ok(())
}
