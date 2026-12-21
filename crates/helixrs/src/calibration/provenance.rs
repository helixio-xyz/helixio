//! Quote ladders, Jacobian metadata and dependencies on upstream curves.

use super::{CalibrationError, CalibrationInstrument, Upstream};
use crate::core::linear::inverse;
use crate::curves::interp::Interpolation;
use jiff::civil::Date;

/// One calibration instrument of the ladder that calibrated a curve, kept so the curve can say
/// what it reprices.
///
/// It carries no curve role. A role is chosen when a curve is *pinned* — the
/// same solved curve can enter a market as a discount curve, a projection curve
/// or both — and this module cannot know which, so a ladder is identified by the
/// [`CurveProvenance`] holding it and a `CurveId` is attached only when one is
/// read back out of a market.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ProvenanceEntry {
    /// The calibration instrument's maturity — the date the column is quoted at.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub maturity: Date,
    /// The quote the calibration instrument was calibrated to, in its own units.
    pub quote: f64,
    /// The tenor the calibration instrument was quoted at, where it carried one.
    pub tenor: Option<crate::statics::time::period::Period>,
    /// The calibration instrument's label where it was quoted at no tenor — a futures contract,
    /// a step window.
    pub label: Option<String>,
}

/// A ladder whose `∂z/∂q` does not have one row and one column per calibration instrument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProvenanceShape {
    /// Calibration instruments the ladder carries.
    pub calibration_instruments: usize,
    /// Rows its Jacobian carries.
    pub rows: usize,
}

impl std::fmt::Display for ProvenanceShape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "a ladder of {} calibration instruments needs a square Jacobian of {} rows, not {}",
            self.calibration_instruments, self.calibration_instruments, self.rows
        )
    }
}

impl std::error::Error for ProvenanceShape {}

/// Which engine built a ladder's `∂q/∂z`.
///
/// Chosen per calibration by the router: the ladder's size against
/// `REVERSE_FROM`, then whether a recording is already open on the thread.
/// Reported on the provenance so the route a ladder took can be read and
/// asserted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum JacobianEngine {
    /// `⌈n/8⌉` tape-free forward passes, eight pillars seeded per pass.
    Lanes,
    /// One reverse recording of every calibration instrument, read back in `sweeps` scalar
    /// sweeps over that recording, one from each calibration instrument's quote.
    Reverse {
        /// How many reverse sweeps the read-back took: one per calibration instrument.
        sweeps: usize,
    },
}

impl JacobianEngine {
    /// The engine's code: `lanes` or `reverse`.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Lanes => "lanes",
            Self::Reverse { .. } => "reverse",
        }
    }

    /// How many reverse sweeps the read-back took, where the reverse engine
    /// built the Jacobian.
    #[must_use]
    pub fn sweeps(&self) -> Option<usize> {
        match self {
            Self::Lanes => None,
            Self::Reverse { sweeps } => Some(*sweeps),
        }
    }
}

/// The ladder a curve was calibrated from: what it reprices, and how its pillars
/// move when those quotes do.
///
/// Held behind an `Arc` once pinned, so a curve serving two roles shares one
/// ladder rather than two copies of it — which is also what makes the two roles'
/// risk meet in the same par column rather than in two disjoint sets.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CurveProvenance {
    /// One entry per calibration instrument, in solve order — the same order as the curve's flat
    /// parameter vector, and the same length.
    entries: Vec<ProvenanceEntry>,
    /// `∂z/∂q`, row-major: `jacobian[pillar][calibration_instrument]` is how far pillar
    /// `pillar`'s parameter moves per unit move in calibration instrument `calibration_instrument`'s quote.
    ///
    /// Rows are in the curve's flat parameter order, so a risk entry's
    /// `node_index` **is** the row index. Columns are in calibration instrument order, and are
    /// identified by this ladder together with their position — not by a curve
    /// role, so a curve pinned under two roles presents one column set to both.
    ///
    /// Always square, with one row and one column per entry — the constructors
    /// admit no other shape.
    jacobian: Vec<Vec<f64>>,
    /// Which engine built `jacobian`. `Lanes` for a ladder stood up from
    /// parts, which carries no record of how its matrix was made.
    jacobian_engine: JacobianEngine,
    /// The curves this curve was solved against, each with the columns its
    /// quotes get: how far every pillar here moves per unit move in an
    /// upstream quote, every other quote held. Empty for a self-discounting
    /// ladder, and for one stood up from parts.
    dependencies: Vec<LadderDependency>,
}

