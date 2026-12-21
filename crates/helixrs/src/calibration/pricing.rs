//! Resolved calibration views and the roles of upstream curves.

use super::{CalibrationError, CurveProvenance, RefitForm};
use crate::core::scalar::Scalar;
use crate::curves::discount::YieldCurve;
use crate::curves::family::Curve;
use crate::market::context::{
    PricingError, PricingView, ResolvedCredit, ResolvedCurve, ResolvedInflation, RiskFactors,
};
use crate::marketdata::base_correlation::BaseCorrelation;
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::FxRates;

/// The lifted stores a pass prices against, borrowed by every valuation.
///
/// Generic over the mode because two of them read it: the solve seeds one
/// pillar at a time in [`FirstOrderForward`], and the Jacobian seeds a block of them in
/// [`MultiDirectionForward`]. Lifting once per pass rather than once per valuation is the point
/// — a store that does not move should not be re-lifted for every calibration instrument.
pub(super) struct Stores<'a, R: Scalar> {
    pub(super) fixings: &'a FixingStore,
    pub(super) fixing_params: &'a [R],
    pub(super) fx: &'a FxRates,
    pub(super) fx_params: &'a [R],
    pub(super) fixed_discount: Option<&'a ResolvedCurve<'a, R>>,
    /// The foreign curve held fixed beside `fixed_discount`, for a
    /// non-deliverable calibration instrument's conversions; `None` for every other form.
    pub(super) fixed_foreign: Option<&'a ResolvedCurve<'a, R>>,
    /// The inflation curve a calibration instrument reads. `None` for a rate ladder, whose calibration instruments
    /// name no price index; `Some` for an inflation ladder, where it is the
    /// curve under solve.
    pub(super) inflation: Option<ResolvedInflation<'a, R>>,
    /// The credit curve a calibration instrument reads. `None` for a rate or inflation ladder;
    /// `Some` for a credit ladder, where it is the curve under solve.
    pub(super) credit: Option<ResolvedCredit<'a, R>>,
    /// The fixed curves of a collateral ladder, whose curve under solve is a
    /// cross-currency calibration instrument's receive-leg discount. `None` for every other form.
    pub(super) collateral: Option<&'a CollateralCurves<'a, R>>,
    /// The base-correlation curve a tranche reads. Passive in every mode —
    /// correlation is never lifted — and `Some` only for the tranche
    /// bootstrap, where it is the curve under solve.
    pub(super) base_correlation: Option<&'a BaseCorrelation>,
}

/// A curve a ladder is solved against, with the ladder it was itself solved
/// from where it has one.
///
/// What a dependent calibration needs to record how the curve it solves
/// answers to the upstream's quotes: the curve, as the solve reads it, and
/// its ladder, which the dependency's columns compose through. `From<&Curve>`
/// for a bare curve — it records the dependency by name and nothing else, so
/// a par reading through the result refuses rather than reporting the curve's
/// own columns as the whole exposure.
#[derive(Clone, Copy)]
pub struct Upstream<'a> {
    /// The curve, as the solve reads it.
    pub curve: &'a Curve,
    /// Its ladder, where it was calibrated and pinned with one.
    pub ladder: Option<&'a std::sync::Arc<CurveProvenance>>,
}

impl<'a> From<&'a Curve> for Upstream<'a> {
    fn from(curve: &'a Curve) -> Self {
        Upstream {
            curve,
            ladder: None,
        }
    }
}

impl Upstream<'_> {
    /// How the curve names itself where a par reading refuses through it.
    pub(super) fn describe(&self) -> String {
        format!("a curve with {} parameters", self.curve.parameter_count())
    }
}

/// Which fixed curve of a form an upstream block seeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UpstreamSlot {
    Discount,
    Foreign,
    PayDiscount,
    PayProjection,
    RecvProjection,
}

/// Which curve a ladder solves, and where the rest of the view comes from.
///
/// The forms differ only in the role `view_over` gives the curve under
/// solve; the loop, the sweeps, the quote check and the Jacobian are one body.
#[derive(Clone, Copy)]
pub(super) enum Form<'a> {
    /// The curve under solve discounts and projects every calibration instrument.
    SelfDiscounting,
    /// The curve under solve projects; the discount is fixed and passive.
    ProjectionOver(Upstream<'a>),
    /// The curve under solve projects; the discount and the foreign curve a
    /// non-deliverable conversion reads are fixed and passive.
    ProjectionUnder {
        discount: Upstream<'a>,
        foreign: Upstream<'a>,
    },
    /// The curve under solve is a cross-currency calibration instrument's **receive-leg
    /// collateral discount**; the pay leg's discount and both legs' projections
    /// are fixed and passive.
    CollateralUnder {
        pay_discount: Upstream<'a>,
        pay_projection: Upstream<'a>,
        /// `None` for a fixed receive leg, which projects nothing.
        recv_projection: Option<Upstream<'a>>,
        /// The two legs' projection indices, read off the calibration instruments, so the view
        /// can answer each leg's curve by the index it names.
        pay_index: Option<&'a str>,
        recv_index: Option<&'a str>,
    },
}

