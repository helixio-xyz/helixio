//! Sequential discount, projection and cross-currency calibration and refits.

use super::pricing::{Form, Stores, view_over};
use super::provenance::ladder_provenance;
use super::sensitivity::{par_quote_jacobian, upstream_quote_block};
use super::solver::{SolvedPillar, newton_on_pillar, sweeps_exhausted};
use super::{
    CalibrationError, CalibrationInstrument, PillarSolve, Provenance, Tolerance, Upstream,
};
use crate::curves::discount::{PiecewiseDiscount, Seedable, YieldCurve};
use crate::curves::family::Curve;
use crate::curves::interp::Interpolation;
use crate::market::context::{PricingRiskFactors, ResolvedCurve};
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::FxRates;
use crate::qad::FirstOrderForward;
use jiff::civil::Date;

/// A calibrated curve, and how it was reached.
#[derive(Clone, Debug)]
pub struct Calibrated {
    /// The solved curve.
    pub curve: PiecewiseDiscount,
    /// One entry per pillar, in solve order.
    pub solves: Vec<PillarSolve>,
    /// One knot per pillar, in pillar order: the identity a step calibration instrument gave
    /// its pillar, `Anonymous` for a plain calibration instrument. All anonymous on an ordinary
    /// ladder; where any is not, [`curve_value`](Self::curve_value) is a
    /// step curve.
    pub knots: Vec<crate::statics::meetings::KnotKind>,
    /// How many full-curve sweeps moved a pillar after the sequential pass.
    ///
    /// Under a **local** scheme this counts corrections: zero when the ladder
    /// was triangular — no calibration instrument read past its own pillar — and non-zero when
    /// one did, through a payment lag or an index window.
    ///
    /// Under a **global** scheme it counts the fit itself. The sequential pass
    /// only seeds there, so a non-zero count carries none of the above
    /// meaning and says nothing about lagged calibration instruments.
    pub sweeps: usize,
    /// The calibration instruments this curve reprices, or why it cannot be reported.
    pub provenance: Provenance,
    /// What the curve was solved from, kept so it can be solved again from
    /// moved quotes.
    pub refit: std::sync::Arc<CurveRefit>,
}

impl Calibrated {
    /// The solved curve as a market pins it: a step curve carrying its knots
    /// where any calibration instrument gave its pillar an identity, the piecewise curve
    /// otherwise. Evaluation is identical either way — a step curve is a
    /// log-linear curve whose pillars know what they are.
    #[must_use]
    pub fn curve_value(&self) -> Curve {
        use crate::statics::meetings::KnotKind;
        if self.knots.iter().all(|k| matches!(k, KnotKind::Anonymous)) {
            return Curve::Piecewise(self.curve.clone());
        }
        let knots: Vec<(Date, KnotKind)> = self
            .curve
            .pillar_dates()
            .iter()
            .copied()
            .zip(self.knots.iter().cloned())
            .collect();
        let factors: Vec<f64> = self
            .curve
            .parameters()
            .iter()
            .copied()
            .map(f64::exp)
            .collect();
        match crate::curves::step::StepForward::from_discount_factors(
            self.curve.view::<f64>().reference_date(),
            &knots,
            &factors,
        ) {
            Ok(step) => Curve::Step(step),
            // The pillars and factors are the solved curve's own, which a
            // step curve accepts by construction.
            Err(_) => Curve::Piecewise(self.curve.clone()),
        }
    }
}

/// The form a rate ladder was solved in, with the curves it held fixed — the
/// owned twin of the solve's own form, so a refit can name it again.
///
/// The held curves are owned copies without their ladders, so a curve solved
/// again from a refit records each as a dependency it cannot flip: a par
/// reading through the re-solved curve refuses by name rather than reporting
/// the upstream quotes it can no longer reach.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RefitForm {
    /// [`calibrate_on`](crate::calibration::calibrate_on): the curve discounts and projects every calibration instrument.
    SelfDiscounting,
    /// [`calibrate_with_on`](crate::calibration::calibrate_with_on): the curve projects over this held discount.
    ProjectionOver(Curve),
    /// `calibrate_projection_under`: the curve projects over these held
    /// discounts.
    ProjectionUnder {
        /// The settlement-currency discount.
        discount: Box<Curve>,
        /// The local currency's discount under the settlement collateral.
        foreign: Box<Curve>,
    },
    /// [`calibrate_cross_currency_on`](crate::calibration::calibrate_cross_currency_on): the curve is the receive leg's collateral
    /// discount under these held curves.
    CollateralUnder {
        /// The pay leg's discount.
        pay_discount: Box<Curve>,
        /// The pay leg's projection.
        pay_projection: Box<Curve>,
        /// The receive leg's projection; `None` for a fixed receive leg.
        recv_projection: Option<Box<Curve>>,
    },
}