/// What a ladder records about one curve its curve was solved against.
///
/// A curve solved over another — a projection over a discount, a collateral
/// discount from basis swaps against the pay leg's curves, an inflation or
/// survival curve over a nominal discount — moves when the upstream's quotes
/// do, because the solve reprices its calibration instruments on the upstream. The ladder's own
/// `∂z/∂q` cannot say so: its columns are its own calibration instruments. This is the record
/// of the rest: `∂z_self/∂q_up`, already composed through the upstream's own
/// ladder and, transitively, through whatever that ladder was solved against,
/// so a par reading lands on every quote the curve ultimately depends on.
///
/// Where the upstream carried no ladder there is nothing to compose through.
/// The dependency is kept all the same, naming the upstream, so a par reading
/// that reaches it refuses by name rather than reporting the curve's own
/// columns as if they were the whole exposure.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LadderDependency {
    /// The upstream ladder whose calibration instruments the columns are on; `None` where the
    /// upstream was pinned without one.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    ladder: Option<std::sync::Arc<CurveProvenance>>,
    /// `∂z_self/∂q_up`, row-major: `block[pillar][upstream calibration_instrument]`. One row per
    /// pillar of the dependent curve, one column per calibration instrument of `ladder`; empty
    /// where there is no ladder.
    block: Vec<Vec<f64>>,
    /// How the upstream curve describes itself, for the refusal where it
    /// carried no ladder.
    upstream: String,
}

impl LadderDependency {
    /// The upstream ladder, where the upstream carried one.
    #[must_use]
    pub fn ladder(&self) -> Option<&std::sync::Arc<CurveProvenance>> {
        self.ladder.as_ref()
    }

    /// `∂z_self/∂q_up`, indexed `[pillar][upstream calibration_instrument]`; empty without a
    /// ladder.
    #[must_use]
    pub fn block(&self) -> &[Vec<f64>] {
        &self.block
    }

    /// The upstream curve's own description.
    #[must_use]
    pub fn upstream(&self) -> &str {
        &self.upstream
    }
}

/// `a · b` for row-major matrices, `a` of `n × k` and `b` of `k × m`.
///
/// A zero in `a` skips its row of `b` where that row is finite: each sum
/// starts at `+0`, and adding the `±0` a zero factor contributes leaves any
/// sum as it was, so the product is the full one bit for bit. A ladder's
/// Jacobians are triangular, so about half the factors are zero. A row
/// holding an infinity or a NaN is always multiplied, as `0·∞` is NaN.
pub(super) fn matmul(a: &[Vec<f64>], b: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let m = b.first().map_or(0, Vec::len);
    let finite: Vec<bool> = b
        .iter()
        .map(|row| row.iter().all(|v| v.is_finite()))
        .collect();
    a.iter()
        .map(|row| {
            let mut out = vec![0.0; m];
            for ((x, brow), &finite) in row.iter().zip(b).zip(&finite) {
                if *x == 0.0 && finite {
                    continue;
                }
                for (o, y) in out.iter_mut().zip(brow) {
                    *o += x * y;
                }
            }
            out
        })
        .collect()
}

