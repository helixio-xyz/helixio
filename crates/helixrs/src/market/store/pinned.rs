//! Curve handles and the calibration provenance they carry into a market.

use crate::calibration::{Calibrated, CalibratedInflation, CalibratedSurvival, CurveProvenance};
use crate::curves::family::Curve;
use crate::curves::inflation::Inflation;
use crate::curves::survival::Survival;
use std::fmt;
use std::sync::Arc;

/// A curve on its way into a market, together with whatever it knows about how
/// it was built.
///
/// The pinning builders take `impl Into<PinnedCurve>` rather than a curve and a
/// separate provenance argument, so **what** is pinned decides whether a ladder
/// comes with it: an `Arc<Curve>` has no ladder and says so, a [`Calibrated`]
/// carries its own. A caller can still pin a solved curve bare by unwrapping the
/// calibration first, but that is an explicit act rather than an omitted
/// argument.
///
/// [`Calibrated`]: crate::calibration::Calibrated
#[derive(Clone, Debug)]
pub struct PinnedCurve {
    pub(super) curve: Arc<Curve>,
    pub(super) provenance: Option<Arc<CurveProvenance>>,
    pub(super) refit: Option<Arc<crate::calibration::CurveRefit>>,
}

impl From<Arc<Curve>> for PinnedCurve {
    /// A curve pinned on its own: no ladder, because a bare curve does not know
    /// one.
    fn from(curve: Arc<Curve>) -> Self {
        PinnedCurve {
            curve,
            provenance: None,
            refit: None,
        }
    }
}

impl From<Curve> for PinnedCurve {
    fn from(curve: Curve) -> Self {
        PinnedCurve::from(Arc::new(curve))
    }
}

impl From<Calibrated> for PinnedCurve {
    /// A solved curve pinned with the ladder it reprices.
    fn from(calibrated: Calibrated) -> Self {
        PinnedCurve {
            // A step curve where any calibration instrument gave its pillar an identity.
            curve: Arc::new(calibrated.curve_value()),
            // A scheme that withholds its Jacobian pins as a curve with no
            // ladder, which is the state a hand-pinned curve is already in.
            provenance: calibrated.provenance.ladder().cloned().map(Arc::new),
            refit: Some(calibrated.refit),
        }
    }
}

/// A survival curve on its way into a market, with whatever ladder it carries —
/// the credit twin of [`PinnedCurve`], so a [`CalibratedSurvival`] pins the way
/// a [`Calibrated`] does and a bare curve pins with no ladder.
#[derive(Clone, Debug)]
pub struct PinnedSurvival {
    pub(super) curve: Arc<Survival>,
    pub(super) provenance: Option<Arc<CurveProvenance>>,
    pub(super) refit: Option<Arc<crate::calibration::SurvivalRefit>>,
}

impl From<Arc<Survival>> for PinnedSurvival {
    /// A curve pinned on its own: no ladder.
    fn from(curve: Arc<Survival>) -> Self {
        PinnedSurvival {
            curve,
            provenance: None,
            refit: None,
        }
    }
}

impl From<Survival> for PinnedSurvival {
    fn from(curve: Survival) -> Self {
        PinnedSurvival::from(Arc::new(curve))
    }
}

impl From<CalibratedSurvival> for PinnedSurvival {
    /// A bootstrapped curve pinned with the ladder it reprices.
    fn from(calibrated: CalibratedSurvival) -> Self {
        PinnedSurvival {
            curve: Arc::new(Survival::Isda(calibrated.curve)),
            provenance: calibrated.provenance.ladder().cloned().map(Arc::new),
            refit: Some(calibrated.refit),
        }
    }
}

impl From<crate::calibration::CalibratedDensity> for PinnedSurvival {
    /// A curve calibrated in default density pinned with the ladder it
    /// reprices and the refit that solves it again in density.
    fn from(calibrated: crate::calibration::CalibratedDensity) -> Self {
        PinnedSurvival {
            curve: Arc::new(Survival::Density(calibrated.curve)),
            provenance: calibrated.provenance.ladder().cloned().map(Arc::new),
            refit: Some(calibrated.refit),
        }
    }
}

/// An inflation curve on its way into a market, with whatever ladder it
/// carries — the third pin, shaped like [`PinnedCurve`] and [`PinnedSurvival`].
#[derive(Clone, Debug)]
pub struct PinnedInflation {
    pub(super) curve: Arc<Inflation>,
    pub(super) provenance: Option<Arc<CurveProvenance>>,
}

impl From<Arc<Inflation>> for PinnedInflation {
    /// A curve pinned on its own: no ladder.
    fn from(curve: Arc<Inflation>) -> Self {
        PinnedInflation {
            curve,
            provenance: None,
        }
    }
}

impl From<Inflation> for PinnedInflation {
    fn from(curve: Inflation) -> Self {
        PinnedInflation::from(Arc::new(curve))
    }
}