/// The inputs a rate curve was calibrated from, less the published data a
/// market carries: enough to solve the same ladder again — at the same quotes,
/// or at quotes a scenario moved. The rate twin of [`SurvivalRefit`](super::SurvivalRefit).
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CurveRefit {
    /// The curve's reference date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub reference: Date,
    /// The calibration instruments, in solve order.
    pub calibration_instruments: Vec<CalibrationInstrument>,
    /// How hard each pillar was solved.
    pub tolerance: Tolerance,
    /// The interpolation scheme solved under.
    pub scheme: Interpolation,
    /// The form solved in, and the curves it held.
    pub form: RefitForm,
}

impl CurveRefit {
    /// The calibration instruments' quotes, in solve order.
    #[must_use]
    pub fn quotes(&self) -> Vec<f64> {
        self.calibration_instruments
            .iter()
            .map(|r| r.quote)
            .collect()
    }

    /// The same ladder at other quotes, one per calibration instrument in solve order — every
    /// calibration instrument [`requoted`](CalibrationInstrument::requoted), the rest of the refit kept.
    ///
    /// # Errors
    /// [`CalibrationError::Malformed`] when `quotes` does not hold one quote
    /// per calibration instrument, or a calibration instrument cannot be requoted.
    pub fn requoted(&self, quotes: &[f64]) -> Result<Self, CalibrationError> {
        Ok(Self {
            calibration_instruments: requoted_calibration_instruments(
                &self.calibration_instruments,
                quotes,
            )?,
            ..self.clone()
        })
    }

    /// The ladder solved again, by the entry point its form names —
    /// [`calibrate_on`](crate::calibration::calibrate_on), [`calibrate_with_on`](crate::calibration::calibrate_with_on) or [`calibrate_cross_currency_on`](crate::calibration::calibrate_cross_currency_on) — so a
    /// solve at the same quotes is the calibration it came from.
    ///
    /// # Errors
    /// As the entry point.
    pub fn solve(
        &self,
        fixings: &FixingStore,
        fx: &FxRates,
    ) -> Result<Calibrated, CalibrationError> {
        let (reference, calibration_instruments, tolerance, scheme) = (
            self.reference,
            &self.calibration_instruments,
            self.tolerance,
            self.scheme,
        );
        match &self.form {
            RefitForm::SelfDiscounting => calibrate(
                reference,
                calibration_instruments,
                fixings,
                fx,
                tolerance,
                scheme,
            ),
            RefitForm::ProjectionOver(discount) => calibrate_with(
                reference,
                calibration_instruments,
                discount,
                fixings,
                fx,
                tolerance,
                scheme,
            ),
            RefitForm::ProjectionUnder { discount, foreign } => calibrate_projection_under(
                reference,
                discount.as_ref(),
                foreign.as_ref(),
                calibration_instruments,
                fixings,
                fx,
                tolerance,
                scheme,
            ),
            RefitForm::CollateralUnder {
                pay_discount,
                pay_projection,
                recv_projection,
            } => calibrate_cross_currency(
                reference,
                calibration_instruments,
                pay_discount.as_ref(),
                pay_projection.as_ref(),
                recv_projection.as_deref().map(Upstream::from),
                fixings,
                fx,
                tolerance,
                scheme,
            ),
        }
    }
}

/// Every calibration instrument at its quote in `quotes`, in order.
pub(super) fn requoted_calibration_instruments(
    calibration_instruments: &[CalibrationInstrument],
    quotes: &[f64],
) -> Result<Vec<CalibrationInstrument>, CalibrationError> {
    if quotes.len() != calibration_instruments.len() {
        return Err(CalibrationError::Malformed(
            "each calibration instrument needs one quote",
        ));
    }
    calibration_instruments
        .iter()
        .zip(quotes)
        .map(|(calibration_instrument, quote)| calibration_instrument.requoted(*quote))
        .collect()
}

