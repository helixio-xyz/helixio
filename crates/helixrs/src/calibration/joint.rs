//! Simultaneous calibration of interdependent curves.

use super::{
    CalibrationError, CalibrationInstrument, QuoteKind, Tolerance, calibrate, calibrate_with,
};
use crate::core::linear::inverse;
use crate::curves::discount::{PiecewiseDiscount, year_fraction};
use crate::curves::family::Curve;
use crate::curves::interp::Interpolation;
use crate::market::context::PricingRiskFactors;
use crate::market::store::MarketContext;
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::FxRates;
use crate::statics::money::Currency;
use jiff::civil::Date;

/// One curve of a joint solve: the roles it is pinned under — a discount key,
/// a projection index, or both, as a self-discounting overnight curve is — and
/// the calibration instruments whose pillars are its nodes.
#[derive(Clone, Debug)]
pub struct JointCurve {
    /// Where the curve is pinned: `CurveId::Discount` or `CurveId::Projection`
    /// roles, the first naming the curve in the result.
    pub roles: Vec<crate::market::risk::CurveId>,
    /// Its calibration instruments, pillars strictly increasing from the reference date.
    pub calibration_instruments: Vec<CalibrationInstrument>,
}

/// Curves solved together, each under its role, and what the solve cost.
#[derive(Clone, Debug)]
pub struct JointCalibration {
    /// Each solved curve under its first role, in the order the curves were
    /// given.
    pub curves: Vec<(crate::market::risk::CurveId, PiecewiseDiscount)>,
    /// Newton iterations taken, or the maximum per pillar for sequential basis fits.
    pub iterations: usize,
    /// The largest calibration instrument residual left, in the calibration instruments' own units.
    pub residual: f64,
}

/// The shape a joint solve needs: at least one curve, each under discount or
/// projection roles, with calibration instruments whose pillars strictly increase and whose
/// values are read today.
fn check_joint(reference: Date, curves: &[JointCurve]) -> Result<(), CalibrationError> {
    use crate::market::risk::CurveId;
    if curves.is_empty() {
        return Err(CalibrationError::Malformed("a joint solve needs a curve"));
    }
    for curve in curves {
        if curve.roles.is_empty()
            || curve
                .roles
                .iter()
                .any(|r| !matches!(r, CurveId::Discount(_) | CurveId::Projection(_)))
        {
            return Err(CalibrationError::Malformed(
                "a joint solve takes discount and projection curves, each under a role",
            ));
        }
        if curve.calibration_instruments.is_empty() {
            return Err(CalibrationError::Malformed(
                "every curve in a joint solve needs a calibration instrument",
            ));
        }
        let mut prev = reference;
        for calibration_instrument in &curve.calibration_instruments {
            if calibration_instrument.pillar <= prev {
                return Err(CalibrationError::Malformed(
                    "pillar dates must strictly increase from the reference date",
                ));
            }
            prev = calibration_instrument.pillar;
            if matches!(
                calibration_instrument.kind,
                QuoteKind::Priced {
                    settlement: Some(_),
                    ..
                }
            ) {
                return Err(CalibrationError::Malformed(
                    "a joint solve reads a calibration instrument's value today; a price for later settlement is not one",
                ));
            }
        }
    }
    Ok(())
}

/// Each curve read off its slice of the stacked log discount factors.
fn joint_curves(
    reference: Date,
    curves: &[JointCurve],
    z: &[f64],
    scheme: Interpolation,
) -> Result<Vec<PiecewiseDiscount>, CalibrationError> {
    let mut at = 0;
    curves
        .iter()
        .map(|c| {
            let pillars: Vec<(Date, f64)> = c
                .calibration_instruments
                .iter()
                .zip(&z[at..at + c.calibration_instruments.len()])
                .map(|(r, y)| (r.pillar, y.exp()))
                .collect();
            at += c.calibration_instruments.len();
            Ok(
                PiecewiseDiscount::from_discount_factors(reference, &pillars)?
                    .with_interpolation(scheme)?,
            )
        })
        .collect()
}

/// `base` pinning each trial curve under every role it was given — on top of
/// whatever `base` already holds, so a ladder may read a held curve the solve
/// does not move.
fn joint_market(
    base: &MarketContext,
    curves: &[JointCurve],
    built: &[PiecewiseDiscount],
) -> crate::market::store::MarketContext {
    use crate::market::risk::CurveId;
    let mut m = base.clone();
    for (c, curve) in curves.iter().zip(built) {
        let curve = std::sync::Arc::new(Curve::Piecewise(curve.clone()));
        for role in &c.roles {
            m = match role {
                CurveId::Discount(spec) => m.with_discount(spec.clone(), curve.clone()),
                CurveId::Projection(key) => m.with_projection(key.clone(), curve.clone()),
                _ => m,
            };
        }
    }
    m
}

