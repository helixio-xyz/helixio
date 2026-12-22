//! Scenarios: what a shock selects, how it moves it, and the market it
//! leaves. Nothing here mutates the market it is given.

use std::fmt;
use std::sync::Arc;

use jiff::civil::Date;

use crate::core::vocabulary::impl_vocabulary;
use crate::curves::discount::{CurveError, YieldCurve};
use crate::curves::family::{Curve, ParameterLabel};
use crate::curves::inflation::{Inflation, InflationCurve, ShockedInflation};
use crate::curves::spread::{FlatSpread, PiecewiseSpread};
use crate::curves::survival::{ShockedSurvival, Survival};
use crate::curves::transform::Shocked;
use crate::market::context::PricingError;
use crate::market::risk::{CurveId, RiskAxis, VolSurfaceId};
use crate::market::store::{MarketContext, PinnedCurve};
use crate::marketdata::fx::{CurrencyPair, FxRates};
use crate::statics::credit_identity::{CreditCurveId, CreditIndexId};
use crate::statics::daycounts::DayCountFraction;

use super::Book;

/// Why a scenario cannot be applied to a market.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ScenarioError {
    /// The leg selects an input kind no shock transform reaches.
    UnsupportedSelector {
        /// The selector as written.
        selector: String,
    },
    /// The leg names a triangulated discount key, which holds nothing to
    /// move: it is composed from its sources, and moves when they do.
    TriangulatedCurve {
        /// The selector as written.
        selector: String,
        /// The base, numerator and denominator keys it is composed from.
        sources: Vec<String>,
    },
    /// The selected family cannot carry the shape the leg asks for.
    UnsupportedShape {
        /// The selector as written.
        selector: String,
        /// The shape as written.
        shape: &'static str,
    },
    /// An FX leg names a pair the market quotes in neither direction — a
    /// cross it only derives, which cannot move alone without breaking the
    /// triangulation it is derived by.
    UnquotedPair {
        /// The pair as written.
        pair: CurrencyPair,
    },
    /// A vol leg takes a node to zero or below.
    NonPositiveVol {
        /// The selector as written.
        selector: String,
        /// The leg's amount as written: the parallel move, the slope's level,
        /// the bucket's move.
        shift: f64,
    },
    /// The selected input cannot move the way the leg's shift type asks: a
    /// curve relatively, or an FX spot absolutely.
    UnsupportedShiftType {
        /// The selector as written.
        selector: String,
        /// The shift type asked for.
        shift_type: ShiftType,
    },
    /// An FX leg moves a spot by −100% or more.
    NonPositiveSpot {
        /// The selector as written.
        selector: String,
        /// The relative move asked for.
        shift: f64,
    },
    /// A futures price leg names a contract the market quotes no price for.
    UnquotedFuture {
        /// The selector as written.
        selector: String,
    },
    /// A futures price leg takes a price to zero or below.
    NonPositivePrice {
        /// The selector as written.
        selector: String,
        /// The move asked for.
        shift: f64,
    },
    /// A quote leg names a curve pinned with no ladder — a bare curve, a
    /// fitted or jointly solved one, or one re-pinned bare — so it has no
    /// quotes to move. Its hazards move under `credit(ENTITY)`, a rate
    /// curve's zero rates under its own curve id, instead.
    NoQuotes {
        /// The selector as written.
        selector: String,
    },
    /// A curve's ladder does not solve again at the quotes a leg moved it
    /// to, or holds a calibration instrument that cannot be re-struck at a quote.
    Refit {
        /// The selector as written.
        selector: String,
        /// What the calibration refused.
        source: Box<crate::calibration::CalibrationError>,
    },
    /// A tranche model input a leg moved out of its range — a recovery floor
    /// outside `[0, 1)`, a degree of freedom not in `(2, ∞)`.
    CreditModel {
        /// The selector as written.
        selector: String,
        /// What the market refused.
        source: crate::instruments::credit::CreditError,
    },
    /// A shock curve could not be built.
    Curve(CurveError),
    /// The shocked market could not be valued.
    Pricing(PricingError),
}

impl fmt::Display for ScenarioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScenarioError::TriangulatedCurve { selector, sources } => write!(
                f,
                "a scenario cannot shift {selector}: it is a triangulated discount composed \
                 from {}, so shift those and it moves with them",
                sources.join(", ")
            ),
            ScenarioError::UnsupportedSelector { selector } => {
                write!(
                    f,
                    "a scenario cannot shift {selector}: no shock transform reaches it"
                )
            }
            ScenarioError::NonPositiveVol { selector, shift } => write!(
                f,
                "a {shift} move of {selector} takes a vol to zero or below"
            ),
            ScenarioError::UnsupportedShiftType {
                selector,
                shift_type,
            } => write!(
                f,
                "a scenario cannot move {selector} by a {} shift: a curve moves \
                 absolutely in its quote, an FX spot relatively, a vol either way",
                shift_type.code()
            ),
            ScenarioError::UnsupportedShape { selector, shape } => write!(
                f,
                "a scenario cannot apply a {shape} shape to {selector}: its shock is parallel only"
            ),
            ScenarioError::UnquotedPair { pair } => write!(
                f,
                "the market does not quote {pair} in either direction; shock the pairs it is derived from"
            ),
            ScenarioError::NonPositiveSpot { selector, shift } => write!(
                f,
                "a {shift} move of {selector} takes a spot to zero or below"
            ),
            ScenarioError::UnquotedFuture { selector } => write!(
                f,
                "{selector} names a contract the market quotes no price for; pin one with \
                 with_future_price"
            ),
            ScenarioError::NonPositivePrice { selector, shift } => write!(
                f,
                "a move of {shift} in {selector} takes a futures price to zero or below"
            ),
            ScenarioError::NoQuotes { selector } => write!(
                f,
                "{selector} selects a curve pinned with no ladder: it has no quotes to move; \
                 pin a calibrated curve, or move the curve itself (credit(NAME), discount(KEY), \
                 projection(KEY))"
            ),
            ScenarioError::Refit { selector, source } => write!(
                f,
                "the ladder under {selector} does not solve at the moved quotes: {source}"
            ),
            ScenarioError::CreditModel { selector, source } => {
                write!(f, "moving {selector}: {source}")
            }
            ScenarioError::Curve(e) => write!(f, "the shock curve could not be built: {e}"),
            ScenarioError::Pricing(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ScenarioError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ScenarioError::Curve(e) => Some(e),
            ScenarioError::Pricing(e) => Some(e),
            ScenarioError::CreditModel { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<CurveError> for ScenarioError {
    fn from(e: CurveError) -> Self {
        ScenarioError::Curve(e)
    }
}

impl From<PricingError> for ScenarioError {
    fn from(e: PricingError) -> Self {
        ScenarioError::Pricing(e)
    }
}

/// What one leg of a scenario moves.
///
/// Passive data, matched against the market's own identifiers: a selector asks
/// which input, never what it is worth.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Selector {
    /// Every input on one risk axis.
    Axis(RiskAxis),
    /// One identified curve.
    Curve(CurveId),
    /// One quoted FX spot, in the direction written: a relative move `Δ`
    /// takes `base/quote` to `S·(1 + Δ)`. The spot inside an FX-implied
    /// discount curve is held — moving it against that curve's fixed
    /// outrights would be a rate move.
    FxPair(CurrencyPair),
    /// One vol surface: a relative move `Δ` scales every node vol by
    /// `1 + Δ`, keeping the smile's shape and the quoting convention.
    VolSurface(VolSurfaceId),
    /// One FX surface's smile shape, in vol points: its risk reversal
    /// (`fx_rr(BASE/QUOTE)`) or its butterfly (`fx_bf(BASE/QUOTE)`).
    FxSmile {
        /// The surface's pair.
        pair: CurrencyPair,
        /// Which part of the smile moves.
        component: SmileComponent,
    },
    /// One pair of swap indices' market CMS spread correlation
    /// (`cms_spread_correlation(FIRST/SECOND)`), moved absolutely in
    /// correlation units by default — a term structure pillar by pillar at
    /// each pillar's expiry, a flat mark by a parallel move only. The pair is
    /// order-free, as the market keys it.
    CmsSpreadCorrelation {
        /// The first swap-index code, in the market's order.
        first: String,
        /// The second swap-index code.
        second: String,
    },
    /// One credit's CDS quotes (`credit_quotes(IDENTITY)`): the quotes of the
    /// calibration instruments its survival curve was calibrated from — a par spread, or an
    /// upfront on an upfront-quoted calibration instrument — moved absolutely in their own
    /// units by default, and the curve solved again from them in the family
    /// it was solved in. A curve pinned with no ladder has no quotes, and is
    /// refused rather than moved in its hazards.
    CreditQuotes {
        /// The credit, as the market keys its survival curve.
        credit: CreditCurveId,
    },
    /// One rate curve's par quotes (`rate_quotes(CURVE)`, CURVE a rate curve
    /// id such as `discount(USD)` or `projection(USD-SOFR)`): the quotes of
    /// the calibration instruments the curve was calibrated from — a par rate, a basis spread,
    /// a STIR future's futures rate, a bond's price — moved absolutely in
    /// their own units by default, and the curve bootstrapped again from them
    /// in the form it was solved in. A curve pinned with no refit has no
    /// quotes, and is refused rather than moved in its zero rates.
    RateQuotes {
        /// The curve, under the role the market pins it.
        curve: CurveId,
    },
    /// One credit index's tranche model input — its recovery floor
    /// (`recovery_floor(INDEX)`), its double-t factor degrees of freedom
    /// (`factor_dof(INDEX)`) or its idiosyncratic ones
    /// (`idiosyncratic_dof(INDEX)`) — moved by a parallel shift, absolutely
    /// by default, and re-pinned through the market's range check.
    TrancheModel {
        /// The credit-index id, as the market keys the mark.
        index: CreditIndexId,
        /// Which of the index's marks moves.
        input: TrancheInput,
    },
    /// One listed future's quoted price (`future_price(CONTRACT)`), moved by
    /// a parallel shift — absolutely in price points by default, or
    /// relatively. A contract the market quotes no price for is refused.
    FuturePrice(crate::statics::listed_future::ListedFutureId),
}

/// The part of an FX smile a smile-shape leg moves.
///
/// FX options are quoted as an at-the-money vol, a 25-delta risk reversal —
/// the call's vol less the put's — and a 25-delta butterfly — the wings'
/// average less ATM. A node's side is its quote: a call quote is the call
/// wing, a put quote the put wing, and the ATM quote moves with neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SmileComponent {
    /// A move `s` adds `s/2` to the call wing and takes `s/2` off the put wing.
    RiskReversal,
    /// A move `s` adds `s` to both wings.
    Butterfly,
}