impl<'a> Form<'a> {
    /// The form with its held curves owned, as a refit keeps it.
    pub(super) fn owned(self) -> RefitForm {
        match self {
            Form::SelfDiscounting => RefitForm::SelfDiscounting,
            Form::ProjectionOver(discount) => RefitForm::ProjectionOver(discount.curve.clone()),
            Form::ProjectionUnder { discount, foreign } => RefitForm::ProjectionUnder {
                discount: Box::new(discount.curve.clone()),
                foreign: Box::new(foreign.curve.clone()),
            },
            Form::CollateralUnder {
                pay_discount,
                pay_projection,
                recv_projection,
                ..
            } => RefitForm::CollateralUnder {
                pay_discount: Box::new(pay_discount.curve.clone()),
                pay_projection: Box::new(pay_projection.curve.clone()),
                recv_projection: recv_projection.map(|c| Box::new(c.curve.clone())),
            },
        }
    }

    /// The form's fixed curves lifted into mode `R`, passive: they contribute
    /// no derivative to a Newton step or a Jacobian column.
    pub(super) fn lift<R: Scalar>(self) -> LiftedForm<'a, R> {
        self.lift_seeding(None, &[])
            .unwrap_or_else(|_| unreachable!("a passive lift substitutes nothing"))
    }

    /// Every fixed curve lifted passive, except the one in `slot`, lifted over
    /// `params` in place of its stored ones — the pass an upstream block seeds.
    /// With no slot it is [`lift`](Self::lift).
    pub(super) fn lift_seeding<'b, R: Scalar>(
        self,
        slot: Option<UpstreamSlot>,
        params: &'b [R],
    ) -> Result<LiftedForm<'b, R>, CalibrationError>
    where
        'a: 'b,
    {
        let pick = |want: UpstreamSlot, up: Upstream<'a>| -> Result<ResolvedCurve<'b, R>, _> {
            if slot == Some(want) {
                ResolvedCurve::substituted(up.curve, params).map_err(CalibrationError::from)
            } else {
                Ok(ResolvedCurve::lift(up.curve))
            }
        };
        Ok(match self {
            Form::SelfDiscounting => LiftedForm {
                fixed_discount: None,
                fixed_foreign: None,
                collateral: None,
            },
            Form::ProjectionOver(discount) => LiftedForm {
                fixed_discount: Some(pick(UpstreamSlot::Discount, discount)?),
                fixed_foreign: None,
                collateral: None,
            },
            Form::ProjectionUnder { discount, foreign } => LiftedForm {
                fixed_discount: Some(pick(UpstreamSlot::Discount, discount)?),
                fixed_foreign: Some(pick(UpstreamSlot::Foreign, foreign)?),
                collateral: None,
            },
            Form::CollateralUnder {
                pay_discount,
                pay_projection,
                recv_projection,
                pay_index,
                recv_index,
            } => LiftedForm {
                fixed_discount: None,
                fixed_foreign: None,
                collateral: Some(CollateralCurves {
                    pay_discount: pick(UpstreamSlot::PayDiscount, pay_discount)?,
                    pay_projection: pick(UpstreamSlot::PayProjection, pay_projection)?,
                    recv_projection: recv_projection
                        .map(|c| pick(UpstreamSlot::RecvProjection, c))
                        .transpose()?,
                    pay_index,
                    recv_index,
                }),
            },
        })
    }

    /// The curves this form holds fixed, each with the slot it occupies — the
    /// dependencies a ladder solved in it records.
    pub(super) fn upstreams(self) -> Vec<(UpstreamSlot, Upstream<'a>)> {
        match self {
            Form::SelfDiscounting => Vec::new(),
            Form::ProjectionOver(discount) => vec![(UpstreamSlot::Discount, discount)],
            Form::ProjectionUnder { discount, foreign } => vec![
                (UpstreamSlot::Discount, discount),
                (UpstreamSlot::Foreign, foreign),
            ],
            Form::CollateralUnder {
                pay_discount,
                pay_projection,
                recv_projection,
                ..
            } => {
                let mut out = vec![
                    (UpstreamSlot::PayDiscount, pay_discount),
                    (UpstreamSlot::PayProjection, pay_projection),
                ];
                if let Some(recv) = recv_projection {
                    out.push((UpstreamSlot::RecvProjection, recv));
                }
                out
            }
        }
    }

    /// Whether every projection a calibration instrument names is served by the one curve under
    /// solve — true of the single-curve forms, where a calibration instrument projecting two
    /// different indices is a shape the ladder refuses.
    pub(super) fn serves_one_projection(self) -> bool {
        !matches!(self, Form::CollateralUnder { .. })
    }
}

