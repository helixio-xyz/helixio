//! The closed curve-family set, and its per-mode view.
//!
//! A generic `view::<R>()` cannot live on a trait object — a generic method is
//! not object-safe — so the families are enumerated. The set is closed in
//! practice anyway: every implementor is in-crate, and the Python surface cannot
//! expose a foreign Rust implementation.
//!
//! Closing it buys three things beyond the lift: `Clone`, `Debug` and
//! `PartialEq` derive, so no hand-written boxed-clone implementation is
//! needed; composed families become ordinary recursive values; and a
//! new family is a variant the compiler makes you handle everywhere.
//!
//! The set divides three ways. A **leaf** owns its parameters and answers on its
//! own — every spread is one, because a spread is calibrated, quoted and risked
//! as a curve in its own right. A **transform** has no meaning without something
//! to transform, so it carries its base. A **binary** family reads a base together
//! with market data of its own. A spread is composed onto a curve only at
//! resolution, so no stored family is the product of two curves.

use std::fmt;

use jiff::civil::Date;

use crate::statics::meetings::{KnotKind, MeetingId};

use super::binary::{FxImplied, FxImpliedView};
use super::discount::{CurveError, PiecewiseDiscount, PiecewiseView, Seedable, YieldCurve};
use super::flat::{FlatForward, FlatView};
use super::parametric::{
    CubicBSplines, CubicBSplinesView, ExponentialSplines, ExponentialSplinesView, NelsonSiegel,
    NelsonSiegelView, Svensson, SvenssonView,
};
use super::spread::{
    FlatSpread, FlatSpreadView, PiecewiseSpread, PiecewiseSpreadView, RepoSpread, RepoSpreadView,
};
use super::step::{StepForward, StepView};
use super::transform::{
    Rebased, RebasedView, Shocked, ShockedView, UltimateForward, UltimateForwardView,
};
use crate::core::scalar::Scalar;
use crate::curves::closed_set;
use crate::statics::daycounts::DayCountFraction;

/// What one free parameter of a curve *is*, for risk labelling.
///
/// The order a curve reports these in is exactly the order
/// [`Curve::view_with`] consumes a substituted vector and
/// [`Curve::view_seeded`] counts a flat index — one walk, so a risk row and a
/// seeded direction cannot come to mean different pillars.
///
/// This lives on the storage, never on the evaluation trait. A curve's job is to
/// answer what it is worth; what a risk ladder calls its parameters is the
/// lift's business.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParameterLabel {
    /// An ordinary dated pillar.
    Pillar(Date),
    /// A step-curve pillar anchored at a central-bank policy decision.
    Meeting(MeetingId),
    /// A step-curve pillar anchored at a turn-of-period jump.
    Turn(Date),
    /// A single undated level — a flat hazard, a quoted level with no pillar.
    Level,
    /// An FX spot owned by an implied curve.
    Spot,
}

/// A stored discount curve. Passive parameters, no AD state.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Curve {
    // --- leaves -----------------------------------------------------------
    /// Dated log-discount-factor pillars, read between them under the
    /// curve's interpolation scheme (log-linear by default).
    Piecewise(PiecewiseDiscount),
    /// Pillars carrying meeting and turn identity.
    Step(StepForward),
    /// One rate under one convention; no free parameters.
    Flat(FlatForward),
    /// A Nelson-Siegel shape: four free parameters, no pillars.
    ///
    /// A **smoother**, not a repricer — it will not reproduce the quotes it was
    /// fitted to, by design. Reach for a pillar family when exactness matters.
    NelsonSiegel(NelsonSiegel),
    /// A Svensson shape: six free parameters, nesting Nelson-Siegel.
    Svensson(Svensson),
    /// An exponential-splines shape: a normalised basis of decaying
    /// exponentials, `N + 1` free parameters.
    ///
    /// Alone among these it does not guarantee positive decreasing discount
    /// factors, so a fit of it is checked before it is returned.
    ExponentialSplines(ExponentialSplines),
    /// A cubic B-spline discount function on stated knots, `DF(0) = 1` by a
    /// pinned coefficient. Checked after a fit, as the exponential splines are.
    CubicBSplines(CubicBSplines),
    /// A constant spread, as a curve in its own right.
    FlatSpread(FlatSpread),
    /// A dated spread whose pillars are free parameters.
    PiecewiseSpread(PiecewiseSpread),
    /// A repo spread: simple spreads a desk marks, additive over a base the
    /// market declares — composed only when a repo key is resolved.
    RepoSpread(RepoSpread),
    // --- transforms -------------------------------------------------------
    /// A base under a named scenario perturbation.
    Shocked(Shocked),
    /// A base read forward from a later reference date.
    Rebased(Rebased),
    // --- binary -----------------------------------------------------------
    /// A foreign curve implied by FX forwards over a base funding curve.
    FxImplied(FxImplied),
    /// A supplied last liquid forward converging to an ultimate forward.
    UltimateForward(UltimateForward),
}

impl Curve {
    /// A flat curve: one continuously compounded zero rate on `day_count`,
    /// anchored at `reference`, its discount factor `exp(−rate · t)` with `t`
    /// measured on `day_count` — the Rust spelling of Python's
    /// `DiscountCurve.flat`. [`FlatForward::new`](super::flat::FlatForward::new)
    /// takes the full convention, for simple or periodic compounding.
    ///
    /// # Errors
    /// As [`FlatForward::new`](super::flat::FlatForward::new): a non-finite
    /// rate.
    pub fn flat(
        reference: Date,
        rate: f64,
        day_count: crate::statics::daycounts::DayCountFraction,
    ) -> Result<Self, CurveError> {
        use crate::statics::conventions::{Compounding, Frequency, RateConvention};
        // The frequency is unread under continuous compounding; stated so the
        // convention is whole.
        let convention = RateConvention::new(day_count, Compounding::Continuous, Frequency::Annual);
        Ok(Curve::Flat(FlatForward::new(reference, rate, convention)?))
    }

    /// A curve stated as continuously compounded zero rates on `day_count`,
    /// read linearly in the zero rate between nodes. Each node's discount factor is
    /// `exp(−r · t)`, `t` on `day_count` from `reference`.
    ///
    /// A node **on** `reference` states the rate the first segment starts
    /// from ([`AnchoredLinearZero`]); without one the first node's rate holds
    /// flat back to `reference` ([`LinearZero`]). The reading is linear in
    /// ACT/365 fixed time, which is linear in `day_count`'s time for every
    /// ACT/x count, and exact at the nodes for any count.
    ///
    /// [`AnchoredLinearZero`]: super::interp::Interpolation::AnchoredLinearZero
    /// [`LinearZero`]: super::interp::Interpolation::LinearZero
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for a node before `reference`, dates not
    /// strictly increasing, no node after `reference`,
    /// or a non-finite rate.
    pub fn from_zero_rates(
        reference: Date,
        nodes: &[(Date, f64)],
        day_count: crate::statics::daycounts::DayCountFraction,
    ) -> Result<Self, CurveError> {
        use super::discount::{year_fraction, year_fraction_under};
        use super::interp::Interpolation;
        let (anchor, pillars) = match nodes.first() {
            Some((d, r)) if *d == reference => (Some(*r), &nodes[1..]),
            _ => (None, nodes),
        };
        if let Some(r) = anchor
            && !r.is_finite()
        {
            return Err(CurveError::Malformed("a zero rate must be finite"));
        }
        let mut dfs = Vec::with_capacity(pillars.len());
        for (d, r) in pillars {
            if !r.is_finite() {
                return Err(CurveError::Malformed("a zero rate must be finite"));
            }
            dfs.push((
                *d,
                (-r * year_fraction_under(day_count, reference, *d)?).exp(),
            ));
        }
        let curve = PiecewiseDiscount::from_discount_factors(reference, &dfs)?
            .with_rate_day_count(day_count);
        let scheme = match (anchor, pillars.first()) {
            // The anchor moves onto the curve's ACT/365 measure by the first
            // node's ratio of the two times, constant for an ACT/x count.
            (Some(r), Some((d, _))) => Interpolation::AnchoredLinearZero {
                anchor: r * year_fraction_under(day_count, reference, *d)?
                    / year_fraction(reference, *d)?,
            },
            _ => Interpolation::LinearZero,
        };
        Ok(Curve::Piecewise(curve.with_interpolation(scheme)?))
    }

