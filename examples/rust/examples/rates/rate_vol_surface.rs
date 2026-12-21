//! Loading a rates vol grid at the 2 November 2026 close, in seven steps — the
//! Rust twin of `examples/python/rates/rate_vol_surface.py`, step for step on
//! the same verbs.
//!
//! What it is: a rates desk marks its option market as grids of implied vols:
//! an at-the-money swaption grid (option expiry down the side, swap tenor
//! across the top), a cap smile (expiry by strike), and a swaption cube
//! (expiry by tenor by strike offset from the at-the-money forward). This
//! example loads each the way a desk's end-of-day file arrives, reads it the
//! way the pricers read it, and pins it on the market.
//!
//! Convention: rates vols are quoted as normal (Bachelier, basis-point) vols,
//! because rates can be low or negative; lognormal (Black) vols survive in some
//! legacy books. The convention is part of the data: the same numbers under the
//! other convention are a different market. Expiries and tenors are in years.
//! Between nodes a vol is read linearly in vol across the tenor (and strike)
//! axis and linearly in total variance (vol^2 x expiry) across the expiry
//! axis, so the variance to each date never decreases; beyond the grid's edges
//! the edge vol is held flat.
//!
//! What it shows:
//!  1. an ATM swaption grid: a node reads back its quote;
//!  2. between nodes: linear in tenor, linear in total variance in expiry;
//!  3. beyond the edges: the edge vol, flat;
//!  4. normal or lognormal: equivalent quotes give the same ATM price;
//!  5. a cap smile: a strike reads linearly between quoted strikes;
//!  6. a swaption cube on spreads to the forward;
//!  7. both surfaces pinned on one market, each product reading its own.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`, to give the forwards. Every vol grid below is made-up data for
//! illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example rates-rate_vol_surface

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyIndex, AnyInstrument, CapFloorKind, Currency, EuropeanSwaption, InterestRateCapFloor,
    MarketContext, Period, RateVolSurface, Side, StrikeAxis, SwaptionUnderlying, Termination,
    VolConvention, index, template,
};
use jiff::civil::date;

// Made-up data for illustration, not a market record.
// The ATM swaption grid as the file arrives: one row per option expiry, one
// column per swap tenor, normal vols in decimal (0.0104 is 104bp a year).
const EXPIRIES: [f64; 4] = [0.5, 1.0, 2.0, 5.0];
const TENORS: [f64; 3] = [2.0, 5.0, 10.0];
const ATM: [[f64; 3]; 4] = [
    [0.0109, 0.0102, 0.0094],
    [0.0110, 0.0104, 0.0096],
    [0.0108, 0.0103, 0.0096],
    [0.0101, 0.0098, 0.0092],
];
// A cap smile on the quarterly index: one row per expiry, one column per
// absolute strike.
const SMILE_EXPIRIES: [f64; 2] = [1.0, 3.0];
const STRIKES: [f64; 3] = [0.0300, 0.0375, 0.0450];
const SMILE: [[f64; 3]; 2] = [[0.0112, 0.0103, 0.0107], [0.0109, 0.0101, 0.0104]];
// A swaption cube: per expiry, per tenor, a row over spreads to the forward.
const CUBE_EXPIRIES: [f64; 2] = [1.0, 5.0];
const CUBE_TENORS: [f64; 2] = [2.0, 10.0];
const SPREADS: [f64; 3] = [-0.0100, 0.0, 0.0100];
const CUBE: [[[f64; 3]; 2]; 2] = [
    [[0.0118, 0.0110, 0.0114], [0.0103, 0.0096, 0.0099]],
    [[0.0109, 0.0101, 0.0105], [0.0098, 0.0092, 0.0095]],
];