/// A single unknown tenor can be solved one pillar at a time. Keep the
/// entire market in forward mode, seeding only the current log factor.
/// A reset past its pillar may break triangularity, so verify all rows on
/// the finished curve before accepting this shortcut.
fn sequential_basis(
    base: &MarketContext,
    curves: &[JointCurve],
    tolerance: Tolerance,
) -> Result<Option<JointCalibration>, CalibrationError> {
    use super::solver::newton_on_pillar;
    use crate::instruments::AnyInstrument;
    use crate::market::context::PricingRiskFactors;
    use crate::market::risk::{CurveId, MarketInputId};
    use crate::qad::FirstOrderForward;

    let [ladder] = curves else { return Ok(None) };
    let [role @ CurveId::Projection(index)] = ladder.roles.as_slice() else {
        return Ok(None);
    };
    for calibration_instrument in &ladder.calibration_instruments {
        let AnyInstrument::TenorBasis(swap) = &*calibration_instrument.instrument else {
            return Ok(None);
        };
        if !matches!(calibration_instrument.kind, QuoteKind::Spread)
            || (swap.spread_index == *index) == (swap.base_index == *index)
        {
            return Ok(None);
        }
    }

    let reference = base.reference_date();
    let mut z = vec![0.; ladder.calibration_instruments.len()];
    let build = |z: &[f64]| joint_curves(reference, curves, z, Interpolation::LogLinear);
    let market = joint_market(base, curves, &build(&z)?);
    let mut lifted = market.lift::<FirstOrderForward<f64>>();
    let mut slots = Vec::with_capacity(z.len());
    let mut slot = 0;
    market.view(&lifted)?.for_each_input_id(|id| {
        if let MarketInputId::CurveNode {
            curve, node_index, ..
        } = id
            && &curve == role
            && node_index == slots.len()
        {
            slots.push(slot);
        }
        slot += 1;
    });
    if slots.len() != z.len() {
        return Ok(None);
    }
    let mut iterations = 0;
    let mut scratch = Vec::new();
    let mut start = 0.;
    for (j, calibration_instrument) in ladder.calibration_instruments.iter().enumerate() {
        let factors = calibration_instrument.instrument.risk_factors()?;
        let slot = slots[j];
        let solved = newton_on_pillar(
            j,
            calibration_instrument.pillar,
            start,
            None,
            tolerance,
            1.,
            &mut scratch,
            |x, _| {
                lifted.parameters_mut()[slot] = FirstOrderForward::variable(x);
                let view = market.view(&lifted)?;
                calibration_instrument.value(&view.resolve(&factors)?)
            },
        )?;
        z[j] = solved.x;
        lifted.parameters_mut()[slot] = FirstOrderForward::constant(solved.x);
        start = solved.x;
        iterations = iterations.max(solved.iterations);
    }

    let built = build(&z)?;
    // Reuse the same pillar grid and market layout, including any
    // rounding from converting the solved log factors to discounts.
    for (&slot, &x) in slots.iter().zip(built[0].parameters()) {
        lifted.parameters_mut()[slot] = FirstOrderForward::constant(x);
    }
    let mut residual = 0_f64;
    for (calibration_instrument, slot) in ladder.calibration_instruments.iter().zip(slots) {
        let x = lifted.parameters()[slot].value();
        lifted.parameters_mut()[slot] = FirstOrderForward::variable(x);
        let view = market.view(&lifted)?;
        let price = calibration_instrument
            .value(&view.resolve(&calibration_instrument.instrument.risk_factors()?)?)?;
        lifted.parameters_mut()[slot] = FirstOrderForward::constant(x);
        // Large notionals can hit the money rounding floor. Require the
        // implied parameter correction to be within the Newton step budget.
        let slope = price.first_derivative().abs();
        let gap = price.value().abs();
        if !gap.is_finite()
            || !slope.is_finite()
            || slope < f64::EPSILON
            || (gap > tolerance.residual && gap / slope > tolerance.step)
        {
            return Ok(None);
        }
        residual = residual.max(gap);
    }
    Ok(Some(JointCalibration {
        curves: ladder.roles.iter().cloned().zip(built).collect(),
        iterations,
        residual,
    }))
}

