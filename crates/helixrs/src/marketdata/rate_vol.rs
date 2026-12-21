//! Rate volatility surfaces: at-the-money vols on an expiry × tenor grid, as
//! a market-data store.
//!
//! A swaption market quotes one vol per `(option expiry, underlying tenor)`
//! under an explicit [`VolConvention`] — normal (Bachelier) or lognormal
//! (Black-76) — and the convention is authoritative: the engine that prices
//! off the surface is chosen by the data, never inferred from the rate level.
//! Both axes are **year fractions**, not dates, because the same grid serves a
//! second reader: a bond option queries the tenor axis at the underlying's
//! forward modified duration, which has no date. The surface is unit-agnostic
//! on purpose; the reader decides what it passes.
//!
//! Like the FX vol store this one holds passive `f64` node vols and lifts
//! them: a view interpolates **in the pricing mode**, so a queried vol carries
//! the adjoints of the nodes it read and vega per node arrives on its own risk
//! axis from the ordinary risk pass.
//!
//! **Interpolation (the named rule):** linear in *vol* across the tenor axis,
//! then by default linear in *total variance* `σ²·T` across the expiry axis, with **flat
//! vol extrapolation** beyond either grid edge. A uniform bump of every node
//! therefore does not move an interpolated vol by the same amount — node vega
//! is what a desk hedges with, and the sum of node vegas is not the vega of
//! the interpolated vol.

use std::borrow::Cow;
use std::fmt;

use crate::core::scalar::Scalar;
use crate::core::vocabulary::impl_vocabulary;
use crate::marketdata::MarketDataError;

/// The quoting convention a rate vol is expressed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum VolConvention {
    /// Normal (Bachelier) volatility — absolute, valid at negative rates.
    Normal,
    /// Lognormal (Black-76) volatility — relative.
    Lognormal,
}

impl_vocabulary! {
    VolConvention, "volatility convention";
    Normal    => "normal";
    Lognormal => "lognormal";
}

/// A surface that cannot be built or cannot answer.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum RateVolError {
    /// An empty or non-ascending axis, a ragged grid, or a non-finite or
    /// non-positive vol.
    Malformed(&'static str),
    /// A read named a coordinate the surface's strike axis does not carry.
    WrongStrikeAxis {
        /// What the read asked for.
        asked: &'static str,
        /// What the surface's axis measures.
        carried: &'static str,
    },
    /// A substituted view was handed the wrong number of parameters.
    ParameterCountMismatch {
        /// How many the surface has.
        expected: usize,
        /// How many were supplied.
        given: usize,
    },
    /// The SABR formula or its ATM solve refused the inputs.
    Sabr(crate::models::sabr::SabrError),
}

impl fmt::Display for RateVolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RateVolError::Malformed(why) => write!(f, "malformed rate vol surface: {why}"),
            RateVolError::WrongStrikeAxis { asked, carried } => write!(
                f,
                "this surface is quoted at {carried}, so it cannot be read at {asked}"
            ),
            RateVolError::ParameterCountMismatch { expected, given } => write!(
                f,
                "this surface has {expected} node vols, but {given} were supplied"
            ),
            RateVolError::Sabr(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RateVolError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sabr(error) => Some(error),
            _ => None,
        }
    }
}

impl From<RateVolError> for MarketDataError {
    fn from(e: RateVolError) -> Self {
        match e {
            RateVolError::ParameterCountMismatch { expected, given } => {
                MarketDataError::ParameterCountMismatch { expected, given }
            }
            RateVolError::Malformed(why) => MarketDataError::Malformed(why),
            RateVolError::WrongStrikeAxis { .. } => {
                MarketDataError::Malformed("a vol surface was read on the wrong strike axis")
            }
            RateVolError::Sabr(_) => MarketDataError::Malformed(
                "the SABR smile cannot be read at these parameters and this strike",
            ),
        }
    }
}

/// What the numbers on a surface's strike axis measure.
///
/// A cap market quotes a smile at absolute rates; a swaption cube quotes one
/// at spreads to the at-the-money forward, resolving a column as
/// `strike = atm_forward + spread`. The two are not the same
/// coordinate, and a reader holding one cannot name the other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum StrikeAxis {
    /// Absolute rate strikes — what a cap quotes, and what a smiled surface
    /// means unless its axis says otherwise.
    #[default]
    Absolute,
    /// Additive offsets from the at-the-money forward, as a swaption cube's
    /// strike spreads are.
    SpreadToAtm,
}

impl_vocabulary! {
    StrikeAxis, "strike axis";
    Absolute    => "absolute";
    SpreadToAtm => "spread_to_atm";
}

/// A year fraction as basis points of a year — the exactly comparable form a
/// risk key carries. Grid pillars are small positive year counts, so the
/// product is a modest positive integer and the cast can neither truncate
/// nor lose a sign.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn years_basis_points(years: f64) -> u32 {
    (years * 10_000.0).round() as u32
}

/// A rate strike as basis points — the exactly comparable form a risk key
/// carries, signed because a cap market quotes a strike below zero. Strikes
/// are small rates, so the product is a modest integer and the cast can
/// neither truncate nor overflow.
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn rate_basis_points(rate: f64) -> i32 {
    (rate * 10_000.0).round() as i32
}

/// Strictly ascending, finite, non-empty.
fn ascending_axis(xs: &[f64], what: &'static str) -> Result<(), RateVolError> {
    if xs.is_empty() {
        return Err(RateVolError::Malformed(match what {
            "expiry" => "a surface needs at least one expiry",
            "strike" => "a smile needs at least one strike",
            _ => "a surface needs at least one tenor",
        }));
    }
    if xs.iter().any(|x| !x.is_finite()) {
        return Err(RateVolError::Malformed("a pillar must be finite"));
    }
    if xs.windows(2).any(|w| w[0] >= w[1]) {
        return Err(RateVolError::Malformed(match what {
            "expiry" => "expiry pillars must be strictly ascending",
            "strike" => "strike pillars must be strictly ascending",
            _ => "tenor pillars must be strictly ascending",
        }));
    }
    Ok(())
}

/// A rate vol surface over `(expiry_years, tenor_years)`, optionally carrying a
/// smile in absolute rate strikes.
///
/// Pillars are strictly ascending. Parameters are ordered expiry-major, then
/// tenor, then strike, so a surface quoted at the money — one strike, unnamed —
/// lays its grid out exactly as `expiries.len() × tenors.len()` row-major.
/// Off-node queries follow the module's named interpolation rule.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RateVolSurface {
    expiries: Vec<f64>,
    tenors: Vec<f64>,
    /// Ascending strike pillars where the surface carries a smile; `None` is a
    /// surface quoted at the money, which reads flat in strike. What the
    /// numbers mean is `strike_axis`.
    strikes: Option<Vec<f64>>,
    /// Whether `strikes` are absolute rates or spreads to the at-the-money
    /// forward. Absolute unless a constructor says otherwise.
    strike_axis: StrikeAxis,
    /// Node vols in parameter order — the free parameters.
    vols: Vec<f64>,
    linear_volatility: bool,
    convention: VolConvention,
    /// The day count the expiry axis is measured on: the years from
    /// valuation to an option's fixing or expiry, for the read and for the
    /// variance. Act/365F unless the surface says otherwise.
    day_count: crate::statics::daycounts::DayCountFraction,
}

