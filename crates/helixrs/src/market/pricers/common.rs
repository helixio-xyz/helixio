//! Error conversion and helpers used across product families.

use crate::cashflows::primitives::CashflowError;
use crate::core::scalar::Scalar;
use crate::core::solve::{SolveFailure, SolveTolerance, brent_monotone};
use crate::instruments::bonds;
use crate::market::context::{PricingError, PricingView};
use crate::models::lattice::TimeGrid;

impl From<CashflowError> for PricingError {
    fn from(e: CashflowError) -> Self {
        match e {
            CashflowError::Curve(c) => PricingError::Curve(c),
            CashflowError::MarketData(m) => PricingError::MarketData(m),
            // A malformed leg, not a missing input: the trade says a rate
            // accrues and carries no rate to accrue.
            CashflowError::MissingContractRate => PricingError::MalformedDeclaration {
                product: "a leg accruing one contract rate",
                detail: "a coupon on it carries no contract rate".to_owned(),
            },
            // The curves the leg was priced against hold none for a coupon's
            // index: the product's declaration does not cover its own leg.
            CashflowError::NoCurveForIndex { index } => {
                PricingError::UndeclaredProjection { index }
            }
            // A path that holds one curve met a stub reading two: the product
            // does not carry interpolated stubs on this entry point.
            CashflowError::InterpolatedStubOnOneCurve { .. } => {
                PricingError::UnsupportedForProduct {
                    entry_point: "a one-curve valuation of an interpolated stub",
                    product: "a leg electing stub interpolation",
                }
            }
            // The product did not declare cap vols for its leg's options, or
            // the entry point carries none.
            CashflowError::PayoffWithoutCapVols { currency } => {
                PricingError::MissingCapVols { currency }
            }
            CashflowError::PayoffWithoutYoyVols { index } => {
                PricingError::MissingYoyInflationVols { index }
            }
            CashflowError::PayoffWithoutCpiVols { index } => {
                PricingError::MissingCpiInflationVols { index }
            }
            CashflowError::MalformedPayoff(e) => PricingError::MalformedDeclaration {
                product: "a coupon with an option on its rate",
                detail: e.to_string(),
            },
            // The leg's declaration does not cover its CPI coupon's index.
            CashflowError::NoIndexForCoupon { .. } => PricingError::UnsupportedForProduct {
                entry_point: "npv without a resolved inflation curve",
                product: "CpiCoupon",
            },
            CashflowError::PayoffNotLognormal => PricingError::UnsupportedForProduct {
                entry_point: "a non-positive forward or strike under a lognormal surface",
                product: "a coupon with an option on its rate",
            },
            CashflowError::CmsWithoutSwaptionVols { currency } => {
                PricingError::MissingSwaptionVols { currency }
            }
            CashflowError::CmsRefused { detail } => PricingError::MalformedDeclaration {
                product: "a CMS coupon",
                detail,
            },
        }
    }
}

/// One basis point, the unit [`Leg::bpv`](crate::cashflows::legs::Leg::bpv)
/// reports in.
pub(super) const ONE_BP: f64 = 1e-4;

/// Rejects a zero annuity before a par measure divides by it.
///
/// The as-of filter yields an exactly-empty sum for a matured trade, so the
/// comparison is against zero exactly — no epsilon is invented.
pub(super) fn require_annuity<R: Scalar>(
    annuity: &R,
    entry_point: &'static str,
    product: &'static str,
) -> Result<(), PricingError> {
    if annuity.value() == 0.0 {
        return Err(PricingError::DegenerateAnnuity {
            entry_point,
            product,
        });
    }
    Ok(())
}

/// The slice `date` sits on, which must be exact.
///
/// # Errors
/// [`PricingError::Curve`] if the grid was not built with the date.
pub(super) fn exact_step(grid: &TimeGrid, date: jiff::civil::Date) -> Result<usize, PricingError> {
    match grid.step_of(date) {
        Some(i) if grid.dates[i] == date => Ok(i),
        _ => Err(PricingError::Curve(
            crate::curves::discount::CurveError::Malformed(
                "a bond date is not an exact lattice slice — the grid must carry the bond's own dates",
            ),
        )),
    }
}