    /// This curve under a flat continuously compounded zero spread on
    /// `day_count`, measured from its own reference: `DF(t) = DF(t)·exp(−s·τ)`.
    /// A [`Shocked`] transform over a
    /// flat curve, labelled `zero_spread`.
    ///
    /// # Errors
    /// [`CurveError`] for a non-finite spread.
    pub fn with_zero_spread(
        self,
        spread: f64,
        day_count: crate::statics::daycounts::DayCountFraction,
    ) -> Result<Self, CurveError> {
        use super::discount::YieldCurve;
        let reference = YieldCurve::<f64>::reference_date(&self.view::<f64>());
        let shock = Curve::flat(reference, spread, day_count)?;
        Ok(Curve::Shocked(Shocked::new(self, shock, "zero_spread")))
    }

    /// This curve's discount factors times `spread`'s, a [`Shocked`]
    /// transform labelled `spread`. With a zero-rate curve as `spread` it adds
    /// that curve's zero rates on its day count; [`with_zero_spread`](Self::with_zero_spread) is the flat case.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if `spread` is anchored on another date.
    pub fn with_spread(self, spread: Curve) -> Result<Self, CurveError> {
        use super::discount::YieldCurve;
        if YieldCurve::<f64>::reference_date(&self.view::<f64>())
            != YieldCurve::<f64>::reference_date(&spread.view::<f64>())
        {
            return Err(CurveError::Malformed(
                "a spread curve must share the reference date of the curve it spreads",
            ));
        }
        Ok(Curve::Shocked(Shocked::new(self, spread, "spread")))
    }

    /// This curve read forward from `reference`: its discount factor over its
    /// own there, a [`Rebased`] transform.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for a `reference` before this curve's own.
    pub fn rebased(self, reference: Date) -> Result<Self, CurveError> {
        Ok(Curve::Rebased(Rebased::new(self, reference)?))
    }

    /// Keep base discounts through `cutoff`, then use the instantaneous forward
    /// U + (L − U) exp(−alpha x) for x ACT/365F years past cutoff.
    /// Both forwards are annual continuous rates. A supplied L different from
    /// the left forward creates a jump in the forward, never in the discount.
    /// Zero alpha holds L forever. Lift order is L, U, alpha, then the base.
    ///
    /// # Errors
    /// Rejects nonfinite assumptions, negative speed and an invalid cutoff.
    pub fn with_ultimate_forward(
        self,
        cutoff: Date,
        last_liquid: f64,
        ultimate: f64,
        alpha: f64,
    ) -> Result<Self, CurveError> {
        for (value, name) in [
            (last_liquid, "last liquid forward"),
            (ultimate, "ultimate forward"),
            (alpha, "convergence speed"),
        ] {
            super::discount::require_finite(value, name, Some(cutoff))?;
        }
        if alpha < 0.0 {
            return Err(CurveError::Malformed(
                "convergence speed alpha must be nonnegative",
            ));
        }
        let anchor = self.view::<f64>().log_discount(cutoff)?;
        super::discount::require_finite(anchor, "cutoff log discount", Some(cutoff))?;
        Ok(Self::UltimateForward(UltimateForward {
            base: Box::new(self),
            cutoff,
            assumptions: [last_liquid, ultimate, alpha],
        }))
    }