/// Linear in x between nodes, flat beyond the outer ones.
fn linear(nodes: &[f64], values: &[f64], x: f64) -> f64 {
    let n = nodes.len();
    if x <= nodes[0] {
        return values[0];
    }
    if x >= nodes[n - 1] {
        return values[n - 1];
    }
    let hi = nodes
        .iter()
        .position(|&node| node > x)
        .expect("an inner point");
    let w = (x - nodes[hi - 1]) / (nodes[hi] - nodes[hi - 1]);
    values[hi - 1] + (values[hi] - values[hi - 1]) * w
}

/// Linear in total variance between two expiries.
fn in_variance(t0: f64, v0: f64, t1: f64, v1: f64, t: f64) -> f64 {
    let w = (t - t0) / (t1 - t0);
    ((v0 * v0 * t0 * (1.0 - w) + v1 * v1 * t1 * w) / t).sqrt()
}

fn rows<const N: usize>(grid: &[[f64; N]], cell: impl Fn(f64) -> f64) -> Vec<Vec<f64>> {
    grid.iter()
        .map(|row| row.iter().map(|&v| cell(v)).collect())
        .collect()
}

// --- 1. Load the ATM swaption grid -----------------------------------------------
// The surface takes the file's axes and rows as they stand and the convention
// they were quoted in. At a node it reads back the quote itself: nothing is
// smoothed or refitted on the way in.
fn load_the_grid() -> Result<RateVolSurface> {
    let atm = RateVolSurface::new(
        EXPIRIES.to_vec(),
        TENORS.to_vec(),
        &rows(&ATM, |v| v),
        VolConvention::Normal,
    )?;
    let node = atm.view::<f64>().vol(1.0, 5.0);
    println!("expiries {:?}  tenors {:?}", atm.expiries(), atm.tenors());
    println!("1Y x 5Y node {:.1}bp", node * 1e4);
    assert_eq!(node, ATM[1][1]);
    assert!(atm.expiries() == EXPIRIES && atm.tenors() == TENORS);
    Ok(atm)
}

// --- 2. Between nodes ------------------------------------------------------------
// A 3Y option on a 7Y swap sits inside four nodes. Across tenor the read is
// linear in vol; across expiry it is linear in total variance, which keeps the
// variance to a later date at least the variance to an earlier one (a calendar
// arbitrage otherwise). Linear in vol across expiry would give another number.
fn between_nodes(atm: &RateVolSurface) -> f64 {
    let between = atm.view::<f64>().vol(3.0, 7.0);
    let column: Vec<f64> = ATM.iter().map(|row| linear(&TENORS, row, 7.0)).collect();
    println!("3Y x 7Y {:.2}bp", between * 1e4);
    assert!(
        (between - in_variance(EXPIRIES[2], column[2], EXPIRIES[3], column[3], 3.0)).abs() < 1e-15
    );
    assert!(
        (between - linear(&EXPIRIES, &column, 3.0)).abs() > 1e-8,
        "not linear in vol across expiry"
    );
    between
}

// --- 3. Beyond the edges ---------------------------------------------------------
// Short of the first expiry, past the last, and outside the tenor axis, the
// read is the edge node's vol: no slope is invented where nothing is quoted.
fn beyond_the_edges(atm: &RateVolSurface) {
    let view = atm.view::<f64>();
    let probes = [
        (0.25, 5.0),
        (10.0, 5.0),
        (1.0, 1.0),
        (1.0, 30.0),
        (0.25, 30.0),
    ];
    let edges: Vec<f64> = probes
        .iter()
        .map(|&(expiry, tenor)| view.vol(expiry, tenor))
        .collect();
    for ((expiry, tenor), vol) in probes.iter().zip(&edges) {
        println!("  {expiry:5.2}Y x {tenor:4.1}Y  {:6.1}bp", vol * 1e4);
    }
    assert_eq!(
        edges,
        [ATM[0][1], ATM[3][1], ATM[1][0], ATM[1][2], ATM[0][2]]
    );
}

