//! Scalar lifting, layout validation and risk read-back.

use super::identifiers::Span;
use super::inputs::Input;
use super::state::Term;
use super::{MarketContext, MarketView};
use crate::core::scalar::Scalar;
use crate::curves::discount::{CurveError, Seedable};
use crate::instruments::AnyInstrument;
use crate::market::context::PricingError;
use crate::market::risk::{CurveId, MarketInputId, RiskEntry, RiskError, RiskVector};
use crate::qad::{Adjoint, Tape};
use std::sync::Arc;

impl MarketContext {
    /// **The lift order.** Every stored input, as the lift reads it, in the one
    /// sequence the layout, the flattened vector, the input identifiers and
    /// the differentiability check are all produced from.
    ///
    /// This is the only place the order is written down. The two storeless
    /// inputs — fixings and FX spots — are always yielded, even when empty,
    /// so a market that later gains a fixing does not move any other input;
    /// the marks come last, so a market that gains one moves none either.
    pub(super) fn inputs(&self) -> impl Iterator<Item = Input<'_>> {
        self.state
            .terms
            .iter()
            .map(|(id, t)| Input::Term(id, t))
            .chain(std::iter::once(Input::Fixings(
                &self.state.observations.fixings,
            )))
            .chain(std::iter::once(Input::Fx(&self.state.observations.fx)))
            .chain(self.state.vols.iter().map(|(id, s)| Input::Vol(id, s)))
            .chain(self.state.terms.iter().filter_map(|(id, t)| match (id, t) {
                (CurveId::Credit(credit), Term::Survival(e)) => {
                    e.recovery.map(|r| Input::Recovery(credit, r))
                }
                _ => None,
            }))
            .chain(self.state.marks.iter().map(|(id, m)| Input::Mark(id, m)))
    }

    /// Where each input's parameters sit in the lifted vector, in
    /// [`inputs`](Self::inputs) order.
    ///
    /// Computed once per stored state and shared: every lift clones the `Arc`,
    /// and a view checks its layout by pointer before it compares by value.
    pub(super) fn spans(&self) -> &Arc<[Span]> {
        self.layout.get_or_init(|| Arc::from(self.compute_spans()))
    }

    fn compute_spans(&self) -> Vec<Span> {
        let mut start = 0;
        self.inputs()
            .map(|input| {
                let len = input.parameter_count();
                let span = Span {
                    source: input.source(),
                    start,
                    len,
                };
                start += len;
                span
            })
            .collect()
    }

    /// Every stored parameter, end to end, in [`inputs`](Self::inputs) order.
    pub(super) fn stored_parameters(&self) -> Vec<f64> {
        // One vector, sized from the cached layout; each input extends it in
        // place rather than flattening into its own.
        let mut out = Vec::with_capacity(self.parameter_count());
        for input in self.inputs() {
            input.extend_into(&mut out);
        }
        out
    }

    /// How many free parameters this market holds in total.
    #[must_use]
    pub fn parameter_count(&self) -> usize {
        self.spans().iter().map(|s| s.len).sum()
    }

    /// **The lift.** This market's parameters in mode `R`, plus the layout the
    /// read-back walks.
    ///
    /// Takes `&self` and returns owned values: the stored market is neither
    /// mutated nor copied — only its `f64` parameters are converted, which is
    /// the one thing an active mode genuinely needs its own copy of. The curves
    /// themselves stay where they are and are borrowed by the view.
    #[must_use]
    pub fn lift<R: Scalar>(&self) -> LiftedMarket<R> {
        LiftedMarket {
            values: self.stored_parameters().into_iter().map(R::from).collect(),
            spans: Arc::clone(self.spans()),
        }
    }

    /// **The forward-mode lift.** This market's parameters in mode `R`, with the
    /// parameter at flat `index` carrying a unit derivative and every other a zero
    /// one.
    ///
    /// The market is addressed as **one flat vector**, in
    /// [`input_ids`](MarketView::input_ids) order, so a caller names an input
    /// once rather than naming a curve and then an offset into it. That is the
    /// shape a one-input, one-output derivative wants: seed, one forward pass,
    /// read the derivative off the result. No tape, no recording, no reverse sweep
    /// — which is the whole reason a sequential solve does not belong in reverse
    /// mode.
    ///
    /// # Errors
    /// [`CurveError::NoSuchParameter`] if `index` is past the last lifted
    /// parameter.
    ///
    /// [`CurveError::NoSuchParameter`]: crate::curves::discount::CurveError::NoSuchParameter
    pub fn lift_seeded<R: Scalar + Seedable>(
        &self,
        index: usize,
    ) -> Result<LiftedMarket<R>, CurveError> {
        let stored = self.stored_parameters();
        let count = stored.len();
        if index >= count {
            return Err(CurveError::NoSuchParameter { index, count });
        }
        let mut direction = vec![0.0; count];
        direction[index] = 1.0;
        self.lift_stored_along(stored, &direction)
    }

    /// **The directional forward-mode lift.** This market's parameters in mode
    /// `R`, each carrying the derivative `direction` gives it.
    ///
    /// The generalisation of [`lift_seeded`](Self::lift_seeded), and the shape a
    /// second-order measure along a direction wants: one forward pass returns
    /// the value, the directional first derivative and the directional second
    /// derivative together. It is also the only way to differentiate with
    /// respect to a curve pinned under two roles, where one stored pillar is two
    /// lifted parameters and moving "the pillar" means moving both.
    ///
    /// The derivative is set with arithmetic in the mode itself —
    /// `value + seed(0)·derivative` — so no mode needs a second constructor for it.
    ///
    /// # Errors
    /// [`CurveError::ParameterCountMismatch`] if `direction` is not exactly as
    /// long as this market's parameter vector.
    ///
    /// [`CurveError::ParameterCountMismatch`]: crate::curves::discount::CurveError::ParameterCountMismatch
    pub fn lift_directional<R: Scalar + Seedable>(
        &self,
        direction: &[f64],
    ) -> Result<LiftedMarket<R>, CurveError> {
        self.lift_stored_along(self.stored_parameters(), direction)
    }

    /// The directional lift over an already-flattened parameter vector, so the
    /// seeded entry point flattens once rather than twice.
    fn lift_stored_along<R: Scalar + Seedable>(
        &self,
        stored: Vec<f64>,
        direction: &[f64],
    ) -> Result<LiftedMarket<R>, CurveError> {
        if direction.len() != stored.len() {
            return Err(CurveError::ParameterCountMismatch {
                expected: stored.len(),
                given: direction.len(),
            });
        }
        let unit = R::seed(0.0);
        let values = stored
            .into_iter()
            .zip(direction)
            .map(|(x, t)| unit * *t + x)
            .collect();
        Ok(LiftedMarket {
            values,
            spans: Arc::clone(self.spans()),
        })
    }

    /// `read` applied to this market's resolved view of `factors`: the lift,
    /// the view and the resolution a market-bound read needs, in one call —
    /// `market.priced(&option.risk_factors()?, |v| option.diagnostics(v))`.
    ///
    /// # Errors
    /// Whatever the view or the resolution refuses — an undated market, a
    /// misdated or missing curve — and whatever `read` returns.
    pub fn priced<T>(
        &self,
        factors: &crate::market::context::RiskFactors<'_>,
        read: impl FnOnce(&crate::market::context::PricingView<'_, f64>) -> Result<T, PricingError>,
    ) -> Result<T, PricingError> {
        let lifted = self.lift::<f64>();
        let view = self.view(&lifted)?;
        read(&view.resolve(factors)?)
    }

    /// A view over this market at `lifted`'s parameters.
    ///
    /// # Errors
    /// [`PricingError::Curve`] if `lifted` was produced from a different market
    /// and its layout no longer matches, or — carrying
    /// [`CurveError::ReferenceDateMismatch`] — if a curve as of another date was
    /// bound through an infallible binder and not bound again since.
    pub fn view<'a, R: Scalar>(
        &'a self,
        lifted: &'a LiftedMarket<R>,
    ) -> Result<MarketView<'a, R>, PricingError> {
        if self.as_of.is_none() {
            return Err(PricingError::Undated);
        }
        // A curve bound through an infallible binder as of another date: the
        // record the binder left, refused here in every profile.
        if let Some(mismatch) = self.misdated.values().next() {
            return Err(PricingError::Curve(CurveError::ReferenceDateMismatch(
                Box::new(mismatch.clone()),
            )));
        }
        // By pointer first — a lift from this very market shares its layout —
        // and by value only for a lift from an equal clone.
        let layout = self.spans();
        if !Arc::ptr_eq(&lifted.spans, layout) && *lifted.spans != **layout {
            return Err(PricingError::Curve(CurveError::ParameterCountMismatch {
                expected: self.parameter_count(),
                given: lifted.values.len(),
            }));
        }
        Ok(MarketView {
            market: self,
            lifted,
            resolutions: std::cell::Cell::new(0),
        })
    }
}

