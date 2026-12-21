//! Quote Jacobians, engine routing and calibration checks.

use super::bootstrap::curve_from;
use super::pricing::{Form, Stores, UpstreamSlot, view_over};
use super::{CalibrationError, CalibrationInstrument, JacobianEngine, QuoteKind, Tolerance};
use crate::core::scalar::Scalar;
use crate::curves::family::Curve;
use crate::curves::inflation::Inflation;
use crate::curves::interp::Interpolation;
use crate::curves::survival::Survival;
use crate::market::context::{
    Priceable, PricingView, ResolvedCredit, ResolvedCurve, ResolvedInflation,
};
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::FxRates;
use crate::qad::{Adjoint, MultiDirectionForward, Tape};
use jiff::civil::Date;

/// `∂q/∂z`: calibration instrument `i`'s **par quote** against pillar `j`, on the solved curve.
///
/// Built from `par_rate`, which is generic over the scalar and a pure function
/// of the curve — so one forward pass seeded at pillar `j` prices every calibration instrument and
/// yields one whole **column**. `n` passes give the matrix.
///
/// This is the quantity the calibration Jacobian inverts. The alternative
/// decomposition — `∂r/∂z` scaled by `∂r_i/∂q_i` — needs a derivative with
/// respect to a scalar *inside* an instrument, and instruments hold their terms
/// as `f64`: the genericity in this library is in the view, not the trade. The
/// two agree, since `∂q_i/∂z_j = −(∂r_i/∂z_j)/(∂r_i/∂q_i)`, but only this one is
/// reachable without a rebuild-with-a-new-quote seam on every instrument arm.
///
/// Every entry is computed. `∂q/∂z` is lower triangular exactly when no calibration instrument
/// reads past its own pillar, and `tests/residual_jacobian_structure.rs`
/// measures a real dual-curve ladder that does — one cell, small, and five
/// orders of magnitude above the difference's noise floor. A triangular solve
/// would be almost right, which is the worst kind.
///
/// Eight forward lanes price every calibration instrument in ⌈n/8⌉ passes. This width
/// balances small ladders against the cost of repeated valuations.
const LANES: usize = 8;

/// One forward pass is faster at four and eight pillars. At sixteen, a
/// reverse sweep is faster.
/// An open recording always requires forward mode because tapes cannot nest.
///
/// The two engines agree to a few ulp, not exactly: `MultiDirectionForward` and the reverse
/// sweep accumulate a quotient's derivative in different orders. The curve a
/// calibration returns is bit-identical in every mode; only the last bits of
/// its provenance Jacobian depend on which side of this threshold the ladder
/// fell.
const REVERSE_FROM: usize = 8;

/// The engine a quote block runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Lanes,
    Reverse,
}

/// Which engine builds the Jacobian of an `n`-pillar ladder on this thread.
///
/// Size first, so a small ladder never asks about the tape; then the thread:
/// a recording already open means a caller is differentiating *through* this
/// calibration, and a second recording would panic on nesting where the
/// eight-direction engine, which records nothing, runs inside it unnoticed.
fn route(n: usize) -> Route {
    if n <= REVERSE_FROM {
        return Route::Lanes;
    }
    if Tape::<f64>::get_active().is_some() {
        return Route::Lanes;
    }
    Route::Reverse
}

/// Runs `f` on this thread's calibration tape and adjoint buffer: created on
/// the first call, kept at the largest capacity either ever reached, the tape
/// cleared on every recording. Its own rather than the trading layer's — that
/// one is the tape a risk pass is recording on, and a calibration inside a
/// risk pass has already been routed away from here.
///
/// The buffer is kept for the same reason the tape is: a forty-pillar
/// ladder's is 2.5 MB, and a fresh allocation of that size per calibration
/// is page faults the sweep then pays for.
fn with_calibration_tape<T>(f: impl FnOnce(&mut Tape<f64>, &mut Vec<f64>) -> T) -> T {
    thread_local! {
        static TAPE: std::cell::RefCell<(Tape<f64>, Vec<f64>)> =
            std::cell::RefCell::new((Tape::<f64>::empty(), Vec::new()));
    }
    TAPE.with(|cell| {
        let mut kept = cell.borrow_mut();
        let (tape, derivs) = &mut *kept;
        f(tape, derivs)
    })
}

/// `(read_back, dq, engine)`: every calibration instrument's quote at the parameters,
/// `dq[i][j] = ∂qᵢ/∂paramⱼ`, and which engine built it.
type QuoteBlock = (Vec<f64>, Vec<Vec<f64>>, JacobianEngine);