// --- 4. Normal or lognormal ------------------------------------------------------
// A lognormal vol is relative to the rate's level: sigma_N ~ sigma_LN x F at the
// money. Quote the 1Y5Y as a lognormal vol, divide the grid by the forward,
// and the at-the-money payer prices (with Black now, not Bachelier) to within
// a fraction of a percent of the normal price: the same market, two units.
fn normal_or_lognormal(
    curves: &MarketContext,
    atm: &RateVolSurface,
) -> Result<(AnyInstrument, f64)> {
    let usd = Currency::new("USD")?;
    let sofr = template("USD-SOFR-OIS")?;
    let forward = sofr
        .swap(MARKET_DATE)?
        .with_maturity("1Y5Y".parse::<Termination>()?)?
        .with_notional(1e6)
        .with_fixed_rate(0.0)
        .build()?
        .par_rate(curves)?;
    let AnyInstrument::Ois(underlying) = sofr
        .swap(MARKET_DATE)?
        .with_maturity("1Y5Y".parse::<Termination>()?)?
        .with_notional(25e6)
        .with_fixed_rate(forward)
        .build()?
    else {
        unreachable!("a SOFR swap is an overnight indexed swap")
    };
    let option = EuropeanSwaption::new(
        SwaptionUnderlying::Ois(underlying),
        date(2027, 11, 2),
        forward,
        Side::Payer,
    )?;
    let option = AnyInstrument::from(option);
    let lognormal = RateVolSurface::new(
        EXPIRIES.to_vec(),
        TENORS.to_vec(),
        &rows(&ATM, |v| v / forward),
        VolConvention::Lognormal,
    )?;
    let as_normal = option.npv(&curves.clone().with_swaption_vols(usd, atm.clone()))?;
    let as_lognormal = option.npv(&curves.clone().with_swaption_vols(usd, lognormal))?;
    println!("ATM 1Y5Y payer: normal {as_normal:.2}  lognormal {as_lognormal:.2}");
    assert!((as_lognormal - as_normal).abs() < 0.01 * as_normal);
    Ok((option, as_normal))
}

// --- 5. A cap smile ------------------------------------------------------------------
// Caps trade at many strikes, so their grid carries a strike axis: one row
// per expiry over absolute strikes, on one index tenor (a quarter). A strike
// reads linearly in vol between quoted strikes and flat beyond them; across
// expiry, linear in total variance as before.
fn cap_smile() -> Result<(RateVolSurface, f64)> {
    let smile = RateVolSurface::smile(
        SMILE_EXPIRIES.to_vec(),
        0.25,
        STRIKES.to_vec(),
        &rows(&SMILE, |v| v),
        VolConvention::Normal,
    )?;
    let view = smile.view::<f64>();
    for k in [0.0200, 0.0340, 0.0400, 0.0600] {
        let vol = view.vol_at_strike(1.0, 0.25, k)?;
        println!("  1Y caplet at {:.2}%  {:6.2}bp", k * 100.0, vol * 1e4);
        assert!((vol - linear(&STRIKES, &SMILE[0], k)).abs() < 1e-15);
    }
    let at_2y = view.vol_at_strike(2.0, 0.25, 0.0400)?;
    let expected = in_variance(
        1.0,
        linear(&STRIKES, &SMILE[0], 0.04),
        3.0,
        linear(&STRIKES, &SMILE[1], 0.04),
        2.0,
    );
    assert!((at_2y - expected).abs() < 1e-15);
    Ok((smile, at_2y))
}