/// Which of a credit index's tranche model marks a
/// [`Selector::TrancheModel`] leg moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrancheInput {
    /// The Amraoui–Hitier recovery floor.
    RecoveryFloor,
    /// The double-t factor's degrees of freedom.
    FactorDof,
    /// The double-t names' idiosyncratic degrees of freedom.
    IdiosyncraticDof,
}

impl TrancheInput {
    /// Every input, in spelling order.
    const ALL: [TrancheInput; 3] = [
        TrancheInput::RecoveryFloor,
        TrancheInput::FactorDof,
        TrancheInput::IdiosyncraticDof,
    ];

    /// The selector's prefix: `recovery_floor`, `factor_dof` or
    /// `idiosyncratic_dof`.
    fn prefix(self) -> &'static str {
        match self {
            TrancheInput::RecoveryFloor => "recovery_floor",
            TrancheInput::FactorDof => "factor_dof",
            TrancheInput::IdiosyncraticDof => "idiosyncratic_dof",
        }
    }
}

impl SmileComponent {
    /// What a move `s` adds to the node `quote` names: nothing at ATM.
    fn at(self, quote: crate::marketdata::fx_vol::DeltaQuote, s: f64) -> f64 {
        if quote.is_atm() {
            return 0.0;
        }
        match self {
            SmileComponent::RiskReversal => {
                if quote.is_call() {
                    s / 2.0
                } else {
                    -s / 2.0
                }
            }
            SmileComponent::Butterfly => s,
        }
    }

    /// The selector's prefix: `fx_rr` or `fx_bf`.
    fn prefix(self) -> &'static str {
        match self {
            SmileComponent::RiskReversal => "fx_rr",
            SmileComponent::Butterfly => "fx_bf",
        }
    }
}

impl Selector {
    /// The selector moving the market's CMS spread correlation for the swap
    /// indices `first` and `second`, in either order.
    #[must_use]
    pub fn cms_spread_correlation(first: &str, second: &str) -> Self {
        let (first, second) = crate::market::cms::correlation_pair(first, second);
        Selector::CmsSpreadCorrelation {
            first: first.to_owned(),
            second: second.to_owned(),
        }
    }

    /// The selector moving `input`, one of the credit index `index`'s
    /// tranche model marks.
    #[must_use]
    pub fn tranche_model(index: CreditIndexId, input: TrancheInput) -> Self {
        Selector::TrancheModel { index, input }
    }

    /// The selector moving the CDS quotes `entity`'s survival curve was
    /// calibrated from, and solving the curve again.
    #[must_use]
    pub fn credit_quotes(credit: CreditCurveId) -> Self {
        Selector::CreditQuotes { credit }
    }

    /// The selector moving the par quotes the rate curve `curve` was
    /// calibrated from, and bootstrapping it again.
    #[must_use]
    pub fn rate_quotes(curve: CurveId) -> Self {
        Selector::RateQuotes { curve }
    }

    /// Whether this selector admits the curve `id` names.
    #[must_use]
    pub fn admits(&self, id: &CurveId) -> bool {
        match self {
            Selector::Axis(axis) => axis_of_curve(id) == *axis,
            Selector::Curve(target) => target == id,
            Selector::FxPair(_)
            | Selector::VolSurface(_)
            | Selector::FxSmile { .. }
            | Selector::CmsSpreadCorrelation { .. }
            | Selector::CreditQuotes { .. }
            | Selector::RateQuotes { .. }
            | Selector::TrancheModel { .. }
            | Selector::FuturePrice(_) => false,
        }
    }

    /// Whether this selector reaches the vol surface `id`.
    fn admits_vol(&self, id: &VolSurfaceId) -> bool {
        match self {
            Selector::Axis(axis) => id.axis() == *axis,
            Selector::VolSurface(target) => target == id,
            Selector::Curve(_)
            | Selector::FxPair(_)
            | Selector::FxSmile { .. }
            | Selector::CmsSpreadCorrelation { .. }
            | Selector::CreditQuotes { .. }
            | Selector::RateQuotes { .. }
            | Selector::TrancheModel { .. }
            | Selector::FuturePrice(_) => false,
        }
    }

    /// Whether this selector reaches vol surfaces at all.
    fn selects_vols(&self) -> bool {
        matches!(
            self,
            Selector::Axis(
                RiskAxis::FxVol | RiskAxis::RateVol | RiskAxis::CreditVol | RiskAxis::InflationVol
            ) | Selector::VolSurface(_)
        )
    }

    /// Which FX spots this selector reaches, if any.
    fn fx_target(&self) -> Option<FxTarget> {
        match self {
            Selector::Axis(RiskAxis::Fx) => Some(FxTarget::Every),
            Selector::FxPair(pair) => Some(FxTarget::Pair(*pair)),
            Selector::Axis(_)
            | Selector::Curve(_)
            | Selector::VolSurface(_)
            | Selector::FxSmile { .. }
            | Selector::CmsSpreadCorrelation { .. }
            | Selector::CreditQuotes { .. }
            | Selector::RateQuotes { .. }
            | Selector::TrancheModel { .. }
            | Selector::FuturePrice(_) => None,
        }
    }