impl RateVolSurface {
    /// Interpolate volatility directly across expiries when enabled.
    /// The default interpolates total variance. Both rules extrapolate flat volatility.
    #[must_use]
    pub fn with_linear_volatility(mut self, enabled: bool) -> Self {
        self.linear_volatility = enabled;
        self
    }

    /// Whether interpolation across expiries is linear in volatility.
    pub fn linear_volatility(&self) -> bool {
        self.linear_volatility
    }

    /// This surface with every node vol multiplied by `factor` — a relative
    /// vol shock. Axes, strikes, strike axis and quoting convention carry
    /// over, so a smile keeps its shape and a normal surface stays normal.
    ///
    /// A positive factor keeps every node positive and finite, so this
    /// cannot fail; a caller refuses a non-positive one first.
    #[must_use]
    pub fn scaled(&self, factor: f64) -> Self {
        Self {
            vols: self.vols.iter().map(|v| v * factor).collect(),
            ..self.clone()
        }
    }

    /// This surface with each node vol replaced by `f(expiry_years, vol)` —
    /// a vol shock by expiry. `None` when a node leaves `(0, ∞)`. Axes,
    /// strikes and convention carry over.
    #[must_use]
    pub fn mapped(&self, f: impl Fn(f64, f64) -> f64) -> Option<Self> {
        // Expiry-major: each expiry owns an equal block of nodes.
        let per_expiry = self.vols.len() / self.expiries.len();
        let vols: Vec<f64> = self
            .vols
            .iter()
            .enumerate()
            .map(|(i, v)| f(self.expiries[i / per_expiry], *v))
            .collect();
        vols.iter()
            .all(|v| v.is_finite() && *v > 0.0)
            .then(|| Self {
                vols,
                ..self.clone()
            })
    }

    /// A surface from ascending `expiries` (years) × `tenors` (years) and one
    /// row of vols per expiry, in tenor order.
    ///
    /// # Errors
    /// [`RateVolError::Malformed`] on an empty or non-ascending axis, a row
    /// count or row length that does not match the axes, or a non-finite or
    /// non-positive vol.
    pub fn new(
        expiries: Vec<f64>,
        tenors: Vec<f64>,
        rows: &[Vec<f64>],
        convention: VolConvention,
    ) -> Result<Self, RateVolError> {
        ascending_axis(&expiries, "expiry")?;
        ascending_axis(&tenors, "tenor")?;
        if rows.len() != expiries.len() {
            return Err(RateVolError::Malformed(
                "the grid needs exactly one row of vols per expiry",
            ));
        }
        let mut vols = Vec::with_capacity(expiries.len() * tenors.len());
        for row in rows {
            if row.len() != tenors.len() {
                return Err(RateVolError::Malformed(
                    "every row of the grid needs exactly one vol per tenor",
                ));
            }
            for v in row {
                if !v.is_finite() || *v <= 0.0 {
                    return Err(RateVolError::Malformed(
                        "a node vol must be finite and strictly positive",
                    ));
                }
                vols.push(*v);
            }
        }
        Ok(RateVolSurface {
            expiries,
            tenors,
            strikes: None,
            strike_axis: StrikeAxis::Absolute,
            vols,
            convention,
            linear_volatility: false,
            day_count: crate::statics::daycounts::DayCountFraction::Act365Fixed,
        })
    }

    /// A surface carrying a smile: the cap market's quote grid of ascending
    /// `expiries` (years) at one `tenor_years` across ascending absolute rate
    /// `strikes`, with one row of vols per expiry and one entry per strike.
    ///
    /// # Errors
    /// [`RateVolError::Malformed`] on an empty or non-ascending axis, a row
    /// count or row length that does not match the axes, or a non-finite or
    /// non-positive vol.
    pub fn smile(
        expiries: Vec<f64>,
        tenor_years: f64,
        strikes: Vec<f64>,
        rows: &[Vec<f64>],
        convention: VolConvention,
    ) -> Result<Self, RateVolError> {
        ascending_axis(&expiries, "expiry")?;
        ascending_axis(&strikes, "strike")?;
        if !tenor_years.is_finite() {
            return Err(RateVolError::Malformed("a pillar must be finite"));
        }
        if rows.len() != expiries.len() {
            return Err(RateVolError::Malformed(
                "the grid needs exactly one row of vols per expiry",
            ));
        }
        let mut vols = Vec::with_capacity(expiries.len() * strikes.len());
        for row in rows {
            if row.len() != strikes.len() {
                return Err(RateVolError::Malformed(
                    "every row of the grid needs exactly one vol per strike",
                ));
            }
            for v in row {
                if !v.is_finite() || *v <= 0.0 {
                    return Err(RateVolError::Malformed(
                        "a node vol must be finite and strictly positive",
                    ));
                }
                vols.push(*v);
            }
        }
        Ok(RateVolSurface {
            expiries,
            tenors: vec![tenor_years],
            strikes: Some(strikes),
            strike_axis: StrikeAxis::Absolute,
            vols,
            convention,
            linear_volatility: false,
            day_count: crate::statics::daycounts::DayCountFraction::Act365Fixed,
        })
    }