/// The pass a quote block hands its engine: every calibration instrument's quote on whatever
/// view the seeded parameters build, in the engine's mode.
type QuotesFor<'a, R> = &'a mut dyn FnMut(&[R]) -> Result<Vec<R>, CalibrationError>;

/// Every calibration instrument's quote read back on the curve `params` describes, and its
/// derivative with respect to every log discount factor: a [`QuoteBlock`]
/// with `dq[i][j] = ∂qᵢ/∂zⱼ`, from eight-direction forward-mode passes or reverse
/// sweeps, whichever engine the ladder's size and this thread route to.
///
/// One body for the provenance Jacobian and the smoothed fit, so the two
/// cannot describe different calibrations.
#[allow(clippy::too_many_arguments)]
pub(super) fn quote_block(
    reference: Date,
    dates: &[Date],
    params: &[f64],
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    form: Form<'_>,
    scheme: Interpolation,
) -> Result<QuoteBlock, CalibrationError> {
    let curve = curve_from(reference, dates, params, scheme)?;
    // The quote each calibration instrument reads back at the solution, captured on the first
    // pass and checked once the whole matrix is built — the diagonal has to
    // speak first.
    match route(params.len()) {
        Route::Lanes => discount_quotes_in::<MultiDirectionForward<f64, LANES>>(
            &curve,
            calibration_instruments,
            fixings,
            fx,
            form,
            |quotes_for| {
                let (read_back, dq) =
                    quotes_over_lanes(params, calibration_instruments, quotes_for)?;
                Ok((read_back, dq, JacobianEngine::Lanes))
            },
        ),
        Route::Reverse => discount_quotes_in::<Adjoint<f64>>(
            &curve,
            calibration_instruments,
            fixings,
            fx,
            form,
            |quotes_for| quotes_in_reverse(params, calibration_instruments, quotes_for),
        ),
    }
}

/// The discount form's pass in mode `R`: the stores lifted once, then `run`
/// handed the closure that values every calibration instrument on the curve `seeded` describes.
///
/// The Jacobian runs in its own mode, so it lifts its own stores: the solve's
/// are `FirstOrderForward` and cannot be reused at another width. Lifting once per quote
/// block rather than once per valuation is the point — a store that does not
/// move should not be re-lifted for every calibration instrument.
fn discount_quotes_in<R: Scalar>(
    curve: &Curve,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    form: Form<'_>,
    run: impl FnOnce(
        &mut dyn FnMut(&[R]) -> Result<Vec<R>, CalibrationError>,
    ) -> Result<QuoteBlock, CalibrationError>,
) -> Result<QuoteBlock, CalibrationError> {
    let fixing_params: Vec<R> = fixings.parameters().iter().copied().map(R::from).collect();
    let fx_params: Vec<R> = fx.parameters().iter().copied().map(R::from).collect();
    let lifted = form.lift::<R>();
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
    run(&mut |seeded| {
        let under_solve = ResolvedCurve::substituted(curve, seeded)?;
        let view = view_over(under_solve, &stores)?;
        calibration_instrument_quotes(&view, calibration_instruments)
    })
}

/// `∂q/∂z_up` for the upstream curve in `slot`: every calibration instrument's quote on the
/// solved curve, lifted passive at its solution, with the upstream's
/// parameters seeded in its place — the block a dependent ladder composes
/// into columns on the upstream's quotes. The same two engines, routed on the
/// upstream's parameter count; an upstream with no parameters has no block.
#[allow(clippy::too_many_arguments)]
pub(super) fn upstream_quote_block(
    reference: Date,
    dates: &[Date],
    log_dfs: &[f64],
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    form: Form<'_>,
    slot: UpstreamSlot,
    scheme: Interpolation,
) -> Result<Vec<Vec<f64>>, CalibrationError> {
    let curve = curve_from(reference, dates, log_dfs, scheme)?;
    let upstream = form
        .upstreams()
        .into_iter()
        .find(|(s, _)| *s == slot)
        .map(|(_, u)| u)
        .ok_or(CalibrationError::Malformed(
            "the form holds no curve in that slot",
        ))?;
    let params: Vec<f64> = upstream.curve.parameters().to_vec();
    if params.is_empty() {
        return Ok(vec![Vec::new(); calibration_instruments.len()]);
    }
    let (_, dq, _) = match route(params.len()) {
        Route::Lanes => upstream_quotes_in::<MultiDirectionForward<f64, LANES>>(
            &curve,
            calibration_instruments,
            fixings,
            fx,
            form,
            slot,
            |quotes_for| {
                let (read_back, dq) =
                    quotes_over_lanes(&params, calibration_instruments, quotes_for)?;
                Ok((read_back, dq, JacobianEngine::Lanes))
            },
        )?,
        Route::Reverse => upstream_quotes_in::<Adjoint<f64>>(
            &curve,
            calibration_instruments,
            fixings,
            fx,
            form,
            slot,
            |quotes_for| quotes_in_reverse(&params, calibration_instruments, quotes_for),
        )?,
    };
    Ok(dq)
}

