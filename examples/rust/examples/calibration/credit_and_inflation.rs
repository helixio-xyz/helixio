//! A credit curve from par spreads, and an inflation curve from breakevens —
//! the Rust twin of `examples/python/calibration/credit_and_inflation.py`, step
//! for step on the same verbs.
//!
//! What it is: the two calibrations that sit on top of a rates curve. A credit
//! desk marks a name's survival curve from the par spreads its credit default
//! swaps quote: the curve is solved until each standard CDS struck at its quoted
//! spread is worth nothing. An inflation desk marks an index curve from the
//! breakevens zero-coupon inflation swaps quote: the curve of projected index
//! levels is solved until each swap struck at its breakeven is worth nothing.
//! Both discount on the rates curve marked from the close.
//!
//! Convention: CDS, the standard single-name contract, quarterly premium on
//! Act/360, maturities rolling to the 20th of March, June, September or
//! December, 40% recovery for senior unsecured debt. A par spread is the premium
//! that makes protection and premium legs equal. Survival is solved either as
//! piecewise-flat hazard rates (the market standard) or as a default density
//! linear between pillars. Zero-coupon inflation swap: at maturity one side pays
//! (1 + K)^T - 1, the other I(T) / I(0) - 1, where each index level is read three
//! months before the date it belongs to (the observation lag), so the base level
//! is a published print and each pillar is a lagged date.
//!
//! What it shows:
//! 1. one standard CDS per par spread, struck at its spread;
//! 2. the survival curve in both forms, every CDS back to its spread;
//! 3. what the curve says: survival falls with time, near the credit triangle;
//! 4. a trade on the curve: off-par coupon, value signed by spread minus coupon;
//! 5. one zero-coupon inflation swap per breakeven, on the published CPI;
//! 6. the index curve: every swap back to nothing, levels rising, par on quote.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) and `US_CPI_U` (synthetic)
//! from the shared market in `src/lib.rs`. The name NORTHWIND, its par spreads
//! and the CPI breakevens are made-up data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example calibration-credit_and_inflation

use helixio_examples::{MARKET_DATE, US_CPI_U, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AccrualCompounding, AnyInstrument, CalibrationInstrument, CreditCurveId, CreditDefaultSwap,
    Currency, Curve, DayCountFraction, FixingKey, FixingStore, FxRates, InflationCurve,
    LevelInterpolation, MarketContext, Survival, SurvivalProbability, ZeroCouponInflationSwap,
    calibrate_inflation_on, calibrate_survival_density_on, calibrate_survival_on, cds_standard,
    lagged_observation,
};
use jiff::civil::{Date, date};

const RECOVERY: f64 = 0.4;
// Made-up data for illustration, not a market record: NORTHWIND's par spreads
// by maturity in years, and US CPI zero-coupon breakevens by maturity in years.
const PAR_SPREADS: [(u32, f64); 5] = [
    (1, 0.0045),
    (3, 0.0070),
    (5, 0.0095),
    (7, 0.0110),
    (10, 0.0122),
];
const BREAKEVENS: [(i16, f64); 6] = [
    (1, 0.0255),
    (2, 0.0248),
    (3, 0.0244),
    (5, 0.0241),
    (7, 0.0240),
    (10, 0.0242),
];

fn northwind() -> Result<CreditCurveId> {
    Ok("NORTHWIND/SeniorUnSec/XR14/USD".parse()?)
}

/// The date `years` after the close, on the same day of the year.
fn after(years: i16) -> Date {
    date(
        MARKET_DATE.year() + years,
        MARKET_DATE.month(),
        MARKET_DATE.day(),
    )
}

/// A standard CDS on NORTHWIND, bought protection.
fn cds(years: u32, notional: f64, coupon: f64) -> AnyInstrument {
    let swap = CreditDefaultSwap::standard(
        &cds_standard(),
        MARKET_DATE,
        "NORTHWIND",
        Currency::USD,
        years,
        notional,
    )
    .with_coupon(coupon)
    .build()
    .expect("a standard contract");
    AnyInstrument::Cds(swap)
}

/// A zero-coupon swap on US CPI from the close to `maturity`.
fn zero_coupon_inflation_swap(maturity: Date, notional: f64, breakeven: f64) -> AnyInstrument {
    let swap = ZeroCouponInflationSwap::new(
        Currency::USD,
        "US-CPI-U",
        MARKET_DATE,
        maturity,
        notional,
        breakeven,
        3,
    )
    .accruing(
        DayCountFraction::Act365Fixed,
        AccrualCompounding::Compounded,
    );
    AnyInstrument::from(swap)
}