    /// A surface over all three axes: ascending `expiries` (years), ascending
    /// `tenors` (years) and ascending absolute rate `strikes`, with one vol per
    /// triple — `cells[expiry][tenor][strike]`.
    ///
    /// The cap market quotes one index at a time, which is what
    /// [`smile`](Self::smile) takes; this is the surface a currency needs when
    /// two index tenors both carry a skew.
    ///
    /// # Errors
    /// [`RateVolError::Malformed`] on an empty or non-ascending axis, a nesting
    /// whose lengths do not match the axes, or a non-finite or non-positive
    /// vol.
    pub fn cube(
        expiries: Vec<f64>,
        tenors: Vec<f64>,
        strikes: Vec<f64>,
        cells: &[Vec<Vec<f64>>],
        convention: VolConvention,
    ) -> Result<Self, RateVolError> {
        ascending_axis(&expiries, "expiry")?;
        ascending_axis(&tenors, "tenor")?;
        ascending_axis(&strikes, "strike")?;
        if cells.len() != expiries.len() {
            return Err(RateVolError::Malformed(
                "the cube needs exactly one row of vols per expiry",
            ));
        }
        let mut vols = Vec::with_capacity(expiries.len() * tenors.len() * strikes.len());
        for row in cells {
            if row.len() != tenors.len() {
                return Err(RateVolError::Malformed(
                    "every row of the cube needs exactly one cell per tenor",
                ));
            }
            for cell in row {
                if cell.len() != strikes.len() {
                    return Err(RateVolError::Malformed(
                        "every cell of the cube needs exactly one vol per strike",
                    ));
                }
                for v in cell {
                    if !v.is_finite() || *v <= 0.0 {
                        return Err(RateVolError::Malformed(
                            "a node vol must be finite and strictly positive",
                        ));
                    }
                    vols.push(*v);
                }
            }
        }
        Ok(RateVolSurface {
            expiries,
            tenors,
            strikes: Some(strikes),
            strike_axis: StrikeAxis::Absolute,
            vols,
            convention,
            linear_volatility: false,
            day_count: crate::statics::daycounts::DayCountFraction::Act365Fixed,
        })
    }

    /// This surface with its expiry axis measured on `day_count`: time to each fixing
    /// or expiry is counted on it, both to read the vol and as the variance
    /// time.
    #[must_use]
    pub fn with_day_count(
        mut self,
        day_count: crate::statics::daycounts::DayCountFraction,
    ) -> Self {
        self.day_count = day_count;
        self
    }

    /// The day count the expiry axis is measured on.
    #[must_use]
    pub fn day_count(&self) -> crate::statics::daycounts::DayCountFraction {
        self.day_count
    }

    /// The quoting convention, which selects the pricing formula.
    #[must_use]
    pub fn convention(&self) -> VolConvention {
        self.convention
    }

    /// The expiry pillars, in years, ascending.
    #[must_use]
    pub fn expiries(&self) -> &[f64] {
        &self.expiries
    }

    /// The tenor pillars, in years, ascending.
    #[must_use]
    pub fn tenors(&self) -> &[f64] {
        &self.tenors
    }

    /// The strike pillars, ascending, where the surface carries a smile.
    #[must_use]
    pub fn strikes(&self) -> Option<&[f64]> {
        self.strikes.as_deref()
    }

    /// Whether the surface carries a smile — a strike axis its reads collapse.
    #[must_use]
    pub fn is_smiled(&self) -> bool {
        self.strikes.is_some()
    }

    /// What the strike pillars measure: absolute rates, or spreads to the
    /// at-the-money forward.
    #[must_use]
    pub fn strike_axis(&self) -> StrikeAxis {
        self.strike_axis
    }

    /// The same cube, read at **spreads to the at-the-money forward** rather
    /// than at absolute rates — as a swaption cube is quoted, its columns
    /// resolving as `strike = atm_forward + spread`.
    ///
    /// Each node holds the total vol at its own spread, not a spread over a
    /// separate at-the-money surface, so every node stays one free parameter
    /// of the risk lift.
    #[must_use]
    pub fn over_the_forward(mut self) -> Self {
        self.strike_axis = StrikeAxis::SpreadToAtm;
        self
    }

    /// How many strike columns the grid holds: one where there is no smile.
    fn strike_count(&self) -> usize {
        self.strikes.as_ref().map_or(1, Vec::len)
    }

    /// The free parameters — every node vol, row-major by expiry.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.vols
    }

    /// `(expiry_years, tenor_years, strike)` per parameter, in parameter order,
    /// with no strike where the surface carries no smile.
    #[must_use]
    pub fn parameter_keys(&self) -> Vec<(f64, f64, Option<f64>)> {
        let strikes: Vec<Option<f64>> = match &self.strikes {
            Some(ks) => ks.iter().map(|k| Some(*k)).collect(),
            None => vec![None],
        };
        let mut keys = Vec::with_capacity(self.vols.len());
        for e in &self.expiries {
            for t in &self.tenors {
                for k in &strikes {
                    keys.push((*e, *t, *k));
                }
            }
        }
        keys
    }

    /// How many parameters the surface holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.vols.len()
    }

    /// Whether the surface holds no parameters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.vols.is_empty()
    }

    /// The surface at mode `R`: the passive lift borrows, every active mode
    /// converts.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> RateVolView<'_, R> {
        RateVolView {
            data: self,
            params: R::lift(&self.vols),
        }
    }

    /// The surface over a caller's parameter vector.
    ///
    /// # Errors
    /// [`RateVolError::ParameterCountMismatch`] on the wrong length.
    pub fn view_with<'a, R: Scalar>(
        &'a self,
        params: &'a [R],
    ) -> Result<RateVolView<'a, R>, RateVolError> {
        if params.len() != self.vols.len() {
            return Err(RateVolError::ParameterCountMismatch {
                expected: self.vols.len(),
                given: params.len(),
            });
        }
        Ok(RateVolView {
            data: self,
            params: Cow::Borrowed(params),
        })
    }
}

/// A rate smile as a registry holds it: a grid, or a SABR surface beside it.
#[derive(Clone, Debug, PartialEq)]
pub enum RateSmile {
    /// A grid of quoted vols, read by interpolation.
    Grid(RateVolSurface),
    /// A SABR model smile.
    Sabr(crate::marketdata::sabr::SabrVolSurface),
}

impl From<RateVolSurface> for RateSmile {
    fn from(surface: RateVolSurface) -> Self {
        RateSmile::Grid(surface)
    }
}

impl From<crate::marketdata::sabr::SabrVolSurface> for RateSmile {
    fn from(surface: crate::marketdata::sabr::SabrVolSurface) -> Self {
        RateSmile::Sabr(surface)
    }
}