    /// The axes and curves no shock transform reaches.
    fn supported(&self) -> Result<(), ScenarioError> {
        let reachable = match self {
            Selector::Axis(axis) => matches!(
                axis,
                RiskAxis::Rate
                    | RiskAxis::Credit
                    | RiskAxis::Repo
                    | RiskAxis::SecuritySpread
                    | RiskAxis::Inflation
                    | RiskAxis::Fx
                    | RiskAxis::FxVol
                    | RiskAxis::RateVol
                    | RiskAxis::CreditVol
                    | RiskAxis::InflationVol
                    | RiskAxis::FuturePrice
            ),
            Selector::Curve(_)
            | Selector::FxPair(_)
            | Selector::VolSurface(_)
            | Selector::FxSmile { .. }
            | Selector::CmsSpreadCorrelation { .. }
            | Selector::CreditQuotes { .. }
            | Selector::RateQuotes { .. }
            | Selector::TrancheModel { .. }
            | Selector::FuturePrice(_) => true,
        };
        if reachable {
            Ok(())
        } else {
            Err(ScenarioError::UnsupportedSelector {
                selector: self.to_string(),
            })
        }
    }
}

impl fmt::Display for Selector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Selector::Axis(axis) => write!(f, "the {axis} axis"),
            Selector::Curve(id) => write!(f, "{id}"),
            Selector::FxPair(pair) => write!(f, "fx({pair})"),
            Selector::VolSurface(id) => write!(f, "{id}"),
            Selector::FxSmile { pair, component } => write!(f, "{}({pair})", component.prefix()),
            Selector::CmsSpreadCorrelation { first, second } => {
                write!(f, "cms_spread_correlation({first}/{second})")
            }
            Selector::CreditQuotes { credit } => write!(f, "credit_quotes({credit})"),
            Selector::RateQuotes { curve } => write!(f, "rate_quotes({curve})"),
            Selector::TrancheModel { index, input } => write!(f, "{}({index})", input.prefix()),
            Selector::FuturePrice(contract) => write!(f, "future_price({contract})"),
        }
    }
}

/// The FX spots an FX leg reaches.
#[derive(Clone, Copy, Debug, PartialEq)]
enum FxTarget {
    /// Every quoted pair, in its stored direction.
    Every,
    /// One pair, in the direction written.
    Pair(CurrencyPair),
}

/// A spelling that names no selector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectorParseError {
    /// The spelling as given.
    pub spelling: String,
    /// When the shape was a known selector but the key inside refused it —
    /// a credit identity or an index without its version — that key's
    /// reason, so the refusal is the identity parser's and not the shape's.
    pub reason: Option<String>,
}

impl SelectorParseError {
    fn shape(spelling: &str) -> Self {
        Self {
            spelling: spelling.to_owned(),
            reason: None,
        }
    }
    fn because(spelling: &str, reason: impl fmt::Display) -> Self {
        Self {
            spelling: spelling.to_owned(),
            reason: Some(reason.to_string()),
        }
    }
}

impl fmt::Display for SelectorParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} selects nothing; accepted: an axis ({}), discount(KEY), projection(KEY), credit(IDENTITY), repo(KEY), security-spread(KEY), inflation(KEY), fx(BASE/QUOTE), fx_vol(BASE/QUOTE), fx_rr(BASE/QUOTE), fx_bf(BASE/QUOTE), cms_spread_correlation(FIRST/SECOND), credit_quotes(IDENTITY), rate_quotes(CURVE), recovery_floor(INDEX), factor_dof(INDEX), idiosyncratic_dof(INDEX), swaption_vol(CCY), cap_vol(CCY), bond_yield_vol(CCY), credit_vol(IDENTITY), yoy_inflation_vol(INDEX), cpi_inflation_vol(INDEX), future_price(EXCHANGE-ROOT-YYYY-MM), future_option_vol(EXCHANGE-ROOT-YYYY-MM)",
            self.spelling,
            // The axes are the vocabulary's own list, so one added there is
            // named here.
            RiskAxis::members()
                .iter()
                .map(|axis| axis.code())
                .collect::<Vec<_>>()
                .join(", ")
        )?;
        if let Some(reason) = &self.reason {
            write!(f, "; {reason}")?;
        }
        Ok(())
    }
}

impl std::error::Error for SelectorParseError {}

impl From<RiskAxis> for Selector {
    /// Every input on the axis.
    fn from(axis: RiskAxis) -> Self {
        Selector::Axis(axis)
    }
}

impl From<CurveId> for Selector {
    /// The one curve.
    fn from(curve: CurveId) -> Self {
        Selector::Curve(curve)
    }
}

impl From<CurrencyPair> for Selector {
    /// The pair's quoted spot.
    fn from(pair: CurrencyPair) -> Self {
        Selector::FxPair(pair)
    }
}

impl From<VolSurfaceId> for Selector {
    /// The one vol surface.
    fn from(surface: VolSurfaceId) -> Self {
        Selector::VolSurface(surface)
    }
}

impl TryFrom<&str> for Selector {
    type Error = SelectorParseError;

    /// The selector `spelling` names, as [`FromStr`](std::str::FromStr) reads it.
    fn try_from(spelling: &str) -> Result<Self, Self::Error> {
        spelling.parse()
    }
}

/// The inverse of [`Display`](fmt::Display): an axis name, a curve, or
/// `fx(BASE/QUOTE)`.
impl std::str::FromStr for Selector {
    type Err = SelectorParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        // The bare axis name, or the phrase `Display` writes it as.
        let axis_name = trimmed
            .strip_prefix("the ")
            .and_then(|rest| rest.strip_suffix(" axis"))
            .unwrap_or(trimmed);
        if let Ok(axis) = axis_name.parse::<RiskAxis>() {
            return Ok(Selector::Axis(axis));
        }
        if let Some(inner) = trimmed
            .strip_prefix("fx(")
            .or_else(|| trimmed.strip_prefix("FX("))
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return inner
                .parse::<CurrencyPair>()
                .map(Selector::FxPair)
                .map_err(|_| SelectorParseError::shape(trimmed));
        }
        for component in [SmileComponent::RiskReversal, SmileComponent::Butterfly] {
            if let Some(inner) = trimmed
                .strip_prefix(component.prefix())
                .and_then(|rest| rest.strip_prefix('('))
                .and_then(|rest| rest.strip_suffix(')'))
            {
                return inner
                    .parse::<CurrencyPair>()
                    .map(|pair| Selector::FxSmile { pair, component })
                    .map_err(|_| SelectorParseError::shape(trimmed));
            }
        }
        if let Some(inner) = trimmed
            .strip_prefix("cms_spread_correlation(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return match inner.split_once('/') {
                Some((a, b)) if !a.trim().is_empty() && !b.trim().is_empty() => {
                    Ok(Selector::cms_spread_correlation(a.trim(), b.trim()))
                }
                _ => Err(SelectorParseError::shape(trimmed)),
            };
        }
        if let Some(inner) = trimmed
            .strip_prefix("credit_quotes(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return inner
                .trim()
                .parse::<CreditCurveId>()
                .map(Selector::credit_quotes)
                .map_err(|e| SelectorParseError::because(trimmed, e));
        }
        if let Some(inner) = trimmed
            .strip_prefix("rate_quotes(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return match inner.trim().parse::<CurveId>() {
                Ok(
                    curve @ (CurveId::Discount(_)
                    | CurveId::Projection(_)
                    | CurveId::Repo(_)
                    | CurveId::SecuritySpread(_)),
                ) => Ok(Selector::rate_quotes(curve)),
                _ => Err(SelectorParseError::shape(trimmed)),
            };
        }
        for input in TrancheInput::ALL {
            if let Some(inner) = trimmed
                .strip_prefix(input.prefix())
                .and_then(|rest| rest.strip_prefix('('))
                .and_then(|rest| rest.strip_suffix(')'))
            {
                return inner
                    .trim()
                    .parse::<CreditIndexId>()
                    .map(|index| Selector::tranche_model(index, input))
                    .map_err(|e| SelectorParseError::because(trimmed, e));
            }
        }
        if let Some(inner) = trimmed
            .strip_prefix("future_price(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return inner
                .trim()
                .parse::<crate::statics::listed_future::ListedFutureId>()
                .map(Selector::FuturePrice)
                .map_err(|e| SelectorParseError::because(trimmed, e));
        }
        if let Ok(id) = trimmed.parse::<VolSurfaceId>() {
            return Ok(Selector::VolSurface(id));
        }
        trimmed
            .parse::<CurveId>()
            .map(Selector::Curve)
            .map_err(|e| match e.reason {
                Some(reason) => SelectorParseError::because(trimmed, reason),
                None => SelectorParseError::shape(trimmed),
            })
    }
}

