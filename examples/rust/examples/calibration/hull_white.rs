//! Hull-White calibrated to the swaptions a callable bond implies, and pinned —
//! the Rust twin of `examples/python/calibration/hull_white.py`, step for step
//! on the same verbs.
//!
//! What it is: a callable bond is a bullet bond less a Bermudan call the issuer
//! holds: on each call date the issuer may redeem at par, and does when rates
//! have fallen. That option is priced on a short-rate model, Hull-White, whose
//! volatility must reproduce the European swaptions the call could be exercised
//! into: one per call date, each on a swap running from the call date to the
//! bond's maturity (a co-terminal strip). The library reads the strip off the
//! bond, fits the volatility to the quoted vols, and hands back a market with
//! the model pinned, ready to price the bond.
//!
//! Convention: Hull-White, dr = (theta(t) - a r) dt + sigma dW. theta is fitted
//! to the discount curve, so the model reprices every zero-coupon bond; a, the
//! mean reversion, is chosen by the desk (it sets how correlated short and long
//! rates are), and sigma is fitted to swaption vols quoted as at-the-money
//! normal (basis point) vols. The pinned market holds them under
//! `HW-USD-MEAN-REVERSION`, `HW-USD-SIGMA` (flat) or one `HW-USD-SIGMA-<date>`
//! per piece. The bond here: US-style semiannual coupon on 30/360, called at par.
//!
//! What it shows:
//! 1. the callable: a bullet bond with a schedule of par calls;
//! 2. the co-terminal strip the bond implies, quoted on the market;
//! 3. a flat sigma fitted and pinned, and the same market pinned by hand;
//! 4. a piecewise sigma, one piece per call date, in place of the flat one;
//! 5. the call is worth something: callable below bullet, cheaper as vol rises;
//! 6. a stronger mean reversion needs a larger sigma to match the same vols.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The bond's terms and the swaption vols are made-up data for
//! illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example calibration-hull_white

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, Callability, CallableBond, Currency, DayCountFraction, FixedRateBond, Frequency,
    MarketContext, SigmaShape, SigmaTerm, calibrate_hull_white_and_pin,
    hull_white_mean_reversion_label, hull_white_sigma_label, strip_from_callable,
};
use jiff::civil::date;

const MEAN_REVERSION: f64 = 0.03;
// Made-up data for illustration, not a market record: an at-the-money normal
// vol for each swaption in the strip, shortest expiry first.
const STRIP_VOLS: [f64; 4] = [0.0098, 0.0095, 0.0093, 0.0090];

/// The flat sigma `market` has pinned for USD.
fn pinned_sigma(market: &MarketContext) -> Result<f64> {
    Ok(market.pinned_input(&hull_white_sigma_label(Currency::USD))?)
}

// --- 1. The callable -----------------------------------------------------------
// A 4.10% semiannual bond issued in May 2026, maturing May 2033, callable at par
// on four May anniversaries from 2028. Made-up terms for illustration.
fn the_callable() -> Result<(CallableBond, AnyInstrument)> {
    let bond = FixedRateBond::bullet(
        Currency::USD,
        date(2026, 5, 15),
        date(2033, 5, 15),
        0.0410,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )?;
    let calls: Vec<Callability> = [2028, 2029, 2030, 2031]
        .iter()
        .map(|y| Callability::call(date(*y, 5, 15), 100.0))
        .collect();
    // With an empty call schedule the same product is the bullet bond itself.
    let bullet = AnyInstrument::from(CallableBond::new(bond.clone(), Vec::new()));
    let callable = CallableBond::new(bond, calls);
    println!(
        "{} with {} calls",
        AnyInstrument::from(callable.clone()).product_name(),
        callable.schedule.len()
    );
    Ok((callable, bullet))
}

// --- 2. The strip it implies ------------------------------------------------------
// One European swaption per call date, each on a swap that runs to the bond's
// maturity: exercising the call on a date is, to the issuer, entering that swap.
// The curve comes from the close; each vol is pinned on the market under the
// (expiry, end) pair the fit will read it at.
fn the_strip(callable: &CallableBond) -> Result<MarketContext> {
    let strip = strip_from_callable(callable, MARKET_DATE);
    assert_eq!(
        strip.len(),
        callable.schedule.len(),
        "one swaption per call date"
    );
    assert!(
        strip.iter().all(|p| p.end == date(2033, 5, 15)),
        "co-terminal: every swap ends at maturity"
    );
    let mut market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    for (point, vol) in strip.iter().zip(STRIP_VOLS) {
        market = market.with_flat_swaption_vol(Currency::USD, point.expiry, point.end, vol);
        println!(
            "  {} into {}: normal vol {:.0}bp",
            point.expiry,
            point.end,
            vol * 1e4
        );
    }
    Ok(market)
}

