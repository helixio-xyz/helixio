//! Hull-White calibration to a callable's strip, verified end to end: the
//! implied strip, quotes by label, the Gauss-Newton fit's round trip, the
//! implicit quote sensitivities, chain-rule market vega against a bump, and
//! calibrate-and-pin feeding the lattice.
//!
//! # Oracle
//!
//! The fit is held to round trips and bumps. The figures
//! `the_flat_fit_keeps_its_numbers` holds are Helixio's own values, pinned to
//! detect regressions.

// The synthetic-quote helper replicates the calibration's own schedule
// arithmetic, casts included.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

use crate::common::d;
use jiff::civil::Date;

use helixrs::{
    AnyInstrument, Book, CalibratedSigma, CallKind, CallPrice, Callability, CallableBond,
    DayCountFraction, FixedRateBond, Frequency, HullWhite, SigmaShape, SigmaTerm, StripPoint,
    Trade, calibrate_hull_white, calibrate_hull_white_and_pin, market_vega, payer_swaption,
    strip_from_callable,
};

use helixrs::{
    CalibrationError, CollateralSpec, Curve, MarketContext, PiecewiseDiscount, Priceable,
    PricingRiskFactors, YieldCurve, hull_white_mean_reversion_label, hull_white_sigma_label,
    swaption_normal_vol_label,
};

const A: f64 = 0.03;
const SIGMA_TRUE: f64 = 0.012;
const PHI_0: f64 = 0.398_942_280_401_432_7;

fn valuation() -> Date {
    d(2026, 1, 1)
}

fn flat_curve(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2033, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"))
}

fn host() -> FixedRateBond {
    FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        valuation(),
        d(2031, 1, 1),
        0.06,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
}

/// Two exercisable calls: a two-point co-terminal strip.
fn callable() -> CallableBond {
    CallableBond::new(
        host(),
        vec![
            Callability::call(d(2028, 6, 15), 100.0),
            Callability::call(d(2029, 6, 15), 100.0),
        ],
    )
}

fn bare_market() -> MarketContext {
    let ccy = "USD".parse().expect("a currency");
    MarketContext::new(valuation()).with_discount(
        CollateralSpec::Currency(ccy),
        std::sync::Arc::new(flat_curve(0.045)),
    )
}

/// The annual Act/365F underlying the calibration uses — rebuilt here so the
/// synthetic quotes are produced by the same convention the fit prices with.
fn underlying(expiry: Date, end: Date) -> (Vec<Date>, Vec<f64>, f64) {
    let yf = |a: Date, b: Date| DayCountFraction::Act365Fixed.year_fraction(a, b);
    let expiry_years = yf(valuation(), expiry);
    let tenor_years = yf(expiry, end);
    let n = (tenor_years.round() as usize).max(1);
    let mut dates = Vec::new();
    let mut taus = Vec::new();
    let mut prev = expiry;
    for i in 1..=n {
        let date = if i == n {
            end
        } else {
            valuation()
                + jiff::Span::new().days(
                    ((expiry_years + tenor_years * i as f64 / n as f64) * 365.0).round() as i64,
                )
        };
        taus.push(yf(prev, date));
        dates.push(date);
        prev = date;
    }
    (dates, taus, expiry_years)
}

/// A market whose quotes are the model's own prices at `sigma`, expressed as
/// ATM normal vols — so a calibration must recover `sigma`.
fn synthetic_market(sigma: f64) -> MarketContext {
    let ccy = "USD".parse().expect("a currency");
    let curve = flat_curve(0.045);
    let view = curve.view::<f64>();
    let model = HullWhite::new(A, sigma).expect("well formed");
    let mut market = bare_market();
    for point in strip_from_callable(&callable(), valuation()) {
        let (dates, taus, life) = underlying(point.expiry, point.end);
        let annuity: f64 = dates
            .iter()
            .zip(&taus)
            .map(|(dt, tau)| tau * view.discount(*dt).expect("in range"))
            .sum();
        let fwd = (view.discount(point.expiry).expect("in range")
            - view
                .discount(*dates.last().expect("non-empty"))
                .expect("in range"))
            / annuity;
        let price: f64 =
            payer_swaption(&model.lift(), &view, point.expiry, &dates, &taus, fwd).expect("prices");
        let normal_vol = price / (annuity * life.sqrt() * PHI_0);
        market = market.with_pinned_input(
            swaption_normal_vol_label(ccy, point.expiry, point.end),
            normal_vol,
        );
    }
    market
}