    /// Every date this curve's forward can change at: the pillars of each
    /// dated leaf it is built from, through every transform and binary, in
    /// order. Between two consecutive nodes a curve read log-linearly carries
    /// one flat forward, which is what an integral closed-form on flat
    /// intervals — the ISDA CDS protection and accrual integrals — needs its
    /// grid to respect. Smooth families have none; a node too many costs
    /// nothing (a flat interval split in two integrates to the same value), a
    /// node missing averages two forwards.
    #[must_use]
    pub fn node_dates(&self) -> Vec<jiff::civil::Date> {
        let mut out: Vec<jiff::civil::Date> = match self {
            Curve::UltimateForward(c) => vec![c.cutoff],
            Curve::Piecewise(c) => c.pillar_dates().to_vec(),
            Curve::Step(c) => c.pillar_dates().to_vec(),
            Curve::PiecewiseSpread(c) => c.pillar_dates().to_vec(),
            Curve::RepoSpread(c) => c.pillar_dates().to_vec(),
            _ => Vec::new(),
        };
        for part in Family::parts(self) {
            out.extend(part.node_dates());
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

// The lifts and the `Family` forwards, from the one variant list.
closed_set!(Curve => CurveView {
    Piecewise,
    Step,
    Flat,
    NelsonSiegel,
    Svensson,
    ExponentialSplines,
    CubicBSplines,
    FlatSpread,
    PiecewiseSpread,
    RepoSpread,
    Shocked,
    Rebased,
    FxImplied,
    UltimateForward,
});

/// The mode lift every closed family set provides: a view type per mode, and
/// the three ways of producing one.
///
/// Implemented for each set by the crate-private `closed_set!` macro, which
/// forwards to the inherent lifts it generates. Not object-safe — `view`
/// is generic over the mode — which is why the sets are closed enums rather
/// than trait objects, and why this is a bound for generic code rather than a
/// `dyn` vocabulary.
pub trait Lift: Sized {
    /// This family lifted into mode `R`, borrowing the storage for `'a`.
    type View<'a, R: Scalar>
    where
        Self: 'a;

    /// This family lifted into mode `R`.
    fn view<R: Scalar>(&self) -> Self::View<'_, R>;

    /// One step of a substituted walk: this family takes its own parameters
    /// off the front of `rest`, then its parts take theirs, in
    /// [`parameter_owners`](Family::parameter_owners) order.
    fn view_with_slice<'a, R: Scalar>(&'a self, rest: &mut &'a [R]) -> Self::View<'a, R>;

    /// One step of a seeded walk: this family consumes the seed if it falls
    /// among its own parameters, and passes it on to its parts otherwise.
    fn view_seeding<R: Scalar + Seedable>(&self, seed: &mut Option<usize>) -> Self::View<'_, R>;
}

/// The parameter discipline every closed family set shares.
///
/// A set states four facts per variant — the parameters it owns *directly*,
/// the families it *reads*, the labels of its own parameters, and its own
/// reason for refusing adjoints — and inherits everything that follows from
/// them: the count, the owner walk, the labels in lift order, the composed
/// refusal, and the checked substituted and seeded lifts. One definition of
/// each walk, so no set can count, flatten or label its parameters
/// differently from another.
///
/// This is the *storage and lift* discipline only — what the survival module
/// calls "the same discipline as the discount side". Each set keeps its own
/// evaluation trait and vocabulary: a survival curve answers survival
/// probabilities and a discount curve answers discount factors, and nothing
/// here asks one to answer the other.
///
/// Every method is also available inherently on each set, so a caller needs
/// no import; the trait is the bound generic code names.
pub trait Family: Lift + Clone + fmt::Debug + PartialEq {
    /// The free parameters this family owns *directly*.
    ///
    /// A pure rebase owns none: its parameters belong to the curve it reads,
    /// which reports its own on its own risk axis. Flattening them here would
    /// merge two axes that a risk ladder must keep apart. A family may be
    /// both — read a base *and* own a parameter — as [`Curve::FxImplied`] does.
    fn parameters(&self) -> &[f64];

    /// Every family this one reads, in evaluation order. A leaf reads none.
    ///
    /// This is how a risk lift walks a composition to find the
    /// parameter-owning leaves without each family reimplementing the walk.
    fn parts(&self) -> Vec<&Self>;

    /// The labels for the parameters this family owns *directly*, in the order
    /// [`parameters`](Self::parameters) reports them.
    fn own_labels(&self) -> Vec<ParameterLabel>;

    /// Why this family *itself* cannot report correct parameter sensitivities,
    /// if it cannot — its own scheme only, not its parts'.
    fn own_refusal(&self) -> Option<&'static str>;

    /// This family lifted into mode `R` over `params`, in place of its stored
    /// ones.
    ///
    /// `params` is one flat vector over every free parameter reachable, in
    /// [`parameter_owners`](Self::parameter_owners) order, exactly as a seeded
    /// index counts. The view **borrows** it at every depth, so substituting
    /// costs no allocation, and the stored family is not touched: a
    /// reverse-mode risk pass registers one vector of tape handles, hands it
    /// here, and reads its adjoints back afterwards. There is no shadow copy to
    /// keep in step and no AD state to clear afterwards.
    ///
    /// # Errors
    /// [`CurveError::ParameterCountMismatch`] if `params` is not exactly as long
    /// as this family's free parameter vector.
    fn view_with<'a, R: Scalar>(
        &'a self,
        params: &'a [R],
    ) -> Result<Self::View<'a, R>, CurveError> {
        let expected = self.parameter_count();
        if params.len() != expected {
            return Err(CurveError::ParameterCountMismatch {
                expected,
                given: params.len(),
            });
        }
        let mut rest = params;
        Ok(self.view_with_slice(&mut rest))
    }

    /// This family lifted into forward mode with parameter `index` carrying a
    /// unit derivative and every other a zero derivative.
    ///
    /// `index` is a single flat index over every free parameter reachable from
    /// this family, in the order [`parameter_owners`](Self::parameter_owners)
    /// reports them — so a composition is addressed as one parameter vector
    /// rather than by naming a leaf and an offset into it. That is the shape the
    /// sequential calibration solve wants: one input, one output, one forward
    /// pass, and `.first_derivative()` read straight off the result. No tape, no
    /// reverse sweep.
    ///
    /// # Errors
    /// [`CurveError::NoSuchParameter`] if `index` is past the last free
    /// parameter.
    fn view_seeded<R: Scalar + Seedable>(
        &self,
        index: usize,
    ) -> Result<Self::View<'_, R>, CurveError> {
        let count = self.parameter_count();
        if index >= count {
            return Err(CurveError::NoSuchParameter { index, count });
        }
        Ok(self.view_seeding(&mut Some(index)))
    }

    /// Every free parameter reachable from this family, counted once.
    ///
    /// A recursive sum, not a collected owner list: this runs per curve per
    /// trade on the value-only path (`view_with` length-checks with it), so it
    /// must not allocate for a leaf.
    fn parameter_count(&self) -> usize {
        self.parameters().len()
            + self
                .parts()
                .into_iter()
                .map(Self::parameter_count)
                .sum::<usize>()
    }

    /// Visits every parameter-owning family reachable from this one, in
    /// [`parameter_owners`](Self::parameter_owners) order, without collecting
    /// them. The lift flattens parameters through this so a market of leaves
    /// allocates one vector, not one per curve.
    fn for_each_owner<'a>(&'a self, f: &mut dyn FnMut(&'a Self)) {
        let parts = self.parts();
        if parts.is_empty() {
            f(self);
            return;
        }
        if !self.parameters().is_empty() {
            f(self);
        }
        for part in parts {
            part.for_each_owner(f);
        }
    }

    /// Every parameter-owning family reachable from this one, depth first,
    /// including this one.
    ///
    /// Owning parameters and reading other families are independent — an
    /// [`FxImplied`] does both — so a family reports itself when it owns
    /// parameters and still recurses into what it reads. A family that owns
    /// none and reads none is a degenerate leaf and reports itself, so the walk
    /// never silently drops a family.
    fn parameter_owners(&self) -> Vec<&Self> {
        let parts = self.parts();
        if parts.is_empty() {
            return vec![self];
        }
        let mut out = Vec::new();
        if !self.parameters().is_empty() {
            out.push(self);
        }
        out.extend(parts.into_iter().flat_map(Self::parameter_owners));
        out
    }

    /// What each free parameter reachable from this family is, in the same
    /// order [`view_with`](Self::view_with) consumes them.
    ///
    /// One walk drives the substituted lift, the seeded lift and this, so a
    /// risk row cannot be labelled with a pillar the lift installed somewhere
    /// else. The length is [`parameter_count`](Self::parameter_count) by
    /// construction, and a test asserts it for every family of every set.
    fn parameter_labels(&self) -> Vec<ParameterLabel> {
        self.parameter_owners()
            .iter()
            .flat_map(|c| c.own_labels())
            .collect()
    }

    /// Why this family cannot report correct parameter sensitivities, if it
    /// cannot.
    ///
    /// `None` means every scheme reachable from here records exact adjoints,
    /// which is what every family answers today. `Some(reason)` means a risk
    /// read-back must fail loud with that reason rather than return numbers
    /// whose sign is not justified — a judgement each scheme makes, asked
    /// here of the whole composition, because a composed curve is no more
    /// differentiable than the least differentiable curve it reads.
    fn adjoint_refusal(&self) -> Option<&'static str> {
        if let Some(reason) = self.own_refusal() {
            return Some(reason);
        }
        self.parts().into_iter().find_map(Self::adjoint_refusal)
    }
}

impl Family for Curve {
    fn parameters(&self) -> &[f64] {
        match self {
            Curve::Piecewise(c) => c.parameters(),
            Curve::Step(c) => c.parameters(),
            Curve::Flat(c) => c.parameters(),
            Curve::NelsonSiegel(c) => c.parameters(),
            Curve::Svensson(c) => c.parameters(),
            Curve::ExponentialSplines(c) => c.parameters(),
            Curve::CubicBSplines(c) => c.parameters(),
            Curve::FlatSpread(c) => c.parameters(),
            Curve::PiecewiseSpread(c) => c.parameters(),
            Curve::RepoSpread(c) => c.parameters(),
            Curve::UltimateForward(c) => &c.assumptions,
            Curve::FxImplied(c) => c.parameters(),
            Curve::Shocked(_) | Curve::Rebased(_) => &[],
        }
    }