// --- 3. A flat sigma, fitted and pinned -------------------------------------------
// One sigma for four quotes is a least-squares fit, not an exact one: the fit
// reports how far it leaves each swaption. The market it hands back carries the
// mean reversion chosen and the sigma fitted; a market pinned by hand with the
// same two numbers prices the callable identically, because they are all the
// model is.
fn a_flat_sigma(market: &MarketContext, callable: &CallableBond) -> Result<(f64, f64)> {
    let (pinned, fit) =
        calibrate_hull_white_and_pin(market, callable, MEAN_REVERSION, SigmaShape::Flat)?;
    println!(
        "flat fit: mean reversion {:.6}, {} evaluations",
        fit.mean_reversion, fit.evaluations
    );
    for row in &fit.fits {
        println!(
            "  {} into {}: vol misfit {:+.2}bp",
            row.point.expiry,
            row.point.end,
            row.vol_misfit * 1e4
        );
    }
    let sigma = pinned_sigma(&pinned)?;
    assert_eq!(
        pinned.pinned_input(&hull_white_mean_reversion_label(Currency::USD))?,
        MEAN_REVERSION
    );
    assert!(sigma > 0.0);
    let instrument = AnyInstrument::from(callable.clone());
    let value = instrument.npv(&pinned)?;
    let by_hand = market
        .clone()
        .with_hull_white(Currency::USD, MEAN_REVERSION, sigma);
    println!(
        "flat sigma {sigma:.6}: callable {value:.6}, pinned by hand {:.6}",
        instrument.npv(&by_hand)?
    );
    assert_eq!(instrument.npv(&by_hand)?, value);
    Ok((sigma, value))
}

// --- 4. A piecewise sigma -----------------------------------------------------------
// One piece per call date gives as many unknowns as quotes, so each swaption can
// be matched: the first piece runs to the first expiry, the next to the second,
// and so on. Pinning the pieces replaces the flat sigma: the two spellings never
// sit side by side on one market.
fn a_piecewise_sigma(
    market: &MarketContext,
    callable: &CallableBond,
    bullet: &AnyInstrument,
    value: f64,
) -> Result<()> {
    let (piecewise, fit) =
        calibrate_hull_white_and_pin(market, callable, MEAN_REVERSION, SigmaShape::Piecewise)?;
    let SigmaTerm::Pieces { values, .. } = &fit.sigma else {
        unreachable!("a piecewise fit")
    };
    println!(
        "piecewise fit: {} pieces, mean reversion {:.6}, {} evaluations",
        values.len(),
        fit.mean_reversion,
        fit.evaluations
    );
    let mut pieces = Vec::new();
    for (end, label) in fit.piece_ends.iter().zip(fit.labels()) {
        let piece = piecewise.pinned_input(&label)?;
        println!("  sigma to {end}: {piece:.6}");
        pieces.push(piece);
    }
    assert_eq!(pieces.len(), callable.schedule.len());
    assert!(pieces.iter().all(|piece| *piece > 0.0));
    assert!(
        piecewise
            .try_pinned_input(&hull_white_sigma_label(Currency::USD))
            .is_none(),
        "the pieces replace the flat sigma"
    );
    let piecewise_value = AnyInstrument::from(callable.clone()).npv(&piecewise)?;
    println!("callable on the piecewise sigma {piecewise_value:.6}");
    assert!(
        (piecewise_value - value).abs() < 0.05 * (bullet.npv(market)? - value),
        "a closer fit, a nearby price"
    );
    Ok(())
}

// --- 5. What the call is worth --------------------------------------------------------
// The holder of a callable is short the call, so the callable is worth less than
// the same bond with no calls, by the value of the issuer's option. An option is
// worth more as volatility rises, so with half as much sigma again the callable
// is cheaper still.
fn what_the_call_is_worth(
    market: &MarketContext,
    callable: &CallableBond,
    bullet: &AnyInstrument,
    sigma: f64,
    value: f64,
) -> Result<()> {
    let straight = bullet.npv(market)?;
    let richer = AnyInstrument::from(callable.clone()).npv(&market.clone().with_hull_white(
        Currency::USD,
        MEAN_REVERSION,
        1.5 * sigma,
    ))?;
    println!(
        "bullet {straight:.6}, callable {value:.6}: the call is worth {:.6} per 100",
        straight - value
    );
    println!("with sigma x 1.5 the callable is {richer:.6}");
    assert!(value < straight, "the holder is short the issuer's call");
    assert!(richer < value, "the call is worth more as volatility rises");
    Ok(())
}

// --- 6. Mean reversion and sigma ---------------------------------------------------------
// Mean reversion pulls the short rate back, damping how far rates can wander by
// the time each swap's rate is set. To reproduce the same swaption vols, a model
// with stronger mean reversion needs a larger sigma: the two are chosen
// together, which is why a desk fixes a and fits sigma.
fn mean_reversion_and_sigma(
    market: &MarketContext,
    callable: &CallableBond,
    sigma: f64,
) -> Result<()> {
    let (stronger, _) = calibrate_hull_white_and_pin(market, callable, 0.08, SigmaShape::Flat)?;
    let stronger_sigma = pinned_sigma(&stronger)?;
    println!(
        "mean reversion 0.03: sigma {sigma:.6}; mean reversion 0.08: sigma {stronger_sigma:.6}"
    );
    assert!(stronger_sigma > sigma);
    Ok(())
}

fn main() -> Result<()> {
    let (callable, bullet) = the_callable()?;
    let market = the_strip(&callable)?;
    let (sigma, value) = a_flat_sigma(&market, &callable)?;
    a_piecewise_sigma(&market, &callable, &bullet, value)?;
    what_the_call_is_worth(&market, &callable, &bullet, sigma, value)?;
    mean_reversion_and_sigma(&market, &callable, sigma)
}