/// Solves several rate curves at once — each a [`JointCurve`], its calibration instruments'
/// pillars its nodes — by damped Newton on the stacked log discount factors.
///
/// The sequential solve ([`calibrate_on`](super::calibrate_on), then
/// [`calibrate_with_on`](super::calibrate_with_on)) needs an order
/// in which each ladder depends on curves already solved; a discount curve
/// quoted only through OIS/IBOR basis swaps and an IBOR curve quoted through
/// IRS have none, since every calibration instrument reads both. Here every calibration instrument's residual —
/// its value less its [`target`](CalibrationInstrument::target) — and its gradient over every
/// curve's nodes come from one pricing-mode risk pass on a market holding all
/// the trial curves, so the Jacobian's off-diagonal blocks are the pricing
/// mode's own adjoints, never a finite difference. Each curve starts from the
/// sequential solve where that succeeds, and flat at its first calibration instrument's quote
/// where it does not; a step is halved until the residual norm falls.
///
/// The market supplies the reference date, the fixings and the FX rates, and
/// may already hold curves the ladders read but do not solve — a tenor basis
/// ladder's base index, a term ladder's discount pinned yesterday. The trial
/// curves are pinned over `base` at each iteration; `base` itself is
/// untouched. `options` gives the scheme and the tolerance.
///
/// For one log-linear projection quoted by tenor basis spreads, the solver
/// first fits one pillar at a time. If any calibration instrument fails the final repricing
/// check, it retries with the full system.
///
/// # Errors
/// [`CalibrationError::Malformed`] for a curve with no calibration instruments, a role other
/// than a discount or projection curve, or pillars that do not ascend;
/// [`CalibrationError::FitNotConverged`] when the iteration budget runs out;
/// [`CalibrationError::SingularJacobian`] when a Newton system is singular;
/// a pricing failure as itself.
#[allow(clippy::too_many_lines)]
pub fn calibrate_jointly_on(
    base: &MarketContext,
    curves: &[JointCurve],
    options: &super::solver::CalibrationOptions,
) -> Result<JointCalibration, CalibrationError> {
    use crate::market::risk::MarketInputId;
    let (tolerance, scheme) = (options.tolerance, options.scheme);
    let reference = base.reference_date();
    let fixings = base.fixings();
    let fx = base.fx();
    check_joint(reference, curves)?;
    // A failed shortcut leaves the general solver and its diagnostics intact.
    if scheme == Interpolation::LogLinear
        && let Ok(Some(solved)) = sequential_basis(base, curves, tolerance)
    {
        return Ok(solved);
    }
    let offsets: Vec<usize> = curves
        .iter()
        .scan(0, |at, c| {
            let here = *at;
            *at += c.calibration_instruments.len();
            Some(here)
        })
        .collect();
    let n: usize = curves.iter().map(|c| c.calibration_instruments.len()).sum();
    let calibration_instruments: Vec<&CalibrationInstrument> = curves
        .iter()
        .flat_map(|c| c.calibration_instruments.iter())
        .collect();

    // The calibration instruments as books, one per currency: each is valued in
    // its own, so a gradient carries no FX row. Beside each trade, its row.
    let mut books: Vec<(Currency, Vec<usize>, crate::trading::Book)> = Vec::new();
    let mut reads_a_spread = false;
    for (i, calibration_instrument) in calibration_instruments.iter().enumerate() {
        let instrument = &calibration_instrument.instrument;
        // An instrument that cannot state its inputs is refused by the pass.
        reads_a_spread |= instrument
            .risk_factors()
            .is_ok_and(|factors| factors.security_spread.is_some());
        let currency = instrument.currency();
        let trade = crate::trading::Trade::new(
            "CALIBRATION_INSTRUMENT",
            std::sync::Arc::clone(instrument),
            1.0,
        );
        match books.iter_mut().find(|(c, _, _)| *c == currency) {
            Some((_, rows, book)) => {
                rows.push(i);
                *book = std::mem::take(book).with(trade);
            }
            None => books.push((currency, vec![i], crate::trading::Book::new().with(trade))),
        }
    }
    // Pinning a trial discount curve solves the spread of every bond quote
    // held on it again, which only an instrument reading one has a use for.
    let trial_base = if reads_a_spread {
        std::borrow::Cow::Borrowed(base)
    } else {
        std::borrow::Cow::Owned(base.clone().without_requotes())
    };

    // Every calibration instrument's residual and its gradient over the stacked nodes.
    let linearise = |z: &[f64]| -> Result<(Vec<f64>, Vec<Vec<f64>>), CalibrationError> {
        let trial = joint_curves(reference, curves, z, scheme)?;
        let market = joint_market(&trial_base, curves, &trial);
        let mut residuals = vec![0.0; n];
        let mut jacobian = vec![vec![0.0; n]; n];
        for (currency, rows, book) in &books {
            // One recording for the book, swept once per instrument: each
            // gradient is the one a book of that instrument alone reports.
            let readings = book
                .risk_by_trade(&market, *currency, |value, risk| {
                    let mut gradient = vec![0.0; n];
                    for entry in risk.entries() {
                        if let MarketInputId::CurveNode {
                            curve, node_index, ..
                        } = &entry.id
                            && let Some(k) = curves.iter().position(|c| c.roles.contains(curve))
                        {
                            gradient[offsets[k] + node_index] += entry.value;
                        }
                    }
                    Ok((value, gradient))
                })
                .map_err(|e| match e {
                    crate::market::risk::RiskError::Pricing(p) => CalibrationError::from(p),
                    _ => CalibrationError::Malformed("a joint solve needs every curve's adjoint"),
                })?;
            for (&i, (value, gradient)) in rows.iter().zip(readings) {
                residuals[i] = value - calibration_instruments[i].target();
                jacobian[i] = gradient;
            }
        }
        Ok((residuals, jacobian))
    };
    let norm = |r: &[f64]| r.iter().map(|x| x * x).sum::<f64>().sqrt();

    let done = |z: &[f64], iterations: usize, residual: f64| {
        let solved = joint_curves(reference, curves, z, scheme)?;
        Ok(JointCalibration {
            curves: curves
                .iter()
                .map(|c| c.roles[0].clone())
                .zip(solved)
                .collect(),
            iterations,
            residual,
        })
    };
    let mut z = joint_seed(reference, curves, fixings, fx, tolerance, scheme);
    let (mut residuals, mut jacobian) = linearise(&z)?;
    // One more check than steps, as the ladder's solve: the residual the last
    // allowed step leaves is read before the budget is called spent.
    for iteration in 0..=tolerance.max_iterations {
        let worst = residuals.iter().fold(0.0_f64, |m, r| m.max(r.abs()));
        // `f64::max` drops a NaN; a non-finite calibration instrument is never solved.
        if worst <= tolerance.residual && residuals.iter().all(|r| r.is_finite()) {
            return done(&z, iteration, worst);
        }
        if iteration == tolerance.max_iterations {
            break;
        }
        let inverse = inverse(&jacobian).ok_or(CalibrationError::SingularJacobian)?;
        let step: Vec<f64> = inverse
            .iter()
            .map(|row| -row.iter().zip(&residuals).map(|(a, r)| a * r).sum::<f64>())
            .collect();
        let before = norm(&residuals);
        let mut scale = 1.0;
        let mut accepted = None;
        for _ in 0..=tolerance.max_backtracks {
            let trial: Vec<f64> = z.iter().zip(&step).map(|(a, s)| a + scale * s).collect();
            if let Ok((r, j)) = linearise(&trial)
                && norm(&r) < before
            {
                accepted = Some((trial, r, j));
                break;
            }
            scale *= 0.5;
        }
        let Some((next, r, j)) = accepted else {
            // A step already below the step tolerance that no scale of the
            // line search improves is the floor, not a failure: the residual
            // left is the money's last representable digit — a real-notional
            // calibration instrument's floor sits above any residual tolerance worth asking
            // for — and the parameters have nowhere meaningful left to move.
            // A *large* step that will not descend stays the error it is.
            if step.iter().all(|s| s.abs() <= tolerance.step) {
                return done(&z, iteration, worst);
            }
            return Err(CalibrationError::FitNotConverged {
                residual: before,
                iterations: iteration,
            });
        };
        z = next;
        residuals = r;
        jacobian = j;
    }
    Err(CalibrationError::FitNotConverged {
        residual: norm(&residuals),
        iterations: tolerance.max_iterations,
    })
}