impl From<CalibratedInflation> for PinnedInflation {
    /// A solved curve pinned with the ladder it reprices.
    fn from(calibrated: CalibratedInflation) -> Self {
        PinnedInflation {
            curve: Arc::new(Inflation::Piecewise(calibrated.curve)),
            provenance: calibrated.provenance.ladder().cloned().map(Arc::new),
        }
    }
}

impl PinnedInflation {
    /// This curve with `provenance` as its ladder.
    ///
    /// # Errors
    /// [`ProvenanceMismatch`] if the ladder's calibration instrument count differs from the
    /// curve's parameter count.
    pub fn with_provenance(
        mut self,
        provenance: Arc<CurveProvenance>,
    ) -> Result<Self, ProvenanceMismatch> {
        let parameters = self.curve.parameters().len();
        if provenance.len() != parameters {
            return Err(ProvenanceMismatch {
                calibration_instruments: provenance.len(),
                parameters,
            });
        }
        self.provenance = Some(provenance);
        Ok(self)
    }

    /// The curve.
    #[must_use]
    pub fn curve(&self) -> &Arc<Inflation> {
        &self.curve
    }

    /// The ladder, when one was pinned.
    #[must_use]
    pub fn provenance(&self) -> Option<&Arc<CurveProvenance>> {
        self.provenance.as_ref()
    }
}

impl PinnedSurvival {
    /// This curve with `provenance` as its ladder.
    ///
    /// # Errors
    /// [`ProvenanceMismatch`] if the ladder's calibration instrument count differs from the
    /// curve's parameter count.
    pub fn with_provenance(
        mut self,
        provenance: Arc<CurveProvenance>,
    ) -> Result<Self, ProvenanceMismatch> {
        let parameters = self.curve.parameters().len();
        if provenance.len() != parameters {
            return Err(ProvenanceMismatch {
                calibration_instruments: provenance.len(),
                parameters,
            });
        }
        self.provenance = Some(provenance);
        Ok(self)
    }

    /// This pin with what the curve was calibrated from, so a market holding
    /// it can solve it again under a moved recovery with its quotes held.
    #[must_use]
    pub fn with_refit(mut self, refit: Arc<crate::calibration::SurvivalRefit>) -> Self {
        self.refit = Some(refit);
        self
    }

    /// The curve.
    #[must_use]
    pub fn curve(&self) -> &Arc<Survival> {
        &self.curve
    }

    /// The ladder, when one was pinned.
    #[must_use]
    pub fn provenance(&self) -> Option<&Arc<CurveProvenance>> {
        self.provenance.as_ref()
    }
}

/// A ladder attached to a curve it does not describe.
///
/// Unreachable through [`From<Calibrated>`], which builds curve and ladder from
/// one solve. It exists for [`PinnedCurve::with_provenance`], the seam that
/// attaches a ladder obtained elsewhere — where the two can disagree, and where
/// saying so early beats an out-of-bounds read at flip time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProvenanceMismatch {
    /// Calibration instruments the ladder carries.
    pub calibration_instruments: usize,
    /// Parameters the curve carries, by the flat walk a risk entry's
    /// `node_index` counts within.
    pub parameters: usize,
}

impl fmt::Display for ProvenanceMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a ladder of {} calibration instruments cannot describe a curve of {} parameters",
            self.calibration_instruments, self.parameters
        )
    }
}

impl std::error::Error for ProvenanceMismatch {}

impl PinnedCurve {
    /// This curve pinned with a ladder taken from elsewhere — the seam a caller
    /// uses to pin one solved curve under a second role, sharing the first
    /// pinning's handle rather than copying the ladder.
    ///
    /// # Errors
    /// [`ProvenanceMismatch`] when the ladder's calibration instrument count is not the curve's
    /// parameter count, so a mis-paired ladder never reaches a market.
    pub fn with_provenance(
        mut self,
        provenance: Arc<CurveProvenance>,
    ) -> Result<Self, ProvenanceMismatch> {
        // `parameter_count` is the flat walk the lift uses, not the leaf's own
        // slice: a ladder attached to a composed curve must match the vector a
        // risk entry's `node_index` counts within.
        let parameters = self.curve.parameter_count();
        if provenance.len() != parameters {
            return Err(ProvenanceMismatch {
                calibration_instruments: provenance.len(),
                parameters,
            });
        }
        self.provenance = Some(provenance);
        Ok(self)
    }

    /// This pin with what the curve was calibrated from, so a market holding
    /// it can solve it again from moved quotes.
    #[must_use]
    pub fn with_refit(mut self, refit: Arc<crate::calibration::CurveRefit>) -> Self {
        self.refit = Some(refit);
        self
    }

    /// The curve handle.
    #[must_use]
    pub fn curve(&self) -> &Arc<Curve> {
        &self.curve
    }

    /// The ladder, where one came with it.
    #[must_use]
    pub fn provenance(&self) -> Option<&Arc<CurveProvenance>> {
        self.provenance.as_ref()
    }
}
