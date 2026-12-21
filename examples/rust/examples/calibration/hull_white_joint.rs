//! Hull-White's mean reversion and volatility fitted together, in six steps —
//! the Rust twin of `examples/python/calibration/hull_white_joint.py`, step for
//! step on the same verbs.
//!
//! What it is: Hull-White has two numbers: a volatility, sigma, and a mean
//! reversion, a, the speed at which the short rate is pulled back. A desk
//! usually chooses a and fits sigma. Given swaptions that differ in expiry and
//! in the length of the swap behind them, both can be fitted at once, because a
//! decides how a short-rate move spreads along the curve: the stronger it is,
//! the less a long swap's rate moves beside a short one's. This example fits
//! one strip of swaption quotes both ways and compares.
//!
//! Convention: Hull-White, dr = (theta(t) - a r) dt + sigma dW, with theta
//! fitted to the discount curve. Quotes are at-the-money normal (basis point)
//! vols, one per `(expiry, end)` point, each pinned on the market as a flat vol
//! under the point's label. Each point's swap pays annually from expiry to end.
//! Both fits minimise the sum of squared price errors per unit notional, not
//! vol errors; the misfit is reported in vol, as price error over Bachelier
//! vega.
//!
//! What it shows:
//! 1. the market and the strip: five quotes, differing in expiry and in tail;
//! 2. mean reversion held fixed: one sigma fitted, and how far it leaves each;
//! 3. mean reversion and sigma together: both fitted to the same quotes;
//! 4. the comparison: the joint fit is closer, and holds the fixed fit inside;
//! 5. what each quote does to sigma and to mean reversion, against a refit;
//! 6. the fit pinned on the market, pricing a swaption on the strip.
//!
//! Limitations: one flat sigma: the joint fit has no piecewise shape. Two
//! parameters for five quotes is still a least-squares fit, not an exact one. A
//! strip that cannot tell the two apart (a single point) is refused.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The strip and its vols are made-up data for illustration, not
//! a market record.
//!
//! Run:  cargo run -p helixio-examples --example calibration-hull_white_joint

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, CalibratedSigma, CollateralSpec, Currency, EuropeanSwaption, MarketContext,
    Side, SigmaShape, SigmaTerm, StripPoint, SwaptionEngine, SwaptionUnderlying, Termination,
    calibrate_hull_white_joint, calibrate_hull_white_to_strip, hull_white_sigma_label, template,
};
use jiff::civil::{Date, date};

const FIXED_MEAN_REVERSION: f64 = 0.03;
const NOTIONAL: f64 = 10e6;
// Made-up data for illustration, not a market record: (expiry, end, ATM normal
// vol). Short and long tails at two expiries, so the strip is not one diagonal.
const STRIP: [(Date, Date, f64); 5] = [
    (date(2027, 11, 2), date(2029, 11, 2), 0.0108),
    (date(2027, 11, 2), date(2036, 11, 2), 0.0092),
    (date(2029, 11, 2), date(2034, 11, 2), 0.0096),
    (date(2031, 11, 3), date(2033, 11, 3), 0.0099),
    (date(2031, 11, 3), date(2036, 11, 3), 0.0091),
];

const USD: Currency = Currency::USD;

fn points() -> Vec<StripPoint> {
    let point = |(expiry, end, _): &(Date, Date, f64)| StripPoint {
        expiry: *expiry,
        end: *end,
    };
    STRIP.iter().map(point).collect()
}

/// The flat sigma of `fit`.
fn flat_sigma(fit: &CalibratedSigma) -> f64 {
    let SigmaTerm::Flat(sigma) = fit.sigma else {
        unreachable!("a flat fit")
    };
    sigma
}

/// The strip fitted with mean reversion held at `mean_reversion`.
fn fixed_fit(market: &MarketContext, mean_reversion: f64) -> Result<CalibratedSigma> {
    Ok(calibrate_hull_white_to_strip(
        market,
        USD,
        CollateralSpec::from(USD),
        &points(),
        mean_reversion,
        SigmaShape::Flat,
    )?)
}

/// The strip fitted for mean reversion and sigma together: the core call
/// behind Python's `calibration.hull_white_joint(market, "USD", points)`.
fn joint_fit(market: &MarketContext) -> Result<CalibratedSigma> {
    Ok(calibrate_hull_white_joint(
        market,
        USD,
        CollateralSpec::from(USD),
        &points(),
    )?)
}