/// The risk axis a curve identifier belongs to — the classifier
/// [`axis_of`](crate::market::risk::axis_of) applies to a node, read from the
/// curve alone. Total: every curve belongs to exactly one axis.
pub(crate) fn axis_of_curve(id: &CurveId) -> RiskAxis {
    match id {
        CurveId::Discount(_) | CurveId::Projection(_) => RiskAxis::Rate,
        CurveId::Credit(_) => RiskAxis::Credit,
        CurveId::Repo(_) => RiskAxis::Repo,
        CurveId::SecuritySpread(_) => RiskAxis::SecuritySpread,
        CurveId::Inflation(_) => RiskAxis::Inflation,
    }
}

/// How much a selected quote moves, and with what shape.
///
/// The amount is in the units the input is **quoted** in: a continuously
/// compounded zero rate for a discount, projection, repo or security-spread
/// curve, a hazard for a credit curve. Nothing here is expressed in the
/// parameters a curve happens to store.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Shift {
    /// The same move at every tenor.
    Parallel(f64),
    /// `level + per_year·(τ − pivot_years)`, τ in years from the curve's own
    /// reference date — a steepener or a flattener.
    Slope {
        /// The move at the pivot.
        level: f64,
        /// How much more the move is, per year beyond the pivot.
        per_year: f64,
        /// Where the slope pivots, in years.
        pivot_years: f64,
    },
    /// A move at the pillars inside `[from, to]` and nothing outside — one
    /// bucket of a key-rate ladder.
    Bucket {
        /// The first date the move reaches.
        from: Date,
        /// The last date the move reaches.
        to: Date,
        /// The move inside the window.
        shift: f64,
    },
    /// `shift` at `peak`, falling linearly to nothing at `left` and at `right`
    /// and nothing beyond them; a missing corner holds `shift` flat on its
    /// side. One bucket of a triangular sensitivity ladder.
    Tent {
        /// Where the move starts rising, or `None` to hold it flat before `peak`.
        left: Option<Date>,
        /// Where the move is the whole of `shift`.
        peak: Date,
        /// Where the move has fallen to nothing, or `None` to hold it flat after `peak`.
        right: Option<Date>,
        /// The move at the peak.
        shift: f64,
    },
}

/// The tent's weight at `x`, its corners on the same axis: one at `peak`,
/// linear to zero at each present corner, flat on a side whose corner is absent.
fn tent_weight(x: f64, left: Option<f64>, peak: f64, right: Option<f64>) -> f64 {
    let side = |corner: Option<f64>| match corner {
        None => 1.0,
        Some(c) if (x - c) * (peak - c) <= 0.0 => 0.0,
        Some(c) => (x - c) / (peak - c),
    };
    if x <= peak { side(left) } else { side(right) }
}

/// Whether a leg's amount moves an input relatively, `x·(1 + s)`, or
/// absolutely, `x + s`.
///
/// A leg may leave it unset, and then each input moves in its default way:
/// a curve absolutely in its quote, an FX spot and a vol relatively. Naming
/// it asks for the other where one exists — a vol moved in vol points — and a
/// type an input cannot take is refused rather than invented.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShiftType {
    /// `x·(1 + s)`.
    Relative,
    /// `x + s`, in the input's own units.
    Absolute,
}

impl_vocabulary! {
    ShiftType, "shift type";
    Relative => "relative";
    Absolute => "absolute";
}

impl Shift {
    /// The shape's name, for an error that has to say which one was asked for.
    fn name(self) -> &'static str {
        match self {
            Shift::Parallel(_) => "parallel",
            Shift::Slope { .. } => "slope",
            Shift::Bucket { .. } => "bucket",
            Shift::Tent { .. } => "tent",
        }
    }

    /// The amount a leg is written with: the parallel move, the slope's move
    /// at its pivot, the bucket's move inside its window.
    fn headline(self) -> f64 {
        match self {
            Shift::Parallel(amount) => amount,
            Shift::Slope { level, .. } => level,
            Shift::Bucket { shift, .. } | Shift::Tent { shift, .. } => shift,
        }
    }

    /// The move this shape asks for at a vol node expiring `expiry_years`
    /// after `as_of`, Act/365F: a bucket's dates are measured the same way,
    /// so one rule places a node on every surface.
    fn at_expiry(self, expiry_years: f64, as_of: Date) -> f64 {
        match self {
            Shift::Parallel(amount) => amount,
            Shift::Slope {
                level,
                per_year,
                pivot_years,
            } => per_year.mul_add(expiry_years - pivot_years, level),
            Shift::Bucket { from, to, shift } => {
                let years = |date| DayCountFraction::Act365Fixed.year_fraction(as_of, date);
                if (years(from)..=years(to)).contains(&expiry_years) {
                    shift
                } else {
                    0.0
                }
            }
            Shift::Tent {
                left,
                peak,
                right,
                shift,
            } => {
                let years = |date| DayCountFraction::Act365Fixed.year_fraction(as_of, date);
                shift * tent_weight(expiry_years, left.map(years), years(peak), right.map(years))
            }
        }
    }

    /// The move this shape asks for at `date`, `tau` years from the reference.
    fn at(self, date: Date, tau: f64) -> f64 {
        match self {
            Shift::Parallel(amount) => amount,
            Shift::Slope {
                level,
                per_year,
                pivot_years,
            } => per_year.mul_add(tau - pivot_years, level),
            Shift::Bucket { from, to, shift } => {
                if (from..=to).contains(&date) {
                    shift
                } else {
                    0.0
                }
            }
            Shift::Tent {
                left,
                peak,
                right,
                shift,
            } => {
                // Days from the peak: the tent is linear in time, so any origin will do.
                let day = |d: Date| f64::from((d - peak).get_days());
                shift * tent_weight(day(date), left.map(day), 0.0, right.map(day))
            }
        }
    }
}

/// One leg of a scenario: what it moves, and by how much.
///
/// Named apart from [`Leg`](crate::cashflows::legs::Leg), the compiled strip of
/// coupons a trade pays: the two share nothing but the word, and only one of
/// them is a thing that accrues.
#[derive(Clone, Debug, PartialEq)]
pub struct ScenarioLeg {
    /// Which inputs the leg reaches.
    pub selector: Selector,
    /// The quote-space move.
    pub shift: Shift,
    /// Relative or absolute; `None` keeps the selected input's own
    /// convention.
    pub shift_type: Option<ShiftType>,
}

impl ScenarioLeg {
    /// Refuses a shift type the selected input cannot take: a curve moves
    /// absolutely in its quote, an FX spot relatively, and a vol either way.
    fn check_shift_type(&self) -> Result<(), ScenarioError> {
        let Some(shift_type) = self.shift_type else {
            return Ok(());
        };
        let takes = if self.selector.selects_vols()
            || matches!(
                self.selector,
                Selector::CmsSpreadCorrelation { .. }
                    | Selector::CreditQuotes { .. }
                    | Selector::RateQuotes { .. }
                    | Selector::TrancheModel { .. }
                    | Selector::FuturePrice(_)
                    | Selector::Axis(RiskAxis::FuturePrice)
            ) {
            true
        } else if matches!(self.selector, Selector::FxSmile { .. }) {
            // A risk reversal is quoted in vol points and is often near zero
            // or negative, so a relative move of one has no meaning.
            shift_type == ShiftType::Absolute
        } else if self.selector.fx_target().is_some() {
            shift_type == ShiftType::Relative
        } else {
            shift_type == ShiftType::Absolute
        };
        if takes {
            Ok(())
        } else {
            Err(ScenarioError::UnsupportedShiftType {
                selector: self.selector.to_string(),
                shift_type,
            })
        }
    }
}

