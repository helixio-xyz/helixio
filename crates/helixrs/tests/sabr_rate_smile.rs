//! The SABR rate smile, verified end to end: the forwards a fit reads, the fit
//! itself on a market's grid, every rate-option family priced off a SABR
//! surface, its risk, and its refusals.
//!
//! # Oracle
//!
//! The recorded forward swap rate is the one `rates_options` pins: one of
//! Helixio's own values, pinned to detect regressions. Everything else here is
//! a round trip, an identity or a refusal.

use crate::common::{d, eur, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::statics::indices::registry;
use helixrs::statics::templates::registry::template;
use helixrs::statics::time::period::{Period, PeriodUnit};
use helixrs::{
    AnyIndex, CollateralSpec, Curve, DayCountFraction, MarketContext, PiecewiseDiscount,
    RateVolSurface, SabrFormula, SabrParams, SabrSpec, SabrVolSurface, VolConvention,
    alpha_from_atm, calibrate_sabr, caplet_forwards, sabr_implied_vol, swaption_forwards,
};

fn valuation() -> Date {
    d(2026, 1, 1)
}
fn years(n: i32) -> Period {
    Period::new(n, PeriodUnit::Year)
}
fn n(i: usize) -> f64 {
    f64::from(u32::try_from(i).expect("a small count"))
}

/// A curve from zero rates on Act/365F, log-linear between pillars.
fn zero_curve(pillars: &[(Date, f64)]) -> Curve {
    let dfs: Vec<(Date, f64)> = pillars
        .iter()
        .map(|&(date, z)| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &dfs).expect("curve"))
}

/// The USD SOFR market of `rates_options.rs`.
fn sofr_market() -> MarketContext {
    let c = Arc::new(zero_curve(&[
        (d(2027, 1, 1), 0.0280),
        (d(2031, 1, 1), 0.0310),
        (d(2036, 1, 1), 0.0330),
        (d(2041, 1, 1), 0.0340),
    ]));
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&c))
        .with_projection("USD-SOFR", c)
}

const EURIBOR: &str = "EUR-EURIBOR-3M";

/// The EUR market of `cap_floor.rs`.
fn euribor_market() -> MarketContext {
    let c = Arc::new(zero_curve(&[
        (d(2026, 7, 1), 0.020),
        (d(2027, 1, 1), 0.023),
        (d(2028, 1, 1), 0.027),
        (d(2031, 1, 1), 0.030),
    ]));
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), Arc::clone(&c))
        .with_projection(EURIBOR, c)
}

fn euribor() -> helixrs::IborIndex {
    match registry::lookup(EURIBOR) {
        Some(AnyIndex::Ibor(i)) => i,
        _ => panic!("{EURIBOR} is a registered term index"),
    }
}

// --- the forwards a fit reads -----------------------------------------------------

/// The 1y×5y forward is the recorded forward swap rate: the template's
/// forward tenor dates the swap 2027-01-05 to 2032-01-05, the dates the fixture's
/// swaption exercises into.
#[test]
fn the_swaption_forward_is_the_recorded_forward_swap_rate() {
    let sofr = template("USD-SOFR-OIS").expect("a registered template");
    let forwards = swaption_forwards(
        &sofr_market(),
        &sofr,
        &[years(1), years(2)],
        &[years(5), years(10)],
    )
    .expect("priced");
    assert_eq!(forwards.len(), 2);
    assert!(forwards.iter().all(|row| row.len() == 2));
    assert!(
        (forwards[0][0] - 0.032_443_858_235_570).abs() < 1e-14,
        "{}",
        forwards[0][0]
    );
}

#[test]
fn a_template_that_builds_no_swap_is_refused() {
    let bond = helixrs::statics::templates::registry::codes()
        .into_iter()
        .map(|(_, _, code)| code)
        .find(|code| helixrs::swap_index_code(&template(code).expect("registered")).is_none())
        .expect("a template that is not a swap");
    let t = template(bond).expect("registered");
    assert!(matches!(
        swaption_forwards(&sofr_market(), &t, &[years(1)], &[years(5)]),
        Err(helixrs::PricingError::Curve(_))
    ));
}