// --- 6. A swaption cube --------------------------------------------------------------
// A swaption cube is quoted at spreads to each swap's own at-the-money forward,
// not at absolute strikes: "+100bp" means a different rate for every expiry
// and tenor. The surface records which axis it carries, because the numbers
// alone cannot tell a 1% strike from a 100bp spread, and a read must name the
// offset: Rust reads a spread with `vol_at_spread` and refuses an
// absolute-strike read on a spread axis.
fn swaption_cube() -> Result<()> {
    let cells: Vec<Vec<Vec<f64>>> = CUBE
        .iter()
        .map(|expiry| expiry.iter().map(|row| row.to_vec()).collect())
        .collect();
    let cube = RateVolSurface::cube(
        CUBE_EXPIRIES.to_vec(),
        CUBE_TENORS.to_vec(),
        SPREADS.to_vec(),
        &cells,
        VolConvention::Normal,
    )?
    .over_the_forward();
    let view = cube.view::<f64>();
    let at_spread = view.vol_at_spread(1.0, 6.0, 0.0050)?;
    let per_tenor: Vec<f64> = CUBE[0]
        .iter()
        .map(|cell| linear(&SPREADS, cell, 0.0050))
        .collect();
    println!(
        "cube axis {}; 1Y x 6Y at +50bp {:.2}bp",
        cube.strike_axis().code(),
        at_spread * 1e4
    );
    assert_eq!(cube.strike_axis(), StrikeAxis::SpreadToAtm);
    assert!((at_spread - linear(&CUBE_TENORS, &per_tenor, 6.0)).abs() < 1e-15);
    let refused = view
        .vol_at_strike(1.0, 6.0, 0.0350)
        .expect_err("a cube read must name its offset");
    println!("an absolute-strike read: {refused}");
    Ok(())
}

// --- 7. Pin both surfaces and price ---------------------------------------------
// A currency carries a swaption surface and a cap surface side by side; each
// product reads its own. A cap at 4.00% off the smile is the cap off the
// smile's 4.00% column: the smile is a surface per strike.
fn pin_and_price(
    curves: &MarketContext,
    atm: RateVolSurface,
    smile: RateVolSurface,
    (between, at_2y): (f64, f64),
    (option, as_normal): (&AnyInstrument, f64),
) -> Result<()> {
    let usd = Currency::new("USD")?;
    let market = curves
        .clone()
        .with_swaption_vols(usd, atm)
        .with_cap_vols(usd, smile);
    let swaption_read = market
        .swaption_vols(usd)
        .expect("a pinned swaption surface")
        .view::<f64>()
        .vol(3.0, 7.0);
    let cap_read = market
        .cap_vols(usd)
        .expect("a pinned cap surface")
        .view::<f64>()
        .vol_at_strike(2.0, 0.25, 0.0400)?;
    assert_eq!(swaption_read, between);
    assert_eq!(cap_read, at_2y);
    let column_4: Vec<Vec<f64>> = SMILE
        .iter()
        .map(|row| vec![linear(&STRIKES, row, 0.04)])
        .collect();
    let column_4 = RateVolSurface::new(
        SMILE_EXPIRIES.to_vec(),
        vec![0.25],
        &column_4,
        VolConvention::Normal,
    )?;
    let Some(AnyIndex::Overnight(sofr)) = index("USD-SOFR") else {
        unreachable!("SOFR is an overnight index")
    };
    let cap = InterestRateCapFloor::on_overnight(
        &sofr,
        date(2026, 11, 4),
        date(2029, 11, 5),
        "3M".parse::<Period>()?,
        25e6,
        0.0400,
        CapFloorKind::Cap,
    )?;
    let cap = AnyInstrument::from(cap);
    let off_smile = cap.npv(&market)?;
    let off_column = cap.npv(&curves.clone().with_cap_vols(usd, column_4))?;
    println!(
        "ATM 1Y5Y payer {:.2}; 3Y cap at 4.00% {off_smile:.2}",
        option.npv(&market)?
    );
    assert_eq!(option.npv(&market)?, as_normal);
    assert!(
        (off_smile - off_column).abs() < 1e-6,
        "the smile at 4.00% is its 4.00% column"
    );
    Ok(())
}

fn main() -> Result<()> {
    let atm = load_the_grid()?;
    let between = between_nodes(&atm);
    beyond_the_edges(&atm);
    let curves = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let (option, as_normal) = normal_or_lognormal(&curves, &atm)?;
    let (smile, at_2y) = cap_smile()?;
    swaption_cube()?;
    pin_and_price(&curves, atm, smile, (between, at_2y), (&option, as_normal))
}