impl CurveProvenance {
    /// This ladder also carrying columns on the quotes of `upstream`, a curve
    /// its curve was solved against.
    ///
    /// `dq_dz_up` is `∂q_self/∂z_up`, `[calibration_instrument][upstream parameter]`: how every
    /// calibration instrument's read-back quote moves when the upstream's pillars do, the curve
    /// under solve held. Holding the quotes fixed instead — which is what a
    /// calibration does — gives `∂z_self/∂z_up = −(∂z_self/∂q_self)·(∂q_self/∂z_up)`,
    /// and composing that with the upstream's `∂z_up/∂q_up` puts the columns
    /// on the upstream's quotes. The upstream's own dependencies compose the
    /// same way, so the chain is flattened here rather than walked at every
    /// par reading; two routes onto one ladder sum into one block.
    ///
    /// An upstream without a ladder is recorded by name and nothing else. An
    /// upstream with no parameters at all cannot move the curve and records
    /// nothing.
    #[must_use]
    pub fn with_upstream(
        mut self,
        upstream: &str,
        ladder: Option<&std::sync::Arc<CurveProvenance>>,
        dq_dz_up: &[Vec<f64>],
    ) -> Self {
        let Some(ladder) = ladder else {
            self.dependencies.push(LadderDependency {
                ladder: None,
                block: Vec::new(),
                upstream: upstream.to_owned(),
            });
            return self;
        };
        if dq_dz_up.first().is_none_or(Vec::is_empty) {
            return self;
        }
        // ∂z_self/∂z_up, then onto whichever quotes the upstream answers to.
        let dz_dz_up: Vec<Vec<f64>> = matmul(&self.jacobian, dq_dz_up)
            .into_iter()
            .map(|row| row.into_iter().map(|x| -x).collect())
            .collect();
        let mut landed = vec![LadderDependency {
            ladder: Some(std::sync::Arc::clone(ladder)),
            block: matmul(&dz_dz_up, ladder.jacobian()),
            upstream: upstream.to_owned(),
        }];
        for further in ladder.dependencies() {
            landed.push(LadderDependency {
                ladder: further.ladder.clone(),
                block: if further.ladder.is_some() {
                    matmul(&dz_dz_up, &further.block)
                } else {
                    Vec::new()
                },
                upstream: further.upstream.clone(),
            });
        }
        for incoming in landed {
            let same = self
                .dependencies
                .iter_mut()
                .find(|d| match (&d.ladder, &incoming.ladder) {
                    (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
                    (None, None) => d.upstream == incoming.upstream,
                    _ => false,
                });
            match same {
                Some(existing) => {
                    for (row, add) in existing.block.iter_mut().zip(&incoming.block) {
                        for (x, y) in row.iter_mut().zip(add) {
                            *x += y;
                        }
                    }
                }
                None => self.dependencies.push(incoming),
            }
        }
        self
    }

    /// The curves this ladder's curve was solved against, with the columns
    /// their quotes get; empty for a curve solved on its own.
    #[must_use]
    pub fn dependencies(&self) -> &[LadderDependency] {
        &self.dependencies
    }

    /// A ladder from its parts, both required.
    ///
    /// The calibration builds its own; this is the seam for a caller standing
    /// one up from elsewhere. Both parts are taken together because a ladder
    /// carrying calibration instruments but no `∂z/∂q` is a half-thing: it would satisfy the
    /// calibration instrument-count check at pinning and then have no row for any pillar to land
    /// on, which is a failure discovered at the far end of the system from the
    /// mistake.
    ///
    /// # Errors
    /// [`ProvenanceShape`] unless `jacobian` is square with one row and one
    /// column per entry.
    pub fn from_parts(
        entries: Vec<ProvenanceEntry>,
        jacobian: Vec<Vec<f64>>,
    ) -> Result<Self, ProvenanceShape> {
        let n = entries.len();
        if jacobian.len() != n || jacobian.iter().any(|row| row.len() != n) {
            return Err(ProvenanceShape {
                calibration_instruments: n,
                rows: jacobian.len(),
            });
        }
        Ok(CurveProvenance {
            entries,
            jacobian,
            jacobian_engine: JacobianEngine::Lanes,
            dependencies: Vec::new(),
        })
    }

    /// `∂z/∂q`, row-major and indexed `[pillar][calibration_instrument]`.
    #[must_use]
    pub fn jacobian(&self) -> &[Vec<f64>] {
        &self.jacobian
    }

    /// Which engine built [`jacobian`](Self::jacobian).
    #[must_use]
    pub fn jacobian_engine(&self) -> JacobianEngine {
        self.jacobian_engine
    }

    /// This ladder, recorded as built by `engine`.
    #[must_use]
    pub fn with_engine(mut self, engine: JacobianEngine) -> Self {
        self.jacobian_engine = engine;
        self
    }

    /// The ladder's calibration instruments, in solve order.
    #[must_use]
    pub fn entries(&self) -> &[ProvenanceEntry] {
        &self.entries
    }

    /// How many calibration instruments — equally, how many pillars the curve carries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the ladder is empty. A calibration never produces one; the method
    /// exists because a length accessor without it is a clippy lint.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// What a converged solve knows about the ladder behind its curve.
///
/// A [`CurveProvenance`] is deliberately whole — calibration instruments *and* `∂z/∂q`, because
/// one without the other is a half-thing that passes the calibration instrument-count check at
/// pinning and then has no row for any pillar to land on. So a scheme that
/// cannot report a Jacobian does not get a hollowed-out provenance: it gets
/// none, and this enum carries the reason in its place.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Provenance {
    /// The ladder and the Jacobian it implies.
    Ladder(Box<CurveProvenance>),
    /// The scheme's coefficients are solved passively, so `∂z/∂q` taken
    /// through them would be frozen against the very quantities a par risk
    /// pass differentiates. The curve is sound — the residual that produced it
    /// was exact — but what it implies for par risk cannot be stated.
    Withheld {
        /// The scheme solved under.
        scheme: Interpolation,
        /// Its own reason, from [`Interpolation::adjoint_refusal`].
        reason: &'static str,
    },
}

impl Provenance {
    /// The ladder, if one could be reported.
    #[must_use]
    pub fn ladder(&self) -> Option<&CurveProvenance> {
        match self {
            Provenance::Ladder(p) => Some(p),
            Provenance::Withheld { .. } => None,
        }
    }

    /// Why no ladder is reported, if none is.
    #[must_use]
    pub fn refusal(&self) -> Option<&'static str> {
        match self {
            Provenance::Ladder(_) => None,
            Provenance::Withheld { reason, .. } => Some(reason),
        }
    }