/// A rate smile as a registry holds it, borrowed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RateSmileRef<'a> {
    /// A grid.
    Grid(&'a RateVolSurface),
    /// A SABR surface.
    Sabr(&'a crate::marketdata::sabr::SabrVolSurface),
}

/// A rate smile lifted into mode `R`, whichever representation it is.
#[derive(Clone, Debug)]
pub enum RateSmileView<'a, R: Scalar> {
    /// A grid.
    Grid(RateVolView<'a, R>),
    /// A SABR surface.
    Sabr(crate::marketdata::sabr::SabrVolView<'a, R>),
}

impl<'a, R: Scalar> RateSmileView<'a, R> {
    /// The day count the smile's expiries are measured on: a grid's own, a
    /// SABR surface's Act/365F.
    #[must_use]
    pub fn day_count(&self) -> crate::statics::daycounts::DayCountFraction {
        match self {
            RateSmileView::Grid(g) => g.day_count(),
            RateSmileView::Sabr(_) => crate::statics::daycounts::DayCountFraction::Act365Fixed,
        }
    }

    /// The smile's convention.
    #[must_use]
    pub fn convention(&self) -> VolConvention {
        match self {
            RateSmileView::Grid(g) => g.convention(),
            RateSmileView::Sabr(s) => s.convention(),
        }
    }

    /// The vol at `(expiry_years, tenor_years)` of `strike` at `forward` —
    /// the read every smiled product makes. A grid reads at
    /// the spread `strike − forward` (the forward's passive value) on a
    /// surface quoted at spreads, at the strike on one quoted at absolute
    /// strikes, at the money on one without a smile; the forward carries no
    /// derivative through it. A SABR surface reads its model at the forward,
    /// so the forward's adjoints flow through the vol.
    ///
    /// # Errors
    /// [`RateVolError::Sabr`] where the SABR smile refuses.
    pub fn vol_at(
        &self,
        expiry_years: f64,
        tenor_years: f64,
        forward: R,
        strike: f64,
    ) -> Result<R, RateVolError> {
        match self {
            RateSmileView::Grid(g) => match (g.strikes(), g.strike_axis()) {
                (Some(_), StrikeAxis::SpreadToAtm) => {
                    g.vol_at_spread(expiry_years, tenor_years, strike - forward.value())
                }
                _ => g.vol_at_strike(expiry_years, tenor_years, strike),
            },
            RateSmileView::Sabr(s) => s.vol_at(expiry_years, tenor_years, forward, strike),
        }
    }

    /// The displacement a lognormal vol off this smile is priced at: a
    /// shifted-lognormal SABR smile's shift, zero on a grid (whose lognormal
    /// vols are plain Black) and on a normal smile (which a shift leaves
    /// unchanged).
    #[must_use]
    pub fn displacement(&self) -> f64 {
        match self {
            RateSmileView::Sabr(s) if s.convention() == VolConvention::Lognormal => {
                s.surface().shift()
            }
            _ => 0.0,
        }
    }

    /// The undiscounted option on `forward` at `strike` at `vol` over `t`,
    /// priced in this smile's convention: Bachelier for a normal smile,
    /// Black-76 at [`displacement`](Self::displacement) for a lognormal one.
    /// A grid's lognormal read prices exactly as plain Black-76.
    ///
    /// # Errors
    /// [`ModelError::NotLognormal`] for a non-positive displaced forward or
    /// strike under a lognormal smile.
    ///
    /// [`ModelError::NotLognormal`]: crate::models::analytic::ModelError::NotLognormal
    pub fn undiscounted(
        &self,
        forward: R,
        strike: f64,
        vol: R,
        t: f64,
        kind: crate::models::analytic::OptionKind,
    ) -> Result<R, crate::models::analytic::ModelError> {
        use crate::models::analytic::{bachelier, black76};
        match self.convention() {
            VolConvention::Normal => Ok(bachelier(forward, strike, vol, t, kind)),
            VolConvention::Lognormal => match self.displacement() {
                0.0 => black76(forward, strike, vol, t, kind),
                d => black76(forward + d, strike + d, vol, t, kind),
            },
        }
    }

    /// The grid, where the smile is one — for the reads only a grid answers.
    #[must_use]
    pub fn grid(&self) -> Option<&RateVolView<'a, R>> {
        match self {
            RateSmileView::Grid(g) => Some(g),
            RateSmileView::Sabr(_) => None,
        }
    }

    /// The derivative-free projection.
    #[must_use]
    pub fn passive(&self) -> RateSmileView<'a, f64> {
        match self {
            RateSmileView::Grid(g) => RateSmileView::Grid(g.passive()),
            RateSmileView::Sabr(s) => RateSmileView::Sabr(s.passive()),
        }
    }
}

/// Where a passive coordinate falls on an axis, found once and applied to
/// every row a read collapses: one node at or beyond an edge, or the two
/// around it and the weight of the upper. Linear between them, flat outside;
/// the coordinate is passive, so only the node vols carry derivatives.
#[derive(Clone, Copy)]
enum Bracket {
    At(usize),
    Between { lo: usize, hi: usize, w: f64 },
}

impl Bracket {
    fn locate(nodes: &[f64], x: f64) -> Self {
        let n = nodes.len();
        if x <= nodes[0] {
            return Bracket::At(0);
        }
        if x >= nodes[n - 1] {
            return Bracket::At(n - 1);
        }
        let hi = nodes.partition_point(|&node| node <= x);
        let lo = hi - 1;
        let w = (x - nodes[lo]) / (nodes[hi] - nodes[lo]);
        Bracket::Between { lo, hi, w }
    }

    fn apply<R: Scalar>(self, at: impl Fn(usize) -> R) -> R {
        match self {
            Bracket::At(i) => at(i),
            Bracket::Between { lo, hi, w } => {
                let (below, above) = (at(lo), at(hi));
                below + (above - below) * w
            }
        }
    }
}

/// A surface lifted into mode `R`.
#[derive(Clone, Debug)]
pub struct RateVolView<'a, R: Scalar> {
    data: &'a RateVolSurface,
    params: Cow<'a, [R]>,
}

impl<'a, R: Scalar> RateVolView<'a, R> {
    /// The lifted node vols, in parameter order.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The surface's convention.
    #[must_use]
    pub fn convention(&self) -> VolConvention {
        self.data.convention
    }

    /// The day count the surface's expiry axis is measured on.
    #[must_use]
    pub fn day_count(&self) -> crate::statics::daycounts::DayCountFraction {
        self.data.day_count
    }

    /// The strike pillars, on the surface's own strike axis, where it
    /// carries a smile.
    #[must_use]
    pub fn strikes(&self) -> Option<&[f64]> {
        self.data.strikes()
    }

    /// What the surface's strike pillars measure.
    #[must_use]
    pub fn strike_axis(&self) -> StrikeAxis {
        self.data.strike_axis()
    }

    /// The at-the-money vol at expiry pillar `i` and tenor pillar `j`: the
    /// first strike column, which is the whole grid where the surface
    /// carries no smile.
    fn node(&self, i: usize, j: usize) -> R {
        let at = (i * self.data.tenors.len() + j) * self.data.strike_count();
        self.params.as_ref()[at]
    }

    /// [`read`](Self::read) at the money with the tenor coordinate
    /// itself in the mode: the segment is chosen on the passive value and the
    /// weight is mode arithmetic, so a query at a market-dependent coordinate
    /// (a bond option's forward duration) carries the coordinate's adjoints as
    /// well as the nodes'.
    fn at_tenor_in(&self, i: usize, tenor_years: R) -> R {
        let nodes = &self.data.tenors;
        let n = nodes.len();
        let tenor = tenor_years.value();
        if tenor <= nodes[0] {
            return self.node(i, 0);
        }
        if tenor >= nodes[n - 1] {
            return self.node(i, n - 1);
        }
        let hi = nodes.partition_point(|&node| node <= tenor);
        let lo = hi - 1;
        let w = (tenor_years - nodes[lo]) / (nodes[hi] - nodes[lo]);
        let (below, above) = (self.node(i, lo), self.node(i, hi));
        below + (above - below) * w
    }