/// The caplet forwards land one per row the stripper strips, in its order.
#[test]
fn caplet_forwards_line_up_with_the_stripped_rows() {
    let m = euribor_market();
    let effective = d(2026, 1, 15);
    let quotes: Vec<helixrs::CapQuote> = [d(2027, 1, 15), d(2028, 1, 15), d(2029, 1, 15)]
        .into_iter()
        .zip([0.0070, 0.0085, 0.0095])
        .map(|(termination, vol)| helixrs::CapQuote { termination, vol })
        .collect();
    let stripped = helixrs::strip_caplet_vols(
        &euribor(),
        effective,
        &quotes,
        None,
        true,
        helixrs::StripScheme::ConstantBetweenQuotes,
        VolConvention::Normal,
        &m,
        helixrs::Tolerance::default(),
    )
    .expect("strips");
    let (expiries, forwards) =
        caplet_forwards(&m, &euribor(), effective, d(2029, 1, 15), true).expect("projected");
    assert_eq!(expiries, stripped.expiries());
    assert_eq!(forwards.len(), expiries.len());
    assert!(
        forwards
            .iter()
            .all(|row| row.len() == 1 && row[0] > 0.02 && row[0] < 0.04)
    );
}

// --- a fitted swaption smile, priced and risked ----------------------------------

const SPREADS: [f64; 6] = [-0.0100, -0.0050, 0.0, 0.0050, 0.0100, 0.0200];

fn swaption_expiry() -> Date {
    d(2027, 1, 5)
}

/// The fixture's 1y×5y payer on SOFR, struck at `strike`.
fn swaption(strike: f64) -> helixrs::EuropeanSwaption {
    let built = helixrs::swap_builder_on_index(swaption_expiry(), d(2032, 1, 5), "USD-SOFR")
        .expect("a registered index")
        .with_notional(10_000_000.0)
        .with_fixed_rate(strike)
        .with_side(helixrs::Side::Payer)
        .build()
        .expect("well specified");
    let helixrs::AnyInstrument::Ois(swap) = built else {
        panic!("an OIS");
    };
    helixrs::EuropeanSwaption::new(
        helixrs::SwaptionUnderlying::Ois(swap),
        swaption_expiry(),
        strike,
        helixrs::statics::conventions::Side::Payer,
    )
    .expect("well formed")
}

fn sabr_spec() -> SabrSpec {
    SabrSpec::new(SabrFormula::HaganNormal, 0.5, 0.01).expect("a SABR configuration")
}

/// A normal spread cube over 1y/2y × 5y/10y at the market's own forwards: a
/// SABR smile per node, nudged off it so no slice fits exactly.
fn swaption_cube(forwards: &[Vec<f64>]) -> RateVolSurface {
    let expiries = [1.0, 2.0];
    let cells: Vec<Vec<Vec<f64>>> = expiries
        .iter()
        .enumerate()
        .map(|(e, &t)| {
            forwards[e]
                .iter()
                .enumerate()
                .map(|(j, &f)| {
                    let atm = 0.0085 + 0.0005 * n(e + j);
                    let (rho, nu) = (-0.25 + 0.1 * n(j), 0.40 - 0.05 * n(e));
                    let alpha =
                        alpha_from_atm(SabrFormula::HaganNormal, f, atm, t, 0.5, rho, nu, 0.01)
                            .expect("an alpha");
                    let p = SabrParams {
                        alpha,
                        beta: 0.5,
                        rho,
                        nu,
                        shift: 0.01,
                    };
                    SPREADS
                        .iter()
                        .enumerate()
                        .map(|(i, &s)| {
                            let v = sabr_implied_vol(SabrFormula::HaganNormal, f, f + s, t, &p)
                                .expect("a vol");
                            v * (1.0 + 1e-3 * n(i + 3 * j + 7 * e).sin())
                        })
                        .collect()
                })
                .collect()
        })
        .collect();
    RateVolSurface::cube(
        expiries.to_vec(),
        vec![5.0, 10.0],
        SPREADS.to_vec(),
        &cells,
        VolConvention::Normal,
    )
    .expect("well formed")
    .over_the_forward()
}