// --- the strip ----------------------------------------------------------------

#[test]
fn the_strip_skips_make_whole_maturity_and_history() {
    let bond = CallableBond::new(
        host(),
        vec![
            Callability::call(d(2028, 6, 15), 100.0),
            Callability {
                date: d(2029, 6, 15),
                price: CallPrice::MakeWhole { spread_bp: 25.0 },
                kind: CallKind::Call,
            },
            Callability::call(d(2031, 1, 1), 100.0), // on maturity
            Callability::call(d(2025, 6, 15), 100.0), // history
            Callability::call(d(2028, 6, 15), 100.0), // duplicate
        ],
    );
    let strip = strip_from_callable(&bond, valuation());
    assert_eq!(strip.len(), 1);
    assert_eq!(strip[0].expiry, d(2028, 6, 15));
    assert_eq!(strip[0].end, d(2031, 1, 1));
}

// --- quotes by label ----------------------------------------------------------

#[test]
fn a_missing_quote_names_its_label() {
    let ccy = "USD".parse().expect("a currency");
    // Only the first point is quoted.
    let market = bare_market().with_pinned_input(
        swaption_normal_vol_label(ccy, d(2028, 6, 15), d(2031, 1, 1)),
        0.0060,
    );
    match calibrate_hull_white(&market, &callable(), A, SigmaShape::Flat) {
        Err(CalibrationError::MissingQuote { label }) => {
            assert_eq!(
                label,
                swaption_normal_vol_label(ccy, d(2029, 6, 15), d(2031, 1, 1))
            );
        }
        other => panic!("expected MissingQuote, got {other:?}"),
    }
    assert!(matches!(
        calibrate_hull_white(
            &bare_market(),
            &CallableBond::new(host(), Vec::new()),
            A,
            SigmaShape::Flat
        ),
        Err(CalibrationError::EmptyStrip)
    ));
}

// --- the fit ------------------------------------------------------------------

#[test]
fn a_synthetic_market_round_trips() {
    let calibrated = calibrate_hull_white(
        &synthetic_market(SIGMA_TRUE),
        &callable(),
        A,
        SigmaShape::Flat,
    )
    .expect("fits");
    assert!(
        (calibrated.flat().expect("flat") - SIGMA_TRUE).abs() < 1e-8,
        "fitted {} vs true {SIGMA_TRUE}",
        calibrated.flat().expect("flat")
    );
    assert_eq!(calibrated.fits.len(), 2);
    for fit in &calibrated.fits {
        assert!(fit.vol_misfit.abs() < 1e-9, "misfit {}", fit.vol_misfit);
        assert!((fit.model - fit.market).abs() < 1e-10);
    }
    // Gauss-Newton: a handful of evaluations.
    assert!(
        calibrated.evaluations <= 12,
        "{} evaluations",
        calibrated.evaluations
    );
}

/// `∂σ/∂ν_i` from the optimality condition matches re-running the fit under
/// a bumped quote.
#[test]
fn implicit_quote_sensitivities_match_bumped_recalibration() {
    let ccy = "USD".parse().expect("a currency");
    let base = synthetic_market(SIGMA_TRUE);
    let calibrated = calibrate_hull_white(&base, &callable(), A, SigmaShape::Flat).expect("fits");
    for (i, point) in strip_from_callable(&callable(), valuation())
        .iter()
        .enumerate()
    {
        let label = swaption_normal_vol_label(ccy, point.expiry, point.end);
        let quote = base.try_pinned_input(&label).expect("pinned");
        let h = 1e-6;
        let up = calibrate_hull_white(
            &base.clone().with_pinned_input(label.clone(), quote + h),
            &callable(),
            A,
            SigmaShape::Flat,
        )
        .expect("fits")
        .flat()
        .expect("flat");
        let dn = calibrate_hull_white(
            &base.clone().with_pinned_input(label.clone(), quote - h),
            &callable(),
            A,
            SigmaShape::Flat,
        )
        .expect("fits")
        .flat()
        .expect("flat");
        let fd = (up - dn) / (2.0 * h);
        let reported = calibrated.d_sigma_d_vol[0][i];
        assert!(
            (reported - fd).abs() <= 1e-4 * fd.abs().max(1e-3),
            "point {i}: reported {reported} vs bumped {fd}"
        );
    }
}