/// A named perturbation of the market, written in the units its quotes are
/// made in.
///
/// **Passive data**, and applied by *building a market* rather than mutating
/// one: the stored curves are reference-counted and untouched, and the shocked
/// market wraps them in their family's shock transform. Two scenarios can be
/// applied to one market independently, and neither is visible to the other or
/// to anything else holding the base.
///
/// The shock owns no free parameters — a transform's parts are the curves it
/// reads — so a shocked market lifts to a vector of the **same length in the
/// same order** as its base. That is what lets a risk pass, a report and a P&L
/// attribution run under a scenario and line up with the base row for row.
#[derive(Clone, Debug, PartialEq)]
pub struct Scenario {
    /// What a report keys this scenario's row by, and the label the shock
    /// transforms carry.
    pub label: String,
    /// The legs, applied in order, so two legs on one input compose.
    pub legs: Vec<ScenarioLeg>,
    /// What an FX spot leg holds fixed on an FX-implied curve.
    pub fx_mode: FxMode,
}

/// What an FX spot move holds fixed on the FX-implied discount curves.
///
/// An FX-implied curve derives a currency's discount factors from a spot and
/// forward outrights by covered interest parity; its spot is a free parameter,
/// and the AD FX delta moves it with the outrights held. A scenario can hold
/// either side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FxMode {
    /// The implied curves are left as they are: their rates are held, so the
    /// outrights a trade reads move with the spot. The default.
    #[default]
    RatesHeld,
    /// The implied curves' spots move with the pair and their outrights are
    /// held, so their rates are re-derived by covered interest parity — what
    /// the AD FX delta measures.
    OutrightsHeld,
}

impl MarketContext {
    /// This market under `scenario`: every admitted input wrapped in its
    /// family's shock transform, everything else carried through. The receiver
    /// is untouched, and the result is a market like any other — value, risk,
    /// report and attribution all run against it.
    ///
    /// # Errors
    /// [`ScenarioError`] if a leg names an input kind that has no shock, asks
    /// a family for a shape it cannot carry, or if a shock curve is malformed.
    pub fn under(&self, scenario: &Scenario) -> Result<MarketContext, ScenarioError> {
        scenario.apply(self)
    }
}

impl Scenario {
    /// A scenario with no legs — the identity, until one is added.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            legs: Vec::new(),
            fx_mode: FxMode::RatesHeld,
        }
    }

    /// This scenario with one more leg. `selector` is a [`Selector`] or
    /// anything that converts into one without failing — a [`RiskAxis`], a
    /// [`CurveId`], a [`CurrencyPair`], a [`VolSurfaceId`]; a spelling is
    /// parsed first (`"projection(USD-SOFR)".parse()?`).
    #[must_use]
    pub fn with(mut self, selector: impl Into<Selector>, shift: Shift) -> Self {
        self.legs.push(ScenarioLeg {
            selector: selector.into(),
            shift,
            shift_type: None,
        });
        self
    }

    /// This scenario with a parallel leg: every input `selector` admits moved
    /// by `amount`, in the units it is quoted in.
    #[must_use]
    pub fn shift(self, selector: impl Into<Selector>, amount: f64) -> Self {
        self.with(selector, Shift::Parallel(amount))
    }

    /// This scenario with a slope leg: `level + per_year·(τ − pivot_years)`,
    /// τ in years from the curve's own reference date.
    #[must_use]
    pub fn slope(
        self,
        selector: impl Into<Selector>,
        level: f64,
        per_year: f64,
        pivot_years: f64,
    ) -> Self {
        self.with(
            selector,
            Shift::Slope {
                level,
                per_year,
                pivot_years,
            },
        )
    }

    /// This scenario with a bucket leg: `amount` at the pillars between
    /// `start` and `end`, nothing elsewhere.
    #[must_use]
    pub fn bucket(
        self,
        selector: impl Into<Selector>,
        start: Date,
        end: Date,
        amount: f64,
    ) -> Self {
        self.with(
            selector,
            Shift::Bucket {
                from: start,
                to: end,
                shift: amount,
            },
        )
    }

    /// This scenario with a tent leg: `amount` at `peak`, linear to nothing at
    /// `left` and `right`; a missing corner holds `amount` flat on its side.
    #[must_use]
    pub fn tent(
        self,
        selector: impl Into<Selector>,
        left: Option<Date>,
        peak: Date,
        right: Option<Date>,
        amount: f64,
    ) -> Self {
        self.with(
            selector,
            Shift::Tent {
                left,
                peak,
                right,
                shift: amount,
            },
        )
    }

    /// This scenario moving FX-implied curves' spots with every FX leg and
    /// holding their outrights ([`FxMode::OutrightsHeld`]), so an FX shock's
    /// P&L is the one the AD FX delta predicts.
    #[must_use]
    pub fn holding_outrights(mut self) -> Self {
        self.fx_mode = FxMode::OutrightsHeld;
        self
    }

    /// This scenario with one more leg, moving its inputs as `shift_type`
    /// says — a vol leg in vol points under [`ShiftType::Absolute`].
    #[must_use]
    pub fn with_shift_type(
        mut self,
        selector: impl Into<Selector>,
        shift: Shift,
        shift_type: ShiftType,
    ) -> Self {
        self.legs.push(ScenarioLeg {
            selector: selector.into(),
            shift,
            shift_type: Some(shift_type),
        });
        self
    }

    /// Every rate curve's zero rate moved by `shift`, reported under `label`.
    ///
    /// Discount **and** projection curves: a rates scenario that moved only
    /// what a book discounts on would report a basis move as a rates move.
    #[must_use]
    pub fn parallel(label: impl Into<String>, shift: f64) -> Self {
        Self::new(label).shift(RiskAxis::Rate, shift)
    }

    /// `market` under this scenario: every admitted input wrapped in its
    /// family's shock transform, everything else carried through.
    ///
    /// # Errors
    /// [`ScenarioError`] if a leg names an input kind that has no shock, asks
    /// a family for a shape it cannot carry, or if a shock curve is malformed.
    fn apply(&self, market: &MarketContext) -> Result<MarketContext, ScenarioError> {
        for leg in &self.legs {
            leg.selector.supported()?;
            leg.check_shift_type()?;
            if let Selector::Curve(id) | Selector::RateQuotes { curve: id } = &leg.selector
                && let Some(sources) = market.discount_ratio_sources(id)
            {
                return Err(ScenarioError::TriangulatedCurve {
                    selector: leg.selector.to_string(),
                    sources: sources.iter().map(ToString::to_string).collect(),
                });
            }
        }
        let mut out = market.clone();
        for leg in &self.legs {
            for (id, curve) in out.curves() {
                if !leg.selector.admits(&id) {
                    continue;
                }
                let shocked = Arc::new(self.shocked_curve(&curve, leg.shift)?);
                out = repin(out, &id, shocked);
            }
            for (entity, curve, recovery) in out.credit_curves() {
                let id = CurveId::Credit(entity.clone());
                if !leg.selector.admits(&id) {
                    continue;
                }
                let Shift::Parallel(amount) = leg.shift else {
                    return Err(ScenarioError::UnsupportedShape {
                        selector: leg.selector.to_string(),
                        shape: leg.shift.name(),
                    });
                };
                let shocked =
                    ShockedSurvival::parallel(curve.as_ref().clone(), amount, self.label.clone());
                out = out.with_credit_curve(entity, Arc::new(Survival::Shocked(shocked)), recovery);
            }
            if let Some(target) = leg.selector.fx_target() {
                let Shift::Parallel(amount) = leg.shift else {
                    return Err(ScenarioError::UnsupportedShape {
                        selector: leg.selector.to_string(),
                        shape: leg.shift.name(),
                    });
                };
                out = shocked_fx(out, &leg.selector, target, amount)?;
                if self.fx_mode == FxMode::OutrightsHeld {
                    out = shocked_fx_implied(out, target, amount)?;
                }
            }
            if leg.selector.selects_vols() {
                out = shocked_vols(out, leg)?;
            }
            if let Selector::FxSmile { pair, component } = leg.selector {
                out = shocked_smile(out, leg, pair, component)?;
            }
            if let Selector::CmsSpreadCorrelation { first, second } = &leg.selector {
                out = shocked_spread_correlation(out, leg, first, second)?;
            }
            if let Selector::CreditQuotes { credit } = &leg.selector {
                out = shocked_credit_quotes(out, leg, credit)?;
            }
            if let Selector::RateQuotes { curve } = &leg.selector {
                out = shocked_rate_quotes(out, leg, curve)?;
            }
            if let Selector::TrancheModel { index, input } = &leg.selector {
                out = shocked_tranche_model(out, leg, index, *input)?;
            }
            match &leg.selector {
                Selector::FuturePrice(contract) => {
                    out = shocked_future_prices(out, leg, Some(contract))?;
                }
                Selector::Axis(RiskAxis::FuturePrice) => {
                    out = shocked_future_prices(out, leg, None)?;
                }
                _ => {}
            }
            for (key, curve) in out.inflation_curves() {
                if !leg.selector.admits(&CurveId::Inflation(key.clone())) {
                    continue;
                }
                let shocked = self.shocked_inflation(&curve, leg.shift)?;
                out = out.with_inflation_curve(key, Arc::new(Inflation::Shocked(shocked)));
            }
        }
        Ok(out)
    }

    /// `curve` under `shift`, a move in its zero inflation rate: parallel as
    /// one level, a dated shape evaluated at the curve's nodes after its base
    /// date and interpolated between them — the rate side's rule.
    fn shocked_inflation(
        &self,
        curve: &Inflation,
        shift: Shift,
    ) -> Result<ShockedInflation, ScenarioError> {
        let base = curve.clone();
        if let Shift::Parallel(amount) = shift {
            return Ok(ShockedInflation::parallel(base, amount, self.label.clone()));
        }
        let anchor = base.base_date();
        let day_count = DayCountFraction::Act365Fixed;
        let reference = base.view::<f64>().reference_date();
        let knots: Vec<(Date, f64)> = base
            .node_dates()
            .iter()
            .copied()
            .filter(|date| *date > anchor)
            .map(|date| {
                (
                    date,
                    shift.at(date, day_count.year_fraction(reference, date)),
                )
            })
            .collect();
        if knots.is_empty() {
            // Nothing projected to hang a shape on: the curve is its anchor.
            return Ok(ShockedInflation::parallel(base, 0.0, self.label.clone()));
        }
        Ok(ShockedInflation::dated(base, &knots, self.label.clone())?)
    }

    /// `curve` under `shift`, as a shock composed onto it.
    ///
    /// A parallel move is a [`FlatSpread`], whose log discount is `−Δ·τ`, so
    /// composing it moves the zero rate by exactly `Δ` at every tenor. A dated
    /// shape is a [`PiecewiseSpread`] over the base's own pillar dates — or a
    /// tenor grid when it has none — interpolating the spread linearly between them.
    fn shocked_curve(&self, curve: &Curve, shift: Shift) -> Result<Curve, ScenarioError> {
        let base = curve.clone();
        let reference = base.view::<f64>().reference_date();
        // A repo spread is a desk's marks, not a discount curve: the shift
        // moves the spreads themselves, and the result stays a spread so the
        // key still composes over its base.
        if let Curve::RepoSpread(spread) = &base {
            let day_count = DayCountFraction::Act365Fixed;
            let moved = spread
                .moved(|date, s| s + shift.at(date, day_count.year_fraction(reference, date)))?;
            return Ok(Curve::RepoSpread(moved));
        }
        let shock = match shift {
            Shift::Parallel(amount) => Curve::FlatSpread(FlatSpread::new(reference, amount)?),
            dated => {
                let day_count = DayCountFraction::Act365Fixed;
                let mut dates: Vec<Date> = base
                    .parameter_labels()
                    .into_iter()
                    .filter_map(|label| match label {
                        ParameterLabel::Pillar(date) | ParameterLabel::Turn(date) => Some(date),
                        ParameterLabel::Meeting(_)
                        | ParameterLabel::Level
                        | ParameterLabel::Spot => None,
                    })
                    .filter(|date| *date > reference)
                    .collect();
                if dates.is_empty() {
                    // A fitted, flat or meeting-dated curve has no dated
                    // pillar to hang the shape on: lay it on a tenor grid, so
                    // the shape still moves the curve instead of vanishing:
                    // 1M to 9M, then yearly to 60Y.
                    dates = [1, 3, 6, 9]
                        .into_iter()
                        .chain((1..=60).map(|years| 12 * years))
                        .filter_map(|m| reference.checked_add(jiff::Span::new().months(m)).ok())
                        .collect();
                }
                // A tent's corners are where its slope changes: sampled there,
                // the linear spread between samples is the tent exactly.
                if let Shift::Tent {
                    left, peak, right, ..
                } = dated
                {
                    dates.extend(
                        [left, Some(peak), right]
                            .into_iter()
                            .flatten()
                            .filter(|date| *date > reference),
                    );
                    dates.sort_unstable();
                    dates.dedup();
                }
                let pillars: Vec<(Date, f64)> = dates
                    .into_iter()
                    .map(|date| {
                        let tau = day_count.year_fraction(reference, date);
                        (date, dated.at(date, tau))
                    })
                    .collect();
                Curve::PiecewiseSpread(PiecewiseSpread::new(reference, &pillars)?)
            }
        };
        Ok(Curve::Shocked(Shocked::new(
            base,
            shock,
            self.label.clone(),
        )))
    }
}