    /// Collapses the expiry axis at `expiry`, reading expiry pillar `i`'s vol
    /// through `at`: flat in vol beyond the edges, linear in the selected quantity
    /// between pillars. Only the pillars the collapse weighs are read.
    fn across_expiry(&self, expiry: f64, at: impl Fn(usize) -> R) -> R {
        let exp = &self.data.expiries;
        let n = exp.len();
        if expiry <= exp[0] {
            return at(0);
        }
        if expiry >= exp[n - 1] {
            return at(n - 1);
        }
        let hi = exp.partition_point(|&e| e <= expiry);
        let lo = hi - 1;
        let (t_lo, t_hi) = (exp[lo], exp[hi]);
        let w = (expiry - t_lo) / (t_hi - t_lo);
        let (below, above) = (at(lo), at(hi));
        if self.data.linear_volatility {
            return below * (1. - w) + above * w;
        }
        let variance = (below * below * t_lo) * (1.0 - w) + (above * above * t_hi) * w;
        (variance / expiry).sqrt()
    }

    /// The at-the-money vol at `(expiry_years, tenor_years)`: linear in vol
    /// across the tenor axis, by default linear in total variance across the expiry axis,
    /// flat beyond every edge. Both coordinates are passive — a swaption's
    /// expiry and tenor are contract terms.
    ///
    /// This is the read of a surface without a smile. A surface carrying one is
    /// read through [`vol_at_strike`](Self::vol_at_strike), and resolution keeps
    /// a smiled surface out of the registries whose reads name no strike.
    #[must_use]
    pub fn vol(&self, expiry_years: f64, tenor_years: f64) -> R {
        self.read(expiry_years, tenor_years, None)
    }

    /// The vol at `(expiry_years, tenor_years)` and `strike`: the strike axis
    /// collapsed first — linear in vol between strikes, flat beyond both edges
    /// — then the tenor and expiry collapses of [`vol`](Self::vol). A surface
    /// quoted at the money carries no strike axis and returns exactly what
    /// [`vol`](Self::vol) returns, whatever the strike.
    ///
    /// # Errors
    /// [`RateVolError::WrongStrikeAxis`] on a surface quoted at spreads to the
    /// forward: an absolute strike names no column of it, and the forward it
    /// would be measured against is the instrument's to supply.
    pub fn vol_at_strike(
        &self,
        expiry_years: f64,
        tenor_years: f64,
        strike: f64,
    ) -> Result<R, RateVolError> {
        match (self.data.strikes.is_some(), self.data.strike_axis) {
            (true, StrikeAxis::SpreadToAtm) => Err(RateVolError::WrongStrikeAxis {
                asked: "an absolute strike",
                carried: "spreads to the at-the-money forward",
            }),
            _ => Ok(self.read(expiry_years, tenor_years, Some(strike))),
        }
    }

    /// The vol at `(expiry_years, tenor_years)` and `spread` — the read a
    /// swaption makes, its spread being `strike − forward`.
    ///
    /// # Errors
    /// [`RateVolError::WrongStrikeAxis`] on a surface whose strikes are
    /// absolute rates: a spread names no column of it.
    pub fn vol_at_spread(
        &self,
        expiry_years: f64,
        tenor_years: f64,
        spread: f64,
    ) -> Result<R, RateVolError> {
        match (self.data.strikes.is_some(), self.data.strike_axis) {
            (true, StrikeAxis::Absolute) => Err(RateVolError::WrongStrikeAxis {
                asked: "a spread to the forward",
                carried: "absolute rate strikes",
            }),
            // No smile reads flat, so a spread is as good a coordinate as any.
            _ => Ok(self.read(expiry_years, tenor_years, Some(spread))),
        }
    }

    /// The three-axis collapse both reads share.
    ///
    /// The tenor and strike brackets are located once for the whole read, not
    /// once per expiry row and tenor column.
    fn read(&self, expiry_years: f64, tenor_years: f64, strike: Option<f64>) -> R {
        let d = self.data;
        let tenor = Bracket::locate(&d.tenors, tenor_years);
        let smile = match (&d.strikes, strike) {
            (Some(ks), Some(k)) => Some(Bracket::locate(ks, k)),
            _ => None,
        };
        let (tenors, strikes) = (d.tenors.len(), d.strike_count());
        let params = self.params.as_ref();
        self.across_expiry(expiry_years, |i| {
            tenor.apply(|j| {
                let at = (i * tenors + j) * strikes;
                match smile {
                    Some(k) => k.apply(|s| params[at + s]),
                    None => params[at],
                }
            })
        })
    }

    /// [`vol`](Self::vol) with the tenor coordinate in the mode — the read a
    /// bond option makes at its forward modified duration, so the vol carries
    /// the duration's adjoints through the interpolation weights. At the money,
    /// like [`vol`](Self::vol): a bond option's strike is a price, not a rate,
    /// so it names no column of a rate smile.
    #[must_use]
    pub fn vol_at_tenor_in(&self, expiry_years: f64, tenor_years: R) -> R {
        self.across_expiry(expiry_years, |i| self.at_tenor_in(i, tenor_years))
    }

    /// The derivative-free projection.
    #[must_use]
    pub fn passive(&self) -> RateVolView<'a, f64> {
        self.data.view::<f64>()
    }
}

#[cfg(test)]
mod tests {
    use super::{RateVolError, RateVolSurface, VolConvention, years_basis_points};

    fn grid() -> RateVolSurface {
        RateVolSurface::new(
            vec![1.0, 2.0, 3.0, 5.0],
            vec![2.0, 5.0, 10.0],
            &[
                vec![0.0090, 0.0100, 0.0110],
                vec![0.0095, 0.0105, 0.0115],
                vec![0.0100, 0.0110, 0.0120],
                vec![0.0105, 0.0115, 0.0125],
            ],
            VolConvention::Normal,
        )
        .expect("well formed")
    }

    #[test]
    fn linear_volatility_interpolates_active_nodes_and_keeps_flat_edges() {
        let s = grid().with_linear_volatility(true);
        let view = s.view::<f64>();
        assert!((view.vol(2.25, 7.5) - 0.011125).abs() < 1e-15);
        assert_eq!(view.vol(0.5, 1.), 0.009);
        assert_eq!(view.vol(7., 11.), 0.0125);
        assert!(s.scaled(1.1).linear_volatility());
        assert_eq!(s.with_linear_volatility(false), grid());
    }