/// Calibrates a discount curve so that each calibration instrument’s model value matches its target.
///
/// Pillars solve **in order**, each against the instrument quoted for it. A
/// piecewise log-linear curve extends its last segment's forward beyond its
/// last pillar, so a calibration instrument maturing at pillar `j` depends only on pillars up to
/// `j` — which is what makes the sequential solve valid, and what lets each
/// step carry a curve holding only the pillars solved so far.
///
/// Each underlying instrument both discounts and projects on the curve under
/// solve — the self-discounting form. For a projection curve solved against a
/// discount curve already known, see [`calibrate_with_on`](crate::calibration::calibrate_with_on).
///
/// Each Newton step runs in **forward mode**, seeded at the pillar being solved:
/// one input, one output, value and derivative from a single pass. No tape is
/// opened and no reverse sweep runs.
///
/// # Errors
/// [`CalibrationError`] if the ladder is malformed, a pillar does not converge,
/// a pillar has no effect on its own instrument, or a valuation fails.
pub(crate) fn calibrate(
    reference: Date,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    tolerance: Tolerance,
    scheme: Interpolation,
) -> Result<Calibrated, CalibrationError> {
    solve_ladder(
        reference,
        calibration_instruments,
        fixings,
        fx,
        tolerance,
        Form::SelfDiscounting,
        scheme,
    )
}

/// Calibrates a projection curve against a caller-supplied discount curve.
///
/// The same sequential forward-mode solve as [`calibrate_on`](crate::calibration::calibrate_on), with each calibration instrument's
/// instrument **discounted on `discount`** and **projected off the curve under
/// solve**. The discount curve is lifted passive into the mode, so it
/// contributes no derivative: the Newton step is exactly the residual's
/// sensitivity through the projection path, and a calibration instrument that does not project —
/// one whose value the pillar cannot move — reports
/// [`CalibrationError::Insensitive`] rather than taking a step on nothing.
///
/// This is the second half of a dual-curve set: an OIS ladder solved by
/// [`calibrate_on`](crate::calibration::calibrate_on) for the discount, then each term index's swap ladder solved
/// here against it. The projection curve reprices its own quotes under the
/// discounting the market actually applies, which a self-discounting solve of
/// the same ladder would not.
///
/// # Errors
/// As [`calibrate_on`](crate::calibration::calibrate_on).
pub(crate) fn calibrate_with<'a>(
    reference: Date,
    calibration_instruments: &[CalibrationInstrument],
    discount: impl Into<Upstream<'a>>,
    fixings: &FixingStore,
    fx: &FxRates,
    tolerance: Tolerance,
    scheme: Interpolation,
) -> Result<Calibrated, CalibrationError> {
    solve_ladder(
        reference,
        calibration_instruments,
        fixings,
        fx,
        tolerance,
        Form::ProjectionOver(discount.into()),
        scheme,
    )
}

/// Calibrates an index's projection curve from non-deliverable swaps, against
/// the held settlement-currency `discount` and the held `foreign` curve — the
/// local currency's discount under the settlement collateral, which every
/// conversion reads. [`calibrate_with_on`](crate::calibration::calibrate_with_on)'s solve with the foreign slot filled.
///
/// # Errors
/// As [`calibrate_on`](crate::calibration::calibrate_on).
#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate_projection_under<'a>(
    reference: Date,
    discount: impl Into<Upstream<'a>>,
    foreign: impl Into<Upstream<'a>>,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    tolerance: Tolerance,
    scheme: Interpolation,
) -> Result<Calibrated, CalibrationError> {
    solve_ladder(
        reference,
        calibration_instruments,
        fixings,
        fx,
        tolerance,
        Form::ProjectionUnder {
            discount: discount.into(),
            foreign: foreign.into(),
        },
        scheme,
    )
}