    /// The ladder also carrying columns on `upstream`'s quotes, from
    /// `∂q_self/∂z_up` — see [`CurveProvenance::with_upstream`]. A withheld
    /// provenance stays withheld.
    #[must_use]
    pub(super) fn with_upstream(self, upstream: Upstream<'_>, dq_dz_up: &[Vec<f64>]) -> Self {
        match self {
            Provenance::Ladder(ladder) => Provenance::Ladder(Box::new(ladder.with_upstream(
                &upstream.describe(),
                upstream.ladder,
                dq_dz_up,
            ))),
            withheld @ Provenance::Withheld { .. } => withheld,
        }
    }
}

/// `∂q/∂z` inverted into the ladder a curve carries: `∂z/∂q` row-major with
/// one entry per calibration instrument.
pub(super) fn ladder_provenance(
    dq: &[Vec<f64>],
    calibration_instruments: &[CalibrationInstrument],
    engine: JacobianEngine,
) -> Result<Provenance, CalibrationError> {
    let jacobian = inverse(dq).ok_or(CalibrationError::SingularJacobian)?;
    Ok(Provenance::Ladder(Box::new(CurveProvenance {
        entries: calibration_instruments
            .iter()
            .map(|r| ProvenanceEntry {
                maturity: r.pillar,
                quote: r.quote,
                tenor: r.tenor,
                label: r.label.clone(),
            })
            .collect(),
        jacobian,
        jacobian_engine: engine,
        dependencies: Vec::new(),
    })))
}

#[cfg(test)]
mod dependency_tests {
    use std::sync::Arc;

    use super::{CurveProvenance, ProvenanceEntry};
    use jiff::civil::Date;

    fn one_calibration_instrument(jacobian: f64) -> CurveProvenance {
        let entry = ProvenanceEntry {
            maturity: Date::new(2030, 1, 1).expect("a date"),
            quote: 0.02,
            tenor: None,
            label: None,
        };
        CurveProvenance::from_parts(vec![entry], vec![vec![jacobian]]).expect("square")
    }

    /// `∂z_self/∂q_up = −(∂z_self/∂q_self)·(∂q_self/∂z_up)·(∂z_up/∂q_up)`, hop by
    /// hop, and two routes onto one ladder sum into one block.
    #[test]
    fn dependencies_compose_through_the_chain_and_merge_on_one_ladder() {
        let third = Arc::new(one_calibration_instrument(2.0));
        // B over C: ∂z_b/∂z_c = −3·0.5 = −1.5; onto C's quote: −1.5·2 = −3.
        let upstream = Arc::new(one_calibration_instrument(3.0).with_upstream(
            "C",
            Some(&third),
            &[vec![0.5]],
        ));
        assert_eq!(upstream.dependencies().len(), 1);
        assert_eq!(upstream.dependencies()[0].block(), &[vec![-3.0]]);
        // A over B: ∂z_a/∂z_b = −4·0.25 = −1; onto B: −1·3 = −3; onto C: −1·(−3) = 3.
        let own =
            one_calibration_instrument(4.0).with_upstream("B", Some(&upstream), &[vec![0.25]]);
        assert_eq!(own.dependencies().len(), 2);
        assert!(Arc::ptr_eq(
            own.dependencies()[0].ladder().expect("B"),
            &upstream
        ));
        assert_eq!(own.dependencies()[0].block(), &[vec![-3.0]]);
        assert!(Arc::ptr_eq(
            own.dependencies()[1].ladder().expect("C"),
            &third
        ));
        assert_eq!(own.dependencies()[1].block(), &[vec![3.0]]);
        // A also solved directly against C: ∂z_a/∂z_c = −4·0.1 = −0.4; onto C's
        // quote −0.8, summed into the block already there.
        let own = own.with_upstream("C", Some(&third), &[vec![0.1]]);
        assert_eq!(own.dependencies().len(), 2);
        let onto_c = &own.dependencies()[1];
        assert!(Arc::ptr_eq(onto_c.ladder().expect("C"), &third));
        assert!(
            (onto_c.block()[0][0] - 2.2).abs() < 1e-12,
            "{:?}",
            onto_c.block()
        );
    }

    /// An upstream without a ladder is kept by name; one without parameters
    /// is not a dependency at all.
    #[test]
    fn a_bare_upstream_is_named_and_an_empty_one_is_nothing() {
        let own = one_calibration_instrument(1.0).with_upstream("a flat curve", None, &[vec![0.3]]);
        assert_eq!(own.dependencies().len(), 1);
        assert!(own.dependencies()[0].ladder().is_none());
        assert_eq!(own.dependencies()[0].upstream(), "a flat curve");
        assert!(own.dependencies()[0].block().is_empty());
        let third = Arc::new(one_calibration_instrument(2.0));
        let own = one_calibration_instrument(1.0).with_upstream(
            "no parameters",
            Some(&third),
            &[Vec::new()],
        );
        assert!(own.dependencies().is_empty());
    }
}