/// The upstream pass in mode `R` — [`discount_quotes_in`] with the seed moved
/// from the curve under solve to the fixed curve in `slot`.
fn upstream_quotes_in<R: Scalar>(
    curve: &Curve,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    form: Form<'_>,
    slot: UpstreamSlot,
    run: impl FnOnce(
        &mut dyn FnMut(&[R]) -> Result<Vec<R>, CalibrationError>,
    ) -> Result<QuoteBlock, CalibrationError>,
) -> Result<QuoteBlock, CalibrationError> {
    let fixing_params: Vec<R> = fixings.parameters().iter().copied().map(R::from).collect();
    let fx_params: Vec<R> = fx.parameters().iter().copied().map(R::from).collect();
    let under_solve = ResolvedCurve::<R>::lift(curve);
    run(&mut |seeded| {
        let lifted = form.lift_seeding::<R>(Some(slot), seeded)?;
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
        let view = view_over(under_solve.clone(), &stores)?;
        calibration_instrument_quotes(&view, calibration_instruments)
    })
}

/// The reverse engine: every calibration instrument's quote recorded **once** on the thread's
/// calibration tape, the parameters registered as inputs and the quotes as
/// outputs, and `dq` read back by one scalar sweep per quote over that one
/// recording. Returns `(read_back, dq, Reverse { sweeps })`.
///
/// **Scalar, not vector.** A calibration instrument's statements carry an adjoint in its own
/// quote's direction and in no other, so a vector sweep carrying every
/// direction through every statement does a calibration instrument count's worth of work per
/// statement to move one non-zero direction, over a buffer of `variables × calibration_instruments`
/// doubles (2.5 MB on a forty-pillar ladder). A scalar sweep from each quote
/// does that direction's work alone over one buffer of `variables` doubles, and
/// skips the other calibration instruments' statements at a load and a compare each. Each
/// direction's accumulation runs in the same order either way, so the matrix is
/// the vector sweep's, bit for bit.
///
/// Called only by [`route`]'s reverse arm, which has already established that
/// no recording is open on this thread.
fn quotes_in_reverse(
    params: &[f64],
    calibration_instruments: &[CalibrationInstrument],
    quotes_for: QuotesFor<'_, Adjoint<f64>>,
) -> Result<QuoteBlock, CalibrationError> {
    let n = params.len();
    with_calibration_tape(|tape, derivs| {
        let _rec = tape.record();
        let mut seeded: Vec<Adjoint<f64>> = params.iter().copied().map(Adjoint::from).collect();
        Adjoint::ensure_recorded_all(&mut seeded, tape);
        let mut quotes = quotes_for(&seeded)?;
        debug_assert_eq!(
            quotes.len(),
            calibration_instruments.len(),
            "one quote per calibration instrument"
        );
        Adjoint::ensure_recorded_all(&mut quotes, tape);
        let read_back: Vec<f64> = quotes.iter().map(Adjoint::value).collect();
        let m = quotes.len();

        // Cleared and resized rather than rebuilt: the capacity is the kept
        // buffer's. Each sweep reads and writes nothing above its own quote,
        // and what it did write is zeroed after it, so every sweep starts on
        // zeros.
        let variables = usize::try_from(tape.variable_count()).expect("a variable count");
        derivs.clear();
        derivs.resize(variables, 0.0);
        let mut dq = vec![vec![0.0; n]; m];
        // Calibration instruments are recorded one after another, each ending at its quote, so
        // the earlier quotes' slots split the recording below a quote into
        // segments the sweep can jump where no adjoint reached them. Only
        // while the slots ascend: a quote registered after the fact (one no
        // parameter moved) sits above every calibration instrument and ends the split.
        let tops: Vec<usize> = quotes.iter().map(slot).collect();
        let ascending = 1 + tops.windows(2).take_while(|w| w[0] < w[1]).count();
        for (i, (quote, out)) in quotes.iter().zip(dq.iter_mut()).enumerate() {
            let top = slot(quote);
            derivs[top] = 1.0;
            // What the sweep left untouched, still zero; empty when it may
            // have written anywhere below `top`.
            let untouched = if i < ascending {
                tape.sweep_from_segments(top, derivs, &tops[..i])
            } else {
                tape.sweep_from(top, derivs);
                0..0
            };
            for (j, param) in seeded.iter().enumerate() {
                // A parameter is registered before any quote is recorded,
                // so its slot is below every quote's.
                out[j] = derivs[slot(param)];
            }
            if untouched.is_empty() {
                derivs[..=top].fill(0.0);
            } else {
                derivs[..untouched.start].fill(0.0);
                derivs[untouched.end..=top].fill(0.0);
            }
        }
        Ok((read_back, dq, JacobianEngine::Reverse { sweeps: m }))
    })
}