/// Calibrates the discount curve of a cross-currency swap's **receive leg under
/// its collateral** — EUR under a USD CSA, from EUR/USD basis swaps — against a
/// pay-leg discount curve and both legs' projection curves already known.
///
/// The same sequential solve as [`calibrate_on`](crate::calibration::calibrate_on), sweeps included, with every rate
/// role of the view fixed and passive and the curve under solve in the receive
/// leg's discount slot. Which curve is solved is therefore a property of how
/// the calibration instrument was built: a template swap receives its quoted-spread leg, so for a
/// basis quoted on EUR the receive leg is EUR and this solves EUR under the
/// template's CSA. To solve the other side, build the calibration instrument [`reversed`].
///
/// A calibration instrument is a [`CalibrationInstrument::spread`] at the quoted basis: the swap's value is exactly
/// affine in its spread, so the fair basis is what the quote is verified
/// against. The FX spot comes from `fx`, as it does for pricing. A calibration instrument
/// projecting two different indices is what a cross-currency swap is, and is
/// accepted in this form.
///
/// The result is the same [`Calibrated`] a rate ladder returns — the curve, its
/// solves and sweeps, and provenance with the par-quote Jacobian — because
/// nothing about a solved discount curve is cross-currency once it is solved.
///
/// [`reversed`]: crate::instruments::rates::CrossCurrencySwap::reversed
///
/// # Errors
/// As [`calibrate_on`](crate::calibration::calibrate_on); a missing FX pair fails through the swap's own error,
/// naming the pair.
#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate_cross_currency<'a>(
    reference: Date,
    calibration_instruments: &[CalibrationInstrument],
    pay_discount: impl Into<Upstream<'a>>,
    pay_projection: impl Into<Upstream<'a>>,
    recv_projection: Option<Upstream<'a>>,
    fixings: &FixingStore,
    fx: &FxRates,
    tolerance: Tolerance,
    scheme: Interpolation,
) -> Result<Calibrated, CalibrationError> {
    // The indices the two projection curves serve, read off whichever calibration instruments
    // declare them: an FX swap declares none, a basis swap both, a fixed-float
    // swap one. Every calibration instrument must solve one collateral key.
    let (pay_index, recv_index) = collateral_ladder_indices(calibration_instruments)?;
    if recv_index.is_some() && recv_projection.is_none() {
        return Err(CalibrationError::Malformed(
            "the receive leg projects an index and no projection curve was given; `None` is for \
             a fixed receive leg",
        ));
    }
    solve_ladder(
        reference,
        calibration_instruments,
        fixings,
        fx,
        tolerance,
        Form::CollateralUnder {
            pay_discount: pay_discount.into(),
            pay_projection: pay_projection.into(),
            recv_projection,
            pay_index,
            recv_index,
        },
        scheme,
    )
}

/// The pay and receive projection indices a collateral ladder's calibration instruments declare,
/// read off any calibration instrument that names one, and the check that every calibration instrument solves the
/// same collateral key.
///
/// # Errors
/// [`CalibrationError::MixedCollateral`] naming two keys; a calibration instrument that
/// declares no foreign discount at all is refused as malformed.
fn collateral_ladder_indices(
    calibration_instruments: &[CalibrationInstrument],
) -> Result<(Option<&str>, Option<&str>), CalibrationError> {
    let mut pay: Option<&str> = None;
    let mut recv: Option<&str> = None;
    let mut key: Option<&crate::statics::collateral::CollateralSpec> = None;
    for calibration_instrument in calibration_instruments {
        let factors = calibration_instrument.instrument.risk_factors()?;
        let Some(foreign) = factors.foreign_discount else {
            return Err(CalibrationError::Malformed(
                "a collateral ladder's calibration instrument declares the collateral discount it solves",
            ));
        };
        match key {
            None => key = Some(foreign),
            Some(first) if first != foreign => {
                return Err(CalibrationError::MixedCollateral {
                    first: first.to_string(),
                    second: foreign.to_string(),
                });
            }
            Some(_) => {}
        }
        if pay.is_none() {
            pay = factors.projection;
        }
        if recv.is_none() {
            recv = factors.second_projection;
        }
    }
    Ok((pay, recv))
}