fn sabr_forwards() -> Vec<Vec<f64>> {
    let sofr = template("USD-SOFR-OIS").expect("a registered template");
    swaption_forwards(
        &sofr_market(),
        &sofr,
        &[years(1), years(2)],
        &[years(5), years(10)],
    )
    .expect("priced")
}

fn npv_on(grid: &RateVolSurface, forwards: &[Vec<f64>], strike: f64, spec: &SabrSpec) -> f64 {
    let fit = calibrate_sabr(grid, forwards, spec).expect("fits");
    let market = sofr_market().with_swaption_vols(usd(), fit.surface);
    helixrs::AnyInstrument::EuropeanSwaption(Box::new(swaption(strike)))
        .npv(&market)
        .expect("priced")
}

#[test]
fn the_cube_fits_every_slice() {
    let forwards = sabr_forwards();
    let fit = calibrate_sabr(&swaption_cube(&forwards), &forwards, &sabr_spec()).expect("fits");
    assert_eq!(fit.slices.len(), 4);
    for s in &fit.slices {
        assert!(s.atm_quoted && s.butterfly_ok, "{s:?}");
        assert!(s.max_error < 5e-5 && s.rms_error < 2e-5, "{s:?}");
    }
}

/// Par vega on a grid quote is what bumping that quote, refitting and
/// repricing measures.
#[test]
fn par_vega_agrees_with_refitting() {
    check_refits(sabr_spec());
}

#[test]
fn equal_weight_par_vega_agrees_with_refitting() {
    check_refits(SabrSpec {
        vega_weighted: false,
        ..sabr_spec()
    });
}

#[test]
fn alpha_interpolation_par_vega_agrees_with_refitting() {
    check_refits(SabrSpec {
        interpolate_alpha: true,
        ..sabr_spec()
    });
}

fn check_refits(spec: SabrSpec) {
    let forwards = sabr_forwards();
    let grid = swaption_cube(&forwards);
    let fit = calibrate_sabr(&grid, &forwards, &spec).expect("fits");
    let market = sofr_market().with_swaption_vols(usd(), fit.surface);
    let strike = 0.036;
    let book = helixrs::Book::new().with(helixrs::Trade::new(
        "SW1",
        helixrs::AnyInstrument::EuropeanSwaption(Box::new(swaption(strike))),
        1.0,
    ));
    let (value, risk) = book.risk_on(&market).expect("values and risks");
    let rows = helixrs::RiskFrame::new(&risk, value, &market)
        .read(
            helixrs::RiskAxis::RateVol,
            helixrs::Basis::Par,
            helixrs::Aggregation::Ladder,
            helixrs::Scale::Unit,
        )
        .expect("a par reading");
    assert!(
        rows.iter().all(|(label, _)| matches!(
            label,
            helixrs::Label::Input(helixrs::MarketInputId::RateVolNode { .. })
        )),
        "{rows:?}"
    );
    // The par rows sum to the node rows' total only through the Jacobian; the
    // check that matters is one quote at a time.
    let h = 1e-6;
    let width = SPREADS.len();
    for (expiry, tenor, column) in [(0, 0, 2), (0, 0, 4), (1, 0, 1), (0, 1, 5)] {
        let node = expiry * 2 + tenor;
        let bumped = |dv: f64| {
            let mut cells = grid.parameters().to_vec();
            cells[node * width + column] += dv;
            let regrid: Vec<Vec<Vec<f64>>> = (0..2)
                .map(|e| {
                    (0..2)
                        .map(|j| cells[(e * 2 + j) * width..(e * 2 + j + 1) * width].to_vec())
                        .collect()
                })
                .collect();
            let g = RateVolSurface::cube(
                vec![1.0, 2.0],
                vec![5.0, 10.0],
                SPREADS.to_vec(),
                &regrid,
                VolConvention::Normal,
            )
            .expect("well formed")
            .over_the_forward();
            npv_on(&g, &forwards, strike, &spec)
        };
        let refit = (bumped(h) - bumped(-h)) / (2.0 * h);
        let key = helixrs::MarketInputId::RateVolNode {
            currency: usd(),
            expiry_bp: [10_000, 20_000][expiry],
            tenor_bp: [50_000, 100_000][tenor],
            spread_bp: Some(helixrs::marketdata::rate_vol::rate_basis_points(
                SPREADS[column],
            )),
        };
        let par = rows
            .iter()
            .find(|(label, _)| label == &helixrs::Label::Input(key.clone()))
            .map_or(0.0, |(_, v)| *v);
        assert!(
            (par - refit).abs() <= 1e-5 * refit.abs().max(1.0),
            "{key}: par {par} vs refit {refit}"
        );
    }
}

