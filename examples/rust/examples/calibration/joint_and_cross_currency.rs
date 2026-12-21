//! Curves solved together, and a currency's curve under another's collateral —
//! the Rust twin of `examples/python/calibration/joint_and_cross_currency.py`,
//! step for step on the same verbs.
//!
//! What it is: two calibrations a bootstrap one curve at a time cannot do. A
//! joint solve stacks several curves' pillars into one Newton system, for
//! ladders that read each other: a euro desk that quotes €STR only through its
//! basis to EURIBOR, and EURIBOR through swaps that discount on €STR, has no
//! curve to solve first. A cross-currency solve finds the curve that discounts
//! euro cashflows collateralised in dollars, from EUR/USD basis swaps priced
//! against the dollar and €STR curves already marked.
//!
//! Convention: €STR discounts euro cash collateralised in euros; EURIBOR 3M
//! swaps project EURIBOR and discount on €STR. A €STR/EURIBOR tenor basis swap
//! pays €STR compounded plus a spread against EURIBOR 3M. A EUR/USD cross-
//! currency basis swap exchanges notionals at the spot and pays €STR plus the
//! quoted basis against SOFR flat; the basis is negative when dollars are dear
//! to borrow against euros. A euro curve under dollar collateral is filed under
//! the key `EUR-CSA-USD`.
//!
//! What it shows:
//! 1. an ordered pair solved jointly is the sequential answer, with no iteration;
//! 2. a coupled pair (€STR through its basis) has no order, so the solve iterates;
//! 3. both coupled curves reprice the swaps they were solved from;
//! 4. cross-currency calibration instruments: basis swaps struck at their quotes at the spot;
//! 5. the euro curve under dollar collateral, filed and repricing every calibration instrument;
//! 6. the basis moves euro discounting by about the basis.
//!
//! Market: `EUR_CLOSE`, `USD_SOFR_CLOSE` and `FX_SPOTS` (made-up closes) from
//! the shared market in `src/lib.rs`. The €STR/EURIBOR basis and EUR/USD basis
//! quotes are made-up data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example calibration-joint_and_cross_currency