/// A market's parameters lifted into one mode, with the layout that labels them.
///
/// Owned by the caller and borrowed by the view, which is what makes the lift
/// free of shared mutable state: registering handles writes here, not into the
/// market, so two threads lifting the same market never meet.
#[derive(Clone, Debug, PartialEq)]
pub struct LiftedMarket<R: Scalar> {
    pub(super) values: Vec<R>,
    /// The layout, shared with the market it was lifted from.
    pub(super) spans: Arc<[Span]>,
}

impl<R: Scalar> LiftedMarket<R> {
    /// The lifted parameters, end to end.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        &self.values
    }

    /// The lifted parameters, mutably.
    ///
    /// Substituting a caller's own numbers is what the lift is for, so moving
    /// one here and repricing is a scenario, a bump, or a finite difference —
    /// and it still leaves the stored market alone. Do not use it on a vector
    /// that has already been [`registered`](LiftedMarket::register): a
    /// registered handle's value and its tape slot travel together, and writing
    /// through one without the other would price at a number the recording never
    /// saw.
    #[must_use]
    pub fn parameters_mut(&mut self) -> &mut [R] {
        &mut self.values
    }

    /// How many parameters were lifted.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the market held no free parameters at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

impl LiftedMarket<Adjoint<f64>> {
    /// Register every lifted parameter as a tape input.
    ///
    /// The one place tape handles are created, and they go into the caller's
    /// own vector rather than the market. Call it inside an open recording, before building the
    /// view.
    pub fn register(&mut self, tape: &mut Tape<f64>) {
        Adjoint::ensure_recorded_all(&mut self.values, tape);
    }
}