// --- vega and pin -------------------------------------------------------------

fn priced_through_seam(market: &MarketContext) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let bond = callable();
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");
    bond.npv(&resolved).expect("prices")
}

/// Chain-rule market vega from ONE risk pass matches bump → recalibrate → reprice.
#[test]
fn chain_rule_market_vega_matches_bump_and_recalibrate() {
    let ccy = "USD".parse().expect("a currency");
    let base = synthetic_market(SIGMA_TRUE);
    let (pinned, calibrated): (MarketContext, CalibratedSigma) =
        calibrate_hull_white_and_pin(&base, &callable(), A, SigmaShape::Flat).expect("fits");

    let book = Book::new().with(Trade::new(
        "CALL-001",
        AnyInstrument::Callable(Box::new(callable())),
        1.0,
    ));
    let (_, risk) = book.risk_on(&pinned).expect("values and risks");
    let vega = market_vega(&calibrated, &risk);
    assert_eq!(vega.len(), 2);

    for (i, (point, chain)) in vega.iter().enumerate() {
        let label = swaption_normal_vol_label(ccy, point.expiry, point.end);
        let quote = base.try_pinned_input(&label).expect("pinned");
        let h = 1e-5;
        let reprice = |q: f64| -> f64 {
            let (m, _) = calibrate_hull_white_and_pin(
                &base.clone().with_pinned_input(label.clone(), q),
                &callable(),
                A,
                SigmaShape::Flat,
            )
            .expect("fits");
            priced_through_seam(&m)
        };
        let fd = (reprice(quote + h) - reprice(quote - h)) / (2.0 * h);
        assert!(
            (chain - fd).abs() <= 1e-3 * fd.abs().max(1.0),
            "point {i}: chain-rule vega {chain} vs bumped {fd}"
        );
        assert!(
            *chain < 0.0,
            "an issuer call is short the strip's volatility"
        );
    }
}

/// Calibrate-and-pin writes exactly what the lattice reads.
#[test]
fn calibrate_and_pin_feeds_the_lattice() {
    let ccy = "USD".parse().expect("a currency");
    let (pinned, calibrated) = calibrate_hull_white_and_pin(
        &synthetic_market(SIGMA_TRUE),
        &callable(),
        A,
        SigmaShape::Flat,
    )
    .expect("fits");
    assert_eq!(
        pinned.try_pinned_input(&hull_white_sigma_label(ccy)),
        Some(calibrated.flat().expect("flat"))
    );
    assert_eq!(
        pinned.try_pinned_input(&hull_white_mean_reversion_label(ccy)),
        Some(A)
    );

    let by_hand = bare_market()
        .with_pinned_input(hull_white_mean_reversion_label(ccy), A)
        .with_pinned_input(
            hull_white_sigma_label(ccy),
            calibrated.flat().expect("flat"),
        );
    assert_eq!(
        priced_through_seam(&pinned),
        priced_through_seam(&by_hand),
        "the pinned market must price as the hand-pinned one"
    );
}

// --- the explicit-strip entry point -------------------------------------------