/// A SABR surface stated by its parameters, not fitted.
fn bare_surface() -> SabrVolSurface {
    SabrVolSurface::new(helixrs::SabrVolSurfaceTerms {
        expiries: vec![1.0, 2.0],
        tenors: vec![5.0, 10.0],
        formula: SabrFormula::HaganNormal,
        beta: 0.5,
        shift: 0.01,
        atm_vols: &[vec![0.0085, 0.0090], vec![0.0090, 0.0095]],
        rhos: &[vec![-0.2, -0.1], vec![-0.2, -0.1]],
        nus: &[vec![0.4, 0.4], vec![0.35, 0.35]],
    })
    .expect("well formed")
}

/// A surface pinned from parameters has no quotes to map onto.
#[test]
fn a_bare_surface_has_no_par_vega() {
    let market = sofr_market().with_swaption_vols(usd(), bare_surface());
    let book = helixrs::Book::new().with(helixrs::Trade::new(
        "SW1",
        helixrs::AnyInstrument::EuropeanSwaption(Box::new(swaption(0.035))),
        1.0,
    ));
    let (value, risk) = book.risk_on(&market).expect("values and risks");
    let err = helixrs::RiskFrame::new(&risk, value, &market)
        .read(
            helixrs::RiskAxis::RateVol,
            helixrs::Basis::Par,
            helixrs::Aggregation::Total,
            helixrs::Scale::Unit,
        )
        .expect_err("no fit, no par basis");
    assert_eq!(
        err,
        helixrs::RiskError::NoSabrFit {
            surface: helixrs::VolSurfaceId::Swaption(usd()),
        }
    );
    assert!(err.lacks_ladder());
}

// --- refusals ---------------------------------------------------------------------

/// A CMS rate integrates the smile out to far strikes, and a SABR smile's far
/// wing has no treatment yet: the read is refused, not integrated untreated.
#[test]
fn a_cms_rate_off_a_sabr_smile_is_refused() {
    use helixrs::market::cms::{SwapIndex, cms_rate};
    let c = Arc::new(zero_curve(&[
        (d(2027, 1, 1), 0.025),
        (d(2041, 1, 1), 0.030),
    ]));
    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), Arc::clone(&c))
        .with_projection("EUR-EURIBOR-6M", c)
        .with_swaption_vols(eur(), bare_surface());
    let index =
        SwapIndex::new("EUR-EURIBOR-6M-IRS", "5Y".parse().expect("a tenor")).expect("an index");
    let projection = index.projection();
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&index.risk_factors(&projection))
        .expect("resolves");
    let err =
        cms_rate(&index, d(2027, 1, 4), d(2028, 1, 5), 0.01, &resolved).expect_err("no SABR wing");
    assert!(
        matches!(
            err,
            helixrs::PricingError::UnsupportedForProduct { entry_point, .. }
                if entry_point.contains("SABR")
        ),
        "{err}"
    );
}

/// A grid reader asked for a SABR surface is told which surface it is, not
/// handed a missing-surface error.
#[test]
fn a_grid_read_of_a_sabr_surface_names_it() {
    let forwards = sabr_forwards();
    let fit = calibrate_sabr(&swaption_cube(&forwards), &forwards, &sabr_spec()).expect("fits");
    let market = sofr_market().with_swaption_vols(usd(), fit.surface);
    assert!(matches!(
        market.swaption_vols(usd()),
        Err(helixrs::PricingError::GridReadOfSabr { .. })
    ));
    assert!(matches!(
        market.swaption_smile(usd()),
        Ok(helixrs::marketdata::rate_vol::RateSmileRef::Sabr(_))
    ));
}

