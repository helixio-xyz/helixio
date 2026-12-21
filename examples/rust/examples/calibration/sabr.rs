//! SABR: a smile from four parameters, and the parameters from a smile — the
//! Rust twin of `examples/python/calibration/sabr.py`, step for step on the same
//! verbs.
//!
//! What it is: how a swaption desk carries a volatility smile. SABR models a
//! forward rate whose volatility is itself random and correlated with the rate;
//! read through Hagan's expansion it gives a closed-form vol at every strike
//! from four numbers. A desk states beta (the backbone: how vol moves with the
//! rate level), takes alpha from the at-the-money vol it sees, and fits rho (the
//! skew) and nu (the vol of vol, the curvature) to the wings. One fitted slice
//! then prices any strike, and its parameters are what risk is read on.
//!
//! Convention: normal (basis point) vols, Hagan's normal expansion, no shift.
//! Strikes are quoted as spreads to the at-the-money forward, which for a
//! swaption is the forward swap rate. The slice here: a 2Y expiry on a 5Y swap
//! (2Yx5Y), beta held at 0.5. The fit holds the ATM vol exactly and fits rho and
//! nu to the whole smile by least squares.
//!
//! What it shows:
//! 1. alpha from the ATM vol, and the smile it implies;
//! 2. rho tilts the smile: lower rho, dearer low strikes against high ones;
//! 3. nu bends it: more vol of vol, higher wings, the ATM point held;
//! 4. a fit to a smile SABR made gives back the rho and nu that made it;
//! 5. a fit to a quoted smile: held at the money, close everywhere else.
//!
//! Market: no shared-market data: SABR works on one forward and one smile. The
//! forward, the parameters and the quoted smile are made-up data for
//! illustration, not a market record (the forward sits near the 2Yx5Y forward
//! of the shared USD SOFR close).
//!
//! Run:  cargo run -p helixio-examples --example calibration-sabr

use helixrs::Result;
use std::collections::BTreeMap;

use helixrs::{
    RateVolSurface, SabrFormula, SabrParams, SabrSpec, SabrVolSurface, SabrVolSurfaceTerms,
    VolConvention, alpha_from_atm, calibrate_sabr, sabr_implied_vol,
};

const FORMULA: SabrFormula = SabrFormula::HaganNormal;
// Made-up data for illustration, not a market record.
const FORWARD: f64 = 0.0385;
const ATM: f64 = 0.0092;
const EXPIRY: f64 = 2.0;
const BETA: f64 = 0.5;
const RHO: f64 = -0.25;
const NU: f64 = 0.40;
const SPREADS: [f64; 9] = [
    -0.015, -0.01, -0.005, -0.0025, 0.0, 0.0025, 0.005, 0.01, 0.015,
];
const QUOTED: [f64; 9] = [
    0.00946, 0.00928, 0.00921, 0.00918, 0.00920, 0.00925, 0.00930, 0.00955, 0.00987,
];
const TENOR: f64 = 5.0;
const ATM_AT: usize = 4;

/// One point of the smile at `alpha`, `rho` and `nu`.
fn vol_at(spread: f64, alpha: f64, rho: f64, nu: f64) -> Result<f64> {
    let params = SabrParams {
        alpha,
        beta: BETA,
        rho,
        nu,
        shift: 0.0,
    };
    Ok(sabr_implied_vol(
        FORMULA,
        FORWARD,
        FORWARD + spread,
        EXPIRY,
        &params,
    )?)
}

/// The normal-vol smile across SPREADS, alpha re-implied so the ATM vol is ATM.
fn smile(rho: f64, nu: f64) -> Result<Vec<f64>> {
    let alpha = alpha_from_atm(FORMULA, FORWARD, ATM, EXPIRY, BETA, rho, nu, 0.0)?;
    SPREADS.iter().map(|s| vol_at(*s, alpha, rho, nu)).collect()
}