/// Every calibration instrument's pillar strictly after the previous one's, and the first after
/// the reference date.
///
/// # Errors
/// [`CalibrationError::OverlappingPillars`] naming both calibration instruments by their column
/// labels; [`CalibrationError::Malformed`] for a first calibration instrument on or before the
/// reference date.
pub fn check_pillars_ascend(
    reference: Date,
    calibration_instruments: &[CalibrationInstrument],
) -> Result<(), CalibrationError> {
    let mut prev: Option<&CalibrationInstrument> = None;
    for calibration_instrument in calibration_instruments {
        match prev {
            None if calibration_instrument.pillar <= reference => {
                return Err(CalibrationError::Malformed(
                    "pillar dates must strictly increase from the reference date",
                ));
            }
            Some(earlier) if calibration_instrument.pillar <= earlier.pillar => {
                return Err(CalibrationError::OverlappingPillars {
                    first: earlier.column_label(),
                    second: calibration_instrument.column_label(),
                    date: calibration_instrument.pillar,
                });
            }
            _ => {}
        }
        prev = Some(calibration_instrument);
    }
    Ok(())
}

/// The one ladder loop behind every `Form`.
///
/// The forms differ only in where the curve under solve sits in the view — as
/// the discount and projection of a self-discounting ladder, or as a projection
/// or collateral discount over passive lifts of the curves `form` carries.
#[allow(clippy::too_many_lines)]
pub(super) fn solve_ladder(
    reference: Date,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    tolerance: Tolerance,
    form: Form<'_>,
    scheme: Interpolation,
) -> Result<Calibrated, CalibrationError> {
    if calibration_instruments.is_empty() {
        return Err(CalibrationError::Malformed(
            "a ladder needs a calibration instrument",
        ));
    }
    // A quote settles on its spot date whether it came off a market or a bare
    // store, so a solve converts as the market that priced its calibration instruments does.
    let dated = fx.clone().dated(reference);
    let fx = &dated;
    check_pillars_ascend(reference, calibration_instruments)?;
    // A step ladder's identity is the piecewise-constant forward between its
    // knots, which only log-linear interpolation gives.
    if calibration_instruments.iter().any(|r| r.knot.is_some())
        && scheme != Interpolation::LogLinear
    {
        return Err(CalibrationError::StepRequiresLogLinear { scheme });
    }

    // A ladder carries one curve under solve, so a calibration instrument that projects two
    // *different* indices cannot be priced in it — the view would hand the
    // same curve to both legs and quietly value a 3s6s basis as if the two
    // tenors coincided. A calibration instrument projecting one index twice is a different
    // thing: an averaged-versus-compounded overnight basis is two legs on one
    // index, and one curve is the right answer for both.
    if form.serves_one_projection() {
        for calibration_instrument in calibration_instruments {
            let factors = calibration_instrument.instrument.risk_factors()?;
            if let (Some(first), Some(second)) = (factors.projection, factors.second_projection)
                && first != second
            {
                return Err(CalibrationError::Malformed(
                    "a calibration_instrument projecting two different indices needs two curves, and a \
                     ladder solves one",
                ));
            }
        }
    }

    // Solved log discount factors, growing one pillar per calibration instrument.
    let mut log_dfs: Vec<f64> = Vec::with_capacity(calibration_instruments.len());
    let mut solves = Vec::with_capacity(calibration_instruments.len());
    // The stores never move during a solve: lifted into the mode once, and
    // borrowed by every iteration's view rather than lifted again per step.
    let fixing_params: Vec<FirstOrderForward<f64>> = fixings
        .parameters()
        .iter()
        .copied()
        .map(FirstOrderForward::from)
        .collect();
    let fx_params: Vec<FirstOrderForward<f64>> = fx
        .parameters()
        .iter()
        .copied()
        .map(FirstOrderForward::from)
        .collect();
    // A fixed discount curve is lifted once, passive: no seed ever touches it.
    let lifted = form.lift::<FirstOrderForward<f64>>();
    let stores = Stores {
        fixings,
        fixing_params: &fixing_params,
        fx,
        fx_params: &fx_params,
        fixed_discount: lifted.fixed_discount.as_ref(),
        fixed_foreign: lifted.fixed_foreign.as_ref(),
        inflation: None,
        credit: None,
        collateral: lifted.collateral.as_ref(),
        base_correlation: None,
    };

    // Which scheme the sequential pass runs under.
    //
    // A **local** scheme solves here: a calibration instrument maturing at pillar `j` cannot
    // read past it, so the prefix curve is a prefix of the answer and the pass
    // converges the ladder.
    //
    // A **global** scheme cannot. Its shape between two pillars moves when the
    // pillars either side move, so the prefix curve is not a prefix of
    // anything and seeding pillar `j` at pillar `j-1`'s level is not a flat
    // extension of the curve being built. The pass therefore runs under
    // `LogLinear` — the cheap triangular solve, whose answer already reprices
    // every calibration instrument under a neighbouring scheme — and the sweeps below do the fit
    // under the scheme the caller asked for. Starting Gauss-Seidel from a
    // solved curve rather than a flat one is what keeps it converging.
    let seed_scheme = if scheme.is_global() {
        Interpolation::LogLinear
    } else {
        scheme
    };

    // The sequential pass: each pillar against its own calibration instrument, on the prefix
    // curve holding the pillars solved so far.
    for (j, calibration_instrument) in calibration_instruments.iter().enumerate() {
        // Seed the new pillar at the previous one's level — a flat extension,
        // which is the closest thing to a prior the curve has.
        let x = log_dfs.last().copied().unwrap_or(0.0);
        let dates: Vec<Date> = calibration_instruments[..=j]
            .iter()
            .map(|r| r.pillar)
            .collect();
        let mut params = log_dfs.clone();
        params.push(x);
        let solved = newton_pillar(
            reference,
            &dates,
            &params,
            j,
            calibration_instrument,
            &stores,
            tolerance,
            seed_scheme,
        )?;
        log_dfs.push(solved.x);
        solves.push(PillarSolve {
            pillar: j,
            iterations: solved.iterations,
            backtracks: solved.backtracks,
            residual: solved.residual,
        });
    }

    // The sweeps: a calibration instrument whose coupon reads past its own pillar — an index
    // window ending a day after the termination, a payment lag — priced on
    // the prefix curve against a flat-forward extrapolation that the next pillar
    // then replaces. Re-solve every such calibration instrument on the finished curve until a
    // sweep moves no pillar beyond the step tolerance, so the curve returned
    // reprices every calibration instrument as a whole, which is what a simultaneous fit would
    // have produced. A triangular ladder settles in the first sweep.
    //
    // Settled is judged on the **parameter**, not on whether Newton took a
    // step: a calibration instrument whose residual floor is above the residual tolerance — a
    // ten-million-notional swap's money has a last digit around `1e-9` —
    // takes a microscopic step on every re-solve forever, and counting those
    // as progress exhausts the sweeps on a curve that stopped moving.
    let dates: Vec<Date> = calibration_instruments.iter().map(|r| r.pillar).collect();
    // One curve for every re-solve: the dates and the scheme do not move, and
    // each solve substitutes the parameters it reads. A curve built per solve
    // would check every discount factor each time; here the one a solve has
    // just moved is checked before the next solve reads the curve, which is
    // where a rebuilt curve would have refused it.
    let swept = curve_from(reference, &dates, &log_dfs, scheme)?;
    let mut moved_last: Option<usize> = None;
    let mut sweeps = 0;
    loop {
        let mut moved = false;
        for (j, calibration_instrument) in calibration_instruments.iter().enumerate() {
            if let Some(k) = moved_last.take() {
                crate::curves::discount::require_discount_factor(dates[k], log_dfs[k].exp())?;
            }
            let solved = newton_pillar_on(
                &swept,
                &log_dfs,
                j,
                calibration_instrument,
                &stores,
                tolerance,
                scheme,
            )?;
            moved_last = Some(j);
            if (solved.x - log_dfs[j]).abs() > tolerance.step {
                moved = true;
            }
            log_dfs[j] = solved.x;
            solves[j].absorb(&solved);
        }
        if !moved {
            break;
        }
        sweeps += 1;
        if sweeps >= tolerance.max_sweeps {
            return Err(sweeps_exhausted(
                scheme,
                sweeps,
                &solves,
                calibration_instruments,
                reference,
            ));
        }
    }

    let curve = curve_from(reference, &dates, &log_dfs, scheme)?;
    let Curve::Piecewise(inner) = curve else {
        unreachable!("built as a piecewise curve")
    };
    // The ladder is recorded only here, on the converged path: a solve that
    // fails returns its error and no curve, so there is no way to hold a curve
    // whose provenance describes a different one.
    // `∂q/∂z` on the solved curve, then inverted: `z(q)` and `q(z)` are inverse
    // maps near the solution, so one is the other's Jacobian inverse.
    // A refusing scheme's Jacobian is not merely unreported — it is not
    // computed. Solved through frozen coefficients it would be wrong, and
    // running the pass anyway would also expose the solve to a spurious
    // `SingularJacobian` from inverting numbers that mean nothing.
    let provenance = if let Some(reason) = scheme.adjoint_refusal() {
        Provenance::Withheld { scheme, reason }
    } else {
        let (dq_dz, engine) = par_quote_jacobian(
            reference,
            &dates,
            &log_dfs,
            calibration_instruments,
            fixings,
            fx,
            form,
            tolerance,
            scheme,
        )?;
        let mut provenance = ladder_provenance(&dq_dz, calibration_instruments, engine)?;
        // Then what the curve was solved against: a block per fixed curve,
        // composed into columns on that curve's own quotes.
        for (slot, upstream) in form.upstreams() {
            // A bare upstream has no quotes to compose onto: recorded by name,
            // its block never built.
            let dq_dz_up = if upstream.ladder.is_some() {
                upstream_quote_block(
                    reference,
                    &dates,
                    &log_dfs,
                    calibration_instruments,
                    fixings,
                    fx,
                    form,
                    slot,
                    scheme,
                )?
            } else {
                Vec::new()
            };
            provenance = provenance.with_upstream(upstream, &dq_dz_up);
        }
        provenance
    };
    Ok(Calibrated {
        curve: inner,
        solves,
        knots: calibration_instruments
            .iter()
            .map(|r| {
                r.knot
                    .clone()
                    .unwrap_or(crate::statics::meetings::KnotKind::Anonymous)
            })
            .collect(),
        sweeps,
        provenance,
        refit: std::sync::Arc::new(CurveRefit {
            reference,
            calibration_instruments: calibration_instruments.to_vec(),
            tolerance,
            scheme,
            form: form.owned(),
        }),
    })
}