/// The callable path is the strip path on the strip the bond implies: same
/// σ, same sensitivities, same fits — so a caller with a chosen strip needs
/// no callable bond to imply it. An empty strip is the same named refusal,
/// and a strip of the caller's own — here the one-point sub-strip — fits on
/// exactly the quotes it names.
#[test]
fn an_explicit_strip_is_the_callable_path_on_its_implied_strip() {
    use helixrs::calibrate_hull_white_to_strip;
    let market = synthetic_market(SIGMA_TRUE);
    let bond = callable();
    let via_bond = calibrate_hull_white(&market, &bond, A, SigmaShape::Flat).expect("fits");
    let ccy = "USD".parse().expect("a currency");
    let collateral = CollateralSpec::Currency(ccy);
    let strip = strip_from_callable(&bond, valuation());
    let via_strip =
        calibrate_hull_white_to_strip(&market, ccy, &collateral, &strip, A, SigmaShape::Flat)
            .expect("fits");
    assert_eq!(via_strip.sigma, via_bond.sigma);
    assert_eq!(via_strip.d_sigma_d_vol, via_bond.d_sigma_d_vol);
    assert_eq!(via_strip.fits.len(), via_bond.fits.len());

    let err = calibrate_hull_white_to_strip(&market, ccy, &collateral, &[], A, SigmaShape::Flat);
    assert!(matches!(err, Err(CalibrationError::EmptyStrip)));

    let one = &strip[..1];
    let sub = calibrate_hull_white_to_strip(&market, ccy, &collateral, one, A, SigmaShape::Flat)
        .expect("fits");
    assert_eq!(sub.fits.len(), 1);
    // One point, one synthetic quote: the fit recovers σ to the solver's digits.
    assert!(
        (sub.flat().expect("flat") - SIGMA_TRUE).abs() < 1e-10,
        "{}",
        sub.flat().expect("flat")
    );
}

/// The flat fit's numbers on an off-model strip, pinned before the fit gained
/// a shape: the σ, every misfit, the quote sensitivities and the evaluation
/// count must not move.
#[test]
fn the_flat_fit_keeps_its_numbers() {
    let ccy = "USD".parse().expect("a currency");
    let market = bare_market()
        .with_pinned_input(
            swaption_normal_vol_label(ccy, d(2028, 6, 15), d(2031, 1, 1)),
            0.0062,
        )
        .with_pinned_input(
            swaption_normal_vol_label(ccy, d(2029, 6, 15), d(2031, 1, 1)),
            0.0071,
        );
    let fit = calibrate_hull_white(&market, &callable(), A, SigmaShape::Flat).expect("fits");
    let mut values = vec![fit.flat().expect("flat")];
    values.extend(fit.fits.iter().map(|f| f.vol_misfit));
    values.extend(fit.d_sigma_d_vol[0].iter().copied());
    assert_eq!(values.len(), FLAT_FIT_BITS.len(), "{fit:?}");
    for (n, (value, bits)) in values.iter().zip(FLAT_FIT_BITS).enumerate() {
        crate::common::assert_pinned(
            *value,
            f64::from_bits(bits),
            &format!("figure {n} of {fit:?}"),
        );
    }
    assert_eq!(fit.evaluations, FLAT_FIT_EVALUATIONS);
}

const FLAT_FIT_BITS: [u64; 5] = [
    0x3f7b_9caf_8336_5046,
    0x3f34_0f3c_6270_da30,
    0xbf44_369e_a5f4_2328,
    0x3fe6_3002_ec73_55dc,
    0x3fd6_04c7_f38a_e21f,
];
const FLAT_FIT_EVALUATIONS: usize = 4;

// --- the piecewise shape --------------------------------------------------------

/// A four-point co-terminal strip to the bond's maturity.
fn four_point_strip() -> Vec<StripPoint> {
    [
        d(2027, 6, 15),
        d(2028, 6, 15),
        d(2029, 6, 15),
        d(2030, 6, 15),
    ]
    .into_iter()
    .map(|expiry| StripPoint {
        expiry,
        end: d(2031, 1, 1),
    })
    .collect()
}

fn years(date: Date) -> f64 {
    DayCountFraction::Act365Fixed.year_fraction(valuation(), date)
}