/// One slice fitted to `quotes`: its numeric diagnostics by column, and its
/// `atm` reading.
fn fitted(quotes: &[f64], vega_weighted: bool) -> Result<(BTreeMap<String, f64>, String)> {
    let cube = RateVolSurface::cube(
        vec![EXPIRY],
        vec![TENOR],
        SPREADS.to_vec(),
        &[vec![quotes.to_vec()]],
        VolConvention::Normal,
    )?
    .over_the_forward();
    let mut spec = SabrSpec::new(FORMULA, BETA, 0.0)?;
    spec.vega_weighted = vega_weighted;
    let fit = calibrate_sabr(&cube, &[vec![FORWARD]], &spec)?;
    let rows = fit.diagnostics();
    let numbers = ["rho", "nu", "alpha", "rms_error", "max_error"]
        .iter()
        .map(|name| {
            (
                (*name).to_owned(),
                rows[*name].numbers().expect("numbers")[0],
            )
        })
        .collect();
    Ok((numbers, rows["atm"].text().expect("text")[0].clone()))
}

// --- 1. A smile from four parameters --------------------------------------------
// alpha is the level of the vol process. Rather than quote it, the desk reads it
// off the ATM vol: alpha_from_atm inverts the expansion at the forward, so the
// smile it implies passes through the ATM vol exactly. Both wings sit above the
// money: the market pays for protection against large moves either way.
fn a_smile() -> Result<Vec<f64>> {
    let alpha = alpha_from_atm(FORMULA, FORWARD, ATM, EXPIRY, BETA, RHO, NU, 0.0)?;
    let base = smile(RHO, NU)?;
    println!("alpha {alpha:.6} from an ATM vol of {:.0}bp", ATM * 1e4);
    for (spread, vol) in SPREADS.iter().zip(&base) {
        println!(
            "  strike {:.4}%  normal vol {:6.2}bp",
            (FORWARD + spread) * 100.0,
            vol * 1e4
        );
    }
    assert!(
        (base[ATM_AT] - ATM).abs() < 1e-15,
        "the implied alpha gives the ATM vol back"
    );
    assert!(
        base[0] > ATM && base[SPREADS.len() - 1] > ATM,
        "both wings above the money"
    );
    Ok(base)
}

// --- 2. rho tilts the smile ----------------------------------------------------
// rho is the correlation between the rate and its vol. Negative, vol rises as
// rates fall, so low strikes (receivers) get dearer against high strikes
// (payers). Read as the gap between two strikes equally far either side of the
// forward, the tilt grows as rho falls.
fn rho_tilts() -> Result<()> {
    let tilt = |rho: f64| -> Result<f64> {
        let s = smile(rho, NU)?;
        Ok(s[0] - s[s.len() - 1])
    };
    let tilts = [tilt(0.0)?, tilt(-0.25)?, tilt(-0.5)?];
    let shown: Vec<String> = tilts.iter().map(|t| format!("{:+.2}bp", t * 1e4)).collect();
    println!("low-minus-high wing at rho 0, -0.25, -0.5: {shown:?}");
    assert!(
        tilts[0] < tilts[1] && tilts[1] < tilts[2],
        "lower rho, dearer low strikes"
    );
    Ok(())
}

// --- 3. nu bends it -------------------------------------------------------------
// nu is the vol of vol. More of it fattens both tails of the rate distribution,
// so both wings rise; alpha is re-implied each time, so the ATM point stays put.
fn nu_bends() -> Result<()> {
    let (calm, wild) = (smile(RHO, 0.20)?, smile(RHO, 0.60)?);
    let last = SPREADS.len() - 1;
    println!(
        "wings at nu 0.2: {:.2}/{:.2}bp; at nu 0.6: {:.2}/{:.2}bp",
        calm[0] * 1e4,
        calm[last] * 1e4,
        wild[0] * 1e4,
        wild[last] * 1e4
    );
    assert!(
        wild[0] > calm[0] && wild[last] > calm[last],
        "more vol of vol, higher wings"
    );
    assert!(
        (wild[ATM_AT] - calm[ATM_AT]).abs() < 1e-15,
        "the ATM vol is held"
    );
    Ok(())
}