// --- a dense ATM matrix with a sparse smile cube ----------------------------------

const DENSE: [f64; 3] = [1.0, 2.0, 3.0];

fn dense_forwards() -> Vec<Vec<f64>> {
    let sofr = template("USD-SOFR-OIS").expect("a registered template");
    swaption_forwards(
        &sofr_market(),
        &sofr,
        &[years(1), years(2), years(3)],
        &[years(5), years(10)],
    )
    .expect("priced")
}

fn atm_matrix(bump: Option<(usize, f64)>) -> RateVolSurface {
    let mut vols = [0.0085, 0.0090, 0.0089, 0.0094, 0.0093, 0.0097];
    if let Some((q, h)) = bump {
        vols[q] += h;
    }
    RateVolSurface::new(
        DENSE.to_vec(),
        vec![5.0, 10.0],
        &vols.chunks(2).map(<[f64]>::to_vec).collect::<Vec<_>>(),
        VolConvention::Normal,
    )
    .expect("well formed")
}

/// The sparse cube on the 1y and 3y rows, built off the 1y/2y cube's shape.
fn sparse_cube(bump: Option<(usize, f64)>) -> (RateVolSurface, Vec<Vec<f64>>) {
    let dense = dense_forwards();
    let forwards = vec![dense[0].clone(), dense[2].clone()];
    let shaped = swaption_cube(&forwards);
    let mut cells = shaped.parameters().to_vec();
    if let Some((q, h)) = bump {
        cells[q] += h;
    }
    let width = SPREADS.len();
    let rows: Vec<Vec<Vec<f64>>> = (0..2)
        .map(|e| {
            (0..2)
                .map(|j| cells[(e * 2 + j) * width..(e * 2 + j + 1) * width].to_vec())
                .collect()
        })
        .collect();
    let cube = RateVolSurface::cube(
        vec![1.0, 3.0],
        vec![5.0, 10.0],
        SPREADS.to_vec(),
        &rows,
        VolConvention::Normal,
    )
    .expect("well formed")
    .over_the_forward();
    (cube, forwards)
}

fn split_fit(atm_bump: Option<(usize, f64)>, cube_bump: Option<(usize, f64)>) -> helixrs::SabrFit {
    let (cube, cube_forwards) = sparse_cube(cube_bump);
    helixrs::calibrate_sabr_with_atm(
        &atm_matrix(atm_bump),
        &dense_forwards(),
        &cube,
        &cube_forwards,
        &sabr_spec(),
    )
    .expect("fits")
}

#[test]
fn split_alpha_uses_the_dense_matrix_forwards() {
    let (cube, cube_forwards) = sparse_cube(None);
    let forwards = dense_forwards();
    let spec = SabrSpec {
        interpolate_alpha: true,
        ..sabr_spec()
    };
    let fit = helixrs::calibrate_sabr_with_atm(
        &atm_matrix(None),
        &forwards,
        &cube,
        &cube_forwards,
        &spec,
    )
    .unwrap();
    assert!(fit.surface.interpolates_alpha());
    let f = forwards[1][0];
    let vol = fit.surface.view::<f64>().vol_at(2., 5., f, f).unwrap();
    assert!((vol - 0.0089).abs() < 1e-13);
}

/// σ_ATM is the matrix's at every node; ρ and ν at the 2y row sit halfway
/// between the cube's 1y and 3y fits.
#[test]
fn the_split_takes_the_atm_from_the_matrix_and_the_smile_from_the_cube() {
    let fit = split_fit(None, None);
    assert_eq!(fit.slices.len(), 4, "one slice per cube node");
    let s = &fit.surface;
    assert_eq!(s.expiries(), DENSE);
    let lifted = s.view::<f64>();
    let (atm, rho, nu) = lifted.node_parameters(2.0, 5.0);
    assert_eq!(atm, 0.0089);
    let (one, three) = (&fit.slices[0], &fit.slices[2]);
    assert!((rho - f64::midpoint(one.rho, three.rho)).abs() < 1e-15);
    assert!((nu - f64::midpoint(one.nu, three.nu)).abs() < 1e-15);
    assert!(fit.slices.iter().all(|f| f.atm_quoted));
}