/// A market quoting `strip` at the model's own prices under `model`.
fn quoted_under(model: &HullWhite, strip: &[StripPoint]) -> MarketContext {
    let ccy = "USD".parse().expect("a currency");
    let curve = flat_curve(0.045);
    let view = curve.view::<f64>();
    let mut market = bare_market();
    for point in strip {
        let (dates, taus, life) = underlying(point.expiry, point.end);
        let annuity: f64 = dates
            .iter()
            .zip(&taus)
            .map(|(dt, tau)| tau * view.discount(*dt).expect("in range"))
            .sum();
        let fwd = (view.discount(point.expiry).expect("in range")
            - view
                .discount(*dates.last().expect("non-empty"))
                .expect("in range"))
            / annuity;
        let price: f64 =
            payer_swaption(&model.lift(), &view, point.expiry, &dates, &taus, fwd).expect("prices");
        market = market.with_pinned_input(
            swaption_normal_vol_label(ccy, point.expiry, point.end),
            price / (annuity * life.sqrt() * PHI_0),
        );
    }
    market
}

fn term_on(strip: &[StripPoint], values: &[f64]) -> HullWhite {
    HullWhite::with_term(
        A,
        SigmaTerm::pieces(
            strip.iter().map(|p| years(p.expiry)).collect(),
            values.to_vec(),
        )
        .expect("well formed"),
    )
    .expect("well formed")
}

fn fit_strip(
    market: &MarketContext,
    strip: &[StripPoint],
) -> Result<CalibratedSigma, CalibrationError> {
    let ccy = "USD".parse().expect("a currency");
    helixrs::calibrate_hull_white_to_strip(
        market,
        ccy,
        CollateralSpec::Currency(ccy),
        strip,
        A,
        SigmaShape::Piecewise,
    )
}

fn pieces(fit: &CalibratedSigma) -> Vec<f64> {
    match &fit.sigma {
        SigmaTerm::Pieces { values, .. } => values.clone(),
        SigmaTerm::Flat(_) => panic!("a piecewise fit returned a flat term"),
    }
}

#[test]
fn a_term_market_round_trips() {
    let strip = four_point_strip();
    let truth = [0.010, 0.013, 0.009, 0.012];
    let fit = fit_strip(&quoted_under(&term_on(&strip, &truth), &strip), &strip).expect("fits");
    for (got, want) in pieces(&fit).iter().zip(truth) {
        assert!((got - want).abs() < 1e-10, "piece {got} vs {want}");
    }
    for f in &fit.fits {
        assert!(f.vol_misfit.abs() < 1e-12, "misfit {}", f.vol_misfit);
    }
    assert_eq!(
        fit.piece_ends,
        strip.iter().map(|p| p.expiry).collect::<Vec<_>>()
    );
}

#[test]
fn a_flat_market_bootstraps_to_equal_pieces() {
    let strip = four_point_strip();
    let model = HullWhite::new(A, SIGMA_TRUE).expect("well formed");
    let fit = fit_strip(&quoted_under(&model, &strip), &strip).expect("fits");
    for got in pieces(&fit) {
        assert!((got - SIGMA_TRUE).abs() < 1e-10, "piece {got}");
    }
}

#[test]
fn collapsing_vols_name_their_point() {
    let strip = four_point_strip();
    let ccy = "USD".parse().expect("a currency");
    let market = quoted_under(&term_on(&strip, &[0.012, 0.012, 0.012, 0.012]), &strip)
        .with_pinned_input(
            swaption_normal_vol_label(ccy, strip[2].expiry, strip[2].end),
            0.0010,
        );
    match fit_strip(&market, &strip) {
        Err(CalibrationError::InfeasibleTerm { expiry, end }) => {
            assert_eq!((expiry, end), (strip[2].expiry, strip[2].end));
        }
        other => panic!("expected an infeasible term, got {other:?}"),
    }
}

#[test]
fn shared_expiries_are_refused() {
    let mut strip = four_point_strip();
    strip.push(StripPoint {
        expiry: strip[1].expiry,
        end: d(2030, 1, 1),
    });
    let market = quoted_under(&HullWhite::new(A, SIGMA_TRUE).expect("model"), &strip);
    assert!(matches!(
        fit_strip(&market, &strip),
        Err(CalibrationError::DuplicateStripExpiry { expiry }) if expiry == strip[1].expiry
    ));
}