// --- 4. The parameters from a smile ----------------------------------------------
// Quote the smile SABR just produced as a one-node cube (one expiry, one tenor,
// strikes as spreads to the forward) and fit it under the same formula and
// beta: rho and nu come back, and nothing is left over.
fn the_parameters_back(base: &[f64]) -> Result<()> {
    let (recovered, _) = fitted(base, true)?;
    println!(
        "recovered rho {:.10}, nu {:.10}, rms error {:.1e}",
        recovered["rho"], recovered["nu"], recovered["rms_error"]
    );
    assert!((recovered["rho"] - RHO).abs() < 1e-8 && (recovered["nu"] - NU).abs() < 1e-8);
    assert!(recovered["rms_error"] < 1e-10);
    Ok(())
}

// --- 5. A fit to a quoted smile ----------------------------------------------------
// A quoted smile is not SABR's own: its points carry bid-offer and rounding. The
// fit holds the ATM quote exactly and leaves a small residual elsewhere; the
// diagnostics say how small, and whether the slice is free of butterfly
// arbitrage (a smile no density could produce).
fn a_quoted_smile() -> Result<()> {
    let (market, atm) = fitted(&QUOTED, true)?;
    println!(
        "quoted smile: rho {:.4}, nu {:.4}, alpha {:.6}, rms {:.2}bp, max {:.2}bp, atm {atm}",
        market["rho"],
        market["nu"],
        market["alpha"],
        market["rms_error"] * 1e4,
        market["max_error"] * 1e4
    );
    let model = SPREADS
        .iter()
        .map(|s| vol_at(*s, market["alpha"], market["rho"], market["nu"]))
        .collect::<Result<Vec<_>>>()?;
    for ((spread, quote), vol) in SPREADS.iter().zip(QUOTED).zip(&model) {
        println!(
            "  spread {:+5.0}bp  quoted {:6.2}bp  SABR {:6.2}bp",
            spread * 1e4,
            quote * 1e4,
            vol * 1e4
        );
    }
    assert!(
        (model[ATM_AT] - QUOTED[ATM_AT]).abs() < 1e-12,
        "the ATM quote is held"
    );
    assert!(
        market["rms_error"] > 0.0,
        "a quoted smile is not SABR's own"
    );
    assert!(
        model
            .iter()
            .zip(QUOTED)
            .all(|(vol, quote)| (vol - quote).abs() <= market["max_error"] + 1e-12)
    );
    // --- 6. Choose expiry interpolation and strike weights independently ---
    let grid = RateVolSurface::new(
        vec![1., 3.],
        vec![TENOR],
        &[vec![0.008], vec![0.012]],
        VolConvention::Normal,
    )?;
    let default_mid = grid.view::<f64>().vol(2., TENOR);
    let linear_mid = grid
        .with_linear_volatility(true)
        .view::<f64>()
        .vol(2., TENOR);
    assert!((linear_mid - 0.010).abs() < 1e-14);
    let (equal, _) = fitted(&QUOTED, false)?;
    assert!((equal["rho"] - market["rho"]).abs() > 1e-6);
    println!(
        "midpoint vols {default_mid:.6} {linear_mid:.6}, equal-weight rho {:.6}",
        equal["rho"]
    );

    // --- 7. Interpolate node alphas at fixed reference forwards ---
    let surface = SabrVolSurface::new(SabrVolSurfaceTerms {
        expiries: vec![1., 3.],
        tenors: vec![TENOR],
        formula: FORMULA,
        beta: BETA,
        shift: 0.,
        atm_vols: &[vec![0.008], vec![0.012]],
        rhos: &[vec![RHO], vec![RHO]],
        nus: &[vec![NU], vec![NU]],
    })?;
    let strike = FORWARD + 0.005;
    let by_atm = surface
        .view::<f64>()
        .vol_at(EXPIRY, TENOR, FORWARD, strike)?;
    let by_alpha = surface
        .with_alpha_interpolation(&[vec![0.034], vec![0.043]])?
        .view::<f64>()
        .vol_at(EXPIRY, TENOR, FORWARD, strike)?;
    assert!((by_atm - by_alpha).abs() > 1e-7);
    println!("off-grid vol by ATM {by_atm:.8}, by alpha {by_alpha:.8}");
    Ok(())
}

fn main() -> Result<()> {
    let base = a_smile()?;
    rho_tilts()?;
    nu_bends()?;
    the_parameters_back(&base)?;
    a_quoted_smile()
}