/// `market` with the smile of `pair`'s FX surface moved in vol points: the
/// leg's shape read at each smile's expiry, and applied to each node by its
/// side of ATM as `component` says. A market with no surface for the pair is
/// returned as it is, as a vol-surface selector does.
///
/// # Errors
/// [`ScenarioError::NonPositiveVol`] when the move takes a node to zero or
/// below.
fn shocked_smile(
    market: MarketContext,
    leg: &ScenarioLeg,
    pair: CurrencyPair,
    component: SmileComponent,
) -> Result<MarketContext, ScenarioError> {
    let Ok(surface) = market.fx_vols(pair) else {
        return Ok(market);
    };
    let as_of = market.reference_date();
    let shocked = surface
        .mapped_nodes(|expiry_years, quote, vol| {
            vol + component.at(quote, leg.shift.at_expiry(expiry_years, as_of))
        })
        .ok_or_else(|| ScenarioError::NonPositiveVol {
            selector: leg.selector.to_string(),
            shift: leg.shift.headline(),
        })?;
    Ok(market.with_fx_vols(shocked))
}

/// `market` with `entity`'s survival curve solved again from its CDS quotes
/// moved by `leg`: each calibration instrument's quote moved by the leg's shape at its pillar —
/// `τ` Act/365F from the curve's reference for a slope — absolutely unless
/// the leg asks for a relative move, the ladder solved in its own family
/// against its own discount at the entity's market recovery, and the result
/// re-pinned with its new ladder and refit. A market that does not hold the
/// entity is carried through.
///
/// # Errors
/// [`ScenarioError::NoQuotes`] when the entity's curve carries no ladder;
/// [`ScenarioError::Refit`] when the moved ladder does not solve.
fn shocked_credit_quotes(
    market: MarketContext,
    leg: &ScenarioLeg,
    credit: &CreditCurveId,
) -> Result<MarketContext, ScenarioError> {
    let Some(recovery) = market
        .credit_curves()
        .into_iter()
        .find_map(|(name, _, recovery)| (name == *credit).then_some(recovery))
    else {
        return Ok(market);
    };
    let Some(refit) = market.survival_refit(credit) else {
        return Err(ScenarioError::NoQuotes {
            selector: leg.selector.to_string(),
        });
    };
    let quotes = moved_quotes(leg, refit.reference, refit.calibration_instruments.iter());
    let refused = |source| ScenarioError::Refit {
        selector: leg.selector.to_string(),
        source: Box::new(source),
    };
    let solved = refit
        .requoted(&quotes)
        .and_then(|moved| moved.solve(recovery, market.fixings(), market.fx()))
        .map_err(refused)?;
    Ok(market.with_credit_curve(credit.clone(), solved, recovery))
}

/// Each calibration instrument quote moved by `leg`'s shape at the calibration instrument's pillar — `τ`
/// Act/365F from `reference` for a slope — absolutely unless the leg asks
/// for a relative move.
fn moved_quotes<'a>(
    leg: &ScenarioLeg,
    reference: Date,
    calibration_instruments: impl Iterator<Item = &'a crate::calibration::CalibrationInstrument>,
) -> Vec<f64> {
    let relative = leg.shift_type == Some(ShiftType::Relative);
    let day_count = DayCountFraction::Act365Fixed;
    calibration_instruments
        .map(|calibration_instrument| {
            let s = leg.shift.at(
                calibration_instrument.pillar,
                day_count.year_fraction(reference, calibration_instrument.pillar),
            );
            if relative {
                calibration_instrument.quote * (1.0 + s)
            } else {
                calibration_instrument.quote + s
            }
        })
        .collect()
}