    #[test]
    fn a_malformed_surface_is_refused() {
        let bad = |e: Vec<f64>, t: Vec<f64>, rows: &[Vec<f64>]| {
            RateVolSurface::new(e, t, rows, VolConvention::Normal)
        };
        assert!(matches!(
            bad(vec![], vec![1.0], &[]),
            Err(RateVolError::Malformed(_))
        ));
        assert!(bad(vec![2.0, 1.0], vec![1.0], &[vec![0.1], vec![0.1]]).is_err());
        assert!(bad(vec![1.0, 2.0], vec![1.0], &[vec![0.1]]).is_err());
        assert!(bad(vec![1.0], vec![1.0, 2.0], &[vec![0.1]]).is_err());
        assert!(bad(vec![1.0], vec![1.0], &[vec![0.0]]).is_err());
        assert!(bad(vec![1.0], vec![1.0], &[vec![f64::NAN]]).is_err());
        assert!(bad(vec![1.0], vec![1.0], &[vec![0.1]]).is_ok());
    }

    /// The rule, reconstructed: linear in vol across tenor, linear in total
    /// variance across expiry, flat past every edge.
    #[test]
    fn the_named_interpolation_rule_holds() {
        let s = grid();
        let v = s.view::<f64>();
        // On a node.
        assert_eq!(v.vol(1.0, 5.0), 0.0100);
        // Across tenor only: 7y between 5y and 10y on the 2y row.
        let want = 0.0105 + (0.0115 - 0.0105) * (7.0 - 5.0) / (10.0 - 5.0);
        assert!((v.vol(2.0, 7.0) - want).abs() < 1e-15);
        // Across expiry: total variance between 2y and 3y at tenor 5y.
        let (v0, v1) = (0.0105_f64, 0.0110_f64);
        let w = (2.75 - 2.0) / (3.0 - 2.0);
        let var = v0 * v0 * 2.0 * (1.0 - w) + v1 * v1 * 3.0 * w;
        assert!((v.vol(2.75, 5.0) - (var / 2.75).sqrt()).abs() < 1e-15);
        // Flat past the grid, both axes.
        assert_eq!(v.vol(0.25, 5.0), v.vol(1.0, 5.0));
        assert_eq!(v.vol(12.0, 5.0), v.vol(5.0, 5.0));
        assert_eq!(v.vol(2.0, 0.5), v.vol(2.0, 2.0));
        assert_eq!(v.vol(2.0, 30.0), v.vol(2.0, 10.0));
        // A fixed figure this test pins, at an off-pillar query.
        let got = v.vol(1.010_958_904_109_589, 5.002_739_726_027_397);
        assert!((got - 0.010_011_652_875_832).abs() < 1e-15, "{got}");
    }

    #[test]
    fn a_mode_valued_tenor_reads_the_same_value() {
        let s = grid();
        let v = s.view::<f64>();
        assert_eq!(v.vol_at_tenor_in(1.5, 7.0), v.vol(1.5, 7.0));
        assert_eq!(v.vol_at_tenor_in(1.5, 0.5), v.vol(1.5, 0.5));
    }

    #[test]
    fn keys_and_years_are_exactly_comparable() {
        let s = grid();
        assert_eq!(s.len(), 12);
        assert_eq!(s.parameter_keys()[4], (2.0, 5.0, None));
        assert_eq!(years_basis_points(1.5), 15_000);
        assert!(matches!(
            s.view::<f64>().data.view_with::<f64>(&[0.1]),
            Err(RateVolError::ParameterCountMismatch { .. })
        ));
    }

    fn smiled() -> RateVolSurface {
        RateVolSurface::smile(
            vec![1.0, 3.0],
            0.25,
            vec![0.01, 0.02, 0.04],
            &[vec![0.0090, 0.0080, 0.0100], vec![0.0110, 0.0100, 0.0120]],
            VolConvention::Normal,
        )
        .expect("well formed")
    }

    #[test]
    fn a_strike_axis_is_validated() {
        let rows = [vec![0.01, 0.02], vec![0.01, 0.02]];
        assert!(
            RateVolSurface::smile(
                vec![1.0, 2.0],
                0.25,
                vec![0.02, 0.01],
                &rows,
                VolConvention::Normal
            )
            .is_err(),
            "strikes out of order"
        );
        assert!(
            RateVolSurface::smile(
                vec![1.0, 2.0],
                0.25,
                vec![0.01, 0.02, 0.03],
                &rows,
                VolConvention::Normal
            )
            .is_err(),
            "a row shorter than the strike axis"
        );
        assert!(
            RateVolSurface::smile(vec![1.0], 0.25, vec![], &[vec![]], VolConvention::Normal)
                .is_err(),
            "an empty strike axis"
        );
    }

    /// The read with its tenor and strike brackets located once per expiry row
    /// and tenor column rather than once per read: the row-by-row reference
    /// the surface's own read matches bit for bit.
    fn row_by_row(s: &RateVolSurface, expiry: f64, tenor: f64, strike: f64) -> f64 {
        fn lin(nodes: &[f64], x: f64, at: impl Fn(usize) -> f64) -> f64 {
            let n = nodes.len();
            if x <= nodes[0] {
                return at(0);
            }
            if x >= nodes[n - 1] {
                return at(n - 1);
            }
            let hi = nodes.partition_point(|&node| node <= x);
            let lo = hi - 1;
            let w = (x - nodes[lo]) / (nodes[hi] - nodes[lo]);
            let (below, above) = (at(lo), at(hi));
            below + (above - below) * w
        }
        let v = s.view::<f64>();
        let p = v.parameters();
        let (nt, nk) = (s.tenors.len(), s.strike_count());
        let ks = s.strikes.as_deref().expect("a smile");
        let row = |i: usize| {
            lin(&s.tenors, tenor, |j| {
                lin(ks, strike, |k| p[(i * nt + j) * nk + k])
            })
        };
        let exp = &s.expiries;
        let n = exp.len();
        if expiry <= exp[0] {
            return row(0);
        }
        if expiry >= exp[n - 1] {
            return row(n - 1);
        }
        let hi = exp.partition_point(|&e| e <= expiry);
        let lo = hi - 1;
        let (t_lo, t_hi) = (exp[lo], exp[hi]);
        let w = (expiry - t_lo) / (t_hi - t_lo);
        let (below, above) = (row(lo), row(hi));
        let variance = (below * below * t_lo) * (1.0 - w) + (above * above * t_hi) * w;
        (variance / expiry).sqrt()
    }