/// Newton on pillar `j` of the curve over `dates` with parameters `params`,
/// starting from `params[j]`, every other pillar held.
///
/// Zero steps means the calibration instrument already priced within tolerance at the start;
/// the residual reported is the last one evaluated.
#[allow(clippy::too_many_arguments)]
fn newton_pillar(
    reference: Date,
    dates: &[Date],
    params: &[f64],
    j: usize,
    calibration_instrument: &CalibrationInstrument,
    stores: &Stores<'_, FirstOrderForward<f64>>,
    tolerance: Tolerance,
    scheme: Interpolation,
) -> Result<SolvedPillar, CalibrationError> {
    // The curve is built **once per solve**: its dates and year fractions
    // do not move between steps, and the view substitutes the parameter
    // vector, so the stored values are never read.
    let curve = curve_from(reference, dates, params, scheme)?;
    newton_pillar_on(
        &curve,
        params,
        j,
        calibration_instrument,
        stores,
        tolerance,
        scheme,
    )
}

/// [`newton_pillar`] on a curve already built over the solve's dates. Only
/// the curve's dates, year fractions and scheme are read: the view
/// substitutes `params`, so the values the curve stores may be any that it
/// was once valid at.
fn newton_pillar_on(
    curve: &Curve,
    params: &[f64],
    j: usize,
    calibration_instrument: &CalibrationInstrument,
    stores: &Stores<'_, FirstOrderForward<f64>>,
    tolerance: Tolerance,
    scheme: Interpolation,
) -> Result<SolvedPillar, CalibrationError> {
    // One seeded vector is overwritten in place at the pillar being solved.
    let mut seeded: Vec<FirstOrderForward<f64>> = params
        .iter()
        .copied()
        .map(FirstOrderForward::<f64>::from)
        .collect();
    let target = calibration_instrument.target();
    newton_on_pillar(
        j,
        calibration_instrument.pillar,
        params[j],
        scheme.adjoint_refusal(),
        tolerance,
        calibration_instrument.money_scale(),
        &mut seeded,
        |xv, seeded| {
            seeded[j] = <FirstOrderForward<f64> as Seedable>::seed(xv);
            let under_solve = ResolvedCurve::substituted(curve, seeded)?;
            let view = view_over(under_solve, stores)?;
            Ok(calibration_instrument.value(&view)? - target)
        },
    )
}

