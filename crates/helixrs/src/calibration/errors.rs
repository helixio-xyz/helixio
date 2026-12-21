//! Calibration failures and their classification.

use super::RecipeQuoteError;
use crate::curves::discount::CurveError;
use crate::curves::interp::Interpolation;
use crate::market::context::PricingError;
use jiff::civil::Date;

/// A calibration that did not produce a curve.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CalibrationError {
    /// The ladder or its arguments are malformed, for the reason carried: no
    /// calibration instruments, pillar dates that do not ascend, quotes and calibration instruments that disagree
    /// in count, or an argument outside what the solve accepts.
    Malformed(&'static str),
    /// A pillar's solve did not converge within its iteration budget.
    ///
    /// Names the pillar and what it reached, because a calibration that quietly
    /// returned its last iterate would produce a curve that reprices nothing.
    NoConvergence {
        /// Which pillar failed, counting from the short end.
        pillar: usize,
        /// The pillar's date.
        date: Date,
        /// The residual still outstanding.
        residual: f64,
    },
    /// A credit pillar solved to a hazard below zero: no non-negative hazard
    /// reprices the calibration instrument's quote on its segment.
    ///
    /// Named rather than let through as a malformed-curve error, because the
    /// curve is not malformed — the quote is inconsistent with the pillars
    /// before it, and the pillar is what a caller needs to look at.
    NegativeHazard {
        /// Which pillar, counting from the short end.
        pillar: usize,
        /// The pillar's date.
        date: Date,
        /// The hazard the solve reached.
        hazard: f64,
    },
    /// A tranche's quote is repriced by no base correlation in `[0, 1)`: the
    /// value keeps one sign across the whole bracket.
    NoCorrelation {
        /// Which tranche, counting from the equity piece.
        tranche: usize,
        /// The tranche's detachment point.
        detach: f64,
    },
    /// A smoothed fit needs the calibration instrument Jacobian under its scheme, and the
    /// scheme asked for declares an adjoint refusal: its coefficients are
    /// placed by comparing ordinates, so a Jacobian through them is frozen.
    SmoothingScheme {
        /// The scheme asked for.
        scheme: Interpolation,
        /// The scheme's own reason, from [`Interpolation::adjoint_refusal`].
        reason: &'static str,
    },
    /// A global fit reached its iteration cap with this residual norm still
    /// outstanding.
    FitNotConverged {
        /// `‖r‖₂` at the last iterate.
        residual: f64,
        /// The iterations spent.
        iterations: usize,
    },
    /// Two calibration instruments of one ladder node the same date, or a later calibration instrument nodes an
    /// earlier one. Named by the calibration instruments' labels so the caller can drop one: a
    /// later pillar never silently replaces an earlier.
    OverlappingPillars {
        /// The earlier calibration instrument's column label.
        first: String,
        /// The calibration instrument that landed on or before it.
        second: String,
        /// The date the second calibration instrument nodes.
        date: Date,
    },
    /// A recipe could not be resolved to calibration instruments. Boxed: the refusal carries
    /// the pillar's key.
    Recipe(Box<RecipeQuoteError>),
    /// A ladder with meeting or turn calibration instruments was asked for a scheme other than
    /// log-linear; a step curve is a piecewise-constant forward.
    StepRequiresLogLinear {
        /// The scheme asked for.
        scheme: Interpolation,
    },
    /// A collateral ladder's calibration instruments solve two different collateral keys.
    MixedCollateral {
        /// The first key declared.
        first: String,
        /// The key that disagreed.
        second: String,
    },
    /// A step direction could not be improved along, however far it was cut.
    ///
    /// Distinct from [`NoConvergence`](Self::NoConvergence): that one is a root
    /// further away than the step budget reaches, this one is a direction that
    /// does not descend from here at any length. The diagnoses point at
    /// different causes — a hard solve against a mis-specified calibration instrument or a curve
    /// shape the scheme cannot represent — and collapsing them would erase the
    /// distinction exactly where a caller needs it.
    StepNotImproving {
        /// Which pillar, counting from the short end.
        pillar: usize,
        /// The pillar's date.
        date: Date,
        /// The residual the step could not get below.
        residual: f64,
    },
    /// The full-curve sweeps reached their bound without settling.
    ///
    /// Distinct from [`NoConvergence`](Self::NoConvergence) on purpose: that
    /// one is a single pillar's Newton solve running out of steps, this one is
    /// the *fit* failing to reach a fixed point. Under a local scheme the
    /// sweeps only correct lagged calibration instruments and this is nearly unreachable; under
    /// a global scheme the sweeps are the fit, so it is a live outcome and the
    /// scheme is the first thing a caller needs to know.
    SweepsExhausted {
        /// The scheme the ladder was solved under.
        scheme: Interpolation,
        /// How many sweeps were taken before giving up.
        sweeps: usize,
        /// The date of the calibration instrument left worst off.
        date: Date,
        /// Its outstanding residual.
        residual: f64,
    },
    /// A pillar the calibration instrument quoted against it cannot move. An instrument that does
    /// not depend on the pillar it is supposed to determine is a mis-specified
    /// ladder, not a hard solve.
    ///
    /// Raised from either of the two places that dependence can be missing, and
    /// they are **not** the same test. The solve raises it when the *residual*
    /// has no gradient, so no Newton step exists. The Jacobian pass raises it
    /// when the *quote* has none — the diagonal of `∂q/∂z` — which the solve
    /// cannot see: a calibration instrument's residual and its quote are different quantities,
    /// and under a scheme whose segment does not reach its right-hand node the
    /// first can respond while the second is deaf. That solve converges, on a
    /// curve it has driven somewhere meaningless, so the question has to be put
    /// again to the quantity the calibration instrument actually declares.
    Insensitive {
        /// Which pillar, counting from the short end.
        pillar: usize,
        /// The pillar's date.
        date: Date,
    },
    /// A calibration instrument's declared quote is not the quote its instrument reprices at on
    /// the solved curve.
    ///
    /// The curve prices every calibration instrument to par, so the par quote read back **is**
    /// what the calibration instrument was booked at. A disagreement means the declared quote
    /// names a scalar other than the instrument's own, and every par
    /// sensitivity in that column would be scaled by the wrong number.
    QuoteMismatch {
        /// Which calibration instrument, counting from the short end.
        pillar: usize,
        /// The calibration instrument's pillar date.
        date: Date,
        /// The quote the calibration instrument declared.
        declared: f64,
        /// The quote it actually reprices at.
        reprices_at: f64,
    },
    /// The calibration Jacobian `∂q/∂z` is singular, so no `∂z/∂q` exists.
    ///
    /// A ladder whose quotes do not independently determine its pillars — two
    /// calibration instruments quoting the same instrument, a calibration instrument with no sensitivity of its own.
    SingularJacobian,
    /// A valuation inside the solve failed.
    Pricing(PricingError),
    /// A curve could not be constructed from the solved parameters.
    Curve(CurveError),
    /// A model calibration was asked to fit an empty instrument strip.
    EmptyStrip,
    /// A strip instrument's quote is not pinned under its canonical label,
    /// and the currency carries no swaption surface to read it from.
    MissingQuote {
        /// The label that did not resolve.
        label: String,
    },
    /// The currency's swaption surface is quoted in lognormal vol over a
    /// forward that is not positive, so a Hull-White strip fit has no Black
    /// price to read a normal vol from.
    SurfaceNotNormal {
        /// The currency.
        currency: crate::statics::money::Currency,
    },
    /// A model parameter fit did not converge within its iteration budget.
    StripNoConvergence {
        /// The least-squares residual norm still outstanding.
        residual: f64,
    },
    /// The fitted parameter sits on the edge of its bracket — the strip wants a
    /// value the model's admissible range does not contain.
    SigmaAtBracketEdge {
        /// The value the fit stopped at.
        sigma: f64,
    },
    /// A piecewise volatility fit met a strip point no non-negative piece
    /// reprices: the variance the earlier pieces carry to its expiry already
    /// prices it above its quote.
    InfeasibleTerm {
        /// The failing point's option expiry.
        expiry: jiff::civil::Date,
        /// The failing point's underlying end.
        end: jiff::civil::Date,
    },
    /// A piecewise volatility fit was given two strip points on one expiry,
    /// which would both claim the same piece.
    DuplicateStripExpiry {
        /// The shared expiry.
        expiry: jiff::civil::Date,
    },
    /// The ladder's calibration instruments could not be built from the template and quotes.
    CalibrationInstruments(crate::products::CalibrationInstrumentBuildError),
}