    #[test]
    fn a_bracketed_read_is_the_row_by_row_read_bit_for_bit() {
        let (expiries, tenors, strikes) = (
            vec![0.5, 1.0, 3.0, 7.0],
            vec![1.0, 2.0, 5.0, 10.0, 30.0],
            vec![0.01, 0.02, 0.025, 0.04, 0.06],
        );
        let cells: Vec<Vec<Vec<f64>>> = (0..expiries.len())
            .map(|i| {
                (0..tenors.len())
                    .map(|j| {
                        (0..strikes.len())
                            .map(|k| {
                                let node = |n: usize| f64::from(u8::try_from(n).expect("small"));
                                0.008 + 0.0003 * node(i) - 0.0002 * node(j) + 0.00017 * node(k * k)
                            })
                            .collect()
                    })
                    .collect()
            })
            .collect();
        let s = RateVolSurface::cube(expiries, tenors, strikes, &cells, VolConvention::Normal)
            .expect("a cube");
        let v = s.view::<f64>();
        let mut reads = 0;
        for expiry in [0.1, 0.5, 0.75, 1.0, 2.2, 3.0, 6.9, 7.0, 12.0] {
            for tenor in [0.25, 1.0, 1.5, 2.0, 4.4, 10.0, 29.0, 30.0, 40.0] {
                for strike in [-0.01, 0.01, 0.013, 0.02, 0.0249, 0.025, 0.05, 0.06, 0.2] {
                    let got = v.vol_at_strike(expiry, tenor, strike).expect("absolute");
                    let want = row_by_row(&s, expiry, tenor, strike);
                    assert_eq!(
                        got.to_bits(),
                        want.to_bits(),
                        "({expiry}, {tenor}, {strike})"
                    );
                    reads += 1;
                }
            }
        }
        assert_eq!(reads, 729);
    }

    #[test]
    fn without_a_smile_every_strike_reads_alike() {
        let s = grid();
        let v = s.view::<f64>();
        assert_eq!(s.strikes(), None);
        assert!(!s.is_smiled());
        let plain = v.vol(2.5, 7.0);
        assert_eq!(v.vol_at_strike(2.5, 7.0, 0.001).expect("absolute"), plain);
        assert_eq!(v.vol_at_strike(2.5, 7.0, 0.42).expect("absolute"), plain);
        assert_eq!(v.vol_at_strike(2.5, 7.0, -0.01).expect("absolute"), plain);
    }

    #[test]
    fn the_smile_interpolates_between_strikes_and_flattens_outside() {
        let s = smiled();
        let v = s.view::<f64>();
        assert_eq!(s.strikes(), Some(&[0.01, 0.02, 0.04][..]));
        // On a node expiry the read is the column itself.
        assert_eq!(v.vol_at_strike(1.0, 0.25, 0.01).expect("absolute"), 0.0090);
        assert_eq!(v.vol_at_strike(1.0, 0.25, 0.02).expect("absolute"), 0.0080);
        // Halfway between two strikes is the linear blend in vol.
        assert!((v.vol_at_strike(1.0, 0.25, 0.015).expect("absolute") - 0.0085).abs() < 1e-15);
        assert!((v.vol_at_strike(1.0, 0.25, 0.03).expect("absolute") - 0.0090).abs() < 1e-15);
        // Flat beyond both edges.
        assert_eq!(v.vol_at_strike(1.0, 0.25, 0.0).expect("absolute"), 0.0090);
        assert_eq!(v.vol_at_strike(1.0, 0.25, -0.02).expect("absolute"), 0.0090);
        assert_eq!(v.vol_at_strike(1.0, 0.25, 0.10).expect("absolute"), 0.0100);
        // The tenor axis holds one pillar, so every tenor reads the same.
        assert_eq!(
            v.vol_at_strike(1.0, 5.0, 0.02).expect("absolute"),
            v.vol_at_strike(1.0, 0.25, 0.02).expect("absolute")
        );
        // The expiry collapse is the same rule as without a smile: total
        // variance interpolated between the two expiry pillars.
        let (lo, hi) = (0.0080_f64, 0.0100_f64);
        let w = 0.5_f64;
        let variance = f64::midpoint(lo * lo * 1.0 * (1.0 - w) * 2.0, hi * hi * 3.0 * w * 2.0);
        assert!(
            (v.vol_at_strike(2.0, 0.25, 0.02).expect("absolute") - (variance / 2.0).sqrt()).abs()
                < 1e-15
        );
    }

    #[test]
    fn a_smiled_surface_keys_its_parameters_by_strike() {
        let s = smiled();
        assert_eq!(s.len(), 6);
        assert_eq!(s.parameter_keys()[0], (1.0, 0.25, Some(0.01)));
        assert_eq!(s.parameter_keys()[2], (1.0, 0.25, Some(0.04)));
        assert_eq!(s.parameter_keys()[3], (3.0, 0.25, Some(0.01)));
        assert_eq!(super::rate_basis_points(0.0125), 125);
        assert_eq!(super::rate_basis_points(-0.005), -50);
    }

    fn cube() -> RateVolSurface {
        RateVolSurface::cube(
            vec![1.0, 3.0],
            vec![0.25, 1.0],
            vec![0.01, 0.02, 0.04],
            &[
                vec![vec![0.0090, 0.0080, 0.0100], vec![0.0110, 0.0100, 0.0120]],
                vec![vec![0.0130, 0.0120, 0.0140], vec![0.0150, 0.0140, 0.0160]],
            ],
            VolConvention::Normal,
        )
        .expect("well formed")
    }

    #[test]
    fn a_cube_carries_two_tenors_each_smiled() {
        let s = cube();
        let v = s.view::<f64>();
        assert_eq!(s.len(), 12);
        assert_eq!(s.strikes(), Some(&[0.01, 0.02, 0.04][..]));
        assert_eq!(s.tenors(), &[0.25, 1.0]);
        // Every node reads its own vol.
        for (i, e) in [1.0, 3.0].iter().enumerate() {
            for (j, t) in [0.25, 1.0].iter().enumerate() {
                for (k, strike) in [0.01, 0.02, 0.04].iter().enumerate() {
                    let want = s.parameters()[i * 6 + j * 3 + k];
                    assert_eq!(
                        v.vol_at_strike(*e, *t, *strike).expect("absolute"),
                        want,
                        "{e} {t} {strike}"
                    );
                }
            }
        }
        // Between the two tenors at one strike: linear in vol.
        let mid = v.vol_at_strike(1.0, 0.625, 0.02).expect("absolute");
        assert!((mid - f64::midpoint(0.0080, 0.0100)).abs() < 1e-15, "{mid}");
        // The parameter keys name all three coordinates.
        assert_eq!(s.parameter_keys()[0], (1.0, 0.25, Some(0.01)));
        assert_eq!(s.parameter_keys()[3], (1.0, 1.0, Some(0.01)));
        assert_eq!(s.parameter_keys()[6], (3.0, 0.25, Some(0.01)));
    }