/// `market` with the rate curve `id` bootstrapped again from its par quotes
/// moved by `leg` (see [`moved_quotes`]), in the form its ladder was solved
/// in — over the curves its refit holds — and re-pinned, with its new ladder
/// and refit, under every role that shares the refit: a self-discounting
/// curve pinned as a discount and a projection moves in both. A curve
/// calibrated over the moved one keeps its own curve. A market that does not
/// hold `id` is carried through.
///
/// # Errors
/// [`ScenarioError::NoQuotes`] when the curve carries no refit;
/// [`ScenarioError::Refit`] when a calibration instrument cannot be re-struck or the moved
/// ladder does not solve.
fn shocked_rate_quotes(
    market: MarketContext,
    leg: &ScenarioLeg,
    id: &CurveId,
) -> Result<MarketContext, ScenarioError> {
    if market.curve(id).is_none() {
        return Ok(market);
    }
    // A repo spread's parameters *are* the desk's quotes: move them in place,
    // over the same base, with nothing to re-solve.
    if let CurveId::Repo(key) = id
        && let Some(over) = market.repo_base(key).cloned()
        && let Some((curve, _)) = market.curve(id)
        && let Curve::RepoSpread(spread) = curve.as_ref()
    {
        let relative = leg.shift_type == Some(ShiftType::Relative);
        let day_count = DayCountFraction::Act365Fixed;
        let reference = spread.reference_date();
        let moved = spread
            .moved(|date, s| {
                let x = leg.shift.at(date, day_count.year_fraction(reference, date));
                if relative { s * (1.0 + x) } else { s + x }
            })
            .map_err(ScenarioError::Curve)?;
        return Ok(market.with_repo_spread(key.clone(), Arc::new(Curve::RepoSpread(moved)), over));
    }
    let Some(refit) = market.curve_refit(id).cloned() else {
        return Err(ScenarioError::NoQuotes {
            selector: leg.selector.to_string(),
        });
    };
    let quotes = moved_quotes(leg, refit.reference, refit.calibration_instruments.iter());
    let refused = |source| ScenarioError::Refit {
        selector: leg.selector.to_string(),
        source: Box::new(source),
    };
    let solved = refit
        .requoted(&quotes)
        .and_then(|moved| moved.solve(market.fixings(), market.fx()))
        .map_err(refused)?;
    let pinned = PinnedCurve::from(solved);
    let roles: Vec<CurveId> = market
        .curve_refits()
        .into_iter()
        .filter(|(_, other)| Arc::ptr_eq(other, &refit))
        .map(|(role, _)| role)
        .collect();
    Ok(roles
        .iter()
        .fold(market, |out, role| repin(out, role, pinned.clone())))
}

/// `market` with its CMS spread correlation for the pair moved by `leg` —
/// absolutely unless the leg asks for a relative move — and re-pinned as the
/// parameters it is, so the layout is kept. A term structure moves pillar by
/// pillar, the leg's shape read at each pillar's expiry (the vol rule); a
/// flat mark has no expiry to read a shape at, so it takes a parallel move
/// only. A market without a mark for the pair is carried through, as a vol
/// leg on a surface it does not hold.
///
/// # Errors
/// [`ScenarioError::UnsupportedShape`] for a slope or a bucket on a flat
/// mark, and the store's refusal of a result outside `[-1, 1]`.
fn shocked_spread_correlation(
    market: MarketContext,
    leg: &ScenarioLeg,
    first: &str,
    second: &str,
) -> Result<MarketContext, ScenarioError> {
    let Some(curve) = market.cms_spread_correlation(first, second) else {
        return Ok(market);
    };
    if curve.is_flat() && !matches!(leg.shift, Shift::Parallel(_)) {
        return Err(ScenarioError::UnsupportedShape {
            selector: leg.selector.to_string(),
            shape: leg.shift.name(),
        });
    }
    let as_of = market.reference_date();
    let relative = leg.shift_type == Some(ShiftType::Relative);
    let moved = curve.mapped(|expiry, _strike, rho| {
        let s = leg.shift.at_expiry(expiry.unwrap_or(0.0), as_of);
        if relative { rho * (1.0 + s) } else { rho + s }
    });
    Ok(market.with_cms_spread_correlation(first, second, moved)?)
}

/// A rate smile moved node by node: a grid's vols, or a SABR surface's ATM
/// vols with ρ and ν held. `None` when a node leaves `(0, ∞)`.
fn shocked_rate_smile(
    smile: crate::marketdata::rate_vol::RateSmileRef<'_>,
    moved: impl Fn(f64, f64) -> f64,
) -> Option<crate::marketdata::rate_vol::RateSmile> {
    use crate::marketdata::rate_vol::{RateSmile, RateSmileRef};
    match smile {
        RateSmileRef::Grid(g) => g.mapped(moved).map(RateSmile::Grid),
        RateSmileRef::Sabr(s) => s.mapped(moved).map(RateSmile::Sabr),
    }
}

/// `market` with the quoted futures prices `leg` selects moved by its
/// parallel shift — absolutely in price points unless the leg says
/// relatively — one contract, or every quoted one when `contract` is `None`.
///
/// # Errors
/// [`ScenarioError::UnsupportedShape`] for a slope or a bucket,
/// [`ScenarioError::UnquotedFuture`] for a named contract the market does not
/// quote, and [`ScenarioError::NonPositivePrice`] for a price moved to zero
/// or below.
fn shocked_future_prices(
    market: MarketContext,
    leg: &ScenarioLeg,
    contract: Option<&crate::statics::listed_future::ListedFutureId>,
) -> Result<MarketContext, ScenarioError> {
    let Shift::Parallel(amount) = leg.shift else {
        return Err(ScenarioError::UnsupportedShape {
            selector: leg.selector.to_string(),
            shape: leg.shift.name(),
        });
    };
    let targets: Vec<(crate::statics::listed_future::ListedFutureId, f64)> = match contract {
        Some(c) => match market.future_price(c) {
            Some(price) => vec![(c.clone(), price)],
            None => {
                return Err(ScenarioError::UnquotedFuture {
                    selector: leg.selector.to_string(),
                });
            }
        },
        None => market
            .future_prices()
            .map(|(c, p)| (c.clone(), p))
            .collect(),
    };
    let mut out = market;
    for (c, price) in targets {
        let moved = if leg.shift_type == Some(ShiftType::Relative) {
            price * (1.0 + amount)
        } else {
            price + amount
        };
        out = out
            .with_future_price(c, moved)
            .map_err(|_| ScenarioError::NonPositivePrice {
                selector: leg.selector.to_string(),
                shift: amount,
            })?;
    }
    Ok(out)
}

/// `market` with the credit index `index`'s tranche model mark `input`
/// moved by a parallel `leg` — absolutely unless the leg asks for a relative
/// move — and re-pinned as the parameter it is, so the layout is kept. A
/// market without the mark is carried through, as a vol leg on a surface it
/// does not hold.
///
/// # Errors
/// [`ScenarioError::UnsupportedShape`] for a slope or a bucket, and
/// [`ScenarioError::CreditModel`] for a result outside the mark's range.
fn shocked_tranche_model(
    market: MarketContext,
    leg: &ScenarioLeg,
    index: &CreditIndexId,
    input: TrancheInput,
) -> Result<MarketContext, ScenarioError> {
    let Shift::Parallel(amount) = leg.shift else {
        return Err(ScenarioError::UnsupportedShape {
            selector: leg.selector.to_string(),
            shape: leg.shift.name(),
        });
    };
    let moved = |x: f64| {
        if leg.shift_type == Some(ShiftType::Relative) {
            x * (1.0 + amount)
        } else {
            x + amount
        }
    };
    let refused = |source| ScenarioError::CreditModel {
        selector: leg.selector.to_string(),
        source,
    };
    match input {
        TrancheInput::RecoveryFloor => match market.recovery_floor(index) {
            Some(floor) => market
                .with_recovery_floor(index.clone(), moved(floor))
                .map_err(refused),
            None => Ok(market),
        },
        TrancheInput::FactorDof | TrancheInput::IdiosyncraticDof => {
            match market.copula_dof(index) {
                Some((factor, idiosyncratic)) => {
                    let (factor, idiosyncratic) = if input == TrancheInput::FactorDof {
                        (moved(factor), idiosyncratic)
                    } else {
                        (factor, moved(idiosyncratic))
                    };
                    market
                        .with_copula_dof(index.clone(), factor, idiosyncratic)
                        .map_err(refused)
                }
                None => Ok(market),
            }
        }
    }
}