impl std::fmt::Display for CalibrationError {
    // One arm per variant, each a sentence: the length is the enum's.
    #[allow(clippy::too_many_lines)]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CalibrationError::Malformed(why) => write!(f, "malformed ladder: {why}"),
            CalibrationError::Recipe(e) => e.fmt(f),
            CalibrationError::StepRequiresLogLinear { scheme } => write!(
                f,
                "a step ladder solves under log-linear interpolation, whose piecewise-constant \
                 forward is what a meeting or turn pillar means; {scheme} was asked for"
            ),
            CalibrationError::MixedCollateral { first, second } => write!(
                f,
                "the ladder's calibration_instruments solve two collateral keys, {first} and {second}; one ladder \
                 solves one curve"
            ),
            CalibrationError::OverlappingPillars {
                first,
                second,
                date,
            } => write!(
                f,
                "the {first} and {second} calibration_instruments overlap: {second} nodes {date}, on or before \
                 {first}'s pillar; a later pillar never replaces an earlier one, so drop one \
                 of the two"
            ),
            CalibrationError::NoConvergence {
                pillar,
                date,
                residual,
            } => write!(
                f,
                "pillar {pillar} ({date}) did not converge; residual {residual:e}"
            ),
            CalibrationError::StepNotImproving {
                pillar,
                date,
                residual,
            } => write!(
                f,
                "pillar {pillar} ({date}): no fraction of the Newton step improved on \
                 residual {residual:e}"
            ),
            CalibrationError::SweepsExhausted {
                scheme,
                sweeps,
                date,
                residual,
            } => write!(
                f,
                "the ladder did not settle under {scheme} after {sweeps} sweeps; \
                 worst calibration_instrument {date} still at residual {residual:e}"
            ),
            CalibrationError::Insensitive { pillar, date } => write!(
                f,
                "pillar {pillar} ({date}) has no effect on the instrument quoted \
                 against it"
            ),
            CalibrationError::SmoothingScheme { scheme, reason } => write!(
                f,
                "a smoothed fit needs the calibration_instrument Jacobian under its scheme, which {scheme} \
                 cannot report: {reason}"
            ),
            CalibrationError::FitNotConverged {
                residual,
                iterations,
            } => write!(
                f,
                "the global fit did not converge in {iterations} iterations; residual norm \
                 {residual:e}"
            ),
            CalibrationError::NoCorrelation { tranche, detach } => write!(
                f,
                "tranche {tranche} (detaching at {detach}) is repriced by no base \
                 correlation in [0, 1)"
            ),
            CalibrationError::NegativeHazard {
                pillar,
                date,
                hazard,
            } => write!(
                f,
                "pillar {pillar} ({date}) solved to a negative hazard {hazard:e}: no \
                 non-negative hazard on that segment reprices its quote"
            ),
            CalibrationError::QuoteMismatch {
                pillar,
                date,
                declared,
                reprices_at,
            } => write!(
                f,
                "calibration_instrument {pillar} ({date}) declares a quote of {declared} but reprices at \
                 {reprices_at} on the solved curve"
            ),
            CalibrationError::SingularJacobian => write!(
                f,
                "the ladder's quotes do not independently determine its pillars; \
                 the calibration Jacobian is singular"
            ),
            CalibrationError::Pricing(e) => write!(f, "{e}"),
            CalibrationError::Curve(e) => write!(f, "{e}"),
            CalibrationError::EmptyStrip => write!(f, "the calibration strip is empty"),
            CalibrationError::MissingQuote { label } => write!(
                f,
                "no quote pinned under the label {label}, and no swaption surface to read it from"
            ),
            CalibrationError::SurfaceNotNormal { currency } => write!(
                f,
                "the {currency} swaption surface is lognormal over a forward that is not \
                 positive, so a Hull-White strip fit has no normal vol to read from it"
            ),
            CalibrationError::StripNoConvergence { residual } => {
                write!(
                    f,
                    "the strip fit did not converge; residual norm {residual:e}"
                )
            }
            CalibrationError::SigmaAtBracketEdge { sigma } => write!(
                f,
                "the fitted sigma {sigma} sits on the bracket edge; the strip is not \
                 representable by a constant volatility in the admissible range"
            ),
            CalibrationError::InfeasibleTerm { expiry, end } => write!(
                f,
                "no non-negative volatility piece reprices the strip point {expiry}x{end}: \
                 the earlier pieces already price it above its quote"
            ),
            CalibrationError::DuplicateStripExpiry { expiry } => write!(
                f,
                "two strip points expire on {expiry}; a piecewise fit needs one point per expiry"
            ),
            CalibrationError::CalibrationInstruments(e) => {
                write!(f, "the ladder could not be built: {e}")
            }
        }
    }
}