/// A registered handle's tape slot, as an index.
fn slot(x: &Adjoint<f64>) -> usize {
    usize::try_from(x.slot()).expect("a slot")
}

/// The block loop every quote block shares: eight forward lanes at a time,
/// each seeding one parameter, `quotes_for` reading every calibration instrument's quote in
/// whatever view the seeded parameters build. Returns `(read_back, dq)`:
/// each calibration instrument's quote at the parameters, and `dq[i][j] = ∂qᵢ/∂paramⱼ`.
fn quotes_over_lanes(
    params: &[f64],
    calibration_instruments: &[CalibrationInstrument],
    mut quotes_for: impl FnMut(
        &[MultiDirectionForward<f64, LANES>],
    ) -> Result<Vec<MultiDirectionForward<f64, LANES>>, CalibrationError>,
) -> Result<(Vec<f64>, Vec<Vec<f64>>), CalibrationError> {
    let n = params.len();
    let m = calibration_instruments.len();
    let mut dq = vec![vec![0.0; n]; m];
    let mut read_back = vec![0.0; m];
    let mut block = 0;
    while block < n {
        let width = LANES.min(n - block);
        let seeded: Vec<MultiDirectionForward<f64, LANES>> = params
            .iter()
            .enumerate()
            .map(|(p, v)| {
                let mut derivatives = [0.0; LANES];
                if p >= block && p < block + width {
                    derivatives[p - block] = 1.0;
                }
                MultiDirectionForward::with_derivatives(*v, derivatives)
            })
            .collect();
        let quotes = quotes_for(&seeded)?;
        debug_assert_eq!(
            quotes.len(),
            calibration_instruments.len(),
            "one quote per calibration instrument"
        );
        for (i, quote) in quotes.iter().enumerate() {
            if block == 0 {
                read_back[i] = quote.value;
            }
            for direction in 0..width {
                dq[i][block + direction] = quote.first_derivatives()[direction];
            }
        }
        block += width;
    }
    Ok((read_back, dq))
}