/// Distinct expiries with different underlying ends still bootstrap: a point
/// depends on the volatility only through the variance to its own expiry.
#[test]
fn a_non_co_terminal_strip_with_distinct_expiries_bootstraps() {
    let strip: Vec<StripPoint> = [
        (d(2027, 6, 15), d(2030, 6, 15)),
        (d(2028, 6, 15), d(2031, 1, 1)),
        (d(2029, 6, 15), d(2034, 6, 15)),
    ]
    .into_iter()
    .map(|(expiry, end)| StripPoint { expiry, end })
    .collect();
    let truth = [0.011, 0.008, 0.012];
    let fit = fit_strip(&quoted_under(&term_on(&strip, &truth), &strip), &strip).expect("fits");
    for (got, want) in pieces(&fit).iter().zip(truth) {
        assert!((got - want).abs() < 1e-10, "piece {got} vs {want}");
    }
}

#[test]
fn piecewise_sensitivities_are_triangular_and_match_bumps() {
    let strip = four_point_strip();
    let ccy = "USD".parse().expect("a currency");
    let base = quoted_under(&term_on(&strip, &[0.010, 0.013, 0.009, 0.012]), &strip);
    let fit = fit_strip(&base, &strip).expect("fits");
    for (i, point) in strip.iter().enumerate() {
        let label = swaption_normal_vol_label(ccy, point.expiry, point.end);
        let quote = base.try_pinned_input(&label).expect("pinned");
        let h = 1e-6;
        let up = pieces(
            &fit_strip(
                &base.clone().with_pinned_input(label.clone(), quote + h),
                &strip,
            )
            .expect("fits"),
        );
        let dn = pieces(
            &fit_strip(
                &base.clone().with_pinned_input(label.clone(), quote - h),
                &strip,
            )
            .expect("fits"),
        );
        for j in 0..strip.len() {
            let reported = fit.d_sigma_d_vol[j][i];
            if j < i {
                assert_eq!(reported, 0.0, "piece {j} moved by quote {i}");
                continue;
            }
            let fd = (up[j] - dn[j]) / (2.0 * h);
            assert!(
                (reported - fd).abs() <= 1e-5 * fd.abs().max(1e-2),
                "d piece {j} / d quote {i}: {reported} vs bumped {fd}"
            );
        }
    }
}

#[test]
fn piecewise_market_vega_matches_bump_and_recalibrate() {
    let ccy = "USD".parse().expect("a currency");
    let strip = strip_from_callable(&callable(), valuation());
    let base = quoted_under(&term_on(&strip, &[0.010, 0.014]), &strip);
    let (pinned, calibrated) =
        calibrate_hull_white_and_pin(&base, &callable(), A, SigmaShape::Piecewise).expect("fits");
    let book = Book::new().with(Trade::new(
        "CALL-001",
        AnyInstrument::Callable(Box::new(callable())),
        1.0,
    ));
    let (_, risk) = book.risk_on(&pinned).expect("values and risks");
    let vega = market_vega(&calibrated, &risk);
    assert_eq!(vega.len(), 2);
    for (i, (point, chain)) in vega.iter().enumerate() {
        let label = swaption_normal_vol_label(ccy, point.expiry, point.end);
        let quote = base.try_pinned_input(&label).expect("pinned");
        let h = 1e-5;
        let reprice = |q: f64| -> f64 {
            let (m, _) = calibrate_hull_white_and_pin(
                &base.clone().with_pinned_input(label.clone(), q),
                &callable(),
                A,
                SigmaShape::Piecewise,
            )
            .expect("fits");
            priced_through_seam(&m)
        };
        let fd = (reprice(quote + h) - reprice(quote - h)) / (2.0 * h);
        assert!(
            (chain - fd).abs() <= 1e-3 * fd.abs().max(1.0),
            "point {i}: chain-rule vega {chain} vs bumped {fd}"
        );
    }
}

