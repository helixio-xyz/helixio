//! The residual Jacobian `∂r/∂z` is **not** triangular, and this file is why.
//!
//! A sequential bootstrap makes `∂r/∂z` lower triangular *when no calibration instrument reads
//! past its own pillar* — the condition the solve reports as `sweeps == 0`. A
//! triangular matrix inverts by forward substitution over its lower triangle
//! alone, which is cheaper and needs only half the entries computed. Whether
//! that shortcut is available is a fact about real ladders, so it is measured.
//!
//! Measured on the two fixtures the calibration spec already pins:
//!
//! | ladder | sweeps | max above diagonal | vs diagonal |
//! |---|---|---|---|
//! | ESTR, self-discounting | 0 | exactly `0` | — |
//! | EURIBOR-3M, dual-curve | 3 | `4.782e3` at (r2, c3) | `4.9e-4` |
//!
//! So the shortcut is **not** available. The EURIBOR-3M ladder's 5Y swap has a
//! last index window ending 2031-01-07, one day past its 2031-01-06 pillar, so
//! that calibration instrument reads the 10Y pillar and couples upward. The coupling is one cell
//! and small, which is the dangerous size: a triangular solve would be *almost*
//! right, and a par ladder built on it would be wrong by a few basis points of
//! its own value with nothing to show for it.
//!
//! It is also not finite-difference noise. At `h = 1e-7` on an NPV of order
//! `1e7`, the central difference's floor is about `1e-2`; the entry is five
//! orders of magnitude above that.
//!
//! The test asserts both halves — a clean triangle where no calibration instrument reads past its
//! pillar, and a specific non-zero above the diagonal where one does — so that
//! a future change to the schedule conventions cannot quietly restore the
//! assumption this file exists to refute.

use crate::common::valuation;
use jiff::civil::Date;

use helixrs::{
    AnyTemplate, CalibrationInstrument, Curve, FixingStore, FxRates, Period, PeriodUnit,
    PiecewiseDiscount, Priceable, PricingView, calibrate_on, calibrate_with_on,
    spot_effective_date, swap_builder_on_index,
};

use helixrs::statics::templates::registry;

const NOTIONAL: f64 = 10_000_000.0;
const ESTR: [f64; 4] = [0.0230, 0.0245, 0.0262, 0.0280];
const EURIBOR_3M: [f64; 4] = [0.0255, 0.0272, 0.0291, 0.0311];
const TENORS: [i32; 4] = [1, 2, 5, 10];

fn ladder(index: &str, template: &str, quotes: &[f64; 4]) -> Vec<CalibrationInstrument> {
    let (spot_lag, calendar, bdc) = match registry::lookup(template).expect("a registered template")
    {
        AnyTemplate::Ois(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        AnyTemplate::Vanilla(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        _ => panic!("a swap template"),
    };
    let spot = spot_effective_date(&calendar, valuation(), spot_lag, bdc);
    TENORS
        .iter()
        .zip(quotes.iter())
        .map(|(years, quote)| {
            let termination =
                calendar.advance(spot, Period::new(*years, PeriodUnit::Year), bdc, false);
            let swap = swap_builder_on_index(spot, termination, index)
                .expect("a registered index")
                .with_notional(NOTIONAL)
                .with_fixed_rate(*quote)
                .build()
                .expect("well specified");
            let pillar = swap.final_payment_date().expect("a dated swap");
            CalibrationInstrument::par(pillar, swap, *quote)
        })
        .collect()
}

/// `∂r_i/∂z_j` by central difference on the solved parameters, where `z_j` is
/// pillar `j`'s log discount factor and `r_i` is calibration instrument `i`'s NPV.
fn residual_jacobian(
    reference: Date,
    dates: &[Date],
    params: &[f64],
    calibration_instruments: &[CalibrationInstrument],
    discount: Option<&Curve>,
) -> Vec<Vec<f64>> {
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let n = params.len();
    let h = 1e-7;
    let price = |p: &[f64]| -> Vec<f64> {
        let pillars: Vec<(Date, f64)> = dates.iter().zip(p).map(|(d, y)| (*d, y.exp())).collect();
        let curve = Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(reference, &pillars).expect("well formed"),
        );
        calibration_instruments
            .iter()
            .map(|calibration_instrument| {
                let view = match discount {
                    Some(disc) => PricingView::<f64>::discounted_by(usd_key(), disc, &fixings, &fx)
                        .projecting(&curve),
                    None => PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx),
                };
                Priceable::npv(&*calibration_instrument.instrument, &view).expect("prices")
            })
            .collect()
    };
    let mut jac = vec![vec![0.0; n]; n];
    for j in 0..n {
        let mut up = params.to_vec();
        let mut down = params.to_vec();
        up[j] += h;
        down[j] -= h;
        let (pu, pd) = (price(&up), price(&down));
        for i in 0..n {
            jac[i][j] = (pu[i] - pd[i]) / (2.0 * h);
        }
    }
    jac
}

