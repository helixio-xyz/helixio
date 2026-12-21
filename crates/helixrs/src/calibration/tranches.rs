//! Base correlation calibration from tranche quotes.

use super::pricing::{Stores, view_over};
use super::{CalibrationError, PillarSolve, Tolerance};
use crate::core::solve::{SolveFailure, SolveTolerance, brent_monotone};
use crate::curves::family::Curve;
use crate::curves::survival::Survival;
use crate::instruments::credit::CdoTranche;
use crate::market::context::{Priceable, ResolvedCredit, ResolvedCurve};
use crate::marketdata::base_correlation::BaseCorrelation;
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::FxRates;

/// A base-correlation curve solved from a tranche capital structure: one
/// correlation per detachment and one solve record per tranche.
#[derive(Clone, Debug)]
pub struct CalibratedBaseCorrelation {
    /// The solved curve: one `(detachment, correlation)` point per tranche.
    pub curve: BaseCorrelation,
    /// One entry per tranche, in solve order; `pillar` is the tranche index.
    pub solves: Vec<PillarSolve>,
}

/// The top of the correlation bracket: the store refuses `1.0` itself.
const RHO_MAX: f64 = 1.0 - 1e-9;

/// The widest step a correlation solve stops on, whatever the caller's
/// [`Tolerance::step`] asks. A tranche's residual is in money on its own
/// notional, so the residual criterion rarely binds and the step is what sets
/// the reprice: a correlation settled to `1e-12` leaves a tranche `1e-7` off
/// zero where `1e-14` leaves it `1e-9`. A tighter request is honoured.
const RHO_STEP: f64 = 1e-14;

/// Safety limit including any fallback bisections.
const SOLVE_CAP: usize = 200;

/// The shape a tranche bootstrap solves: non-empty, attaching at zero,
/// contiguous, detachments strictly increasing to at most one, and every
/// tranche's recovery stated by its contract or by `recovery`.
fn capital_structure(
    tranches: &[CdoTranche],
    recovery: Option<f64>,
) -> Result<(), CalibrationError> {
    if tranches.is_empty() {
        return Err(CalibrationError::Malformed(
            "a capital structure needs a tranche",
        ));
    }
    let mut prev = 0.0;
    for tranche in tranches {
        if tranche.attach != prev {
            return Err(CalibrationError::Malformed(
                "a capital structure must be contiguous from zero: each tranche attaches \
                 where the previous one detaches",
            ));
        }
        if tranche.detach <= tranche.attach || tranche.detach > 1.0 {
            return Err(CalibrationError::Malformed(
                "detachments must strictly increase, to at most one",
            ));
        }
        prev = tranche.detach;
    }
    if recovery.is_none() && tranches.iter().any(|t| t.cds.needs_market_recovery()) {
        return Err(CalibrationError::Malformed(
            "a tranche needs the index's market recovery and the calibration was given \
             none",
        ));
    }
    // The bootstrap prices over no market, so a mark it would read is absent.
    if tranches.iter().any(|t| {
        matches!(
            t.recovery_model,
            crate::instruments::credit::TrancheRecovery::Market
        ) || matches!(t.copula, crate::instruments::credit::TrancheCopula::Market)
    }) {
        return Err(CalibrationError::Malformed(
            "a tranche reads its recovery floor or copula degrees of freedom from the \
             market, which a base-correlation calibration does not hold; state them on \
             the tranche",
        ));
    }
    Ok(())
}