/// Par vega lands on the matrix quotes and the cube quotes, each what bumping
/// it, refitting and repricing measures.
#[test]
fn par_vega_through_the_split_agrees_with_refitting() {
    let strike = 0.034;
    let fit = split_fit(None, None);
    let market = sofr_market().with_swaption_vols(usd(), fit.surface);
    let book = helixrs::Book::new().with(helixrs::Trade::new(
        "SW1",
        helixrs::AnyInstrument::EuropeanSwaption(Box::new(swaption(strike))),
        1.0,
    ));
    let (value, risk) = book.risk_on(&market).expect("values and risks");
    let rows = helixrs::RiskFrame::new(&risk, value, &market)
        .read(
            helixrs::RiskAxis::RateVol,
            helixrs::Basis::Par,
            helixrs::Aggregation::Ladder,
            helixrs::Scale::Unit,
        )
        .expect("a par reading");
    let par = |key: helixrs::MarketInputId| {
        rows.iter()
            .find(|(label, _)| label == &helixrs::Label::Input(key.clone()))
            .map_or(0.0, |(_, v)| *v)
    };
    let price = |fit: helixrs::SabrFit| {
        helixrs::AnyInstrument::EuropeanSwaption(Box::new(swaption(strike)))
            .npv(&sofr_market().with_swaption_vols(usd(), fit.surface))
            .expect("priced")
    };
    let h = 1e-6;
    // The matrix's 1y×5y and 2y×5y quotes: no spread column.
    for (q, expiry_bp) in [(0, 10_000), (2, 20_000)] {
        let refit = (price(split_fit(Some((q, h)), None)) - price(split_fit(Some((q, -h)), None)))
            / (2.0 * h);
        let key = helixrs::MarketInputId::RateVolNode {
            currency: usd(),
            expiry_bp,
            tenor_bp: 50_000,
            spread_bp: None,
        };
        let got = par(key.clone());
        assert!(
            (got - refit).abs() <= 1e-5 * refit.abs().max(1.0),
            "{key}: par {got} vs refit {refit}"
        );
    }
    // The cube's 1y×5y +100bp and 3y×5y −50bp quotes.
    for (q, expiry_bp, column) in [(4, 10_000, 4), (2 * SPREADS.len() + 1, 30_000, 1)] {
        let refit = (price(split_fit(None, Some((q, h)))) - price(split_fit(None, Some((q, -h)))))
            / (2.0 * h);
        let key = helixrs::MarketInputId::RateVolNode {
            currency: usd(),
            expiry_bp,
            tenor_bp: 50_000,
            spread_bp: Some(helixrs::marketdata::rate_vol::rate_basis_points(
                SPREADS[column],
            )),
        };
        let got = par(key.clone());
        assert!(got != 0.0, "{key} carries par vega");
        assert!(
            (got - refit).abs() <= 1e-5 * refit.abs().max(1.0),
            "{key}: par {got} vs refit {refit}"
        );
    }
}

#[test]
fn a_cube_node_off_the_matrix_is_refused() {
    let (cube, cube_forwards) = sparse_cube(None);
    let short = RateVolSurface::new(
        vec![1.0, 2.0],
        vec![5.0, 10.0],
        &[vec![0.0085, 0.0090], vec![0.0089, 0.0094]],
        VolConvention::Normal,
    )
    .expect("well formed");
    let forwards = dense_forwards()[..2].to_vec();
    assert!(matches!(
        helixrs::calibrate_sabr_with_atm(&short, &forwards, &cube, &cube_forwards, &sabr_spec()),
        Err(helixrs::SabrCalibrationError::Grid(_))
    ));
}

// --- every family off a SABR surface ----------------------------------------------