impl CalibrationError {
    /// Whether the solve ran out of budget — steps, sweeps or iterations —
    /// rather than meeting a ladder that has no answer or is mis-specified.
    ///
    /// Exhaustive, so a new variant does not compile until someone decides;
    /// a binding raises this kind as its own exception class.
    #[must_use]
    pub fn is_unconverged(&self) -> bool {
        match self {
            CalibrationError::NoConvergence { .. }
            | CalibrationError::StepNotImproving { .. }
            | CalibrationError::SweepsExhausted { .. }
            | CalibrationError::FitNotConverged { .. }
            | CalibrationError::StripNoConvergence { .. } => true,
            CalibrationError::Malformed(_)
            | CalibrationError::OverlappingPillars { .. }
            | CalibrationError::Recipe(_)
            | CalibrationError::MixedCollateral { .. }
            | CalibrationError::StepRequiresLogLinear { .. }
            | CalibrationError::NegativeHazard { .. }
            | CalibrationError::NoCorrelation { .. }
            | CalibrationError::SmoothingScheme { .. }
            | CalibrationError::Insensitive { .. }
            | CalibrationError::QuoteMismatch { .. }
            | CalibrationError::SingularJacobian
            | CalibrationError::Pricing(_)
            | CalibrationError::Curve(_)
            | CalibrationError::EmptyStrip
            | CalibrationError::MissingQuote { .. }
            | CalibrationError::SurfaceNotNormal { .. }
            | CalibrationError::SigmaAtBracketEdge { .. }
            | CalibrationError::InfeasibleTerm { .. }
            | CalibrationError::DuplicateStripExpiry { .. }
            | CalibrationError::CalibrationInstruments(_) => false,
        }
    }
}

impl std::error::Error for CalibrationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CalibrationError::Pricing(e) => Some(e),
            CalibrationError::Curve(e) => Some(e),
            CalibrationError::CalibrationInstruments(e) => Some(e),
            _ => None,
        }
    }
}

impl From<PricingError> for CalibrationError {
    fn from(e: PricingError) -> Self {
        CalibrationError::Pricing(e)
    }
}

impl From<CurveError> for CalibrationError {
    fn from(e: CurveError) -> Self {
        CalibrationError::Curve(e)
    }
}

impl From<crate::products::CalibrationInstrumentBuildError> for CalibrationError {
    fn from(e: crate::products::CalibrationInstrumentBuildError) -> Self {
        CalibrationError::CalibrationInstruments(e)
    }
}