/// Calibrates a base-correlation curve to a contiguous capital structure of
/// CDO tranches on one index — the market-standard bootstrap.
///
/// **The quotes are the tranches.** Each carries its running coupon and its
/// upfront, so at the solved correlation its value is zero; the residual is
/// its [`npv`](Priceable::npv), as for a par calibration instrument. The structure must attach
/// at zero and be contiguous — each tranche attaching where the previous
/// detaches, detachments strictly increasing — because a base correlation is
/// defined on the cumulative tranche `[0, D]`, and the mezzanine `[A, D]` is
/// priced as the difference of two of them, the lower already solved.
///
/// Each detachment uses safeguarded Brent interpolation on the sign-changing
/// bracket from zero to just below one. The solver falls back to bisection
/// when an interpolation step would leave the bracket or make too little
/// progress. Buyer and seller quotes use the same bracket.
///
/// `recovery` is the index's market recovery; a tranche whose contract fixes
/// its own uses that, and one that needs the market's and finds `None` is
/// refused by name before any solve. The discount and survival curves are the
/// index's, lifted passive.
///
/// # Errors
/// [`CalibrationError::Malformed`] for an empty or non-contiguous structure or
/// a missing recovery; [`CalibrationError::NoCorrelation`] for a tranche no
/// correlation in `[0, 1)` reprices; [`CalibrationError::NoConvergence`] if a
/// bracketed solve does not settle; a valuation error otherwise.
pub fn calibrate_base_correlation(
    discount: &Curve,
    survival: &Survival,
    recovery: Option<f64>,
    tranches: &[CdoTranche],
    tolerance: Tolerance,
) -> Result<CalibratedBaseCorrelation, CalibrationError> {
    capital_structure(tranches, recovery)?;
    // A tranche's premium leg is fixed-rate and its protection leg reads no
    // fixing or FX rate, so the stores are empty and passive.
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let disc = ResolvedCurve::<f64>::lift(discount);
    let credit = ResolvedCredit::<f64>::lift(survival, recovery);
    let mut points: Vec<(f64, f64)> = Vec::with_capacity(tranches.len());
    let mut solves = Vec::with_capacity(tranches.len());
    for (k, tranche) in tranches.iter().enumerate() {
        let price = |trade: &CdoTranche, trial: &[(f64, f64)]| -> Result<f64, CalibrationError> {
            let curve = BaseCorrelation::new(trial).map_err(|_| {
                CalibrationError::Malformed("a trial correlation does not form a curve")
            })?;
            let stores = Stores {
                fixings: &fixings,
                fixing_params: fixings.parameters(),
                fx: &fx,
                fx_params: fx.parameters(),
                fixed_discount: None,
                fixed_foreign: None,
                inflation: None,
                credit: Some(credit.clone()),
                collateral: None,
                base_correlation: Some(&curve),
            };
            let view = view_over(disc.clone(), &stores)?;
            Ok(trade.npv(&view)?)
        };
        // [A,D] is [0,D] less [0,A] at this contract's coupon and
        // upfront. Only D moves, so price the solved attachment once.
        let mut equity = tranche.clone();
        equity.attach = 0.0;
        let lower = if k == 0 {
            0.0
        } else {
            equity.detach = tranche.attach;
            price(&equity, &points[k - 1..])?
        };
        equity.detach = tranche.detach;
        let residual_at = |rho| price(&equity, &[(tranche.detach, rho)]).map(|v| v - lower);
        // The solver takes a plain function; a valuation error is kept
        // aside and reported ahead of whatever the solve made of its NaN.
        let mut failure: Option<CalibrationError> = None;
        let solved = brent_monotone(
            |rho| match residual_at(rho) {
                Ok(v) => v,
                Err(e) => {
                    failure = Some(e);
                    f64::NAN
                }
            },
            0.0,
            RHO_MAX,
            0.0,
            SolveTolerance {
                residual: tolerance.residual,
                step: tolerance.step.min(RHO_STEP),
            },
            SOLVE_CAP,
        );
        if let Some(e) = failure {
            return Err(e);
        }
        let solved = match solved {
            Ok(s) => s,
            Err(SolveFailure::Unbracketed { .. }) => {
                return Err(CalibrationError::NoCorrelation {
                    tranche: k,
                    detach: tranche.detach,
                });
            }
            Err(SolveFailure::Unconverged { residual, .. }) => {
                return Err(CalibrationError::NoConvergence {
                    pillar: k,
                    date: tranche.cds.maturity(),
                    residual,
                });
            }
        };
        points.push((tranche.detach, solved.value));
        // Report the original contract's residual on the actual skew.
        let residual = price(tranche, &points)?;
        solves.push(PillarSolve {
            pillar: k,
            iterations: solved.iterations,
            backtracks: 0,
            residual,
        });
    }
    let curve = BaseCorrelation::new(&points)
        .map_err(|_| CalibrationError::Malformed("the solved correlations do not form a curve"))?;
    Ok(CalibratedBaseCorrelation { curve, solves })
}