use helixio_examples::{EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE, fx_rates, quote_sheet};
use helixrs::Result;
use helixrs::{
    CalibrationInstrument, CollateralSpec, Currency, Curve, CurveId, FixingStore, FxRates,
    JointCalibration, JointCurve, MarketContext, Period, Termination, YieldCurve,
    calibrate_cross_currency_on, calibrate_jointly_on, cross_currency_calibration_instruments,
    par_calibration_instruments, template, tenor_basis_calibration_instrument,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: €STR + spread against
// EURIBOR 3M, by tenor, and the EUR/USD cross-currency basis, by tenor.
const ESTR_EURIBOR_BASIS: [(&str, f64); 5] = [
    ("1Y", 0.00150),
    ("2Y", 0.00153),
    ("5Y", 0.00158),
    ("10Y", 0.00163),
    ("30Y", 0.00155),
];
const EURUSD_BASIS: [(&str, f64); 6] = [
    ("1Y", -0.00085),
    ("2Y", -0.00102),
    ("3Y", -0.00113),
    ("5Y", -0.00124),
    ("7Y", -0.00129),
    ("10Y", -0.00131),
];
const ESTR_ROLES: [&str; 2] = ["discount(EUR)", "projection(EUR-ESTR)"];

fn ten_years() -> Date {
    date(2036, 11, 3)
}

/// The rows of `EUR_CLOSE` quoted on `code`, as `(tenor, quote)`.
fn eur_quotes(code: &str) -> Vec<(&'static str, f64)> {
    EUR_CLOSE
        .iter()
        .filter(|(t, _, _)| *t == code)
        .map(|(_, tenor, q)| (*tenor, *q))
        .collect()
}

fn tenors(rows: &[(&str, f64)]) -> Result<Vec<Period>> {
    Ok(rows
        .iter()
        .map(|(t, _)| t.parse::<Period>())
        .collect::<std::result::Result<Vec<_>, _>>()?)
}

fn ladder(code: &str) -> Result<Vec<CalibrationInstrument>> {
    let rows = eur_quotes(code);
    let rates: Vec<f64> = rows.iter().map(|(_, q)| *q).collect();
    Ok(par_calibration_instruments(
        code,
        MARKET_DATE,
        &tenors(&rows)?,
        &rates,
        1.0,
    )?)
}

/// One curve of a joint solve: its roles and its calibration instruments.
fn joint(roles: &[&str], calibration_instruments: &[CalibrationInstrument]) -> Result<JointCurve> {
    Ok(JointCurve {
        roles: roles
            .iter()
            .map(|r| r.parse::<CurveId>())
            .collect::<std::result::Result<Vec<_>, _>>()?,
        calibration_instruments: calibration_instruments.to_vec(),
    })
}

fn solve_jointly(curves: &[JointCurve]) -> Result<JointCalibration> {
    let (fixings, fx) = (FixingStore::new(), FxRates::default());
    Ok(calibrate_jointly_on(
        &helixrs::MarketContext::new(MARKET_DATE)
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        curves,
        &helixrs::CalibrationOptions::default(),
    )?)
}

fn show(name: &str, solved: &JointCalibration) {
    let roles: Vec<String> = solved
        .curves
        .iter()
        .map(|(role, _)| role.to_string())
        .collect();
    println!(
        "{name}: {roles:?}, {} iterations, residual {:e}",
        solved.iterations, solved.residual
    );
}

/// The discount factor `market` holds under `id`, read on `day`.
fn factor(market: &MarketContext, id: &str, day: Date) -> Result<f64> {
    let (curve, _) = market
        .curve(&id.parse()?)
        .expect("the market holds the curve");
    Ok(curve.view::<f64>().discount(day)?)
}

// --- 1. An ordered pair, solved jointly ------------------------------------------
// €STR swaps, then EURIBOR 3M swaps that discount on €STR: the second ladder
// reads the first, never the reverse. Stacked into one system anyway, the joint
// solve lands on the sequential answer in its first pass and takes no iteration
// beyond it, so it agrees with the recipe, which solves the two in order.
// A curve that is both the discount and the projection is named under both roles.
fn an_ordered_pair(euribor: &[CalibrationInstrument]) -> Result<()> {
    let ordered = solve_jointly(&[
        joint(&ESTR_ROLES, &ladder("EUR-ESTR-OIS")?)?,
        joint(&["projection(EUR-EURIBOR-3M)"], euribor)?,
    ])?;
    show("ordered", &ordered);
    let recipe = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?;
    for (k, role) in ["discount(EUR)", "projection(EUR-EURIBOR-3M)"]
        .iter()
        .enumerate()
    {
        let joint = ordered.curves[k].1.view::<f64>().discount(ten_years())?;
        let sequential = factor(&recipe, role, ten_years())?;
        println!("  {role:<27} 10Y factor: joint {joint:.12}, sequential {sequential:.12}");
        assert!(
            (joint - sequential).abs() < 1e-12,
            "where an order exists, the joint solve is the sequential one"
        );
    }
    Ok(())
}

// --- 2. A coupled pair --------------------------------------------------------------
// Now €STR is quoted only through its basis to EURIBOR 3M. A basis calibration instrument reads
// both curves (€STR on one leg, EURIBOR on the other, both discounted on €STR),
// and every EURIBOR swap discounts on €STR: there is no curve to solve first, so
// Newton iterates on all the pillars at once until every calibration instrument is worth nothing.
fn a_coupled_pair(euribor: &[CalibrationInstrument]) -> Result<JointCalibration> {
    let basis_template = template("EUR-ESTR-EURIBOR-BASIS")?;
    let basis = ESTR_EURIBOR_BASIS
        .iter()
        .map(|(tenor, spread)| {
            Ok(tenor_basis_calibration_instrument(
                "EUR-ESTR-EURIBOR-BASIS",
                &basis_template,
                MARKET_DATE,
                tenor.parse()?,
                *spread,
                1.0,
            )?)
        })
        .collect::<Result<Vec<_>>>()?;
    println!(
        "first basis calibration instrument: {}  {}  quote {}",
        basis[0].pillar,
        basis[0].instrument.product_name(),
        basis[0].quote
    );
    let coupled = solve_jointly(&[
        joint(&ESTR_ROLES, &basis)?,
        joint(&["projection(EUR-EURIBOR-3M)"], euribor)?,
    ])?;
    show("coupled", &coupled);
    assert_eq!(
        Curve::Piecewise(coupled.curves[0].1.clone()).parameter_count(),
        basis.len(),
        "one €STR pillar per basis quote"
    );
    Ok(coupled)
}

// --- 3. Both curves reprice -----------------------------------------------------------
// Filed under their roles, the two curves price each EURIBOR swap struck at its
// quote back to nothing: its projection reads one solved curve and its
// discounting the other. €STR solved this way sits below EURIBOR by about the
// basis, so its factor is the larger.
fn both_curves_reprice(coupled: &JointCalibration) -> Result<()> {
    let estr_curve = Curve::Piecewise(coupled.curves[0].1.clone());
    let market = MarketContext::new(MARKET_DATE)
        .with_discount(Currency::EUR, estr_curve.clone())
        .with_projection("EUR-ESTR", estr_curve.clone())
        .with_projection(
            "EUR-EURIBOR-3M",
            Curve::Piecewise(coupled.curves[1].1.clone()),
        );
    let irs = template("EUR-EURIBOR-3M-IRS")?;
    for (tenor, quote) in eur_quotes("EUR-EURIBOR-3M-IRS") {
        let swap = irs
            .swap(MARKET_DATE)?
            .with_maturity(tenor.parse::<Termination>()?)?
            .with_notional(1e6)
            .with_fixed_rate(quote)
            .build()?;
        assert!(
            swap.npv(&market)?.abs() < 1e-6,
            "EURIBOR {tenor} reprices on the coupled curves"
        );
    }
    println!("every EURIBOR 3M swap reprices on the coupled curves");
    assert!(
        estr_curve.view::<f64>().discount(ten_years())?
            > factor(&market, "projection(EUR-EURIBOR-3M)", ten_years())?
    );
    Ok(())
}

// --- 4. Cross-currency calibration instruments -------------------------------------------------------------
// Both currencies marked from their sheets, and the spot. Each calibration instrument is a EUR/USD
// basis swap from spot to its tenor at its quoted basis, its euro notional set at
// the spot so the initial exchange is worth nothing; the pillar is its last
// payment. The calibration instrument is a (pillar, swap, quote) triple.
fn cross_currency(both: &MarketContext) -> Result<Vec<CalibrationInstrument>> {
    let eurusd = FX_SPOTS
        .iter()
        .find(|(base, quote, _)| (*base, *quote) == ("EUR", "USD"))
        .map(|(_, _, rate)| *rate)
        .expect("a EUR/USD spot");
    let bases: Vec<f64> = EURUSD_BASIS.iter().map(|(_, b)| *b).collect();
    let calibration_instruments = cross_currency_calibration_instruments(
        "EUR-USD-ESTR-SOFR-BASIS",
        MARKET_DATE,
        &tenors(&EURUSD_BASIS)?,
        &bases,
        1.0,
        eurusd,
    )?;
    for calibration_instrument in &calibration_instruments {
        println!(
            "  {}  basis {:+.1}bp  {}",
            calibration_instrument.pillar,
            calibration_instrument.quote * 1e4,
            calibration_instrument.instrument.product_name()
        );
    }
    assert!(both.contents().contains(&("fx", "EUR/USD".to_owned())));
    Ok(calibration_instruments)
}

// --- 5. The euro curve under dollar collateral -----------------------------------------
// A euro cashflow collateralised in dollars is discounted at what dollar
// collateral earns, carried into euros through the basis. The solve holds the
// dollar discount and SOFR projection (the USD leg) and the €STR projection (the
// EUR leg) and moves one euro discount pillar per calibration instrument. Filed under the key a
// euro leg of a dollar-collateralised trade asks for, every basis swap reprices.
fn under_dollar_collateral(
    both: &MarketContext,
    calibration_instruments: &[CalibrationInstrument],
) -> Result<Curve> {
    let (usd, _) = both
        .curve(&"discount(USD)".parse()?)
        .expect("the USD curve");
    let (estr, _) = both
        .curve(&"projection(EUR-ESTR)".parse()?)
        .expect("the €STR projection");
    let solved = calibrate_cross_currency_on(
        &helixrs::MarketContext::new(MARKET_DATE).with_fx_rates(fx_rates(FX_SPOTS)?.clone()),
        calibration_instruments,
        &*usd,
        &*usd,
        Some((&*estr).into()),
        &helixrs::CalibrationOptions::default(),
    )?;
    let curve = solved.curve_value();
    println!(
        "solved: {} calibration instruments, {} sweeps, {} pillars",
        calibration_instruments.len(),
        solved.sweeps,
        curve.parameter_count()
    );
    let collateralised = both.clone().with_discount(
        CollateralSpec::under_csa(Currency::EUR, Currency::USD),
        curve.clone(),
    );
    assert!(
        collateralised
            .contents()
            .contains(&("discount", "EUR-CSA-USD".to_owned()))
    );
    let mut worst: f64 = 0.0;
    for calibration_instrument in calibration_instruments {
        worst = worst.max(
            calibration_instrument
                .instrument
                .npv(&collateralised)?
                .abs(),
        );
    }
    println!("largest basis swap value per unit notional: {worst:.2e}");
    assert!(worst < 1e-12);
    assert_eq!(curve.parameter_count(), calibration_instruments.len());
    Ok(curve)
}

// --- 6. The basis moves the discounting --------------------------------------------------
// The euro curve under dollar collateral earns €STR plus a negative basis, so its
// zero rate sits below €STR's own by about the basis: a euro receivable is worth
// more when it is collateralised in dollars.
fn the_basis_moves_discounting(both: &MarketContext, solved: &Curve) -> Result<()> {
    let (eur, _) = both
        .curve(&"discount(EUR)".parse()?)
        .expect("the EUR curve");
    let own = eur.view::<f64>().zero_rate(ten_years())?;
    let under_usd = solved.view::<f64>().zero_rate(ten_years())?;
    let gap = own - under_usd;
    println!(
        "10Y EUR zero: EUR collateral {own:.6}, USD collateral {under_usd:.6}, gap {:.1}bp",
        gap * 1e4
    );
    let basis_10y = EURUSD_BASIS[EURUSD_BASIS.len() - 1].1;
    assert!(
        0.0 < gap && gap < 2.0 * basis_10y.abs(),
        "the gap is of the order of the basis"
    );
    Ok(())
}

fn main() -> Result<()> {
    let euribor = ladder("EUR-EURIBOR-3M-IRS")?;
    an_ordered_pair(&euribor)?;
    let coupled = a_coupled_pair(&euribor)?;
    both_curves_reprice(&coupled)?;
    let both = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?
        .with_fx_rates(fx_rates(FX_SPOTS)?);
    let calibration_instruments = cross_currency(&both)?;
    let solved = under_dollar_collateral(&both, &calibration_instruments)?;
    the_basis_moves_discounting(&both, &solved)
}