    fn parts(&self) -> Vec<&Curve> {
        match self {
            Curve::Piecewise(_)
            | Curve::Step(_)
            | Curve::Flat(_)
            | Curve::NelsonSiegel(_)
            | Curve::Svensson(_)
            | Curve::ExponentialSplines(_)
            | Curve::CubicBSplines(_)
            | Curve::FlatSpread(_)
            | Curve::PiecewiseSpread(_)
            | Curve::RepoSpread(_) => Vec::new(),
            Curve::Shocked(c) => vec![c.base()],
            Curve::Rebased(c) => vec![c.base()],
            Curve::UltimateForward(c) => vec![&c.base],
            Curve::FxImplied(c) => vec![c.base()],
        }
    }

    fn own_labels(&self) -> Vec<ParameterLabel> {
        match self {
            Curve::Piecewise(c) => dated(c.pillar_dates()),
            Curve::Step(c) => c
                .knot_kinds()
                .iter()
                .zip(c.pillar_dates())
                .map(|(kind, date)| match kind {
                    KnotKind::Meeting(m) => ParameterLabel::Meeting(m.clone()),
                    KnotKind::Turn(d) => ParameterLabel::Turn(*d),
                    KnotKind::Anonymous => ParameterLabel::Pillar(*date),
                })
                .collect(),
            Curve::PiecewiseSpread(c) => dated(c.pillar_dates()),
            Curve::RepoSpread(c) => dated(c.pillar_dates()),
            Curve::UltimateForward(_) => vec![ParameterLabel::Level; 3],
            Curve::FxImplied(_) => vec![ParameterLabel::Spot],
            // Undated coefficients. Each is `Level`, and the risk key's
            // `node_index` — assigned by position — is what tells β₀ from β₂.
            // A named-coefficient label would read better in a report and would
            // cost two public vocabularies a variant each, for a name a caller
            // can get from the form.
            Curve::NelsonSiegel(c) => vec![ParameterLabel::Level; c.parameters().len()],
            Curve::Svensson(c) => vec![ParameterLabel::Level; c.parameters().len()],
            Curve::ExponentialSplines(c) => vec![ParameterLabel::Level; c.parameters().len()],
            Curve::CubicBSplines(c) => vec![ParameterLabel::Level; c.parameters().len()],
            // Families owning no free parameters: a flat curve's rate and a
            // declared spread are exogenous, and a shock owns nothing at all.
            Curve::Flat(_) | Curve::FlatSpread(_) | Curve::Shocked(_) | Curve::Rebased(_) => {
                Vec::new()
            }
        }
    }

    /// Only an interpolation scheme can refuse: the two dated-pillar families
    /// ask theirs, and every other family records exact adjoints in what it
    /// stores. No scheme currently refuses, so this is `None` throughout.
    fn own_refusal(&self) -> Option<&'static str> {
        match self {
            // The curve composes its own, since it may read under two schemes.
            Curve::Piecewise(c) => c.adjoint_refusal(),
            Curve::Step(c) => c.interpolation().adjoint_refusal(),
            _ => None,
        }
    }
}

/// Every date in `dates` as an ordinary pillar.
fn dated(dates: &[Date]) -> Vec<ParameterLabel> {
    dates.iter().copied().map(ParameterLabel::Pillar).collect()
}

/// The structural invariants every family of every set satisfies — the proof
/// that generic code over [`Family`] compiles and runs for all three sets, and
/// the checks each set's tests share rather than copy.
#[cfg(test)]
pub(crate) fn assert_family_invariants<F: Family>(f: &F) {
    use crate::qad::FirstOrderForward;

    let count = f.parameter_count();
    assert_eq!(
        f.parameter_labels().len(),
        count,
        "{f:?}: labels and parameter count disagree"
    );
    let owned: usize = f
        .parameter_owners()
        .iter()
        .map(|o| o.parameters().len())
        .sum();
    assert_eq!(owned, count, "{f:?}: owners' parameters and count disagree");
    if count > 0 {
        let short = vec![0.0_f64; count - 1];
        assert!(
            matches!(
                f.view_with(&short).err(),
                Some(CurveError::ParameterCountMismatch { .. })
            ),
            "{f:?}: a short substitution was not reported"
        );
    }
    assert_eq!(
        f.view_seeded::<FirstOrderForward<f64>>(count).err(),
        Some(CurveError::NoSuchParameter {
            index: count,
            count
        }),
        "{f:?}: a seed past the last parameter was not reported"
    );
}