#[test]
fn a_pinned_piecewise_market_prices_as_a_hand_pinned_one() {
    let ccy = "USD".parse().expect("a currency");
    let strip = strip_from_callable(&callable(), valuation());
    let base = quoted_under(&term_on(&strip, &[0.010, 0.014]), &strip);
    let (pinned, calibrated) =
        calibrate_hull_white_and_pin(&base, &callable(), A, SigmaShape::Piecewise).expect("fits");
    assert!(
        pinned
            .try_pinned_input(&hull_white_sigma_label(ccy))
            .is_none()
    );
    let values = pieces(&calibrated);
    let by_hand = bare_market().with_hull_white(
        ccy,
        A,
        strip
            .iter()
            .map(|p| p.expiry)
            .zip(values.iter().copied())
            .collect::<Vec<_>>(),
    );
    for (end, value) in calibrated.piece_ends.iter().zip(&values) {
        assert_eq!(
            pinned.try_pinned_input(&helixrs::hull_white_sigma_piece_label(ccy, *end)),
            Some(*value)
        );
    }
    assert_eq!(priced_through_seam(&pinned), priced_through_seam(&by_hand));
}

#[test]
fn a_shape_is_a_closed_vocabulary() {
    assert_eq!(
        "piecewise".parse::<SigmaShape>().ok(),
        Some(SigmaShape::Piecewise)
    );
    assert_eq!("FLAT".parse::<SigmaShape>().ok(), Some(SigmaShape::Flat));
    let err = "smooth".parse::<SigmaShape>().expect_err("refused");
    assert!(err.to_string().contains("piecewise"), "{err}");
}

// Independent Gaussian integration of the ATM payer cash flows on a 3.5%
// flat curve, annual 365-day periods, sigma 0.011 and speed 0.065.
fn joint_strip() -> (MarketContext, Vec<StripPoint>) {
    let date = |t: i64| valuation() + jiff::Span::new().days(365 * t);
    let usd = "USD".parse().expect("currency");
    let pillars = [1, 10].map(|t| (date(t), (-0.035 * t as f64).exp()));
    let curve = PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("curve");
    let mut m = MarketContext::new(valuation()).with_discount(
        CollateralSpec::Currency(usd),
        std::sync::Arc::new(Curve::Piecewise(curve)),
    );
    let mut strip = Vec::new();
    for (t, y, q) in [
        (1, 3, 0.010_350_171_491_423_877),
        (4, 9, 0.008_624_959_727_113_884),
        (2, 5, 0.009_726_316_548_679_908),
        (3, 7, 0.009_152_771_647_132_112),
    ] {
        let point = StripPoint {
            expiry: date(t),
            end: date(y),
        };
        strip.push(point);
        m = m.with_pinned_input(swaption_normal_vol_label(usd, point.expiry, point.end), q);
    }
    (m, strip)
}

fn joint(m: &MarketContext, strip: &[StripPoint]) -> Result<CalibratedSigma, CalibrationError> {
    let usd = "USD".parse().expect("currency");
    helixrs::calibrate_hull_white_joint(m, usd, CollateralSpec::Currency(usd), strip)
}

#[test]
fn joint_fit_recovers_both_parameters_and_rejects_bad_strips() {
    let (m, strip) = joint_strip();
    for points in [&strip[..2], &strip[..]] {
        let fit = joint(&m, points).expect("joint fit");
        assert!((fit.flat().expect("flat") - 0.011).abs() < 1e-12);
        assert!((fit.mean_reversion - 0.065).abs() < 1e-11);
        for (f, p) in fit.fits.iter().zip(points) {
            assert_eq!(f.point, *p);
            assert!((f.market - f.model).abs() < 1e-12);
        }
    }
    assert!(matches!(joint(&m, &[]), Err(CalibrationError::EmptyStrip)));
    assert!(matches!(
        joint(&m, &strip[..1]),
        Err(CalibrationError::SingularJacobian)
    ));
    assert!(joint(&m, &[strip[0], strip[0]]).is_err());
    let invalid = StripPoint {
        expiry: valuation(),
        end: strip[1].end,
    };
    assert!(joint(&m, &[invalid, strip[1]]).is_err());
}