impl MarketContext {
    /// The risk vector over this market's lifted parameters, `adjoint_at`
    /// giving the adjoint of the parameter at each position of the lift.
    ///
    /// The one place adjoints are labelled, whether they are read off a tape
    /// or off the sum of several blocks' dense vectors. Sparse: a parameter
    /// whose adjoint is zero produces no row.
    pub(crate) fn risk_vector(&self, adjoint_at: impl Fn(usize) -> f64) -> RiskVector {
        let mut entries = Vec::new();
        // The inputs walk in the order the spans were laid down from, so the
        // two zip: each input labels the slice its span covers.
        for (span, input) in self.spans().iter().zip(self.inputs()) {
            // Adjoints first, labels only for a span something touched: a
            // fixing history the valuation never read costs no strings.
            if span.range().all(|at| adjoint_at(at) == 0.0) {
                continue;
            }
            // A fixing store is one span of every print the market holds, and
            // a valuation reads a few of them: each print is labelled only
            // where its adjoint is not zero, rather than all of them to keep
            // those few.
            if let Input::Fixings(fixings) = input {
                for ((index, date), at) in fixings.shared_key_iter().zip(span.range()) {
                    let adjoint = adjoint_at(at);
                    if adjoint != 0.0 {
                        let id = MarketInputId::Fixing {
                            index: Arc::clone(index),
                            date,
                        };
                        entries.push(RiskEntry { id, value: adjoint });
                    }
                }
                continue;
            }
            let labels = input.labels();
            debug_assert_eq!(
                labels.len(),
                span.len,
                "a stored input labelled {} of its {} parameters",
                labels.len(),
                span.len
            );
            for (id, at) in labels.into_iter().zip(span.range()) {
                let adjoint = adjoint_at(at);
                if adjoint != 0.0 {
                    entries.push(RiskEntry { id, value: adjoint });
                }
            }
        }
        RiskVector::new(entries)
    }
}

/// **The risk pass.** One forward pass, one seed, one reverse sweep, one
/// collection.
///
/// The tape is borrowed rather than created, so a caller valuing the same book
/// repeatedly reuses one allocation: [`Tape::record`] clears the recording and
/// keeps the buffers, which is what makes a steady-state valuation allocate no
/// tape memory at all.
///
/// `value` is called once. Every trade in a book prices inside that one call, so
/// the sweep count does not depend on how many trades or curves there are — it
/// is one, always.
///
/// # Errors
/// [`RiskError::Pricing`] if the valuation failed, or the read-back's own errors.
///
/// # Panics
/// Panics if another recording is already open on this thread — recordings do
/// not nest.
pub fn risk_with<F>(
    market: &MarketContext,
    tape: &mut Tape<f64>,
    value: F,
) -> Result<(f64, RiskVector), RiskError>
where
    F: for<'a> FnOnce(&MarketView<'a, Adjoint<f64>>) -> Result<Adjoint<f64>, PricingError>,
{
    let mut lifted = market.lift::<Adjoint<f64>>();
    let (npv, view_holder);
    {
        let _rec = tape.record();
        lifted.register(tape);
        let view = market.view(&lifted)?;
        let mut out = value(&view)?;
        Adjoint::ensure_recorded_all(std::slice::from_mut(&mut out), tape);
        out.set_adjoint(tape, 1.0);
        tape.sweep();
        npv = out.value();
        view_holder = view.collect_adjoints(tape)?;
    }
    Ok((npv, view_holder))
}

/// The value of one book against `market`, with no derivatives taken.
///
/// The value-only path: the passive lift borrows, the views borrow, and nothing
/// per-curve is allocated for parameters.
///
/// The sum is a single-currency sum. A slice spanning currencies is refused —
/// this entry point has no channel to declare a reporting currency, so use
/// [`Book`](crate::trading::Book) with
/// [`reporting_in`](crate::trading::Book::reporting_in) for a mixed book
/// rather than getting a number in mixed units.
///
/// # Errors
/// [`PricingError`] from the resolution or the pricers, and
/// [`PricingError::MixedCurrencyBook`] if the products disagree on currency.
pub fn npv(market: &MarketContext, book: &[AnyInstrument]) -> Result<f64, PricingError> {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let mut reporting: Option<crate::statics::money::Currency> = None;
    let mut total = 0.0;
    for product in book {
        let ccy = product.currency();
        let rep = *reporting.get_or_insert(ccy);
        if ccy != rep {
            return Err(PricingError::MixedCurrencyBook {
                first: rep,
                second: ccy,
            });
        }
        total += view.npv(product)?;
    }
    Ok(total)
}