/// Print each point's misfit; return the root mean square vol and price misfits.
fn report(fit: &CalibratedSigma) -> (f64, f64) {
    let (mut vol, mut price, mut n) = (0.0, 0.0, 0.0);
    for (row, (_, _, quote)) in fit.fits.iter().zip(STRIP) {
        println!(
            "  {} into {}: vol misfit {:+.2}bp",
            row.point.expiry,
            row.point.end,
            row.vol_misfit * 1e4
        );
        assert!(
            (row.vol_misfit - (row.model / row.market - 1.0) * quote).abs() < 1e-12,
            "at the money, price is linear in vol"
        );
        vol += row.vol_misfit * row.vol_misfit;
        price += (row.model - row.market).powi(2);
        n += 1.0;
    }
    ((vol / n).sqrt(), (price / n).sqrt())
}

// --- 1. The market and the strip ---------------------------------------------------
// The curve comes from the close. Each quote is the normal vol of an
// at-the-money swaption: the right, on the expiry date, to enter a swap running
// to the end date. Tails of two and nine years quoted at one expiry are what
// lets the fit see mean reversion; the short tail is quoted at the higher vol.
fn the_market() -> Result<MarketContext> {
    let mut market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(CollateralSpec::from(USD), &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    for (expiry, end, vol) in STRIP {
        market = market.with_flat_swaption_vol(USD, expiry, end, vol);
        println!("  {} into {}: normal vol {:.0}bp", expiry, end, vol * 1e4);
    }
    assert!(STRIP[0].0 == STRIP[1].0 && STRIP[0].2 > STRIP[1].2);
    Ok(market)
}

// --- 2. Mean reversion held fixed ----------------------------------------------------
// With a chosen at 3%, one sigma is fitted to five quotes. It cannot reach them
// all: at this a the model moves the two-year and nine-year rates too much
// alike, so it leaves the short tail well under its quote.
fn held_fixed(market: &MarketContext) -> Result<(CalibratedSigma, (f64, f64))> {
    let fixed = fixed_fit(market, FIXED_MEAN_REVERSION)?;
    println!(
        "fixed: mean reversion {:.5}, sigma {:.6}, {} evaluations",
        fixed.mean_reversion,
        flat_sigma(&fixed),
        fixed.evaluations
    );
    let misfits = report(&fixed);
    assert!(fixed.mean_reversion == FIXED_MEAN_REVERSION && fixed.shape == SigmaShape::Flat);
    assert!(
        fixed.surface_points.is_empty(),
        "every point had its own pinned quote"
    );
    Ok((fixed, misfits))
}

// --- 3. Mean reversion and sigma together ---------------------------------------------
// The joint fit moves both. It settles on a stronger mean reversion, which
// lowers the long tails' vols beside the short ones', and on a larger sigma to
// make up the level: the two trade off, as the fixed fit already hinted.
fn together(
    market: &MarketContext,
    fixed: &CalibratedSigma,
) -> Result<(CalibratedSigma, (f64, f64))> {
    let joint = joint_fit(market)?;
    println!(
        "joint: mean reversion {:.5}, sigma {:.6}, {} evaluations",
        joint.mean_reversion,
        flat_sigma(&joint),
        joint.evaluations
    );
    let misfits = report(&joint);
    assert!(joint.mean_reversion > FIXED_MEAN_REVERSION && flat_sigma(&joint) > flat_sigma(fixed));
    assert!(joint.shape == SigmaShape::Flat && joint.surface_points.is_empty());
    Ok((joint, misfits))
}

// --- 4. The comparison ------------------------------------------------------------------
// The joint fit searches every (a, sigma); the fixed fit only those with a at
// 3%. So its squared price error cannot be larger. And holding a at the value
// the joint fit found gives back the joint sigma: the fixed fit is the joint
// fit's inner step.
fn the_comparison(
    market: &MarketContext,
    joint: &CalibratedSigma,
    (fixed_vol_rms, fixed_price_rms): (f64, f64),
    (joint_vol_rms, joint_price_rms): (f64, f64),
) -> Result<()> {
    println!(
        "root mean square vol misfit: fixed {:.2}bp, joint {:.2}bp",
        fixed_vol_rms * 1e4,
        joint_vol_rms * 1e4
    );
    let refit = fixed_fit(market, joint.mean_reversion)?;
    println!(
        "sigma with mean reversion held at {:.5}: {:.6}",
        joint.mean_reversion,
        flat_sigma(&refit)
    );
    assert!(joint_price_rms <= fixed_price_rms && joint_vol_rms < fixed_vol_rms);
    assert!((flat_sigma(&refit) - flat_sigma(joint)).abs() < 1e-9);
    Ok(())
}

// --- 5. What each quote does --------------------------------------------------------------
// A hedger needs to know how the model moves when a quote does. The fit reports
// it without refitting, from the condition that the fit is at its minimum. With
// a fixed, a higher quote anywhere raises sigma. In the joint fit a higher
// long-tail quote says "less mean reversion", so it lowers a, and sigma with it.
//
// The core holds these as the fit's fields; Python's `quote_sensitivities()`
// lays the same fields out as a table.
fn what_each_quote_does(
    market: &MarketContext,
    fixed: &CalibratedSigma,
    joint: &CalibratedSigma,
) -> Result<()> {
    let d_sigma = &joint.d_sigma_d_vol[0];
    let d_reversion = joint
        .d_mean_reversion_d_vol
        .as_ref()
        .expect("a joint fit carries the mean reversion's sensitivities");
    for ((point, s), a) in points().iter().zip(d_sigma).zip(d_reversion) {
        println!(
            "  {} into {}: d sigma {s:+.4}, d mean reversion {a:+.3}",
            point.expiry, point.end
        );
    }
    assert!(
        fixed.d_mean_reversion_d_vol.is_none(),
        "a fixed fit has no such column"
    );
    assert!(fixed.d_sigma_d_vol[0].iter().all(|s| *s > 0.0));
    assert!(
        d_sigma[1] < 0.0 && d_reversion[1] < 0.0,
        "the 9-year tail at the first expiry"
    );
    let bump = 1e-6;
    let (expiry, end, vol) = STRIP[1];
    let bumped =
        |vol: f64| joint_fit(&market.clone().with_flat_swaption_vol(USD, expiry, end, vol));
    let (up, down) = (bumped(vol + bump)?, bumped(vol - bump)?);
    let by_refit = (
        (flat_sigma(&up) - flat_sigma(&down)) / (2.0 * bump),
        (up.mean_reversion - down.mean_reversion) / (2.0 * bump),
    );
    println!(
        "  by bump and refit: d sigma {:+.4}, d mean reversion {:+.3}",
        by_refit.0, by_refit.1
    );
    assert!((by_refit.0 - d_sigma[1]).abs() < 1e-5 * d_sigma[1].abs());
    assert!((by_refit.1 - d_reversion[1]).abs() < 1e-5 * d_reversion[1].abs());
    Ok(())
}

// --- 6. Pin the fit and price a swaption ----------------------------------------------------
// The fit is two numbers; pinned on the market they are the model. A real
// at-the-money payer swaption on the strip's second point, into the SOFR swap
// with its own schedule and day count, priced under the pinned model, lands
// within half a percent of the price the fit gave that point's simpler swap.
fn pin_and_price(market: &MarketContext, joint: &CalibratedSigma) -> Result<()> {
    let pinned = market
        .clone()
        .with_hull_white(USD, joint.mean_reversion, flat_sigma(joint));
    assert_eq!(
        pinned.pinned_input(&hull_white_sigma_label(USD))?,
        flat_sigma(joint)
    );
    let (expiry, end, _) = STRIP[1];
    let swap = |rate: f64| -> Result<AnyInstrument> {
        Ok(template("USD-SOFR-OIS")?
            .swap(expiry)?
            .with_maturity(Termination::from(end))?
            .with_notional(NOTIONAL)
            .with_fixed_rate(rate)
            .with_side(Side::Payer)
            .build()?)
    };
    let forward = swap(0.0)?.par_rate(&pinned)?;
    let AnyInstrument::Ois(underlying) = swap(forward)? else {
        unreachable!("a SOFR swap is an overnight indexed swap")
    };
    let payer = AnyInstrument::from(
        EuropeanSwaption::new(
            SwaptionUnderlying::Ois(underlying),
            expiry,
            forward,
            Side::Payer,
        )?
        .with_engine(SwaptionEngine::HullWhite),
    );
    let (value, fitted) = (payer.npv(&pinned)?, NOTIONAL * joint.fits[1].model);
    println!(
        "forward {:.5}%; payer under the pinned model {value:.2}, the fit's price {fitted:.2}",
        forward * 100.0
    );
    assert!((value - fitted).abs() < 0.005 * fitted);
    Ok(())
}

fn main() -> Result<()> {
    let market = the_market()?;
    let (fixed, fixed_rms) = held_fixed(&market)?;
    let (joint, joint_rms) = together(&market, &fixed)?;
    the_comparison(&market, &joint, fixed_rms, joint_rms)?;
    what_each_quote_does(&market, &fixed, &joint)?;
    pin_and_price(&market, &joint)
}