/// A SABR smile with no vol of vol and no correlation is flat: lognormal at
/// β = 1 reads σ_ATM at every strike, the normal β = 0 form likewise. Each
/// paired with the flat grid at that vol.
fn flat_pair(convention: VolConvention, vol: f64) -> (SabrVolSurface, RateVolSurface) {
    let formula = match convention {
        VolConvention::Lognormal => SabrFormula::HaganLognormal,
        VolConvention::Normal => SabrFormula::NormalBetaZero,
    };
    let beta = if convention == VolConvention::Lognormal {
        1.0
    } else {
        0.0
    };
    let one = |v: f64| vec![vec![v; 2]; 2];
    let sabr = SabrVolSurface::new(helixrs::SabrVolSurfaceTerms {
        expiries: vec![0.5, 5.0],
        tenors: vec![0.25, 10.0],
        formula,
        beta,
        shift: 0.0,
        atm_vols: &one(vol),
        rhos: &one(0.0),
        nus: &one(0.0),
    })
    .expect("well formed");
    let grid = RateVolSurface::new(vec![0.5, 5.0], vec![0.25, 10.0], &one(vol), convention)
        .expect("well formed");
    (sabr, grid)
}

fn rel(a: f64, b: f64) -> f64 {
    (a - b).abs() / b.abs().max(1e-300)
}

/// The swaption, the cap, and capped, floored and digital coupons price off a
/// flat SABR smile as off the flat grid it equals.
#[test]
fn every_rate_option_family_prices_off_a_sabr_surface() {
    use helixrs::{Collar, Digital, DigitalStrike, InterestRateCapFloor};
    for (convention, vol) in [
        (VolConvention::Normal, 0.0080),
        (VolConvention::Lognormal, 0.28),
    ] {
        let (sabr, grid) = flat_pair(convention, vol);
        let priced = |product: helixrs::AnyInstrument, on: helixrs::RateSmile, cap: bool| {
            let m = if cap {
                euribor_market().with_cap_vols(eur(), on)
            } else {
                sofr_market().with_swaption_vols(usd(), on)
            };
            product.npv(&m).expect("priced")
        };
        let both = |product: helixrs::AnyInstrument, cap: bool| {
            (
                priced(product.clone(), sabr.clone().into(), cap),
                priced(product, grid.clone().into(), cap),
            )
        };
        let swaption = helixrs::AnyInstrument::EuropeanSwaption(Box::new(swaption(0.034)));
        let cap = helixrs::AnyInstrument::InterestRateCapFloor(Box::new(
            InterestRateCapFloor::new(
                &euribor(),
                d(2026, 1, 15),
                d(2029, 1, 15),
                1e7,
                0.026,
                helixrs::CapFloorKind::Cap,
            )
            .expect("a strip"),
        ));
        let floating = |payoff: &dyn Fn(helixrs::Leg) -> helixrs::Leg| {
            let built = helixrs::swap_builder_on_index(d(2026, 1, 6), d(2029, 1, 8), EURIBOR)
                .expect("a registered index")
                .with_notional(1e7)
                .with_fixed_rate(0.03)
                .build()
                .expect("a swap");
            let helixrs::AnyInstrument::Vanilla(mut swap) = built else {
                panic!("a vanilla swap");
            };
            swap.floating = payoff(swap.floating.clone());
            helixrs::AnyInstrument::Vanilla(swap)
        };
        let collared = floating(&|leg| {
            leg.with_collar(Collar {
                cap: Some(0.031),
                floor: Some(0.022),
            })
        });
        let digital = floating(&|leg| {
            leg.with_digital(Digital {
                call: Some(DigitalStrike {
                    strike: 0.029,
                    payoff: Some(0.01),
                    long: true,
                }),
                put: None,
                naked: false,
                gap: Digital::DEFAULT_GAP,
            })
        });
        for (name, product, on_cap) in [
            ("swaption", swaption, false),
            ("cap", cap, true),
            ("collared coupon", collared, true),
            ("digital coupon", digital, true),
        ] {
            let (on_sabr, on_grid) = both(product, on_cap);
            assert!(
                rel(on_sabr, on_grid) < 1e-12,
                "{name} ({convention:?}): SABR {on_sabr} vs grid {on_grid}"
            );
        }
    }
}