// --- 1. One CDS per par spread ---------------------------------------------------
// Each calibration instrument is the standard contract on the name, struck at its quoted spread
// as its coupon, so at par it is worth nothing; its pillar is its maturity, the
// last date it protects. Single-name CDS today trade on fixed 100bp or 500bp
// coupons with an upfront, but the curve is still marked from par spreads.
fn one_cds_per_spread() -> Vec<CalibrationInstrument> {
    let mut ladder = Vec::new();
    for (years, spread) in PAR_SPREADS {
        let instrument = cds(years, 1.0, spread);
        let maturity = instrument
            .contract_dates()
            .into_iter()
            .find(|(name, _)| *name == "maturity")
            .map(|(_, day)| day)
            .expect("a CDS states its maturity");
        println!(
            "  {years:>2}Y  matures {maturity}  par spread {:.0}bp",
            spread * 1e4
        );
        ladder.push(CalibrationInstrument::par(maturity, instrument, spread));
    }
    ladder
}

// --- 2. Solve, in both forms ------------------------------------------------------
// The solve moves one pillar per CDS, short end first, until each is worth
// nothing at its quoted spread. Flat hazards hold the default intensity flat
// between pillars; the density form holds the default density linear. Filed
// under the name's credit identity with the recovery the quotes assume, each
// form prices every CDS back to its spread.
fn solve_both_forms(
    market: &MarketContext,
    discount: &Curve,
    ladder: &[CalibrationInstrument],
) -> Result<[Survival; 2]> {
    let (fixings, fx, act365) = (
        FixingStore::new(),
        FxRates::default(),
        DayCountFraction::Act365Fixed,
    );
    let hazards = calibrate_survival_on(
        &helixrs::MarketContext::new(MARKET_DATE)
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        ladder,
        discount,
        Some(RECOVERY),
        act365,
        &helixrs::CalibrationOptions::default(),
    )?;
    let settings = helixrs::IsdaCdsConfig::no_bias_flat();
    let alternative = calibrate_survival_on(
        &helixrs::MarketContext::new(MARKET_DATE)
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &settings.configure_calibration_instruments(ladder)?,
        discount,
        Some(RECOVERY),
        act365,
        &helixrs::CalibrationOptions::default(),
    )?;
    assert_eq!(alternative.cds_config(), Some(settings));
    println!("Alternative refit uses {settings:?}");
    let density = calibrate_survival_density_on(
        &helixrs::MarketContext::new(MARKET_DATE)
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        ladder,
        discount,
        Some(RECOVERY),
        act365,
        &helixrs::CalibrationOptions::default(),
    )?;
    println!(
        "solved {} pillars from {} calibration instruments",
        hazards.solves.len(),
        ladder.len()
    );
    let forms = [
        Survival::Isda(hazards.curve),
        Survival::Density(density.curve),
    ];
    for (name, form) in ["flat hazards", "default density"].iter().zip(&forms) {
        let credit = market
            .clone()
            .with_credit_curve(northwind()?, form.clone(), Some(RECOVERY));
        let mut worst: f64 = 0.0;
        for calibration_instrument in ladder {
            worst = worst.max(
                (calibration_instrument.instrument.par_spread(&credit)?
                    - calibration_instrument.quote)
                    .abs(),
            );
            assert!(calibration_instrument.instrument.npv(&credit)?.abs() < 1e-12);
        }
        println!("{name}: largest par-spread miss {:.2e}bp", worst * 1e4);
        assert!(worst < 1e-10);
    }
    Ok(forms)
}

// --- 3. What the curve says --------------------------------------------------------
// Survival falls with time: a name cannot un-default. The credit triangle says
// the average hazard to a maturity is about the par spread over the loss given
// default, spread / (1 - R); here it holds to within ten percent or so. The two
// forms agree on the spreads, not on every date: between pillars they differ.
fn what_the_curve_says(forms: &[Survival; 2], ladder: &[CalibrationInstrument]) -> Result<()> {
    let view = forms[0].view::<f64>();
    let survivals = ladder
        .iter()
        .map(|r| view.survival_probability(r.pillar))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert!(
        survivals.windows(2).all(|w| w[0] > w[1]),
        "survival falls with time"
    );
    for (calibration_instrument, alive) in ladder.iter().zip(&survivals) {
        let hazard = -alive.ln()
            / DayCountFraction::Act365Fixed
                .year_fraction(MARKET_DATE, calibration_instrument.pillar);
        let triangle = calibration_instrument.quote / (1.0 - RECOVERY);
        println!(
            "  {}  survival {alive:.6}  average hazard {:.4}%  spread/(1-R) {:.4}%",
            calibration_instrument.pillar,
            hazard * 100.0,
            triangle * 100.0
        );
        assert!(
            (hazard - triangle).abs() < 0.15 * triangle,
            "the credit triangle"
        );
    }
    let between = date(2030, 5, 1);
    let (flat, linear) = (
        view.survival_probability(between)?,
        forms[1].view::<f64>().survival_probability(between)?,
    );
    println!("survival to {between}: flat hazards {flat:.6}, default density {linear:.6}");
    assert!(flat != linear && (flat - linear).abs() < 0.01);
    Ok(())
}