/// A ladder no calibration instrument reads past is exactly triangular; the ladder that does read
/// past couples above the diagonal, by an amount far above the difference's
/// noise floor.
#[test]
fn a_calibration_instrument_reading_past_its_pillar_couples_above_the_diagonal() {
    let fixings = FixingStore::new();
    let fx = FxRates::new();

    // (a) The self-discounting ESTR ladder: no calibration instrument should read past its pillar.
    let estr = ladder("EUR-ESTR", "EUR-ESTR-OIS", &ESTR);
    let disc_out = calibrate_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &estr,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    let disc = Curve::Piecewise(disc_out.curve.clone());

    // (b) The EURIBOR-3M ladder against it — the fixture whose 5Y window ends a
    //     day past its pillar, and whose solve is known to need a sweep.
    let e3m = ladder("EUR-EURIBOR-3M", "EUR-EURIBOR-3M-IRS", &EURIBOR_3M);
    let proj_out = calibrate_with_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &e3m,
        &disc,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");

    for (name, out, calibration_instruments, discount) in [
        ("ESTR self-discounting", &disc_out, &estr, None),
        ("EURIBOR-3M dual-curve", &proj_out, &e3m, Some(&disc)),
    ] {
        let dates: Vec<Date> = calibration_instruments.iter().map(|r| r.pillar).collect();
        let params = out.curve.parameters().to_vec();
        let jac = residual_jacobian(
            valuation(),
            &dates,
            &params,
            calibration_instruments,
            discount,
        );
        let n = params.len();

        let diag_norm = (0..n).map(|i| jac[i][i].abs()).fold(0.0, f64::max);
        let mut worst_above: f64 = 0.0;
        let mut worst_cell = (0usize, 0usize);
        for (i, row) in jac.iter().enumerate() {
            for (j, entry) in row.iter().enumerate().skip(i + 1) {
                if entry.abs() > worst_above {
                    worst_above = entry.abs();
                    worst_cell = (i, j);
                }
            }
        }
        // The difference's own noise floor: `eps * |npv| / h` on an NPV of
        // order the diagonal, which is what makes the comparison below a
        // statement about the ladder rather than about f64.
        let noise = f64::EPSILON * diag_norm / 1e-7;
        if out.sweeps == 0 {
            assert_eq!(
                worst_above, 0.0,
                "{name}: no calibration instrument reads past its pillar, so nothing may sit above the diagonal"
            );
        } else {
            assert!(
                worst_above > 1e3 * noise,
                "{name}: swept {} times, so a calibration_instrument reads past its pillar and must couple \
                 upward — found {worst_above:e} against a noise floor of {noise:e}",
                out.sweeps
            );
            assert_eq!(
                worst_cell,
                (2, 3),
                "{name}: the coupling is the 5Y calibration instrument reading the 10Y pillar"
            );
        }
    }
}

/// The collateral key a directly-built pricing view declares. These fixtures
/// hold their curve rather than resolving it, so the key names the pin they
/// would have used. `'static` because the view borrows it.
fn usd_key() -> &'static helixrs::CollateralSpec {
    static KEY: std::sync::OnceLock<helixrs::CollateralSpec> = std::sync::OnceLock::new();
    KEY.get_or_init(|| "USD".parse().expect("total"))
}