/// A piecewise curve over `dates` with the given log discount factors, read
/// under `scheme`.
///
/// Every curve a solve builds comes through here — the prefix curves of the
/// sequential pass and the curve returned alike — so a phase cannot optimise
/// against a scheme the caller did not name.
pub(super) fn curve_from(
    reference: Date,
    dates: &[Date],
    log_dfs: &[f64],
    scheme: Interpolation,
) -> Result<Curve, CalibrationError> {
    let pillars: Vec<(Date, f64)> = dates
        .iter()
        .zip(log_dfs)
        .map(|(d, y)| (*d, y.exp()))
        .collect();
    Ok(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(reference, &pillars)?
            .with_interpolation(scheme)?,
    ))
}

/// Calibrates a discount curve on `market` so that each calibration instrument’s model value matches its target.
///
/// The market supplies the reference date, the fixings and the FX rates;
/// `options` the interpolation scheme and the tolerance. Pillars solve **in
/// order**, each against the instrument quoted for it, and each calibration instrument's
/// instrument both discounts and projects on the curve under solve — the
/// self-discounting form. For a projection curve solved against a discount
/// curve already known, see [`calibrate_with_on`].
///
/// The market's own curves are not read: a ladder that reads curves the
/// market holds is solved by
/// [`calibrate_curve_helpers`](super::calibrate_curve_helpers).
///
/// # Errors
/// [`CalibrationError`] if the ladder is malformed, a pillar does not converge,
/// a pillar has no effect on its own instrument, or a valuation fails.
pub fn calibrate_on(
    market: &crate::market::store::MarketContext,
    calibration_instruments: &[CalibrationInstrument],
    options: &super::solver::CalibrationOptions,
) -> Result<Calibrated, CalibrationError> {
    calibrate(
        market.reference_date(),
        calibration_instruments,
        market.fixings(),
        market.fx(),
        options.tolerance,
        options.scheme,
    )
}