#[test]
fn noisy_joint_quote_risk_includes_the_residual_curvature() {
    let (mut m, strip) = joint_strip();
    let usd = "USD".parse().expect("currency");
    let label = |p: StripPoint| swaption_normal_vol_label(usd, p.expiry, p.end);
    m = m.with_pinned_input(label(strip[2]), 0.0101);
    let fit = joint(&m, &strip).expect("noisy fit");
    assert!(fit.fits.iter().any(|f| f.vol_misfit.abs() > 1e-5));
    let da = fit.d_mean_reversion_d_vol.as_ref().expect("joint row");
    for (i, p) in strip.iter().enumerate() {
        let q = m.try_pinned_input(&label(*p)).expect("quote");
        let bump =
            |h| joint(&m.clone().with_pinned_input(label(*p), q + h), &strip).expect("refit");
        for h in [1e-7, 5e-8] {
            let (up, dn) = (bump(h), bump(-h));
            let ds = (up.flat().expect("flat") - dn.flat().expect("flat")) / (2. * h);
            let speed = (up.mean_reversion - dn.mean_reversion) / (2. * h);
            assert!(
                (fit.d_sigma_d_vol[0][i] - ds).abs() < 2e-7,
                "sigma {i}: {} vs {ds}",
                fit.d_sigma_d_vol[0][i]
            );
            assert!(
                (da[i] - speed).abs() < 3e-6,
                "speed {i}: {} vs {speed}",
                da[i]
            );
        }
    }
}

#[test]
fn joint_reprices_jamshidian_quotes_on_shared_expiries_and_irregular_dates() {
    let strip = [d(2032, 7, 20), d(2029, 3, 25), d(2030, 10, 4)].map(|end| StripPoint {
        expiry: d(2027, 6, 15),
        end,
    });
    for (a, sigma) in [(0.002, 0.004), (0.09, 0.02), (0.4, 0.035)] {
        let model = HullWhite::new(a, sigma).expect("model");
        let market = quoted_under(&model, &strip);
        let fit = joint(&market, &strip).expect("joint fit");
        assert!((fit.mean_reversion - a).abs() < 1e-10);
        assert!((fit.flat().expect("flat") - sigma).abs() < 1e-12);
        for f in fit.fits {
            assert!((f.market - f.model).abs() < 1e-12);
        }
    }
}

#[test]
fn bermudan_joint_quote_risk_matches_full_refits() {
    use helixrs::{
        AnyInstrument, BermudanPortfolio, BermudanSwaption, Side, SwaptionUnderlying,
        swap_builder_on_index,
    };
    let (market, strip) = joint_strip();
    let market = market.with_projection("USD-SOFR", std::sync::Arc::new(flat_curve(0.035)));
    let strip = &strip[..2];
    let fit = joint(&market, strip).expect("fit");
    let AnyInstrument::Ois(swap) = swap_builder_on_index(d(2027, 1, 4), d(2032, 1, 4), "USD-SOFR")
        .expect("index")
        .with_notional(1e6)
        .with_fixed_rate(0.036)
        .build()
        .expect("swap")
    else {
        panic!("OIS")
    };
    let right = BermudanSwaption::new(
        SwaptionUnderlying::Ois(swap),
        vec![d(2027, 1, 4), d(2028, 1, 4)],
        0.036,
        Side::Payer,
    )
    .expect("trade");
    let (pv, rows) = right.quote_risk(&market, &fit).expect("vegas");
    let value = |m: &MarketContext| {
        let model = joint(m, strip).expect("refit");
        let pinned = m.clone().with_hull_white(
            fit.currency,
            model.mean_reversion,
            model.flat().expect("sigma"),
        );
        BermudanPortfolio::new(&pinned, &[&right], None)
            .expect("tree")
            .npv(0)
            .expect("position")
    };
    assert!((value(&market) - pv).abs() < 1e-6);
    assert_eq!(rows.len(), 2);
    for (point, v) in rows {
        let label = swaption_normal_vol_label(fit.currency, point.expiry, point.end);
        let q = market.try_pinned_input(&label).expect("quote");
        let bump = |h| value(&market.clone().with_pinned_input(label.clone(), q + h));
        let delta = (bump(1e-7) - bump(-1e-7)) / 2e-7;
        assert!((v - delta).abs() < 1e-5 * delta.abs(), "{v} vs {delta}");
    }
    assert!(
        market
            .try_pinned_input(&hull_white_sigma_label(fit.currency))
            .is_none()
    );
}