/// A SABR swaption's rate delta carries the smile's slope in the forward —
/// the curve moves the forward and the forward moves the vol — and agrees
/// with bumping each curve parameter and repricing.
#[test]
fn a_sabr_swaptions_delta_carries_the_smile() {
    let forwards = sabr_forwards();
    let fit = calibrate_sabr(&swaption_cube(&forwards), &forwards, &sabr_spec()).expect("fits");
    let curve = zero_curve(&[
        (d(2027, 1, 1), 0.0280),
        (d(2031, 1, 1), 0.0310),
        (d(2036, 1, 1), 0.0330),
        (d(2041, 1, 1), 0.0340),
    ]);
    let market_on = |c: Curve| {
        let c = Arc::new(c);
        MarketContext::new(valuation())
            .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&c))
            .with_projection("USD-SOFR", c)
            .with_swaption_vols(usd(), fit.surface.clone())
    };
    let option = helixrs::AnyInstrument::EuropeanSwaption(Box::new(swaption(0.036)));
    let book = helixrs::Book::new().with(helixrs::Trade::new("SW", option.clone(), 1.0));
    let (_, risk) = book.risk_on(&market_on(curve.clone())).expect("risks");
    let Curve::Piecewise(pw) = &curve else {
        panic!("a piecewise curve");
    };
    let params = pw.parameters().to_vec();
    let mut by_node = vec![0.0; params.len()];
    for entry in risk.on_axis(helixrs::RiskAxis::Rate) {
        if let helixrs::MarketInputId::CurveNode { node_index, .. } = &entry.id {
            by_node[*node_index] += entry.value;
        }
    }
    for (node, &ad) in by_node.iter().enumerate() {
        if ad == 0.0 {
            continue;
        }
        let h = 1e-6 * params[node].abs().max(1e-3);
        let priced_at = |bump: f64| {
            let mut p = params.clone();
            p[node] += bump;
            let bumped = Curve::Piecewise(pw.with_parameters(&p).expect("same count"));
            option.npv(&market_on(bumped)).expect("priced")
        };
        let fd = (priced_at(h) - priced_at(-h)) / (2.0 * h);
        assert!(rel(ad, fd) < 1e-6, "node {node}: AD {ad} vs bump {fd}");
    }
    // The pillars the swap reads carry it.
    assert!(by_node.iter().any(|v| *v != 0.0));
}

// --- scenarios --------------------------------------------------------------------

/// A vol leg on a SABR surface moves its ATM vols, α re-implied at each read;
/// ρ and ν are held. A relative +10% scales every σ_ATM node by 1.1.
#[test]
fn a_relative_vol_shift_scales_every_atm_vol_and_holds_the_smile() {
    use helixrs::{Scenario, Selector, Shift, ShiftType, VolSurfaceId};
    let base = sofr_market().with_swaption_vols(usd(), bare_surface());
    let shocked = base
        .under(&Scenario::new("up").with_shift_type(
            Selector::VolSurface(VolSurfaceId::Swaption(usd())),
            Shift::Parallel(0.10),
            ShiftType::Relative,
        ))
        .expect("applies");
    let (before, after) = (
        base.swaption_smile(usd()).expect("pinned"),
        shocked.swaption_smile(usd()).expect("pinned"),
    );
    let (
        helixrs::marketdata::rate_vol::RateSmileRef::Sabr(before),
        helixrs::marketdata::rate_vol::RateSmileRef::Sabr(after),
    ) = (before, after)
    else {
        panic!("both SABR");
    };
    let nodes = before.expiries().len() * before.tenors().len();
    let (p0, p1) = (before.parameters(), after.parameters());
    for i in 0..nodes {
        assert!((p1[i] - 1.1 * p0[i]).abs() < 1e-16, "σ_ATM node {i}");
    }
    assert_eq!(p1[nodes..], p0[nodes..], "ρ and ν are held");
    // And the swaption reprices richer.
    let option = helixrs::AnyInstrument::EuropeanSwaption(Box::new(swaption(0.035)));
    assert!(option.npv(&shocked).expect("priced") > option.npv(&base).expect("priced"));
}