/// Calibrates a projection curve on `market` against a caller-supplied
/// discount curve: each underlying instrument is **discounted on `discount`** and
/// **projected off the curve under solve**.
///
/// This is the second half of a dual-curve set: an OIS ladder solved by
/// [`calibrate_on`] for the discount, then each term index's swap ladder
/// solved here against it. The market supplies the reference date, the
/// fixings and the FX rates; `options` the scheme and the tolerance.
///
/// # Errors
/// As [`calibrate_on`].
pub fn calibrate_with_on<'a>(
    market: &crate::market::store::MarketContext,
    calibration_instruments: &[CalibrationInstrument],
    discount: impl Into<Upstream<'a>>,
    options: &super::solver::CalibrationOptions,
) -> Result<Calibrated, CalibrationError> {
    calibrate_with(
        market.reference_date(),
        calibration_instruments,
        discount,
        market.fixings(),
        market.fx(),
        options.tolerance,
        options.scheme,
    )
}

/// Calibrates a cross-currency basis curve on `market`: the receive leg's
/// discount curve, solved against the pay leg's discount and projection
/// curves and, where it is stated, the receive leg's own projection.
///
/// The market supplies the reference date, the fixings and the FX rates;
/// `options` the scheme and the tolerance.
///
/// # Errors
/// As [`calibrate_on`].
pub fn calibrate_cross_currency_on<'a>(
    market: &crate::market::store::MarketContext,
    calibration_instruments: &[CalibrationInstrument],
    pay_discount: impl Into<Upstream<'a>>,
    pay_projection: impl Into<Upstream<'a>>,
    recv_projection: Option<Upstream<'a>>,
    options: &super::solver::CalibrationOptions,
) -> Result<Calibrated, CalibrationError> {
    calibrate_cross_currency(
        market.reference_date(),
        calibration_instruments,
        pay_discount,
        pay_projection,
        recv_projection,
        market.fixings(),
        market.fx(),
        options.tolerance,
        options.scheme,
    )
}