/// A [`Curve`] lifted into one pricing mode.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum CurveView<'a, R: Scalar> {
    /// See [`Curve::Piecewise`].
    Piecewise(PiecewiseView<'a, R>),
    /// See [`Curve::Step`].
    Step(StepView<'a, R>),
    /// See [`Curve::Flat`].
    Flat(FlatView<'a, R>),
    /// See [`Curve::NelsonSiegel`].
    NelsonSiegel(NelsonSiegelView<'a, R>),
    /// See [`Curve::Svensson`].
    Svensson(SvenssonView<'a, R>),
    /// See [`Curve::ExponentialSplines`].
    ExponentialSplines(ExponentialSplinesView<'a, R>),
    /// See [`Curve::CubicBSplines`].
    CubicBSplines(CubicBSplinesView<'a, R>),
    /// See [`Curve::FlatSpread`].
    FlatSpread(FlatSpreadView<'a, R>),
    /// See [`Curve::PiecewiseSpread`].
    PiecewiseSpread(PiecewiseSpreadView<'a, R>),
    /// See [`Curve::RepoSpread`].
    RepoSpread(RepoSpreadView<'a, R>),
    /// See [`Curve::Shocked`].
    Shocked(ShockedView<'a, R>),
    /// See [`Curve::Rebased`].
    Rebased(RebasedView<'a, R>),
    /// See [`Curve::FxImplied`].
    FxImplied(FxImpliedView<'a, R>),
    /// See [`Curve::UltimateForward`].
    UltimateForward(UltimateForwardView<'a, R>),
}

/// Dispatch one `YieldCurve` method across every variant.
macro_rules! dispatch {
    ($self:ident, $m:ident $(, $a:ident)*) => {
        match $self {
            CurveView::Piecewise(v) => v.$m($($a),*),
            CurveView::Step(v) => v.$m($($a),*),
            CurveView::Flat(v) => v.$m($($a),*),
            CurveView::NelsonSiegel(v) => v.$m($($a),*),
            CurveView::Svensson(v) => v.$m($($a),*),
            CurveView::ExponentialSplines(v) => v.$m($($a),*),
            CurveView::CubicBSplines(v) => v.$m($($a),*),
            CurveView::FlatSpread(v) => v.$m($($a),*),
            CurveView::PiecewiseSpread(v) => v.$m($($a),*),
            CurveView::RepoSpread(v) => v.$m($($a),*),
            CurveView::Shocked(v) => v.$m($($a),*),
            CurveView::Rebased(v) => v.$m($($a),*),
            CurveView::UltimateForward(v) => v.$m($($a),*),
            CurveView::FxImplied(v) => v.$m($($a),*),
        }
    };
}

impl<R: Scalar> YieldCurve<R> for CurveView<'_, R> {
    fn reference_date(&self) -> Date {
        dispatch!(self, reference_date)
    }
    fn discount(&self, date: Date) -> Result<R, CurveError> {
        dispatch!(self, discount, date)
    }
    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        dispatch!(self, log_discount, date)
    }
    fn discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        dispatch!(self, discount_at_ordinal, ordinal)
    }
    fn log_discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        dispatch!(self, log_discount_at_ordinal, ordinal)
    }
    fn rate_day_count(&self) -> DayCountFraction {
        dispatch!(self, rate_day_count)
    }
    fn zero_rate(&self, date: Date) -> Result<R, CurveError> {
        dispatch!(self, zero_rate, date)
    }
    fn forward_rate(&self, start: Date, end: Date) -> Result<R, CurveError> {
        dispatch!(self, forward_rate, start, end)
    }
}

#[cfg(test)]
mod tests {
    use super::{Curve, CurveView};
    use crate::curves::binary::FxImplied;
    use crate::curves::discount::{CurveError, PiecewiseDiscount, YieldCurve};
    use crate::curves::flat::FlatForward;
    use crate::curves::interp::Interpolation;
    use crate::curves::spread::{FlatSpread, PiecewiseSpread, RepoSpread};
    use crate::curves::step::StepForward;
    use crate::curves::transform::Shocked;
    use crate::qad::{Adjoint, FirstOrderForward, SecondOrderForward, Tape};
    use crate::statics::conventions::{Compounding, Frequency, RateConvention};
    use crate::statics::daycounts::DayCountFraction;
    use crate::statics::meetings::KnotKind;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }
    fn r() -> Date {
        d(2026, 1, 1)
    }

    fn piecewise() -> Curve {
        Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(
                r(),
                &[(d(2027, 1, 1), 0.97), (d(2031, 1, 1), 0.84)],
            )
            .expect("well formed"),
        )
    }
    fn flat() -> Curve {
        Curve::Flat(
            FlatForward::new(
                r(),
                0.03,
                RateConvention::new(
                    DayCountFraction::Act365Fixed,
                    Compounding::Continuous,
                    Frequency::Annual,
                ),
            )
            .expect("well formed"),
        )
    }
    fn step() -> Curve {
        Curve::Step(
            StepForward::from_discount_factors(
                r(),
                &[
                    (d(2026, 3, 18), KnotKind::Anonymous),
                    (d(2026, 6, 17), KnotKind::Turn(d(2026, 6, 17))),
                ],
                &[0.9925, 0.9860],
            )
            .expect("well formed"),
        )
    }
    /// A stack over a backward-flat base inherits the fixed anchor:
    /// the base, a shock over it, and an FX-implied curve built on it all
    /// discount to exactly 1 at their reference dates.
    #[test]
    fn a_stack_over_a_backward_flat_base_keeps_the_anchor() {
        let base = || {
            Curve::Piecewise(
                PiecewiseDiscount::from_discount_factors(
                    r(),
                    &[(d(2027, 1, 1), 0.97), (d(2031, 1, 1), 0.84)],
                )
                .expect("well formed")
                .with_interpolation(Interpolation::BackwardFlat)
                .expect("backward flat carries no parameters"),
            )
        };
        let anchored = |c: &Curve| {
            let at = c.view::<f64>().reference_date();
            c.view::<f64>().discount(at).expect("prices")
        };

        assert_eq!(anchored(&base()), 1.0, "the base lost its anchor");
        let shocked = Curve::Shocked(Shocked::new(base(), flat_spread(0.004), "PARALLEL_40BP"));
        assert_eq!(anchored(&shocked), 1.0, "the shock lost the anchor");
        let implied = Curve::FxImplied(
            FxImplied::new(base(), 1.08, r(), &[(d(2027, 1, 1), 1.10)]).expect("well formed"),
        );
        assert_eq!(
            anchored(&implied),
            1.0,
            "the FX-implied curve lost its anchor"
        );
    }

    /// The ordinal entries answer exactly what the date entries answer, for
    /// every family that overrides them and every one that does not: same
    /// bits in the value, and the same refusal before the reference date.
    #[test]
    fn the_ordinal_reads_are_the_date_reads() {
        let curves = [
            piecewise(),
            step(),
            flat(),
            flat_spread(0.004),
            dated_spread(),
            repo(DayCountFraction::Act360),
            piecewise()
                .with_ultimate_forward(d(2028, 1, 1), 0.025, 0.04, 0.25)
                .unwrap(),
            fx_implied(),
            Curve::Shocked(Shocked::new(step(), dated_spread(), "STEP_OVER_SPREAD")),
        ];
        let dates = [
            d(2025, 12, 31),
            r(),
            d(2026, 1, 2),
            d(2026, 3, 18),
            d(2026, 5, 9),
            d(2026, 6, 17),
            d(2027, 1, 1),
            d(2029, 7, 4),
            d(2033, 1, 1),
            d(2040, 2, 29),
        ];
        for curve in &curves {
            let view = curve.view::<f64>();
            for date in dates {
                let ordinal = crate::dates::ordinal(date);
                let bits = |r: Result<f64, CurveError>| r.map(f64::to_bits);
                assert_eq!(
                    bits(view.discount_at_ordinal(ordinal)),
                    bits(view.discount(date)),
                    "{curve:?} discount at {date}"
                );
                assert_eq!(
                    bits(view.log_discount_at_ordinal(ordinal)),
                    bits(view.log_discount(date)),
                    "{curve:?} log discount at {date}"
                );
            }
        }
    }

    fn flat_spread(s: f64) -> Curve {
        Curve::FlatSpread(FlatSpread::new(r(), s).expect("well formed"))
    }
    fn dated_spread() -> Curve {
        Curve::PiecewiseSpread(
            PiecewiseSpread::new(r(), &[(d(2028, 1, 1), 0.004), (d(2033, 1, 1), 0.009)])
                .expect("well formed"),
        )
    }

    fn repo(basis: DayCountFraction) -> Curve {
        Curve::RepoSpread(
            RepoSpread::new(
                r(),
                &[(d(2026, 4, 1), -0.0050), (d(2027, 1, 1), -0.0220)],
                basis,
            )
            .expect("well formed"),
        )
    }
    fn fx_implied() -> Curve {
        Curve::FxImplied(
            FxImplied::new(
                piecewise(),
                34.0,
                r(),
                &[(d(2027, 1, 1), 38.5), (d(2028, 1, 1), 43.0)],
            )
            .expect("well formed"),
        )
    }

    // --- parameter-addressed builders ------------------------------------
    //
    // Each builds one family from a flat parameter vector laid out in exactly
    // the order `parameter_owners` reports — which is what a seeded index means,
    // so writing them out is itself the statement of that contract.

    fn piecewise_from(log_dfs: &[f64]) -> Curve {
        let dates = [d(2027, 1, 1), d(2031, 1, 1)];
        let pillars: Vec<(Date, f64)> = dates
            .iter()
            .zip(log_dfs)
            .map(|(dt, y)| (*dt, y.exp()))
            .collect();
        Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(r(), &pillars).expect("well formed"),
        )
    }
    fn step_from(log_dfs: &[f64]) -> Curve {
        Curve::Step(
            StepForward::from_discount_factors(
                r(),
                &[
                    (d(2026, 3, 18), KnotKind::Anonymous),
                    (d(2026, 6, 17), KnotKind::Turn(d(2026, 6, 17))),
                ],
                &log_dfs.iter().map(|y| y.exp()).collect::<Vec<_>>(),
            )
            .expect("well formed"),
        )
    }
    fn dated_spread_from(spreads: &[f64]) -> Curve {
        Curve::PiecewiseSpread(
            PiecewiseSpread::new(
                r(),
                &[(d(2028, 1, 1), spreads[0]), (d(2033, 1, 1), spreads[1])],
            )
            .expect("well formed"),
        )
    }
    fn repo_from(spreads: &[f64], basis: DayCountFraction) -> Curve {
        Curve::RepoSpread(
            RepoSpread::new(
                r(),
                &[(d(2026, 4, 1), spreads[0]), (d(2027, 1, 1), spreads[1])],
                basis,
            )
            .expect("well formed"),
        )
    }
    fn fx_implied_from(params: &[f64]) -> Curve {
        // Spot first, then the base's pillars: this family owns a parameter and
        // reads a curve, and it consumes its own before recursing.
        Curve::FxImplied(
            FxImplied::new(
                piecewise_from(&params[1..]),
                params[0],
                r(),
                &[(d(2027, 1, 1), 38.5), (d(2028, 1, 1), 43.0)],
            )
            .expect("well formed"),
        )
    }

    const PW: [f64; 2] = [-0.030_459_207_484_708_574, -0.174_353_387_144_777_8];
    const STEP: [f64; 2] = [-0.007_527_9, -0.014_098_5];
    const SPREAD: [f64; 2] = [0.004, 0.009];
    const REPO: [f64; 2] = [-0.0050, -0.0220];

    /// Every family that owns a parameter, or reads a curve that does, built
    /// from one flat parameter vector.
    #[allow(clippy::type_complexity)]
    fn parameterized_families() -> Vec<(&'static str, Box<dyn Fn(&[f64]) -> Curve>, Vec<f64>)> {
        let cat = |a: &[f64], b: &[f64]| -> Vec<f64> { a.iter().chain(b).copied().collect() };
        vec![
            (
                "piecewise",
                Box::new(|p: &[f64]| piecewise_from(p)) as Box<dyn Fn(&[f64]) -> Curve>,
                PW.to_vec(),
            ),
            ("step", Box::new(step_from), STEP.to_vec()),
            ("dated spread", Box::new(dated_spread_from), SPREAD.to_vec()),
            (
                "repo spread, act/360",
                Box::new(|p| repo_from(p, DayCountFraction::Act360)),
                REPO.to_vec(),
            ),
            (
                "repo spread, act/365f",
                Box::new(|p| repo_from(p, DayCountFraction::Act365Fixed)),
                REPO.to_vec(),
            ),
            (
                "shocked",
                Box::new(|p| {
                    Curve::Shocked(Shocked::new(
                        piecewise_from(p),
                        flat_spread(0.002),
                        "PARALLEL_20BP",
                    ))
                }),
                PW.to_vec(),
            ),
            // Two parameter owners in one curve: the FX-implied curve's spot,
            // then its base's pillars. No composite can put a part
            // that owns nothing ahead of one that does (a shock does not walk
            // into its shock curve, and the FX-implied curve seeds its own spot
            // first), so a parameterless leaf's no-op seeded lift is held by
            // `a_seed_past_the_last_parameter_is_reported` on a flat leaf instead.
            (
                "ultimate forward",
                Box::new(|p| {
                    piecewise_from(&p[3..])
                        .with_ultimate_forward(d(2028, 1, 1), p[0], p[1], p[2])
                        .unwrap()
                }),
                cat(&[0.025, 0.04, 0.25], &PW),
            ),
            ("fx implied", Box::new(fx_implied_from), cat(&[34.0], &PW)),
        ]
    }

    /// Every family, so a new variant that is not exercised is visible.
    fn every_family() -> Vec<Curve> {
        vec![
            piecewise(),
            step(),
            flat(),
            flat_spread(0.01),
            dated_spread(),
            repo(DayCountFraction::Act360),
            repo(DayCountFraction::Act365Fixed),
            Curve::Shocked(Shocked::new(
                piecewise(),
                flat_spread(0.002),
                "PARALLEL_20BP",
            )),
            piecewise().rebased(d(2026, 6, 1)).expect("forward"),
            fx_implied(),
            piecewise()
                .with_ultimate_forward(d(2028, 7, 1), -0.01, 0.035, 0.2)
                .expect("a terminal forward"),
            Curve::NelsonSiegel(
                crate::curves::parametric::NelsonSiegel::new(r(), 0.04, -0.01, 0.005, 2.0)
                    .expect("well formed"),
            ),
            Curve::Svensson(
                crate::curves::parametric::Svensson::new(r(), 0.04, -0.01, 0.005, 0.002, 2.0, 6.0)
                    .expect("well formed"),
            ),
            Curve::ExponentialSplines(
                crate::curves::parametric::ExponentialSplines::new(r(), &[0.7, 0.3], 0.15)
                    .expect("well formed"),
            ),
            Curve::CubicBSplines(
                crate::curves::parametric::CubicBSplines::new(
                    r(),
                    &[
                        -30.0, -20.0, 0.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 40.0, 50.0,
                    ],
                    &[0.7, 1.3, 0.9, 0.4, 0.2, 0.1],
                )
                .expect("well formed"),
            ),
        ]
    }

    #[test]
    fn terminal_forward_keeps_the_anchor_and_converges() {
        let cutoff = d(2028, 7, 1);
        let base = piecewise();
        let anchor = base.view::<f64>().discount(cutoff).unwrap();
        for (l, u, a) in [
            (-0.01, 0.035, 0.2),
            (0.02, 0.02, 1.0),
            (-0.01, 0.03, 0.0),
            (-0.01, 0.03, 1e-15),
        ] {
            let curve = base.clone().with_ultimate_forward(cutoff, l, u, a).unwrap();
            assert!(curve.node_dates().contains(&cutoff));
            let v = curve.view::<f64>();
            for date in [r(), d(2027, 5, 1), cutoff] {
                assert_eq!(v.discount(date), base.view::<f64>().discount(date));
            }
            let next = cutoff.tomorrow().unwrap();
            let expected = if a == 0.0 {
                l / 365.0
            } else {
                u / 365.0 - (l - u) * (-a / 365.0).exp_m1() / a
            };
            assert!((v.discount(next).unwrap() - anchor * (-expected).exp()).abs() < 1e-14);
            let far = d(2228, 7, 1);
            let f = v.forward_rate(far, d(2229, 7, 1)).unwrap();
            assert!((f - if a < 1e-12 { l } else { u }).abs() < 1e-11);
            #[cfg(feature = "serde")]
            assert_eq!(
                crate::persist::from_bytes::<Curve>(&crate::persist::to_bytes(&curve).unwrap())
                    .unwrap(),
                curve
            );
        }
        for (l, u, a) in [
            (f64::NAN, 0.03, 0.1),
            (0.02, f64::INFINITY, 0.1),
            (0.02, 0.03, -0.1),
            (0.02, 0.03, f64::NAN),
        ] {
            assert!(base.clone().with_ultimate_forward(cutoff, l, u, a).is_err());
        }
        assert!(
            base.with_ultimate_forward(d(2025, 1, 1), 0.02, 0.03, 0.1)
                .is_err()
        );
    }

    /// A rebased curve: one at its new reference, the base's
    /// ratio beyond it, the base's pillars its parameters, and no going back.
    #[test]
    fn a_rebased_curve_reads_the_base_forward() {
        use crate::curves::discount::YieldCurve;
        let on = d(2026, 6, 1);
        let base = piecewise();
        let rebased = base.clone().rebased(on).expect("forward");
        let (b, v) = (base.view::<f64>(), rebased.view::<f64>());
        assert_eq!(v.reference_date(), on);
        assert_eq!(v.discount(on).expect("prices"), 1.0);
        let at = d(2029, 3, 1);
        let expected = b.discount(at).expect("prices") / b.discount(on).expect("prices");
        assert!((v.discount(at).expect("prices") - expected).abs() < 1e-15);
        assert_eq!(rebased.parameter_count(), base.parameter_count());
        assert!(base.rebased(d(2020, 1, 1)).is_err());
    }

    /// The invariants shared with the other sets, through the one generic
    /// check — which is also the proof that `Family` is usable as a bound.
    #[test]
    fn every_family_satisfies_the_shared_invariants() {
        for c in every_family() {
            super::assert_family_invariants(&c);
        }
    }

    #[test]
    fn every_family_evaluates_in_the_passive_mode() {
        for c in every_family() {
            let df: f64 = c.view::<f64>().discount(d(2029, 6, 1)).expect("prices");
            assert!(df.is_finite() && df > 0.0, "{c:?} gave DF {df}");
        }
        // A continuously-compounded flat curve reproduces its own rate.
        let z: f64 = flat()
            .view::<f64>()
            .zero_rate(d(2029, 1, 1))
            .expect("rates");
        assert!((z - 0.03).abs() < 1e-12, "flat zero rate {z}");
    }

    #[test]
    fn every_family_reports_a_pre_reference_query() {
        for c in every_family() {
            assert!(
                c.view::<f64>().discount(d(2025, 1, 1)).is_err(),
                "{c:?} must reject a date before its reference"
            );
        }
    }

    #[test]
    fn values_are_bit_identical_across_modes_for_every_family() {
        // Several query points, because a family can agree where its
        // arithmetic is exact and diverge where it divides or extrapolates.
        let queries = [d(2026, 8, 1), d(2027, 1, 1), d(2030, 6, 1), d(2040, 1, 1)];
        for c in every_family() {
            for at in queries {
                let passive: f64 = c.view::<f64>().discount(at).expect("prices");

                let mut tape = Tape::<f64>::empty();
                let reverse = {
                    let _rec = tape.record();
                    c.view::<Adjoint<f64>>()
                        .discount(at)
                        .expect("prices")
                        .value()
                };
                let forward1 = c
                    .view::<FirstOrderForward<f64>>()
                    .discount(at)
                    .expect("prices")
                    .value();
                let forward2 = c
                    .view::<SecondOrderForward<f64>>()
                    .discount(at)
                    .expect("prices")
                    .value();

                // Compare modes exactly. Multiplying by a reciprocal instead of
                // performing division can change the last bit.
                for (mode, active) in [
                    ("reverse", reverse),
                    ("forward, first order", forward1),
                    ("forward, second order", forward2),
                ] {
                    assert_eq!(
                        passive, active,
                        "{c:?} at {at} disagreed between the passive mode and {mode}"
                    );
                }
            }
        }
    }

    // An empty dated spread is a multiplier of one: shocking by it reproduces
    // the base.
    #[test]
    fn an_empty_dated_spread_is_transparent() {
        let at = d(2029, 1, 1);
        let empty = Curve::PiecewiseSpread(PiecewiseSpread::new(r(), &[]).expect("well formed"));
        let base: f64 = piecewise().view::<f64>().discount(at).expect("prices");
        let shocked = Curve::Shocked(Shocked::new(piecewise(), empty, "EMPTY"));
        let got: f64 = shocked.view::<f64>().discount(at).expect("prices");
        assert!((got - base).abs() < 1e-15, "{got} vs {base}");
    }

    // Parameters belong to their owners; a shock reports none of its own, and the
    // walk finds every parameter owner underneath it.
    #[test]
    fn parameters_belong_to_leaves_and_the_walk_finds_them() {
        assert!(
            flat().parameters().is_empty(),
            "an exogenous rate is not free"
        );
        assert!(
            flat_spread(0.01).parameters().is_empty(),
            "a declared spread is data"
        );
        assert_eq!(dated_spread().parameters().len(), 2);

        let stack = Curve::Shocked(Shocked::new(
            fx_implied(),
            flat_spread(0.002),
            "PARALLEL_20BP",
        ));
        assert!(
            stack.parameters().is_empty(),
            "a shock owns no parameters of its own"
        );
        // The FX-implied curve's spot (1) plus its piecewise base's pillars.
        let owners = stack.parameter_owners();
        assert_eq!(owners.len(), 2);
        assert_eq!(
            owners.iter().map(|l| l.parameters().len()).sum::<usize>(),
            1 + piecewise().parameters().len()
        );
    }

    // A transform copies nothing — not when built, and not when lifted.
    #[test]
    fn composition_copies_no_parameters_at_any_depth() {
        let base = piecewise();
        let original = base.parameters().as_ptr();
        let composed = Curve::Shocked(Shocked::new(base, flat_spread(0.01), "PARALLEL_100BP"));
        match composed.view::<f64>() {
            CurveView::Shocked(_) => {}
            other => panic!("wrong variant: {other:?}"),
        }
        let leaf = composed
            .parameter_owners()
            .into_iter()
            .find(|l| !l.parameters().is_empty())
            .expect("a parameter-owning leaf");
        assert!(
            std::ptr::eq(leaf.parameters().as_ptr(), original),
            "composing must not copy the base's parameters"
        );
    }

    // Alone, a repo spread is the spread over a unit base: at a pillar it
    // reproduces the simple accrual on its own basis.
    #[test]
    fn a_repo_spread_alone_is_its_simple_accrual() {
        let pillar = d(2027, 1, 1);
        for basis in [DayCountFraction::Act360, DayCountFraction::Act365Fixed] {
            let tau = basis.year_fraction(r(), pillar);
            let expected = 1.0 / (1.0 - 0.0220 * tau);
            let got: f64 = repo(basis).view::<f64>().discount(pillar).expect("prices");
            assert!(
                (got - expected).abs() < 1e-15,
                "{basis:?}: {got} vs {expected}"
            );
        }
    }

    // Flat beyond the last pillar and before the first; linear between.
    #[test]
    fn a_repo_spread_is_flat_outside_and_linear_between() {
        let c = RepoSpread::new(
            r(),
            &[(d(2026, 2, 1), -0.0050), (d(2026, 4, 1), -0.0220)],
            DayCountFraction::Act360,
        )
        .expect("well formed");
        let v = c.view::<f64>();
        for far in [d(2026, 7, 1), d(2028, 1, 1)] {
            assert_eq!(v.spread_at(far).expect("reads"), -0.0220);
        }
        assert_eq!(v.spread_at(d(2026, 1, 10)).expect("reads"), -0.0050);
        // 2026-02-01 → 2026-04-01 is 59 days; halfway on Act/360 is day 29.5,
        // so read the two neighbours and check the interpolant is linear.
        let a = v.spread_at(d(2026, 3, 2)).expect("reads");
        let b = v.spread_at(d(2026, 3, 3)).expect("reads");
        let step = (-0.0220 - -0.0050) / 59.0;
        assert!((b - a - step).abs() < 1e-15, "{a} {b}");
        let mid = -0.0050 + step * 29.0;
        assert!((a - mid).abs() < 1e-15, "{a} vs {mid}");
    }

    #[test]
    fn a_malformed_repo_spread_is_refused() {
        let basis = DayCountFraction::Act360;
        assert!(matches!(
            RepoSpread::new(r(), &[], basis),
            Err(CurveError::Malformed(_))
        ));
        assert!(matches!(
            RepoSpread::new(r(), &[(d(2027, 1, 1), 0.0), (d(2026, 6, 1), 0.0)], basis),
            Err(CurveError::Malformed(_))
        ));
        assert!(matches!(
            RepoSpread::new(r(), &[(d(2027, 1, 1), f64::NAN)], basis),
            Err(CurveError::NonFinite { .. })
        ));
    }

    // Where the spread takes the accrual through zero, the read is refused
    // naming the date.
    #[test]
    fn a_repo_spread_without_positive_accrual_is_refused_at_the_date() {
        let c = RepoSpread::new(r(), &[(d(2027, 1, 1), -2.0)], DayCountFraction::Act360)
            .expect("well formed");
        let at = d(2027, 1, 1);
        let err = YieldCurve::<f64>::discount(&c.view::<f64>(), at).expect_err("no accrual");
        assert!(matches!(err, CurveError::NonPositiveRepoFactor { at: a } if a == at));
    }

    // An FX-implied curve is 1 at the spot date and reprices its own strip: the
    // two properties that make it an implication rather than a fit.
    #[test]
    fn an_fx_implied_curve_anchors_and_reprices_its_strip() {
        let fx = fx_implied();
        let df0: f64 = fx.view::<f64>().discount(r()).expect("prices");
        assert!((df0 - 1.0).abs() < 1e-15, "anchor DF {df0}");

        let base = piecewise();
        for (at, outright) in [(d(2027, 1, 1), 38.5), (d(2028, 1, 1), 43.0)] {
            let dq: f64 = fx.view::<f64>().discount(at).expect("prices");
            let bn: f64 = base.view::<f64>().discount(at).expect("prices");
            let bd: f64 = base.view::<f64>().discount(r()).expect("prices");
            // The implied outright the curve reports back.
            let implied = 34.0 * (bn / bd) / dq;
            assert!(
                (implied - outright).abs() < 1e-12,
                "{implied} vs {outright}"
            );
        }
    }

    // The FX spot is a free parameter and the base is read live, so the curve
    // owns one parameter *and* still reports its base's.
    #[test]
    fn an_fx_implied_curve_owns_its_spot_and_reads_its_base() {
        let fx = fx_implied();
        assert_eq!(fx.parameters(), &[34.0], "the spot is the free parameter");
        let owners = fx.parameter_owners();
        assert_eq!(owners.len(), 2, "the curve itself and its base pillar leaf");
        assert_eq!(
            owners.iter().map(|o| o.parameters().len()).sum::<usize>(),
            3,
            "one spot plus two base pillars"
        );
    }

    // The seeded lift is the calibration solve's shape: one input, one output,
    // one forward pass, `.first_derivative()` read straight off. Every parameter of
    // every family, against a central difference of the same curve rebuilt with
    // that parameter moved.
    #[test]
    fn a_seeded_lift_matches_a_central_difference_for_every_parameter() {
        let at = d(2029, 6, 1);
        for (name, build, base) in parameterized_families() {
            let c = build(&base);
            assert_eq!(
                c.parameter_count(),
                base.len(),
                "{name}: the builder and the walk disagree on the parameter count"
            );
            for i in 0..base.len() {
                let derivative = c
                    .view_seeded::<FirstOrderForward<f64>>(i)
                    .expect("a parameter of this curve")
                    .discount(at)
                    .expect("prices")
                    .first_derivative();

                let h = 1e-7 * base[i].abs().max(1.0);
                let moved = |sign: f64| -> f64 {
                    let mut p = base.clone();
                    p[i] += sign * h;
                    build(&p).view::<f64>().discount(at).expect("prices")
                };
                let fd = (moved(1.0) - moved(-1.0)) / (2.0 * h);
                let rel = (derivative - fd).abs() / fd.abs().max(1e-6);
                assert!(
                    rel < 1e-5,
                    "{name} parameter {i}: seeded {derivative} vs central difference {fd}"
                );
            }
        }
    }

    // No axis may be silently zeroed. A parameter can legitimately be dead at a
    // given date — a step curve is flat beyond its last knot, so an early knot
    // stops mattering there — so the requirement is that each parameter is live
    // *somewhere*. A seeded index landing on the wrong parameter, or on none,
    // fails this at every date.
    #[test]
    fn every_seeded_parameter_is_live_at_some_date() {
        let queries = [
            d(2026, 4, 1),
            d(2027, 6, 1),
            d(2029, 6, 1),
            d(2032, 1, 1),
            d(2040, 1, 1),
        ];
        for (name, build, base) in parameterized_families() {
            let c = build(&base);
            for i in 0..base.len() {
                let seeded = c
                    .view_seeded::<FirstOrderForward<f64>>(i)
                    .expect("a parameter");
                // A date the family cannot answer is not evidence either way.
                let live = queries.iter().any(|at| {
                    seeded
                        .discount(*at)
                        .is_ok_and(|df| df.first_derivative() != 0.0)
                });
                assert!(live, "{name} parameter {i} is dead at every date");
            }
        }
    }

    // A seed past the last parameter names what it could not find.
    #[test]
    fn a_seed_past_the_last_parameter_is_reported() {
        let c = Curve::Shocked(Shocked::new(piecewise(), dated_spread(), "DATED"));
        assert_eq!(c.parameter_count(), 2);
        assert_eq!(
            c.view_seeded::<FirstOrderForward<f64>>(2).err(),
            Some(CurveError::NoSuchParameter { index: 2, count: 2 })
        );
        // A leaf owning nothing passes the seed on untouched, so any seed is
        // past its end.
        assert_eq!(
            flat().view_seeded::<FirstOrderForward<f64>>(0).err(),
            Some(CurveError::NoSuchParameter { index: 0, count: 0 })
        );
    }

    // The evaluation trait is object-safe in every mode, and every family
    // resolves through it. Nothing here is un-object-safe, so no family — the
    // inflation curve included — sits outside the vocabulary the rest share.
    #[test]
    fn every_family_resolves_behind_one_trait_object_in_every_mode() {
        fn through<R: crate::core::scalar::Scalar>(c: &Curve, at: Date) -> R {
            let view = c.view::<R>();
            // The point of the exercise: a `dyn` reference, not the concrete
            // view, and the same one for every family.
            let object: &dyn YieldCurve<R> = &view;
            object.discount(at).expect("prices")
        }
        let at = d(2029, 6, 1);
        for c in every_family() {
            let passive: f64 = through::<f64>(&c, at);
            let mut tape = Tape::<f64>::empty();
            let active = {
                let _rec = tape.record();
                through::<Adjoint<f64>>(&c, at).value()
            };
            let forward = through::<FirstOrderForward<f64>>(&c, at).value();
            assert_eq!(passive, active, "{c:?}");
            assert_eq!(passive, forward, "{c:?}");
        }
    }

    // A shock carries the identity a scenario report keys its row by.
    #[test]
    fn a_shock_carries_its_label() {
        let s = Curve::Shocked(Shocked::new(
            piecewise(),
            flat_spread(0.002),
            "PARALLEL_20BP",
        ));
        match s.view::<f64>() {
            CurveView::Shocked(v) => assert_eq!(v.label(), "PARALLEL_20BP"),
            other => panic!("wrong variant: {other:?}"),
        }
    }
}