/// A [`Form`]'s fixed curves, lifted.
pub(super) struct LiftedForm<'a, R: Scalar> {
    pub(super) fixed_discount: Option<ResolvedCurve<'a, R>>,
    /// The foreign curve a projection-under form holds fixed.
    pub(super) fixed_foreign: Option<ResolvedCurve<'a, R>>,
    pub(super) collateral: Option<CollateralCurves<'a, R>>,
}

/// The fixed curves of a collateral ladder: the pay leg's discount and both
/// legs' projections.
pub(super) struct CollateralCurves<'a, R: Scalar> {
    pay_discount: ResolvedCurve<'a, R>,
    pay_projection: ResolvedCurve<'a, R>,
    recv_projection: Option<ResolvedCurve<'a, R>>,
    /// The indices the two projections serve, declared on the view so a leg
    /// finds its curve by name; `None` where the ladder holds no calibration instrument.
    pay_index: Option<&'a str>,
    recv_index: Option<&'a str>,
}

/// The view a calibration instrument is valued in, with `under_solve` in the role the ladder's
/// form gives it: the discount curve for a self-discounting solve, the
/// projection curve over a fixed discount otherwise.
///
/// Shared by the Newton step and the Jacobian assembly so the two cannot drift:
/// a Jacobian built in a view the solve did not use would describe a different
/// calibration than the one that produced the curve.
pub(super) fn view_over<'a, R: Scalar>(
    under_solve: ResolvedCurve<'a, R>,
    stores: &Stores<'a, R>,
) -> Result<PricingView<'a, R>, CalibrationError> {
    // One curve, one role per form. Single-curve forms: the discount (or the
    // primary projection over a fixed discount), and the second projection
    // either way — cloned into each rather than moved into one, because a
    // calibration instrument's two floating legs may both need it, and reached only by a calibration instrument
    // whose two projection keys are the same index (the guard in
    // `solve_ladder` refuses any other), so this is one index's curve in both
    // of a basis swap's legs. Collateral form: every rate role is fixed and
    // the curve under solve is the receive leg's discount.
    let (disc, fwd, second_fwd, foreign) = match (stores.collateral, stores.fixed_discount) {
        (Some(c), _) => (
            c.pay_discount.clone(),
            Some(c.pay_projection.clone()),
            c.recv_projection.clone(),
            Some(under_solve),
        ),
        (None, None) => (under_solve.clone(), None, Some(under_solve), None),
        (None, Some(fixed)) => (
            fixed.clone(),
            Some(under_solve.clone()),
            Some(under_solve),
            stores.fixed_foreign.cloned(),
        ),
    };
    // A ladder holds its curves directly rather than resolving them by key, so
    // the discount key is the unresolved one — see `unresolved_collateral`.
    // The single-curve forms declare no projection either, and the view then
    // answers every index with its first projection slot, which is the curve
    // under solve (or the discount curve, self-discounting). The collateral
    // form's two legs project off two different curves, so it declares both
    // indices and each leg finds its own by name.
    let mut factors = RiskFactors::discounted_by(crate::market::context::unresolved_collateral());
    if let Some(c) = stores.collateral {
        if let Some(pay) = c.pay_index {
            factors = factors.projecting(pay);
        }
        if let Some(recv) = c.recv_index {
            factors = factors.also_projecting(recv);
        }
    }
    Ok(PricingView::<R> {
        factors,
        as_of: disc.reference_date(),
        disc,
        fwd,
        credit: stores.credit.clone(),
        fixings: stores
            .fixings
            .view_with(stores.fixing_params)
            .map_err(PricingError::from)?,
        fx: stores
            .fx
            .view_with(stores.fx_params)
            .map_err(PricingError::from)?,
        hull_white: None,
        credit_intensity: None,
        credit_crisis: None,
        hull_white_foreign: None,
        cross_currency: None,
        foreign,
        foreign_basket: Vec::new(),
        fx_vol: None,
        swaption_vol: None,
        bond_yield_vol: None,
        cap_vol: None,
        credit_vol: None,
        yoy_vol: None,
        cpi_vol: None,
        future_price: None,
        equity_spots: Vec::new(),
        future_option_vol: None,
        equity_vol: None,
        repo: None,
        second_fwd,
        inflation: stores.inflation.clone(),
        base_correlation: stores.base_correlation.map(BaseCorrelation::view),
        basket: Vec::new(),
        repo_basket: Vec::new(),
        basket_correlation: None,
        cms_spread_correlation: None,
        recovery_floor: None,
        copula_dof: None,
        projection_basket: Vec::new(),
    })
}