/// `market` with every vol surface `leg` selects moved node by node: the
/// leg's shape read at each node's expiry, applied relatively (the default)
/// or in vol points, every surface re-pinned under its own key.
///
/// # Errors
/// [`ScenarioError::NonPositiveVol`] when the move takes any node to zero or
/// below — up front for a relative parallel move of −100% or more, so the
/// refusal does not depend on which surfaces the market holds.
fn shocked_vols(market: MarketContext, leg: &ScenarioLeg) -> Result<MarketContext, ScenarioError> {
    let refusal = || ScenarioError::NonPositiveVol {
        selector: leg.selector.to_string(),
        shift: leg.shift.headline(),
    };
    let absolute = leg.shift_type == Some(ShiftType::Absolute);
    if let Shift::Parallel(amount) = leg.shift
        && !absolute
        && 1.0 + amount <= 0.0
    {
        return Err(refusal());
    }
    let as_of = market.reference_date();
    let moved = |expiry_years: f64, vol: f64| {
        let s = leg.shift.at_expiry(expiry_years, as_of);
        if absolute { vol + s } else { vol * (1.0 + s) }
    };
    let mut out = market;
    for id in out.vol_surface_ids() {
        if !leg.selector.admits_vol(&id) {
            continue;
        }
        out = match id {
            VolSurfaceId::Fx(pair) => match out.fx_vols(pair) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_fx_vols(shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::Swaption(ccy) => match out.swaption_smile(ccy) {
                Ok(smile) => {
                    let shocked = shocked_rate_smile(smile, moved).ok_or_else(refusal)?;
                    out.with_swaption_vols(ccy, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::Cap(ccy) => match out.cap_smile(ccy) {
                Ok(smile) => {
                    let shocked = shocked_rate_smile(smile, moved).ok_or_else(refusal)?;
                    out.with_cap_vols(ccy, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::BondYield(key) => match out.bond_yield_vols(&key) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_bond_yield_vols(key, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::Credit(name) => match out.credit_vols(&name) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_credit_vols(name, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::Equity(name) => match out.equity_vols(&name) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_equity_vols(&name, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::FutureOption(contract) => match out.future_option_vols(&contract) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_future_option_vols(contract, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::YoyInflation(index) => match out.yoy_vols(&index) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_yoy_vols(&index, shocked)
                }
                Err(_) => out,
            },
            VolSurfaceId::CpiInflation(index) => match out.cpi_vols(&index) {
                Ok(s) => {
                    let shocked = s.mapped(moved).ok_or_else(refusal)?;
                    out.with_cpi_vols(&index, shocked)
                }
                Err(_) => out,
            },
        };
    }
    Ok(out)
}

/// `market` with its quoted FX spots moved by `1 + amount`: every stored pair
/// for the axis, or the one `target` names — inverted where the market
/// stores it the other way round, so the named direction moves by exactly
/// `1 + amount`. Crosses move with the legs they are derived from.
fn shocked_fx(
    market: MarketContext,
    selector: &Selector,
    target: FxTarget,
    amount: f64,
) -> Result<MarketContext, ScenarioError> {
    let factor = 1.0 + amount;
    if factor <= 0.0 {
        return Err(ScenarioError::NonPositiveSpot {
            selector: selector.to_string(),
            shift: amount,
        });
    }
    let fx = market.fx();
    let stored = fx.parameter_keys();
    if let FxTarget::Pair(pair) = target
        && !stored.contains(&pair)
        && !stored.contains(&pair.inverse())
    {
        return Err(ScenarioError::UnquotedPair { pair });
    }
    let quotes: Vec<(CurrencyPair, f64)> = stored
        .iter()
        .zip(fx.parameters())
        .map(|(pair, rate)| {
            let moved = match target {
                FxTarget::Every => rate * factor,
                FxTarget::Pair(t) if t == *pair => rate * factor,
                FxTarget::Pair(t) if t.inverse() == *pair => rate / factor,
                FxTarget::Pair(_) => *rate,
            };
            (*pair, moved)
        })
        .collect();
    let shocked = FxRates::from_quotes(&quotes)
        .map_err(|e| ScenarioError::Pricing(PricingError::MarketData(e)))?;
    Ok(market.with_fx_rates(shocked))
}

/// `market` with every FX-implied curve the FX leg reaches moved to its
/// spot times `1 + amount` — divided, where the curve quotes the pair the
/// other way round — with its outrights held. An axis leg reaches every
/// implied curve; a pair leg the ones stating that pair.
///
/// # Errors
/// [`ScenarioError::Curve`] if a moved spot is refused.
fn shocked_fx_implied(
    market: MarketContext,
    target: FxTarget,
    amount: f64,
) -> Result<MarketContext, ScenarioError> {
    let factor = 1.0 + amount;
    let mut out = market;
    for (id, curve) in out.curves() {
        let Curve::FxImplied(implied) = curve.as_ref() else {
            continue;
        };
        let spot = match (target, implied.pair()) {
            (FxTarget::Every, _) => implied.spot() * factor,
            (FxTarget::Pair(t), Some(p)) if p == t => implied.spot() * factor,
            (FxTarget::Pair(t), Some(p)) if p == t.inverse() => implied.spot() / factor,
            (FxTarget::Pair(_), _) => continue,
        };
        let moved = implied.with_spot(spot).map_err(ScenarioError::Curve)?;
        out = repin(out, &id, Arc::new(Curve::FxImplied(moved)));
    }
    Ok(out)
}

/// `market` with the curve `id` names replaced by `curve`: re-pins `curve`
/// under the role `id` names. A credit or an inflation `id` is not re-pinned
/// here (each has its own builder) and returns `market` unchanged.
///
/// A shocked curve arrives here as a bare `Arc`, which pins with **no**
/// provenance and so clears whatever ladder the unshocked curve was pinned with.
/// That is deliberate and not incidental: the ladder calibrated the original, it
/// does not reprice the shock, and a par measure under a scenario should fail
/// loud rather than flip risk through a Jacobian describing a curve that is no
/// longer there.
pub(crate) fn repin(
    market: MarketContext,
    id: &CurveId,
    curve: impl Into<PinnedCurve>,
) -> MarketContext {
    match id {
        CurveId::Discount(spec) => market.with_discount(spec.clone(), curve),
        CurveId::Projection(key) => market.with_projection(key.clone(), curve),
        // A spread re-pins over the base it was declared over, so a shocked
        // spread still composes; a whole curve re-pins whole.
        CurveId::Repo(key) => match market.repo_base(key).cloned() {
            Some(over) => market.with_repo_spread(key.clone(), curve, over),
            None => market.with_repo_curve(key.clone(), curve),
        },
        CurveId::SecuritySpread(key) => market.with_security_spread(key.clone(), curve),
        // Credit and inflation are different closed sets, re-pinned by their
        // own builders; neither is among the curves a rate walk visits.
        CurveId::Credit(_) | CurveId::Inflation(_) => market,
    }
}

/// The book's value under `scenario`, against a market nothing mutates.
///
/// The shorthand for `book.npv_on(&market.under(scenario)?)`
/// — when more than a value is wanted, apply the scenario and use the shocked
/// market like any other.
///
/// # Errors
/// [`ScenarioError`] from building the shocked market or from a pricer.
pub fn npv_under(
    book: &Book,
    market: &MarketContext,
    scenario: &Scenario,
) -> Result<f64, ScenarioError> {
    let shocked = market.under(scenario)?;
    let lifted = shocked.lift::<f64>();
    let view = shocked.view(&lifted)?;
    Ok(book.npv_with(&view)?)
}