/// The `(step, strike, kind)` exercises of `live` entries after `cut`: each on
/// its date rolled by `pays_on` (Bermudan), or under `american` on every slice
/// from its date to the slice before the next entry's, the last on its date
/// alone. `strike(entry, on)` is the redemption on `on`, in currency.
pub(super) fn exercise_steps(
    mut live: Vec<&bonds::Callability>,
    american: bool,
    grid: &TimeGrid,
    cut: jiff::civil::Date,
    pays_on: impl Fn(jiff::civil::Date) -> jiff::civil::Date,
    strike: impl Fn(&bonds::Callability, jiff::civil::Date) -> f64,
) -> Result<Vec<(usize, f64, bonds::CallKind)>, PricingError> {
    live.sort_by_key(|e| e.date);
    let mut exercises = Vec::new();
    for (i, entry) in live.iter().enumerate() {
        // The redemption is paid on the call date rolled by the bond's
        // payment rule, like every other flow. A call on a date whose
        // coupon rolls past it — a Saturday coupon date, or a holiday —
        // therefore redeems on the day that coupon is paid, and the
        // holder keeps the coupon: the accrual ended before the call.
        // Exercising on the unrolled date would redeem ahead of a coupon
        // already earned and drop it. Where nothing rolls this is the
        // call date itself.
        let redeemed = pays_on(entry.date);
        if !american {
            if entry.date > cut {
                exercises.push((
                    exact_step(grid, redeemed)?,
                    strike(entry, entry.date),
                    entry.kind,
                ));
            }
            continue;
        }
        // American: every slice from this entry's date up to the one
        // before the next entry's, each at that day's own dirty price;
        // the last entry on its date alone. A window open before the
        // valuation starts at the first slice.
        let from = if redeemed <= grid.dates[0] {
            0
        } else {
            exact_step(grid, redeemed)?
        };
        let to = match live.get(i + 1) {
            Some(next) => exact_step(grid, pays_on(next.date))?,
            None => from + 1,
        };
        for (offset, &on) in grid.dates[from..to].iter().enumerate() {
            if on <= cut {
                continue;
            }
            exercises.push((from + offset, strike(entry, on), entry.kind));
        }
    }
    Ok(exercises)
}

/// The survival-weighted value of `flows` with the view's credit, refusing
/// a view without a market recovery — a hand-built view lacking one is a
/// missing input, not a zero-recovery price.
pub(super) fn risky_on_view<R: Scalar>(
    flows: &[(jiff::civil::Date, R)],
    face_at: impl Fn(jiff::civil::Date) -> f64,
    maturity: jiff::civil::Date,
    view: &PricingView<'_, R>,
    product: &'static str,
) -> Result<R, PricingError> {
    let credit = view
        .credit
        .as_ref()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "npv without a resolved credit curve",
            product,
        })?;
    let recovery = credit
        .recovery()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "npv without a market recovery",
            product,
        })?;
    let as_of = view.as_of;
    Ok(bonds::risky_value(
        flows, face_at, maturity, &view.disc, credit, recovery, as_of,
    )?)
}

/// The view's credit on `grid`'s steps, recovering on `face_at` — the same
/// refusals as [`risky_on_view`] for a missing curve or recovery.
pub(super) fn step_credit<R: Scalar>(
    grid: &TimeGrid,
    face_at: impl Fn(jiff::civil::Date) -> f64,
    view: &PricingView<'_, R>,
    product: &'static str,
) -> Result<crate::models::lattice::StepCredit<R>, PricingError> {
    let credit = view
        .credit
        .as_ref()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "npv without a resolved credit curve",
            product,
        })?;
    let recovery = credit
        .recovery()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "npv without a market recovery",
            product,
        })?;
    Ok(crate::models::lattice::StepCredit::on_grid(
        grid, credit, recovery, face_at,
    )?)
}

/// The spread at which `clean_at`, monotone decreasing, reprices
/// `clean_price`.
pub(super) fn oas_solve(
    clean_at: impl Fn(f64) -> f64,
    clean_price: f64,
) -> Result<f64, PricingError> {
    // Price is monotone decreasing in the spread; Brent on the bracket until
    // the reprice matches the quote in its own units, and stop there.
    let (lo, hi) = (-0.10, 0.30);
    match brent_monotone(
        clean_at,
        lo,
        hi,
        clean_price,
        SolveTolerance::default(),
        OAS_ITERATION_CAP,
    ) {
        Ok(solved) => Ok(solved.value),
        Err(SolveFailure::Unbracketed { .. }) => Err(PricingError::UnbracketedSolve { lo, hi }),
        Err(SolveFailure::Unconverged {
            residual,
            iterations,
        }) => Err(PricingError::SolverUnconverged {
            solver: "callable_oas",
            residual,
            iterations,
        }),
    }
}

/// The spread solves' backstop. A 0.4-wide bracket reaches `f64` resolution
/// in about fifty halvings even if every interpolated step were refused; the
/// tolerance exits long before, and hitting this is a reported failure.
pub(super) const OAS_ITERATION_CAP: usize = 200;

/// The view's Hull-White parameters, refusing a view without them — a
/// hand-built view lacking the model is a missing input, not a zero-vol
/// price.
pub(super) fn hull_white_parameters<R: Scalar>(
    view: &PricingView<'_, R>,
    product: &'static str,
) -> Result<crate::market::context::HullWhiteParameters<R>, PricingError> {
    match &view.hull_white {
        Some(p) => Ok(p.clone()),
        None => Err(PricingError::UnsupportedForProduct {
            entry_point: "npv without Hull-White parameters",
            product,
        }),
    }
}