/// The stacked log discount factors a joint solve starts from: each curve
/// solved sequentially in the order given — a discount curve self-discounting,
/// a projection curve against the first discount curve — where that succeeds,
/// and flat at its first calibration instrument's quote (as a continuously compounded rate)
/// where it does not.
fn joint_seed(
    reference: Date,
    curves: &[JointCurve],
    fixings: &FixingStore,
    fx: &FxRates,
    tolerance: Tolerance,
    scheme: Interpolation,
) -> Vec<f64> {
    use crate::market::risk::CurveId;
    let mut discount: Option<Curve> = None;
    let mut z = Vec::new();
    for c in curves {
        let sequential = match (&c.roles[0], &discount) {
            (CurveId::Discount(_), _) => calibrate(
                reference,
                &c.calibration_instruments,
                fixings,
                fx,
                tolerance,
                scheme,
            )
            .ok(),
            (CurveId::Projection(_), Some(d)) => calibrate_with(
                reference,
                &c.calibration_instruments,
                d,
                fixings,
                fx,
                tolerance,
                scheme,
            )
            .ok(),
            _ => None,
        };
        if let Some(solved) = sequential {
            if matches!(c.roles[0], CurveId::Discount(_)) && discount.is_none() {
                discount = Some(Curve::Piecewise(solved.curve.clone()));
            }
            z.extend_from_slice(solved.curve.parameters());
        } else {
            let rate = c
                .calibration_instruments
                .first()
                .map(|r| r.quote)
                .filter(|q| q.abs() < 0.5)
                .unwrap_or(0.03);
            for calibration_instrument in &c.calibration_instruments {
                let t = year_fraction(reference, calibration_instrument.pillar).unwrap_or(0.0);
                z.push(-rate * t);
            }
        }
    }
    z
}