/// Every calibration instrument's quote in `view`: the quantity its sensitivity is *with
/// respect to*, which must be the one the solve drove.
fn calibration_instrument_quotes<R: Scalar>(
    view: &PricingView<'_, R>,
    calibration_instruments: &[CalibrationInstrument],
) -> Result<Vec<R>, CalibrationError> {
    calibration_instruments
        .iter()
        .map(|calibration_instrument| {
            // Which quantity this calibration instrument's sensitivity is *with respect to*, and
            // it must be the one the solve drove: a par calibration instrument's par rate, a
            // priced calibration instrument's price. A `par_rate` read on a priced instrument
            // would either fail — a bond has none — or, worse, differentiate
            // something the ladder never solved.
            let quote: R = match calibration_instrument.kind {
                QuoteKind::Par => Priceable::par_rate(&*calibration_instrument.instrument, view)?,
                // Same residual as `Par`, different quantity: the column is
                // ∂(par spread)/∂(parameter), and a `par_rate` read here would
                // silently differentiate the wrong thing.
                QuoteKind::Spread => {
                    Priceable::par_spread(&*calibration_instrument.instrument, view)?
                }
                QuoteKind::Priced {
                    money_per_quote, ..
                } => {
                    // The instrument's value, back in the quote's own units.
                    // The scale is the instrument's, so a declared quote the
                    // curve does not reproduce fails the check below — which
                    // it would not if the scale were derived from that quote.
                    calibration_instrument.value(view)? / money_per_quote
                }
            };
            Ok(quote)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn par_quote_jacobian(
    reference: Date,
    dates: &[Date],
    params: &[f64],
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    form: Form<'_>,
    tolerance: Tolerance,
    scheme: Interpolation,
) -> Result<(Vec<Vec<f64>>, JacobianEngine), CalibrationError> {
    let (read_back, dq, engine) = quote_block(
        reference,
        dates,
        params,
        calibration_instruments,
        fixings,
        fx,
        form,
        scheme,
    )?;
    check_quotes(&read_back, &dq, calibration_instruments, tolerance)?;
    Ok((dq, engine))
}

/// The two things a quote block must satisfy before it becomes a ladder: every
/// calibration instrument moves under its own pillar, and every calibration instrument reads back the quote it was
/// declared at.
///
/// Both tests are written as negated passes so a NaN — a priced calibration instrument with no
/// money per quote, an upfront calibration instrument on zero notional — fails them: a plain
/// comparison lets NaN through, and a ladder of NaN would come back as `Ok`.
pub(super) fn check_quotes(
    read_back: &[f64],
    dq: &[Vec<f64>],
    calibration_instruments: &[CalibrationInstrument],
    tolerance: Tolerance,
) -> Result<(), CalibrationError> {
    for (i, calibration_instrument) in calibration_instruments.iter().enumerate() {
        let moves = dq[i][i].abs() >= f64::EPSILON;
        if !moves {
            return Err(CalibrationError::Insensitive {
                pillar: i,
                date: calibration_instrument.pillar,
            });
        }
    }
    for (i, calibration_instrument) in calibration_instruments.iter().enumerate() {
        let scale = calibration_instrument.quote.abs().max(1.0);
        let reprices = (read_back[i] - calibration_instrument.quote).abs()
            <= tolerance.residual.sqrt() * scale;
        if !reprices {
            return Err(CalibrationError::QuoteMismatch {
                pillar: i,
                date: calibration_instrument.pillar,
                declared: calibration_instrument.quote,
                reprices_at: read_back[i],
            });
        }
    }
    Ok(())
}

/// Every calibration instrument's quote read back on the inflation curve `levels` describes,
/// and its derivative with respect to every node level — the inflation form
/// of the quote block, over the same direction loop.
pub(super) fn inflation_quote_block(
    discount: &Curve,
    storage: &Inflation,
    levels: &[f64],
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
) -> Result<QuoteBlock, CalibrationError> {
    match route(levels.len()) {
        Route::Lanes => inflation_quotes_in::<MultiDirectionForward<f64, LANES>>(
            discount,
            storage,
            calibration_instruments,
            fixings,
            fx,
            |quotes_for| {
                let (read_back, dq) =
                    quotes_over_lanes(levels, calibration_instruments, quotes_for)?;
                Ok((read_back, dq, JacobianEngine::Lanes))
            },
        ),
        Route::Reverse => inflation_quotes_in::<Adjoint<f64>>(
            discount,
            storage,
            calibration_instruments,
            fixings,
            fx,
            |quotes_for| quotes_in_reverse(levels, calibration_instruments, quotes_for),
        ),
    }
}

/// `∂q/∂z_up` for the discount an inflation ladder was solved over: the
/// index curve lifted passive at its solution, the discount seeded — see
/// [`upstream_quote_block`].
pub(super) fn inflation_upstream_block(
    discount: &Curve,
    storage: &Inflation,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
) -> Result<Vec<Vec<f64>>, CalibrationError> {
    let params: Vec<f64> = discount.parameters().to_vec();
    if params.is_empty() {
        return Ok(vec![Vec::new(); calibration_instruments.len()]);
    }
    let (_, dq, _) = match route(params.len()) {
        Route::Lanes => inflation_upstream_in::<MultiDirectionForward<f64, LANES>>(
            discount,
            storage,
            calibration_instruments,
            fixings,
            fx,
            |q| {
                let (read_back, dq) = quotes_over_lanes(&params, calibration_instruments, q)?;
                Ok((read_back, dq, JacobianEngine::Lanes))
            },
        )?,
        Route::Reverse => inflation_upstream_in::<Adjoint<f64>>(
            discount,
            storage,
            calibration_instruments,
            fixings,
            fx,
            |q| quotes_in_reverse(&params, calibration_instruments, q),
        )?,
    };
    Ok(dq)
}

/// The inflation form's upstream pass in mode `R`: the seed on the discount.
fn inflation_upstream_in<R: Scalar>(
    discount: &Curve,
    storage: &Inflation,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    run: impl FnOnce(
        &mut dyn FnMut(&[R]) -> Result<Vec<R>, CalibrationError>,
    ) -> Result<QuoteBlock, CalibrationError>,
) -> Result<QuoteBlock, CalibrationError> {
    let fixing_params: Vec<R> = fixings.parameters().iter().copied().map(R::from).collect();
    let fx_params: Vec<R> = fx.parameters().iter().copied().map(R::from).collect();
    run(&mut |seeded| {
        let seeded_discount = ResolvedCurve::substituted(discount, seeded)?;
        let stores = Stores {
            fixings,
            fixing_params: &fixing_params,
            fx,
            fx_params: &fx_params,
            fixed_discount: None,
            fixed_foreign: None,
            inflation: Some(ResolvedInflation::lift(storage)),
            credit: None,
            collateral: None,
            base_correlation: None,
        };
        let view = view_over(seeded_discount, &stores)?;
        calibration_instrument_quotes(&view, calibration_instruments)
    })
}

/// The inflation form's pass in mode `R` — see [`discount_quotes_in`].
fn inflation_quotes_in<R: Scalar>(
    discount: &Curve,
    storage: &Inflation,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    run: impl FnOnce(
        &mut dyn FnMut(&[R]) -> Result<Vec<R>, CalibrationError>,
    ) -> Result<QuoteBlock, CalibrationError>,
) -> Result<QuoteBlock, CalibrationError> {
    let fixing_params: Vec<R> = fixings.parameters().iter().copied().map(R::from).collect();
    let fx_params: Vec<R> = fx.parameters().iter().copied().map(R::from).collect();
    let fixed_discount = ResolvedCurve::<R>::lift(discount);
    run(&mut |seeded| {
        let under_solve = ResolvedInflation::substituted(storage, seeded)?;
        let stores = Stores {
            fixings,
            fixing_params: &fixing_params,
            fx,
            fx_params: &fx_params,
            fixed_discount: None,
            fixed_foreign: None,
            inflation: Some(under_solve),
            credit: None,
            collateral: None,
            base_correlation: None,
        };
        let view = view_over(fixed_discount.clone(), &stores)?;
        calibration_instrument_quotes(&view, calibration_instruments)
    })
}

/// Every calibration instrument's quote read back on the survival curve `hazards` describes,
/// and its derivative with respect to every segment hazard — the credit form
/// of the quote block, over the same direction loop.
pub(super) fn survival_quote_block(
    discount: &Curve,
    storage: &Survival,
    hazards: &[f64],
    recovery: Option<f64>,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
) -> Result<QuoteBlock, CalibrationError> {
    match route(hazards.len()) {
        Route::Lanes => survival_quotes_in::<MultiDirectionForward<f64, LANES>>(
            discount,
            storage,
            recovery,
            calibration_instruments,
            fixings,
            fx,
            |quotes_for| {
                let (read_back, dq) =
                    quotes_over_lanes(hazards, calibration_instruments, quotes_for)?;
                Ok((read_back, dq, JacobianEngine::Lanes))
            },
        ),
        Route::Reverse => survival_quotes_in::<Adjoint<f64>>(
            discount,
            storage,
            recovery,
            calibration_instruments,
            fixings,
            fx,
            |quotes_for| quotes_in_reverse(hazards, calibration_instruments, quotes_for),
        ),
    }
}

/// `∂q/∂z_up` for the discount a credit ladder was solved over: the survival
/// curve lifted passive at its solution, the discount seeded — see
/// [`upstream_quote_block`].
pub(super) fn survival_upstream_block(
    discount: &Curve,
    storage: &Survival,
    recovery: Option<f64>,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
) -> Result<Vec<Vec<f64>>, CalibrationError> {
    let params: Vec<f64> = discount.parameters().to_vec();
    if params.is_empty() {
        return Ok(vec![Vec::new(); calibration_instruments.len()]);
    }
    let (_, dq, _) = match route(params.len()) {
        Route::Lanes => survival_upstream_in::<MultiDirectionForward<f64, LANES>>(
            discount,
            storage,
            recovery,
            calibration_instruments,
            fixings,
            fx,
            |q| {
                let (read_back, dq) = quotes_over_lanes(&params, calibration_instruments, q)?;
                Ok((read_back, dq, JacobianEngine::Lanes))
            },
        )?,
        Route::Reverse => survival_upstream_in::<Adjoint<f64>>(
            discount,
            storage,
            recovery,
            calibration_instruments,
            fixings,
            fx,
            |q| quotes_in_reverse(&params, calibration_instruments, q),
        )?,
    };
    Ok(dq)
}

/// The survival form's upstream pass in mode `R`: the seed on the discount.
fn survival_upstream_in<R: Scalar>(
    discount: &Curve,
    storage: &Survival,
    recovery: Option<f64>,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    run: impl FnOnce(
        &mut dyn FnMut(&[R]) -> Result<Vec<R>, CalibrationError>,
    ) -> Result<QuoteBlock, CalibrationError>,
) -> Result<QuoteBlock, CalibrationError> {
    let fixing_params: Vec<R> = fixings.parameters().iter().copied().map(R::from).collect();
    let fx_params: Vec<R> = fx.parameters().iter().copied().map(R::from).collect();
    run(&mut |seeded| {
        let seeded_discount = ResolvedCurve::substituted(discount, seeded)?;
        let stores = Stores {
            fixings,
            fixing_params: &fixing_params,
            fx,
            fx_params: &fx_params,
            fixed_discount: None,
            fixed_foreign: None,
            inflation: None,
            credit: Some(ResolvedCredit::lift(storage, recovery)),
            collateral: None,
            base_correlation: None,
        };
        let view = view_over(seeded_discount, &stores)?;
        calibration_instrument_quotes(&view, calibration_instruments)
    })
}

/// The survival form's pass in mode `R` — see [`discount_quotes_in`].
fn survival_quotes_in<R: Scalar>(
    discount: &Curve,
    storage: &Survival,
    recovery: Option<f64>,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    run: impl FnOnce(
        &mut dyn FnMut(&[R]) -> Result<Vec<R>, CalibrationError>,
    ) -> Result<QuoteBlock, CalibrationError>,
) -> Result<QuoteBlock, CalibrationError> {
    let fixing_params: Vec<R> = fixings.parameters().iter().copied().map(R::from).collect();
    let fx_params: Vec<R> = fx.parameters().iter().copied().map(R::from).collect();
    let fixed_discount = ResolvedCurve::<R>::lift(discount);
    run(&mut |seeded| {
        let credit = ResolvedCredit::substituted(storage, seeded, recovery.map(Into::into))?;
        let stores = Stores {
            fixings,
            fixing_params: &fixing_params,
            fx,
            fx_params: &fx_params,
            fixed_discount: None,
            fixed_foreign: None,
            inflation: None,
            credit: Some(credit),
            collateral: None,
            base_correlation: None,
        };
        let view = view_over(fixed_discount.clone(), &stores)?;
        calibration_instrument_quotes(&view, calibration_instruments)
    })
}

/// The Jacobian engines, the route between them, and the reverse engine's
/// read-back — on this module's ten-million-notional par ladder at the sizes
/// the route turns on.
#[cfg(test)]
mod engine_tests {
    use super::{
        CalibrationInstrument, Form, JacobianEngine, LANES, Route, Tolerance, discount_quotes_in,
        quotes_in_reverse, quotes_over_lanes, route, with_calibration_tape,
    };
    use crate::calibration::calibrate;
    use crate::calibration::tests::{ladder, r};
    use crate::curves::family::Curve;
    use crate::curves::interp::Interpolation;
    use crate::marketdata::fixings::FixingStore;
    use crate::marketdata::fx::FxRates;
    use crate::qad::{Adjoint, MultiDirectionForward, Tape};

    /// An `n`-pillar annual par ladder, rates spread so no two calibration instruments match.
    fn par_ladder(n: i32) -> Vec<CalibrationInstrument> {
        let quotes: Vec<(i32, f64)> = (1..=n)
            .map(|y| {
                (
                    y,
                    0.0400 - 0.0002 * f64::from(y) + 0.000_01 * f64::from(y * y),
                )
            })
            .collect();
        ladder(&quotes)
    }

    /// The solved curve and its parameters, for running a quote block on.
    fn solved(calibration_instruments: &[CalibrationInstrument]) -> (Curve, Vec<f64>) {
        let out = calibrate(
            r(),
            calibration_instruments,
            &FixingStore::new(),
            &FxRates::new(),
            Tolerance::default(),
            Interpolation::LogLinear,
        )
        .expect("well posed");
        let params = out.curve.parameters().to_vec();
        (Curve::Piecewise(out.curve), params)
    }

    fn in_lanes(
        curve: &Curve,
        params: &[f64],
        calibration_instruments: &[CalibrationInstrument],
    ) -> (Vec<f64>, Vec<Vec<f64>>) {
        let (read_back, dq, engine) = discount_quotes_in::<MultiDirectionForward<f64, LANES>>(
            curve,
            calibration_instruments,
            &FixingStore::new(),
            &FxRates::new(),
            Form::SelfDiscounting,
            |quotes_for| {
                let (read_back, dq) =
                    quotes_over_lanes(params, calibration_instruments, quotes_for)?;
                Ok((read_back, dq, JacobianEngine::Lanes))
            },
        )
        .expect("prices");
        assert_eq!(engine, JacobianEngine::Lanes);
        (read_back, dq)
    }

    fn in_reverse(
        curve: &Curve,
        params: &[f64],
        calibration_instruments: &[CalibrationInstrument],
    ) -> (Vec<f64>, Vec<Vec<f64>>, usize) {
        let (read_back, dq, engine) = discount_quotes_in::<Adjoint<f64>>(
            curve,
            calibration_instruments,
            &FixingStore::new(),
            &FxRates::new(),
            Form::SelfDiscounting,
            |quotes_for| quotes_in_reverse(params, calibration_instruments, quotes_for),
        )
        .expect("prices");
        let JacobianEngine::Reverse { sweeps } = engine else {
            panic!("the reverse engine reported {engine:?}");
        };
        (read_back, dq, sweeps)
    }

    fn assert_close(label: &str, want: &[Vec<f64>], have: &[Vec<f64>], tolerance: f64) {
        assert_eq!(want.len(), have.len(), "{label}: row count");
        for (i, (w, h)) in want.iter().zip(have).enumerate() {
            assert_eq!(w.len(), h.len(), "{label}: column count on row {i}");
            for (j, (a, b)) in w.iter().zip(h).enumerate() {
                let scale = a.abs().max(1.0);
                assert!(
                    (a - b).abs() <= tolerance * scale,
                    "{label}: dq[{i}][{j}] = {b}, want {a}"
                );
            }
        }
    }

    /// The two engines price the same values and differentiate to a few ulp.
    #[test]
    fn both_engines_build_the_same_jacobian() {
        let calibration_instruments = par_ladder(40);
        let (curve, params) = solved(&calibration_instruments);
        let lanes = in_lanes(&curve, &params, &calibration_instruments);
        let (read_back, dq, sweeps) = in_reverse(&curve, &params, &calibration_instruments);
        assert_eq!(
            sweeps,
            calibration_instruments.len(),
            "one scalar sweep per calibration instrument"
        );
        assert_eq!(
            lanes.0, read_back,
            "the read-back values moved with the engine"
        );
        assert_close("lanes against reverse", &lanes.1, &dq, 1e-12);
    }

    /// Size first, then the thread.
    #[test]
    fn the_route_follows_size_then_the_open_recording() {
        assert_eq!(route(1), Route::Lanes);
        assert_eq!(route(8), Route::Lanes);
        assert_eq!(route(9), Route::Reverse);
        assert_eq!(route(40), Route::Reverse);
        let mut tape = Tape::<f64>::empty();
        {
            let _rec = tape.record();
            assert_eq!(route(40), Route::Lanes, "a large ladder inside a recording");
            assert_eq!(route(4), Route::Lanes);
        }
        assert_eq!(route(40), Route::Reverse, "the recording closed");
    }

    /// One tape and one buffer per thread, kept across calls; a second
    /// recording of the same ladder grows neither.
    #[test]
    fn the_calibration_tape_is_kept_warm() {
        let first = with_calibration_tape(|tape, _| std::ptr::from_mut(tape).addr());
        let second = with_calibration_tape(|tape, _| std::ptr::from_mut(tape).addr());
        assert_eq!(first, second, "two tapes on one thread");

        let calibration_instruments = par_ladder(40);
        let (curve, params) = solved(&calibration_instruments);
        in_reverse(&curve, &params, &calibration_instruments);
        let kept = |tape: &mut Tape<f64>, derivs: &mut Vec<f64>| {
            (
                tape.memory_bytes(),
                tape.variable_count(),
                derivs.capacity(),
            )
        };
        let after_first = with_calibration_tape(kept);
        assert!(after_first.2 > 0, "the buffer was not kept");
        in_reverse(&curve, &params, &calibration_instruments);
        let after_second = with_calibration_tape(kept);
        assert_eq!(
            after_first, after_second,
            "the warm tape or its buffer grew on a repeat recording"
        );
    }

    /// The route is on the provenance a calibration returns.
    #[test]
    fn a_calibration_reports_its_engine() {
        let engine = |n: i32| {
            calibrate(
                r(),
                &par_ladder(n),
                &FixingStore::new(),
                &FxRates::new(),
                Tolerance::default(),
                Interpolation::LogLinear,
            )
            .expect("well posed")
            .provenance
            .ladder()
            .expect("a ladder")
            .jacobian_engine()
        };
        assert_eq!(engine(4), JacobianEngine::Lanes);
        assert_eq!(engine(8), JacobianEngine::Lanes);
        assert_eq!(engine(9), JacobianEngine::Reverse { sweeps: 9 });
    }
}