    #[test]
    fn the_degenerate_cubes_are_the_other_constructors() {
        // One strike against the at-the-money surface over the same axes.
        let flat = grid();
        let one_strike = RateVolSurface::cube(
            flat.expiries().to_vec(),
            flat.tenors().to_vec(),
            vec![0.02],
            &flat
                .parameters()
                .chunks(flat.tenors().len())
                .map(|row| row.iter().map(|v| vec![*v]).collect())
                .collect::<Vec<Vec<Vec<f64>>>>(),
            flat.convention(),
        )
        .expect("well formed");
        let (a, b) = (flat.view::<f64>(), one_strike.view::<f64>());
        for expiry in [0.5, 1.0, 2.5, 7.0] {
            for tenor in [1.0, 3.5, 20.0] {
                assert_eq!(
                    a.vol(expiry, tenor),
                    b.vol_at_strike(expiry, tenor, 0.02).expect("absolute"),
                    "{expiry} x {tenor}"
                );
            }
        }
        // One tenor against the smiled surface over the same axes.
        let smiled = smiled();
        let one_tenor = RateVolSurface::cube(
            smiled.expiries().to_vec(),
            smiled.tenors().to_vec(),
            smiled.strikes().expect("smiled").to_vec(),
            &smiled
                .parameters()
                .chunks(3)
                .map(|cell| vec![cell.to_vec()])
                .collect::<Vec<Vec<Vec<f64>>>>(),
            smiled.convention(),
        )
        .expect("well formed");
        let (c, d) = (smiled.view::<f64>(), one_tenor.view::<f64>());
        for expiry in [0.5, 1.0, 2.0, 5.0] {
            for strike in [0.005, 0.01, 0.015, 0.03, 0.09] {
                assert_eq!(
                    c.vol_at_strike(expiry, 0.25, strike).expect("absolute"),
                    d.vol_at_strike(expiry, 0.25, strike).expect("absolute"),
                    "{expiry} @ {strike}"
                );
            }
        }
    }

    #[test]
    fn a_misshapen_cube_is_refused_by_axis() {
        let good = vec![vec![vec![0.01, 0.02], vec![0.01, 0.02]]];
        let build =
            |expiries: Vec<f64>, tenors: Vec<f64>, strikes: Vec<f64>, cells: &[Vec<Vec<f64>>]| {
                RateVolSurface::cube(expiries, tenors, strikes, cells, VolConvention::Normal)
            };
        let why = |e: RateVolError| match e {
            RateVolError::Malformed(w) => w,
            RateVolError::ParameterCountMismatch { .. }
            | RateVolError::WrongStrikeAxis { .. }
            | RateVolError::Sabr(_) => {
                panic!("a malformed cube is neither a count mismatch nor an axis error")
            }
        };
        assert!(
            why(build(vec![1.0], vec![0.25, 1.0], vec![0.02, 0.01], &good).expect_err("strikes"))
                .contains("strike")
        );
        assert!(
            why(build(vec![1.0], vec![1.0, 0.25], vec![0.01, 0.02], &good).expect_err("tenors"))
                .contains("tenor")
        );
        assert!(
            why(build(vec![1.0, 2.0], vec![0.25, 1.0], vec![0.01, 0.02], &good).expect_err("rows"))
                .contains("per expiry")
        );
        assert!(
            why(build(vec![1.0], vec![0.25], vec![0.01, 0.02], &good).expect_err("cells"))
                .contains("per tenor")
        );
        let ragged = vec![vec![vec![0.01, 0.02], vec![0.01]]];
        assert!(
            why(build(vec![1.0], vec![0.25, 1.0], vec![0.01, 0.02], &ragged).expect_err("strikes"))
                .contains("per strike")
        );
    }

    #[test]
    fn a_relative_surface_reads_at_a_moneyness_and_refuses_a_strike() {
        let cube = smiled().over_the_forward();
        let v = cube.view::<f64>();
        assert_eq!(cube.strike_axis(), super::StrikeAxis::SpreadToAtm);
        // The pillars are now spreads, so the same numbers read as moneyness.
        assert_eq!(v.vol_at_spread(1.0, 0.25, 0.01).expect("relative"), 0.0090);
        assert_eq!(v.vol_at_spread(1.0, 0.25, 0.02).expect("relative"), 0.0080);
        // Between two spreads, and flat beyond the widest.
        assert!((v.vol_at_spread(1.0, 0.25, 0.015).expect("relative") - 0.0085).abs() < 1e-15);
        assert_eq!(v.vol_at_spread(1.0, 0.25, 0.5).expect("relative"), 0.0100);
        // An absolute strike names no column of it.
        let refused = v.vol_at_strike(1.0, 0.25, 0.02).expect_err("wrong axis");
        assert!(
            matches!(refused, RateVolError::WrongStrikeAxis { .. }),
            "{refused:?}"
        );
        assert!(format!("{refused}").contains("spreads to the at-the-money forward"));
    }

    #[test]
    fn an_absolute_surface_refuses_a_spread_and_no_smile_takes_either() {
        let absolute = smiled();
        let v = absolute.view::<f64>();
        assert_eq!(absolute.strike_axis(), super::StrikeAxis::Absolute);
        let refused = v.vol_at_spread(1.0, 0.25, 0.0).expect_err("wrong axis");
        assert!(matches!(refused, RateVolError::WrongStrikeAxis { .. }));
        assert!(format!("{refused}").contains("absolute rate strikes"));

        // A surface with no smile reads flat, so either coordinate is as good
        // as the other and neither is refused.
        let flat = grid();
        let f = flat.view::<f64>();
        let plain = f.vol(2.5, 7.0);
        assert_eq!(f.vol_at_strike(2.5, 7.0, 0.03).expect("no smile"), plain);
        assert_eq!(f.vol_at_spread(2.5, 7.0, -0.01).expect("no smile"), plain);
    }
}

#[cfg(test)]
mod day_count_tests {
    use super::*;
    use crate::statics::daycounts::DayCountFraction;

    /// A surface measures its expiries on Act/365F unless told otherwise,
    /// and a view reads the day count off it.
    #[test]
    fn a_surface_carries_the_day_count_its_expiries_are_measured_on() {
        let surface = RateVolSurface::new(
            vec![1.0],
            vec![0.5],
            &[vec![0.25]],
            VolConvention::Lognormal,
        )
        .expect("well formed");
        assert_eq!(surface.day_count(), DayCountFraction::Act365Fixed);
        let on_360 = surface.clone().with_day_count(DayCountFraction::Act360);
        assert_eq!(on_360.day_count(), DayCountFraction::Act360);
        assert_eq!(on_360.view::<f64>().day_count(), DayCountFraction::Act360);
        assert_eq!(on_360.scaled(2.0).day_count(), DayCountFraction::Act360);
    }
}