// --- 4. A trade on the curve --------------------------------------------------------
// The desk buys 5Y protection on 10mm at the standard 100bp coupon. Its par
// spread is the 5Y quote, as it shares the 5Y calibration instrument's dates. Paying a coupon above
// the par spread, the protection buyer overpays, so the trade is worth less than
// nothing to them; the difference is the upfront the market settles it with.
fn a_trade_on_the_curve(market: &MarketContext, forms: &[Survival; 2]) -> Result<()> {
    let credit = market
        .clone()
        .with_credit_curve(northwind()?, forms[0].clone(), Some(RECOVERY));
    let trade = cds(5, 10e6, 0.0100);
    let (value, par) = (trade.npv(&credit)?, trade.par_spread(&credit)?);
    println!(
        "5Y protection at 100bp: par spread {:.2}bp, value {value:.2}",
        par * 1e4
    );
    let quoted = PAR_SPREADS
        .iter()
        .find(|(y, _)| *y == 5)
        .map(|(_, s)| *s)
        .expect("a 5Y quote");
    assert!((par - quoted).abs() < 1e-10);
    assert_eq!(
        value < 0.0,
        par < 0.0100,
        "an above-par coupon costs the protection buyer"
    );
    Ok(())
}

// --- 5. One inflation swap per breakeven -------------------------------------------
// The published CPI goes in as fixings: it fixes each swap's base level, the
// print three months before the start. Each calibration instrument is a zero-coupon swap from
// today, struck at its breakeven, its pillar the maturity read three months back.
fn one_swap_per_breakeven() -> Result<(FixingStore, Vec<CalibrationInstrument>)> {
    let prints: Vec<_> = US_CPI_U
        .iter()
        .map(|(month, level)| (FixingKey::Typed("US-CPI-U".to_owned()), *month, *level))
        .collect();
    let fixings = FixingStore::from_observations_checked(&prints)?;
    let mut calibration_instruments = Vec::new();
    for (years, breakeven) in BREAKEVENS {
        let maturity = after(years);
        calibration_instruments.push(CalibrationInstrument::par(
            lagged_observation(maturity, 3),
            zero_coupon_inflation_swap(maturity, 1.0, breakeven),
            breakeven,
        ));
    }
    Ok((fixings, calibration_instruments))
}

// --- 6. The index curve ------------------------------------------------------------
// The solve moves one index level per swap until each is worth nothing, on the
// SOFR discount curve. With positive breakevens every projected level sits above
// the last print and rises with time. A new swap struck at a quoted breakeven has
// that breakeven as its par rate; one between two quoted tenors lands between
// their breakevens.
fn the_index_curve(
    market: &MarketContext,
    discount: &Curve,
    fixings: FixingStore,
    calibration_instruments: &[CalibrationInstrument],
) -> Result<()> {
    let inflation = calibrate_inflation_on(
        &helixrs::MarketContext::new(MARKET_DATE).with_fixings(fixings.clone()),
        calibration_instruments,
        discount,
        LevelInterpolation::Linear,
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions::default(),
    )?;
    println!(
        "solved {} index levels from {} calibration instruments",
        inflation.solves.len(),
        calibration_instruments.len()
    );
    let curve = inflation.curve.clone();
    let priced = market
        .clone()
        .with_fixings(fixings)
        .with_inflation_curve("US-CPI-U", inflation);
    let levels = calibration_instruments
        .iter()
        .map(|r| curve.view::<f64>().index_level(r.pillar))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (calibration_instrument, level) in calibration_instruments.iter().zip(&levels) {
        let value = calibration_instrument.instrument.npv(&priced)?;
        println!(
            "  {}  breakeven {:.2}%  CPI {level:.3}  value {:.1e}",
            calibration_instrument.pillar,
            calibration_instrument.quote * 100.0,
            value.abs()
        );
        assert!(value.abs() < 1e-12);
    }
    assert!(levels[0] > US_CPI_U[US_CPI_U.len() - 1].1 && levels.windows(2).all(|w| w[0] < w[1]));
    let quoted = |years: i16| {
        BREAKEVENS
            .iter()
            .find(|(y, _)| *y == years)
            .map(|(_, b)| *b)
    };
    for (years, breakeven) in BREAKEVENS.iter().copied().chain([(4, 0.0240)]) {
        let par_rate =
            zero_coupon_inflation_swap(after(years), 5e6, breakeven).par_rate(&priced)?;
        if quoted(years).is_some() {
            assert!(
                (par_rate - breakeven).abs() < 1e-10,
                "{years}Y par on its quote"
            );
        } else {
            let (three, five) = (quoted(3).expect("3Y"), quoted(5).expect("5Y"));
            println!(
                "4Y breakeven, between the 3Y and 5Y quotes: {:.4}%",
                par_rate * 100.0
            );
            assert!(three.min(five) <= par_rate && par_rate <= three.max(five));
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let (discount, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD curve");
    let ladder = one_cds_per_spread();
    let forms = solve_both_forms(&market, &discount, &ladder)?;
    what_the_curve_says(&forms, &ladder)?;
    a_trade_on_the_curve(&market, &forms)?;
    let (fixings, calibration_instruments) = one_swap_per_breakeven()?;
    the_index_curve(&market, &discount, fixings, &calibration_instruments)
}
