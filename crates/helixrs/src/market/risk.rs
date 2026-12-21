//! The risk vocabulary: the keys a risk vector is reported under, the axis each
//! key belongs to, and the ways a read-back refuses.
//!
//! This module holds **keys only**. It carries no scalar, no tape, and no
//! reference to a mode — a `MarketInputId` is the same value whether it was
//! produced by a reverse sweep or written down by hand. The read-back that
//! produces one lives on the lift ([`MarketView`](super::store::MarketView)),
//! not on the evaluation trait each curve family implements: what a curve
//! answers is what it is worth, and how a ladder labels its parameters is the
//! lift's business.
//!
//! Two properties are load-bearing and are asserted rather than intended.
//!
//! **Every key names its curve.** A meeting or turn pillar carries the
//! [`CurveId`] it belongs to, so two curves knotted at the same policy decision
//! report two rows rather than silently summing into one.
//!
//! **Every arm is classified explicitly.** [`axis_of`] has no catch-all, so a
//! new axis cannot fall through into someone else's measure — the compiler makes
//! whoever adds one decide where it belongs.

use std::fmt;

use jiff::civil::Date;

use super::context::{CollateralSpec, PricingError};
use crate::core::vocabulary::impl_vocabulary;
use crate::marketdata::fx::CurrencyPair;
use crate::statics::credit_identity::{CreditCurveId, CreditIndexId};
use crate::statics::listed_future::ListedFutureId;
use crate::statics::meetings::MeetingId;
use crate::statics::money::Currency;
use crate::statics::time::period::Period;

/// Identifies a stored curve by the **role** it was pinned under.
///
/// The role is part of the identity, not metadata: one stored curve pinned as
/// both a discount and a projection curve carries two risk axes, because a
/// ladder that merged them could not tell a collateral move from a forward move.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CurveId {
    /// A discount curve, keyed by the collateral it discounts.
    Discount(CollateralSpec),
    /// A projection curve, keyed by its floating index name.
    Projection(String),
    /// A survival curve, keyed by the credit identity — a reference entity in
    /// a currency, or an index by family, series and version.
    Credit(CreditCurveId),
    /// A repo/financing curve, keyed by bond or legal entity.
    Repo(String),
    /// A per-security spread curve, keyed by security identifier.
    SecuritySpread(String),
    /// An inflation curve, keyed by price-index name.
    Inflation(String),
}

impl fmt::Display for CurveId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CurveId::Discount(c) => write!(f, "discount({c})"),
            CurveId::Projection(k) => write!(f, "projection({k})"),
            CurveId::Credit(k) => write!(f, "credit({k})"),
            CurveId::Repo(k) => write!(f, "repo({k})"),
            CurveId::SecuritySpread(k) => write!(f, "security-spread({k})"),
            CurveId::Inflation(k) => write!(f, "inflation({k})"),
        }
    }
}

/// A volatility surface, by the store it is pinned in and its key.
///
/// The identity a vol scenario selects by — the surface-level counterpart of
/// the node keys (`FxVolNode`, `RateVolNode`, `CapVolNode`,
/// `BondYieldVolNode`, `CreditVolNode`) a vega ladder reports.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum VolSurfaceId {
    /// A pair's delta-quoted FX vol surface.
    Fx(CurrencyPair),
    /// A currency's swaption vol surface.
    Swaption(Currency),
    /// A currency's cap vol surface.
    Cap(Currency),
    /// A bond yield vol surface, keyed by a currency code or by the
    /// security an option names.
    BondYield(String),
    /// A credit name's CDS option vol surface — a single name's entity or an
    /// index's code.
    Credit(CreditCurveId),
    /// A price index's year-on-year inflation optionlet vol surface.
    YoyInflation(String),
    /// A price index's zero-coupon CPI option vol surface.
    CpiInflation(String),
    /// A listed future's option vol surface — every option exercising into
    /// that contract, serial and quarterly, reads it.
    FutureOption(ListedFutureId),
    /// An equity's option vol surface, by the name the market quotes its spot
    /// under: listed expiry dates × absolute strikes.
    Equity(String),
}

impl VolSurfaceId {
    /// The risk axis the surface's nodes report on.
    #[must_use]
    pub fn axis(&self) -> RiskAxis {
        match self {
            VolSurfaceId::Fx(_) => RiskAxis::FxVol,
            VolSurfaceId::Credit(_) => RiskAxis::CreditVol,
            VolSurfaceId::YoyInflation(_) | VolSurfaceId::CpiInflation(_) => RiskAxis::InflationVol,
            VolSurfaceId::Swaption(_)
            | VolSurfaceId::Cap(_)
            | VolSurfaceId::BondYield(_)
            | VolSurfaceId::FutureOption(_) => RiskAxis::RateVol,
            VolSurfaceId::Equity(_) => RiskAxis::EquityVol,
        }
    }
}

impl fmt::Display for VolSurfaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VolSurfaceId::Fx(pair) => write!(f, "fx_vol({pair})"),
            VolSurfaceId::Swaption(c) => write!(f, "swaption_vol({})", c.code()),
            VolSurfaceId::Cap(c) => write!(f, "cap_vol({})", c.code()),
            VolSurfaceId::BondYield(key) => write!(f, "bond_yield_vol({key})"),
            VolSurfaceId::Credit(name) => write!(f, "credit_vol({name})"),
            VolSurfaceId::YoyInflation(index) => write!(f, "yoy_inflation_vol({index})"),
            VolSurfaceId::CpiInflation(index) => write!(f, "cpi_inflation_vol({index})"),
            VolSurfaceId::FutureOption(contract) => write!(f, "future_option_vol({contract})"),
            VolSurfaceId::Equity(name) => write!(f, "equity_vol({name})"),
        }
    }
}

/// A spelling that names no vol surface: the spelling, and — where a
/// registry's own key refused it — that key's reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolSurfaceIdParseError {
    /// The spelling that was refused.
    pub spelling: String,
    /// The key's own refusal, where the registry was recognised and its key
    /// was not — a `credit_vol(...)` whose identity is misspelled.
    pub reason: Option<String>,
}

impl VolSurfaceIdParseError {
    fn shape(spelling: &str) -> Self {
        Self {
            spelling: spelling.to_owned(),
            reason: None,
        }
    }
}

impl fmt::Display for VolSurfaceIdParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} is not a vol surface; accepted: fx_vol(BASE/QUOTE), swaption_vol(CCY), cap_vol(CCY), bond_yield_vol(CCY), credit_vol(ENTITY/SENIORITY/DOCCLAUSE/CCY | FAMILY.SERIESvVERSION), yoy_inflation_vol(INDEX), cpi_inflation_vol(INDEX), future_option_vol(EXCHANGE-ROOT-YYYY-MM), equity_vol(NAME)",
            self.spelling
        )?;
        if let Some(reason) = &self.reason {
            write!(f, "; {reason}")?;
        }
        Ok(())
    }
}

impl std::error::Error for VolSurfaceIdParseError {}

/// The inverse of [`Display`](fmt::Display).
impl std::str::FromStr for VolSurfaceId {
    type Err = VolSurfaceIdParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        let fail = || VolSurfaceIdParseError::shape(trimmed);
        let (kind, rest) = trimmed.split_once('(').ok_or_else(fail)?;
        let key = rest.strip_suffix(')').ok_or_else(fail)?.trim();
        let currency = || key.parse::<Currency>().map_err(|_| fail());
        Ok(match kind.trim().to_ascii_lowercase().as_str() {
            "fx_vol" => VolSurfaceId::Fx(key.parse::<CurrencyPair>().map_err(|_| fail())?),
            "swaption_vol" => VolSurfaceId::Swaption(currency()?),
            "cap_vol" => VolSurfaceId::Cap(currency()?),
            "bond_yield_vol" if !key.is_empty() => VolSurfaceId::BondYield(key.to_owned()),
            "credit_vol" if !key.is_empty() => {
                VolSurfaceId::Credit(key.parse::<CreditCurveId>().map_err(|e| {
                    VolSurfaceIdParseError {
                        spelling: trimmed.to_owned(),
                        reason: Some(e.to_string()),
                    }
                })?)
            }
            "yoy_inflation_vol" if !key.is_empty() => VolSurfaceId::YoyInflation(key.to_owned()),
            "cpi_inflation_vol" if !key.is_empty() => VolSurfaceId::CpiInflation(key.to_owned()),
            "future_option_vol" => {
                VolSurfaceId::FutureOption(key.parse::<ListedFutureId>().map_err(|e| {
                    VolSurfaceIdParseError {
                        spelling: trimmed.to_owned(),
                        reason: Some(e.to_string()),
                    }
                })?)
            }
            "equity_vol" if !key.is_empty() => VolSurfaceId::Equity(key.to_owned()),
            _ => return Err(fail()),
        })
    }
}

/// The identity a model mark is stored under — a parameter someone chose
/// rather than a curve calibrated from instruments or a fact already
/// printed: a correlation, a tranche's recovery floor or copula degrees of
/// freedom, a watched exogenous scalar. Variants in the order the lift
/// walks the marks, which is this declaration's.
///
/// Crate-visible: the public vocabulary stays the typed verbs, readers,
/// risk rows and scenario selectors, none of which spell a mark this way.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) enum MarkId {
    /// A credit index's base correlation by detachment: one parameter per
    /// quoted point, on the correlation axis.
    BaseCorrelation(CreditIndexId),
    /// A pair of swap indices' CMS spread correlation, the pair in the order
    /// `correlation_pair` puts it: one parameter per pillar, on the
    /// correlation axis.
    CmsSpreadCorrelation(String, String),
    /// A basket's asset correlation, by the caller's key: one parameter, on
    /// the correlation axis.
    BasketCorrelation(String),
    /// A credit index's tranche recovery floor: one parameter, on the
    /// recovery axis.
    RecoveryFloor(CreditIndexId),
    /// A credit index's double-t degrees of freedom, factor and name: two
    /// parameters, on the correlation axis.
    CopulaDof(CreditIndexId),
    /// A listed future's quoted price, per 100 face: one parameter, on the
    /// futures-price axis.
    FuturePrice(ListedFutureId),
    /// An equity's quoted spot, by name: one parameter, on the equity axis.
    EquitySpot(String),
    /// A watched exogenous scalar, by label: one parameter, on no axis — it
    /// has no bump unit. The axis each row sits on is what `axis_of` reads
    /// off the `MarketInputId` the mark labels its parameters with.
    Exogenous(String),
}

impl MarkId {
    /// The listing kind — the `(kind, key)` row's first half, the spelling
    /// `MarketContext::contents` reports for this mark.
    #[must_use]
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            MarkId::BaseCorrelation(_) => "base_correlation",
            MarkId::CmsSpreadCorrelation(..) => "cms_spread_correlation",
            MarkId::BasketCorrelation(_) => "basket_correlation",
            MarkId::RecoveryFloor(_) => "recovery_floor",
            MarkId::CopulaDof(_) => "copula_dof",
            MarkId::FuturePrice(_) => "future_price",
            MarkId::EquitySpot(_) => "equity_spot",
            MarkId::Exogenous(_) => "watched",
        }
    }

    /// The listing key — the row's second half.
    #[must_use]
    pub(crate) fn key(&self) -> String {
        match self {
            MarkId::BasketCorrelation(k) | MarkId::Exogenous(k) | MarkId::EquitySpot(k) => {
                k.clone()
            }
            MarkId::BaseCorrelation(index)
            | MarkId::RecoveryFloor(index)
            | MarkId::CopulaDof(index) => index.to_string(),
            MarkId::CmsSpreadCorrelation(a, b) => format!("{a}/{b}"),
            MarkId::FuturePrice(contract) => contract.to_string(),
        }
    }
}

/// `kind(key)`: the listing row composed, as `CurveId` and `VolSurfaceId`
/// print.
impl fmt::Display for MarkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}({})", self.kind(), self.key())
    }
}

/// A spelling that names no curve: the spelling, and — where a role's own
/// key refused it — that key's reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurveIdParseError {
    /// The spelling that was refused.
    pub spelling: String,
    /// The key's own refusal, where the role was recognised and its key was
    /// not — a `credit(...)` whose identity is misspelled.
    pub reason: Option<String>,
}

impl CurveIdParseError {
    fn shape(spelling: &str) -> Self {
        Self {
            spelling: spelling.to_owned(),
            reason: None,
        }
    }
}

impl fmt::Display for CurveIdParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} is not a curve; accepted: discount(KEY), projection(KEY), credit(ENTITY/SENIORITY/DOCCLAUSE/CCY | FAMILY.SERIESvVERSION), repo(KEY), security-spread(KEY), inflation(KEY)",
            self.spelling
        )?;
        if let Some(reason) = &self.reason {
            write!(f, "; {reason}")?;
        }
        Ok(())
    }
}

impl std::error::Error for CurveIdParseError {}

/// The inverse of [`Display`](fmt::Display), so a curve a risk row names can be
/// named back — what a scenario leg selecting one curve is written with.
impl std::str::FromStr for CurveId {
    type Err = CurveIdParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        let fail = || CurveIdParseError::shape(trimmed);
        let (role, rest) = trimmed.split_once('(').ok_or_else(fail)?;
        let key = rest.strip_suffix(')').ok_or_else(fail)?;
        if key.is_empty() {
            return Err(fail());
        }
        Ok(match role.trim().to_ascii_lowercase().as_str() {
            "discount" => {
                // Collateral parsing is total: every string names some
                // collateral, which is why its error is `Infallible`.
                let Ok(spec) = key.parse::<CollateralSpec>();
                CurveId::Discount(spec)
            }
            "projection" => CurveId::Projection(key.to_owned()),
            // The credit key has a shape of its own, and its refusal says
            // which: a bare entity names no curve, because the identity
            // fills no tier or clause in.
            "credit" => {
                CurveId::Credit(
                    key.parse::<CreditCurveId>()
                        .map_err(|e| CurveIdParseError {
                            spelling: trimmed.to_owned(),
                            reason: Some(e.to_string()),
                        })?,
                )
            }
            "repo" => CurveId::Repo(key.to_owned()),
            "security-spread" => CurveId::SecuritySpread(key.to_owned()),
            "inflation" => CurveId::Inflation(key.to_owned()),
            _ => return Err(fail()),
        })
    }
}

/// The typed key for one entry of a risk vector.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum MarketInputId {
    /// An ordinary dated pillar on an identified curve. `node_index` counts
    /// within that curve's flat parameter vector.
    CurveNode {
        /// The curve the pillar belongs to.
        curve: CurveId,
        /// Position in the curve's flat parameter vector.
        node_index: usize,
        /// The pillar's date, carried so a tenor bucketing needs no lookup.
        date: Date,
    },
    /// A step-curve pillar anchored at a central-bank policy decision.
    MeetingNode {
        /// The curve the pillar belongs to.
        curve: CurveId,
        /// The decision the pillar represents.
        meeting: MeetingId,
    },
    /// A step-curve pillar anchored at a turn-of-period jump.
    TurnNode {
        /// The curve the pillar belongs to.
        curve: CurveId,
        /// The turn date.
        date: Date,
    },
    /// An undated level on an identified curve — a flat hazard, a quoted level
    /// with no pillar. It belongs to its curve's axis but to no tenor bucket.
    CurveLevel {
        /// The curve the level belongs to.
        curve: CurveId,
        /// Position in the curve's flat parameter vector.
        node_index: usize,
    },
    /// The FX spot an implied curve is built over. It sits on the FX axis rather
    /// than the axis of the curve that owns it: it is an FX market fact, and a
    /// rate ladder that swept it up would report an FX move as a rate move.
    CurveFxSpot {
        /// The implied curve that owns the spot.
        curve: CurveId,
    },
    /// A quoted FX spot rate, keyed by ordered pair. Undated.
    FxSpot {
        /// The pair, quoted as *quote per one base*.
        pair: CurrencyPair,
    },
    /// One published index observation. Dated, but on no rate axis: a reset
    /// exposure is per-observation, not per-pillar, and reports on its own
    /// ladder.
    Fixing {
        /// The floating index name, shared with the fixing store it labels.
        index: std::sync::Arc<str>,
        /// The observation date.
        date: Date,
    },
    /// A caller-named differentiable scalar. It has no natural bump unit and
    /// belongs to no axis.
    Exogenous {
        /// The label the scalar was stored under.
        label: String,
    },
    /// One node of a delta-quoted FX vol surface: the quote the market
    /// names it by, which compares to the basis point of delta.
    FxVolNode {
        /// The pair the surface belongs to.
        pair: CurrencyPair,
        /// The smile's expiry.
        expiry: Date,
        /// The node's quote: `25P`, `ATM`, `25C`.
        quote: crate::marketdata::fx_vol::DeltaQuote,
    },
    /// One node of a currency's swaption vol surface. The two year
    /// fractions are carried in basis points of a year so the key stays
    /// exactly comparable.
    RateVolNode {
        /// The currency the surface belongs to.
        currency: Currency,
        /// The option expiry, in basis points of a year (`10_000` = 1y).
        expiry_bp: u32,
        /// The underlying tenor, in basis points of a year.
        tenor_bp: u32,
        /// The smile column, as a spread to the at-the-money forward in basis
        /// points, where the surface carries a smile; absent on one quoted at
        /// the money.
        spread_bp: Option<i32>,
    },
    /// One node of a bond yield vol surface — the same grid type as a
    /// swaption surface, read by a bond option at its forward modified
    /// duration, and told apart from the swaption registry by this key.
    BondYieldVolNode {
        /// The key the surface is pinned under: a currency code, or the
        /// security an option names.
        key: String,
        /// The option expiry, in basis points of a year.
        expiry_bp: u32,
        /// The duration pillar, in basis points of a year.
        duration_bp: u32,
    },
    /// One node of a currency's cap vol surface — the same grid type as a
    /// swaption surface, read by a caplet at its fixing and the index tenor,
    /// and told apart from the swaption registry by this key.
    CapVolNode {
        /// The currency the surface belongs to.
        currency: Currency,
        /// The caplet expiry, in basis points of a year.
        expiry_bp: u32,
        /// The index tenor, in basis points of a year.
        tenor_bp: u32,
        /// The strike column, in basis points, where the surface carries a
        /// smile; absent on a surface quoted at the money.
        strike_bp: Option<i32>,
    },
    /// One node of a credit name's CDS option vol surface, by expiry.
    CreditVolNode {
        /// The credit name the surface belongs to.
        credit: CreditCurveId,
        /// The option expiry, in basis points of a year.
        expiry_bp: u32,
    },
    /// One quoted point of a credit index's base-correlation curve: the
    /// correlation of the base tranche detaching there.
    BaseCorrelationNode {
        /// The credit index the curve belongs to.
        index: CreditIndexId,
        /// The base tranche's detachment, in basis points of the pool
        /// (`300` = 3%).
        detachment_bp: u32,
    },
    /// One entity's market recovery: the rate default settles at, with its
    /// survival curve held.
    Recovery {
        /// The entity the recovery is quoted for.
        credit: CreditCurveId,
    },
    /// One basket's market asset correlation, by the caller's key — the
    /// correlation an nth-to-default basket on a market correlation reads.
    BasketCorrelation {
        /// The key it is pinned under.
        basket: String,
    },
    /// One pair of swap indices' market CMS spread correlation — what a CMS
    /// spread coupon on a market correlation reads. The pair is in the
    /// market's order (the lesser code first), since a correlation is
    /// symmetric. A flat mark is one parameter with no expiry; a term
    /// structure carries one per pillar; a surface carries one per
    /// (expiry, strike) node.
    CmsSpreadCorrelation {
        /// The first swap-index code.
        first: String,
        /// The second swap-index code.
        second: String,
        /// The pillar's option expiry, in basis points of a year; `None` for
        /// a flat mark.
        expiry_bp: Option<u32>,
        /// The pillar's strike, in basis points; `None` for a flat mark or a
        /// term structure.
        strike_bp: Option<i32>,
    },
    /// One node of a price index's year-on-year inflation optionlet vol
    /// surface — what a YoY caplet, floorlet or collared YoY coupon reads.
    YoyVolNode {
        /// The price index's registry code.
        index: String,
        /// The optionlet expiry, in basis points of a year.
        expiry_bp: u32,
        /// The strike column, in basis points, where the surface carries a
        /// smile; absent on a flat surface.
        strike_bp: Option<i32>,
    },
    /// One node of a price index's zero-coupon CPI option vol surface — what
    /// a zero-coupon inflation cap, floor or collared CPI notional reads.
    CpiVolNode {
        /// The price index's registry code.
        index: String,
        /// The option expiry, in basis points of a year.
        expiry_bp: u32,
        /// The annualised zero-coupon strike column, in basis points, where
        /// the surface carries a smile; absent on a flat surface.
        strike_bp: Option<i32>,
    },
    /// One credit index's market Amraoui–Hitier recovery floor — what a
    /// tranche on a market floor reads.
    RecoveryFloor {
        /// The credit-index id.
        index: CreditIndexId,
    },
    /// One credit index's market double-t factor degrees of freedom — what a
    /// tranche on a market copula reads.
    FactorDof {
        /// The credit-index id.
        index: CreditIndexId,
    },
    /// One credit index's market double-t idiosyncratic degrees of freedom.
    IdiosyncraticDof {
        /// The credit-index id.
        index: CreditIndexId,
    },
    /// One parameter of one node of a SABR rate smile — its ATM vol, ρ or ν.
    SabrNode {
        /// The registry the surface is pinned in.
        registry: crate::marketdata::sabr::SabrRegistry,
        /// The currency the surface belongs to.
        currency: Currency,
        /// The node's expiry, in basis points of a year.
        expiry_bp: u32,
        /// The node's tenor, in basis points of a year.
        tenor_bp: u32,
        /// Which of the node's parameters.
        parameter: crate::marketdata::sabr::SabrParameter,
    },
    /// One listed future's quoted price, per 100 face — what an option on the
    /// future reads as its underlying. Undated, and on its own axis: a
    /// futures delta is a price exposure, not a pillar exposure.
    FuturePrice {
        /// The contract quoted.
        contract: ListedFutureId,
    },
    /// One equity's quoted spot. Undated, on the equity axis.
    EquitySpot {
        /// The equity's name, as the trade states it.
        name: String,
    },
    /// One node of a listed future's option vol surface. The strike is
    /// carried in ten-thousandths of a price point so the key stays exactly
    /// comparable.
    FutureOptionVolNode {
        /// The underlying contract the surface belongs to.
        contract: ListedFutureId,
        /// The listed option expiry; `None` on a flat surface.
        expiry: Option<Date>,
        /// The strike, per 100 face, in ten-thousandths (`1_125_000` = 112.5);
        /// `None` on a flat surface.
        strike_bp: Option<u32>,
    },
    /// One node of an equity's option vol surface, keyed as a listed future
    /// option's node is.
    EquityVolNode {
        /// The equity's name.
        name: String,
        /// The listed option expiry; `None` on a flat surface.
        expiry: Option<Date>,
        /// The strike in ten-thousandths of a price unit; `None` on a flat
        /// surface.
        strike_bp: Option<u32>,
    },
}

impl MarketInputId {
    /// The curve this key belongs to, where it belongs to one.
    #[must_use]
    pub fn curve(&self) -> Option<&CurveId> {
        match self {
            MarketInputId::CurveNode { curve, .. }
            | MarketInputId::MeetingNode { curve, .. }
            | MarketInputId::TurnNode { curve, .. }
            | MarketInputId::CurveLevel { curve, .. }
            | MarketInputId::CurveFxSpot { curve } => Some(curve),
            MarketInputId::FxSpot { .. }
            | MarketInputId::Fixing { .. }
            | MarketInputId::Exogenous { .. }
            | MarketInputId::FxVolNode { .. }
            | MarketInputId::RateVolNode { .. }
            | MarketInputId::BondYieldVolNode { .. }
            | MarketInputId::CapVolNode { .. }
            | MarketInputId::YoyVolNode { .. }
            | MarketInputId::CpiVolNode { .. }
            | MarketInputId::CreditVolNode { .. }
            | MarketInputId::BaseCorrelationNode { .. }
            | MarketInputId::Recovery { .. }
            | MarketInputId::BasketCorrelation { .. }
            | MarketInputId::CmsSpreadCorrelation { .. }
            | MarketInputId::RecoveryFloor { .. }
            | MarketInputId::FactorDof { .. }
            | MarketInputId::IdiosyncraticDof { .. }
            | MarketInputId::FuturePrice { .. }
            | MarketInputId::EquitySpot { .. }
            | MarketInputId::FutureOptionVolNode { .. }
            | MarketInputId::EquityVolNode { .. }
            | MarketInputId::SabrNode { .. } => None,
        }
    }

    /// The date this key reports against, where it has one.
    ///
    /// `None` for the undated families — a level, a spot, an exogenous scalar —
    /// which is what keeps them out of a tenor bucketing that would otherwise
    /// have to invent a date for them.
    #[must_use]
    pub fn date(&self) -> Option<Date> {
        match self {
            MarketInputId::CurveNode { date, .. }
            | MarketInputId::TurnNode { date, .. }
            | MarketInputId::Fixing { date, .. } => Some(*date),
            MarketInputId::MeetingNode { meeting, .. } => Some(meeting.date),
            MarketInputId::CurveLevel { .. }
            | MarketInputId::CurveFxSpot { .. }
            | MarketInputId::FxSpot { .. }
            | MarketInputId::Exogenous { .. }
            | MarketInputId::RateVolNode { .. }
            | MarketInputId::BondYieldVolNode { .. }
            | MarketInputId::CapVolNode { .. }
            | MarketInputId::YoyVolNode { .. }
            | MarketInputId::CpiVolNode { .. }
            | MarketInputId::CreditVolNode { .. }
            | MarketInputId::BaseCorrelationNode { .. }
            | MarketInputId::Recovery { .. }
            | MarketInputId::BasketCorrelation { .. }
            | MarketInputId::CmsSpreadCorrelation { .. }
            | MarketInputId::RecoveryFloor { .. }
            | MarketInputId::FactorDof { .. }
            | MarketInputId::IdiosyncraticDof { .. }
            | MarketInputId::FuturePrice { .. }
            | MarketInputId::EquitySpot { .. }
            | MarketInputId::SabrNode { .. } => None,
            MarketInputId::FxVolNode { expiry, .. } => Some(*expiry),
            MarketInputId::FutureOptionVolNode { expiry, .. }
            | MarketInputId::EquityVolNode { expiry, .. } => *expiry,
        }
    }
}

/// A credit vol node's label: `"credit vol CURVE 1y"`, the curve's identity
/// and the expiry in years.
fn write_credit_vol(
    f: &mut fmt::Formatter<'_>,
    credit: &CreditCurveId,
    expiry_bp: u32,
) -> fmt::Result {
    write!(
        f,
        "credit vol {credit} {}y",
        f64::from(expiry_bp) / 10_000.0
    )
}

/// A swaption vol node's label: `"rate vol CCY 1y x 5y"`, with ` @ +25bp`
/// where the surface carries a smile column.
fn write_rate_vol(
    f: &mut fmt::Formatter<'_>,
    currency: Currency,
    expiry_bp: u32,
    tenor_bp: u32,
    spread_bp: Option<i32>,
) -> fmt::Result {
    write!(
        f,
        "rate vol {currency} {}y x {}y",
        f64::from(expiry_bp) / 10_000.0,
        f64::from(tenor_bp) / 10_000.0
    )?;
    match spread_bp {
        Some(s) => write!(f, " @ {s:+}bp"),
        None => Ok(()),
    }
}

/// A cap vol node's label: `"cap vol CCY 1y x 0.25y"`, with ` @ 3%` where the
/// surface carries a strike column.
fn write_cap_vol(
    f: &mut fmt::Formatter<'_>,
    currency: Currency,
    expiry_bp: u32,
    tenor_bp: u32,
    strike_bp: Option<i32>,
) -> fmt::Result {
    write!(
        f,
        "cap vol {currency} {}y x {}y",
        f64::from(expiry_bp) / 10_000.0,
        f64::from(tenor_bp) / 10_000.0
    )?;
    match strike_bp {
        Some(k) => write!(f, " @ {}%", f64::from(k) / 100.0),
        None => Ok(()),
    }
}

/// A futures option vol node's label: `"future option vol CONTRACT"`, then
/// the listed expiry and ` @ STRIKE` where the surface carries them.
fn write_future_option_vol(
    f: &mut fmt::Formatter<'_>,
    contract: &ListedFutureId,
    expiry: Option<Date>,
    strike_bp: Option<u32>,
) -> fmt::Result {
    write_listed_vol(
        f,
        &format!("future option vol {contract}"),
        expiry,
        strike_bp,
    )
}

/// A listed-option vol node: its surface's label, then the expiry and strike
/// where the surface is not flat.
fn write_listed_vol(
    f: &mut fmt::Formatter<'_>,
    label: &str,
    expiry: Option<Date>,
    strike_bp: Option<u32>,
) -> fmt::Result {
    f.write_str(label)?;
    if let Some(expiry) = expiry {
        write!(f, " {expiry}")?;
    }
    match strike_bp {
        Some(k) => write!(f, " @ {}", f64::from(k) / 10_000.0),
        None => Ok(()),
    }
}

/// One inflation vol node's label: `"<kind> inflation vol INDEX 5y"`, with
/// ` @ 2%` where the surface carries a strike column.
fn write_inflation_vol(
    f: &mut fmt::Formatter<'_>,
    kind: &str,
    index: &str,
    expiry_bp: u32,
    strike_bp: Option<i32>,
) -> fmt::Result {
    write!(
        f,
        "{kind} inflation vol {index} {}y",
        f64::from(expiry_bp) / 10_000.0
    )?;
    match strike_bp {
        Some(k) => write!(f, " @ {}%", f64::from(k) / 100.0),
        None => Ok(()),
    }
}

/// A CMS spread correlation's label: the pair, the pillar's expiry in years
/// where the mark is a term structure, and its strike in percent where it has
/// one.
fn write_cms_spread_correlation(
    f: &mut fmt::Formatter<'_>,
    first: &str,
    second: &str,
    expiry_bp: Option<u32>,
    strike_bp: Option<i32>,
) -> fmt::Result {
    write!(f, "cms spread correlation {first}/{second}")?;
    match expiry_bp {
        Some(t) => write!(f, " {}y", f64::from(t) / 10_000.0),
        None => Ok(()),
    }?;
    match strike_bp {
        Some(k) => write!(f, " @ {}%", f64::from(k) / 100.0),
        None => Ok(()),
    }
}

impl fmt::Display for MarketInputId {
    #[allow(clippy::too_many_lines)] // one arm per input family
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MarketInputId::CurveNode { curve, date, .. } => write!(f, "{curve} pillar {date}"),
            MarketInputId::MeetingNode { curve, meeting } => write!(
                f,
                "{curve} {} meeting {}",
                meeting.bank.code(),
                meeting.date
            ),
            MarketInputId::TurnNode { curve, date } => write!(f, "{curve} turn {date}"),
            MarketInputId::CurveLevel { curve, node_index } => {
                write!(f, "{curve} level {node_index}")
            }
            MarketInputId::CurveFxSpot { curve } => write!(f, "{curve} fx spot"),
            MarketInputId::FxSpot { pair } => write!(f, "fx spot {pair}"),
            MarketInputId::Fixing { index, date } => write!(f, "fixing {index} {date}"),
            MarketInputId::Exogenous { label } => write!(f, "exogenous {label}"),
            MarketInputId::FxVolNode {
                pair,
                expiry,
                quote,
            } => write!(f, "fx vol {pair} {expiry} {quote}"),
            MarketInputId::RateVolNode {
                currency,
                expiry_bp,
                tenor_bp,
                spread_bp,
            } => write_rate_vol(f, *currency, *expiry_bp, *tenor_bp, *spread_bp),
            MarketInputId::BondYieldVolNode {
                key,
                expiry_bp,
                duration_bp,
            } => write!(
                f,
                "bond yield vol {key} {}y x {}y-duration",
                f64::from(*expiry_bp) / 10_000.0,
                f64::from(*duration_bp) / 10_000.0
            ),
            MarketInputId::CapVolNode {
                currency,
                expiry_bp,
                tenor_bp,
                strike_bp,
            } => write_cap_vol(f, *currency, *expiry_bp, *tenor_bp, *strike_bp),
            MarketInputId::CreditVolNode { credit, expiry_bp } => {
                write_credit_vol(f, credit, *expiry_bp)
            }
            MarketInputId::YoyVolNode {
                index,
                expiry_bp,
                strike_bp,
            } => write_inflation_vol(f, "yoy", index, *expiry_bp, *strike_bp),
            MarketInputId::CpiVolNode {
                index,
                expiry_bp,
                strike_bp,
            } => write_inflation_vol(f, "cpi", index, *expiry_bp, *strike_bp),
            MarketInputId::BaseCorrelationNode {
                index,
                detachment_bp,
            } => write!(
                f,
                "base correlation {index} {}%",
                f64::from(*detachment_bp) / 100.0
            ),
            MarketInputId::Recovery { credit } => write!(f, "recovery {credit}"),
            MarketInputId::BasketCorrelation { basket } => write!(f, "basket correlation {basket}"),
            MarketInputId::CmsSpreadCorrelation {
                first,
                second,
                expiry_bp,
                strike_bp,
            } => write_cms_spread_correlation(f, first, second, *expiry_bp, *strike_bp),
            MarketInputId::RecoveryFloor { index } => write!(f, "recovery floor {index}"),
            MarketInputId::FactorDof { index } => write!(f, "factor dof {index}"),
            MarketInputId::IdiosyncraticDof { index } => write!(f, "idiosyncratic dof {index}"),
            MarketInputId::FuturePrice { contract } => write!(f, "future price {contract}"),
            MarketInputId::EquitySpot { name } => write!(f, "equity spot {name}"),
            MarketInputId::SabrNode {
                registry,
                currency,
                expiry_bp,
                tenor_bp,
                parameter,
            } => write!(
                f,
                "sabr {} {currency} {}y x {}y {}",
                registry.code(),
                f64::from(*expiry_bp) / 10_000.0,
                f64::from(*tenor_bp) / 10_000.0,
                parameter.code()
            ),
            MarketInputId::FutureOptionVolNode {
                contract,
                expiry,
                strike_bp,
            } => write_future_option_vol(f, contract, *expiry, *strike_bp),
            MarketInputId::EquityVolNode {
                name,
                expiry,
                strike_bp,
            } => write_listed_vol(f, &format!("equity vol {name}"), *expiry, *strike_bp),
        }
    }
}

/// The class of market input a measure reads.
///
/// An axis is a **filter**, not a label: a measure declaring one sums only the
/// entries belonging to it. [`axis_of`] is the single classifier, and it has no
/// catch-all arm — adding a key without deciding its axis does not compile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RiskAxis {
    /// Discount and projection pillars, including meeting and turn knots.
    Rate,
    /// Survival-curve parameters — the CS01 axis.
    Credit,
    /// FX spot, quoted or implied — the FX-delta axis.
    Fx,
    /// Inflation-curve parameters.
    Inflation,
    /// Per-security spread curves — a bond's spread axis, distinct from the
    /// benchmark curve it is quoted over.
    SecuritySpread,
    /// Repo/financing curves. Distinct from [`RiskAxis::Rate`]: a repo pillar is
    /// a financing spread, not a discount rate.
    Repo,
    /// FX vol-surface nodes — the FX vega axis.
    FxVol,
    /// Rate vol-surface nodes — swaption, cap, bond-yield, future-option and
    /// SABR — the rate vega axis.
    RateVol,
    /// Correlation marks: base-correlation points, bucketed by detachment,
    /// basket and CMS spread correlations, and a copula's degrees of freedom.
    Correlation,
    /// Market recoveries, one per entity, with the survival curve held, and a
    /// credit index's recovery floor.
    Recovery,
    /// Credit vol-surface nodes — the CDS option vega axis.
    CreditVol,
    /// Inflation vol-surface nodes — the year-on-year optionlet and
    /// zero-coupon CPI option vega axis.
    InflationVol,
    /// Quoted listed-futures prices — the futures-delta axis of an option on
    /// a future. Distinct from [`RiskAxis::Rate`]: a price point is not a
    /// pillar.
    FuturePrice,
    /// Quoted equity spots — the equity-delta axis.
    Equity,
    /// Equity vol-surface nodes — the equity option vega axis.
    EquityVol,
}

// The one spelling of an axis: snake case, what a report row or a Python
// caller writes. Declared once, so the parser, the rejection and every
// measure grammar that embeds an axis read the same list.
impl_vocabulary! {
    RiskAxis, "risk axis";
    Rate           => "rate";
    Credit         => "credit";
    Fx             => "fx";
    Inflation      => "inflation";
    SecuritySpread => "security_spread";
    Repo           => "repo";
    FxVol          => "fx_vol";
    RateVol        => "rate_vol";
    Correlation    => "correlation";
    Recovery       => "recovery";
    CreditVol      => "credit_vol";
    InflationVol   => "inflation_vol";
    FuturePrice    => "future_price";
    Equity         => "equity";
    EquityVol      => "equity_vol";
}

impl RiskAxis {
    /// Every axis, for a caller sweeping them.
    pub const ALL: [RiskAxis; 15] = [
        RiskAxis::Rate,
        RiskAxis::Credit,
        RiskAxis::Fx,
        RiskAxis::Inflation,
        RiskAxis::SecuritySpread,
        RiskAxis::Repo,
        RiskAxis::FxVol,
        RiskAxis::RateVol,
        RiskAxis::Correlation,
        RiskAxis::Recovery,
        RiskAxis::CreditVol,
        RiskAxis::InflationVol,
        RiskAxis::FuturePrice,
        RiskAxis::Equity,
        RiskAxis::EquityVol,
    ];

    /// The desk this axis's risk is run on.
    ///
    /// Exhaustive, like [`axis_of`]: a new axis does not compile until someone
    /// decides whose it is. A bond's security spread is Credit — it is the
    /// spread over the benchmark, not the benchmark.
    #[must_use]
    pub fn asset_class(self) -> AssetClass {
        match self {
            RiskAxis::Rate | RiskAxis::Repo | RiskAxis::RateVol | RiskAxis::FuturePrice => {
                AssetClass::Rates
            }
            RiskAxis::Credit
            | RiskAxis::Recovery
            | RiskAxis::Correlation
            | RiskAxis::SecuritySpread
            | RiskAxis::CreditVol => AssetClass::Credit,
            RiskAxis::Fx | RiskAxis::FxVol => AssetClass::Fx,
            RiskAxis::Inflation | RiskAxis::InflationVol => AssetClass::Inflation,
            RiskAxis::Equity | RiskAxis::EquityVol => AssetClass::Equity,
        }
    }

    /// The kind of quantity this axis's quote is — what a caller's default
    /// scale is chosen per.
    ///
    /// Keyed by the quote rather than by the desk, so a caller who wants every
    /// vol in basis points says so once, whether the vol is a rate's or an
    /// FX pair's.
    #[must_use]
    pub fn quantity_kind(self) -> QuantityKind {
        match self {
            RiskAxis::Rate | RiskAxis::Repo | RiskAxis::Inflation => QuantityKind::Rate,
            RiskAxis::Credit | RiskAxis::SecuritySpread => QuantityKind::Spread,
            RiskAxis::RateVol
            | RiskAxis::FxVol
            | RiskAxis::CreditVol
            | RiskAxis::InflationVol
            | RiskAxis::EquityVol => QuantityKind::Vol,
            RiskAxis::Recovery => QuantityKind::Recovery,
            RiskAxis::Correlation => QuantityKind::Correlation,
            RiskAxis::Fx => QuantityKind::Fx,
            RiskAxis::FuturePrice | RiskAxis::Equity => QuantityKind::Price,
        }
    }
}

/// A set of risk axes: what a product's value can depend on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AxisSet(u16);

impl AxisSet {
    /// No axis.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn bit(axis: RiskAxis) -> u16 {
        let position = RiskAxis::ALL
            .iter()
            .position(|a| *a == axis)
            .expect("every axis is in ALL");
        1 << position
    }

    /// This set and `axis`.
    #[must_use]
    pub fn with(self, axis: RiskAxis) -> Self {
        AxisSet(self.0 | Self::bit(axis))
    }

    /// This set without `axis`.
    #[must_use]
    pub fn without(self, axis: RiskAxis) -> Self {
        AxisSet(self.0 & !Self::bit(axis))
    }

    /// Whether `axis` is in the set.
    #[must_use]
    pub fn contains(self, axis: RiskAxis) -> bool {
        self.0 & Self::bit(axis) != 0
    }

    /// Every axis in either set.
    #[must_use]
    pub fn union(self, other: AxisSet) -> Self {
        AxisSet(self.0 | other.0)
    }
}

impl FromIterator<RiskAxis> for AxisSet {
    fn from_iter<I: IntoIterator<Item = RiskAxis>>(iter: I) -> Self {
        iter.into_iter().fold(AxisSet::new(), AxisSet::with)
    }
}

/// The desk a risk axis belongs to — the grouping a caller looks for a measure
/// under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum AssetClass {
    /// Discounting, projection, repo, rate vol and listed-futures prices.
    Rates,
    /// Hazard, recovery, correlation, credit vol and a bond's own spread.
    Credit,
    /// FX spot and FX vol.
    Fx,
    /// Inflation curves and inflation vol.
    Inflation,
    /// Equity spots and equity vol.
    Equity,
}

impl_vocabulary! {
    AssetClass, "asset class";
    Rates     => "rates";
    Credit    => "credit";
    Fx        => "fx";
    Inflation => "inflation";
    Equity    => "equity";
}

impl AssetClass {
    /// Every class, in the order a catalogue lists them.
    pub const ALL: [AssetClass; 5] = [
        AssetClass::Rates,
        AssetClass::Credit,
        AssetClass::Fx,
        AssetClass::Inflation,
        AssetClass::Equity,
    ];
}

/// The kind of quote an axis moves — what a default scale is keyed by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum QuantityKind {
    /// A rate: a zero rate, a repo rate, an inflation level or breakeven.
    Rate,
    /// A spread: a hazard, a bond's spread over its benchmark.
    Spread,
    /// A volatility.
    Vol,
    /// A recovery rate.
    Recovery,
    /// A correlation.
    Correlation,
    /// An FX spot.
    Fx,
    /// A quoted price, in points per 100 face.
    Price,
}

impl_vocabulary! {
    QuantityKind, "quantity kind";
    Rate        => "rate";
    Spread      => "spread";
    Vol         => "vol";
    Recovery    => "recovery";
    Correlation => "correlation";
    Fx          => "fx";
    Price       => "price";
}

impl QuantityKind {
    /// Every kind.
    pub const ALL: [QuantityKind; 7] = [
        QuantityKind::Rate,
        QuantityKind::Spread,
        QuantityKind::Vol,
        QuantityKind::Recovery,
        QuantityKind::Correlation,
        QuantityKind::Fx,
        QuantityKind::Price,
    ];
}

/// The axis `id` belongs to, or `None` where it belongs to none.
///
/// Two families are deliberately off-axis. A **fixing** is an exposure to one
/// past observation, not to a curve parameter, and folding it into a rate bucket
/// would put a realised reset beside a forward pillar. An **exogenous** scalar
/// has no natural bump unit at all. Both are reportable through their own
/// reductions; neither belongs to a delta measure.
#[must_use]
pub fn axis_of(id: &MarketInputId) -> Option<RiskAxis> {
    match id {
        MarketInputId::CurveNode { curve, .. }
        | MarketInputId::MeetingNode { curve, .. }
        | MarketInputId::TurnNode { curve, .. }
        | MarketInputId::CurveLevel { curve, .. } => Some(match curve {
            CurveId::Discount(_) | CurveId::Projection(_) => RiskAxis::Rate,
            CurveId::Credit(_) => RiskAxis::Credit,
            CurveId::Repo(_) => RiskAxis::Repo,
            CurveId::SecuritySpread(_) => RiskAxis::SecuritySpread,
            CurveId::Inflation(_) => RiskAxis::Inflation,
        }),
        MarketInputId::CurveFxSpot { .. } | MarketInputId::FxSpot { .. } => Some(RiskAxis::Fx),
        MarketInputId::FxVolNode { .. } => Some(RiskAxis::FxVol),
        MarketInputId::RateVolNode { .. }
        | MarketInputId::BondYieldVolNode { .. }
        | MarketInputId::CapVolNode { .. }
        | MarketInputId::FutureOptionVolNode { .. }
        | MarketInputId::SabrNode { .. } => Some(RiskAxis::RateVol),
        MarketInputId::FuturePrice { .. } => Some(RiskAxis::FuturePrice),
        MarketInputId::EquitySpot { .. } => Some(RiskAxis::Equity),
        MarketInputId::EquityVolNode { .. } => Some(RiskAxis::EquityVol),
        MarketInputId::CreditVolNode { .. } => Some(RiskAxis::CreditVol),
        MarketInputId::YoyVolNode { .. } | MarketInputId::CpiVolNode { .. } => {
            Some(RiskAxis::InflationVol)
        }
        MarketInputId::BaseCorrelationNode { .. }
        | MarketInputId::BasketCorrelation { .. }
        | MarketInputId::CmsSpreadCorrelation { .. }
        | MarketInputId::FactorDof { .. }
        | MarketInputId::IdiosyncraticDof { .. } => Some(RiskAxis::Correlation),
        MarketInputId::Recovery { .. } | MarketInputId::RecoveryFloor { .. } => {
            Some(RiskAxis::Recovery)
        }
        MarketInputId::Fixing { .. } | MarketInputId::Exogenous { .. } => None,
    }
}

/// Whether `id` belongs to `axis` — the filter every delta measure applies.
#[must_use]
pub fn on_axis(id: &MarketInputId, axis: RiskAxis) -> bool {
    axis_of(id) == Some(axis)
}

/// One entry of a risk vector: an input, and the derivative of the valuation
/// with respect to it.
#[derive(Clone, Debug, PartialEq)]
pub struct RiskEntry {
    /// The market input this derivative attributes to.
    pub id: MarketInputId,
    /// `∂value/∂input`, in the input's own units.
    pub value: f64,
}

/// The risk vector one pass produced.
///
/// Sorted by key, so two runs of the same valuation compare directly, and
/// **sparse**: an input the valuation was insensitive to produces no entry
/// rather than a zero row. A ladder full of structural zeroes hides the one axis
/// that was zeroed by mistake.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RiskVector {
    entries: Vec<RiskEntry>,
}

impl RiskVector {
    /// A vector over `entries`, sorted by key.
    #[must_use]
    pub fn new(mut entries: Vec<RiskEntry>) -> Self {
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        Self { entries }
    }

    /// The entries, in key order.
    #[must_use]
    pub fn entries(&self) -> &[RiskEntry] {
        &self.entries
    }

    /// How many entries the vector holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the valuation was insensitive to every lifted input.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The derivative reported for `id`, if any.
    #[must_use]
    pub fn get(&self, id: &MarketInputId) -> Option<f64> {
        // The entries are sorted by key, so the first one not before `id` is
        // the one a scan from the front would have found.
        let at = self.entries.partition_point(|e| e.id < *id);
        self.entries
            .get(at)
            .filter(|e| &e.id == id)
            .map(|e| e.value)
    }

    /// The entries on `axis`, in key order.
    #[must_use]
    pub fn on_axis(&self, axis: RiskAxis) -> Vec<&RiskEntry> {
        self.entries
            .iter()
            .filter(|e| on_axis(&e.id, axis))
            .collect()
    }

    /// The parallel sum of `axis` — **only** that axis.
    ///
    /// For example, rate delta excludes credit, repo and FX exposure
    /// even when the portfolio carries all four.
    #[must_use]
    pub fn total_on(&self, axis: RiskAxis) -> f64 {
        self.entries
            .iter()
            .filter(|e| on_axis(&e.id, axis))
            .map(|e| e.value)
            .sum()
    }

    /// The entries belonging to `curve`, in key order.
    #[must_use]
    pub fn on_curve(&self, curve: &CurveId) -> Vec<&RiskEntry> {
        self.entries
            .iter()
            .filter(|e| e.id.curve() == Some(curve))
            .collect()
    }

    /// Every axis this vector carries an entry on.
    #[must_use]
    pub fn axes(&self) -> Vec<RiskAxis> {
        RiskAxis::ALL
            .into_iter()
            .filter(|a| self.entries.iter().any(|e| on_axis(&e.id, *a)))
            .collect()
    }
}

/// A risk pass that cannot report what it was asked for.
///
/// Every arm names the input it is about. None of them is a zero: a sensitivity
/// that cannot be computed correctly is reported as absent, never as `0.0`,
/// because a zero is indistinguishable from a genuine insensitivity and a desk
/// reading one would hedge nothing.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum RiskError {
    /// A curve's interpolation cannot record correct first-order adjoints, so no
    /// amount of registering would make its ladder trustworthy. Carries the
    /// reason, which names the remedy.
    NonDifferentiable {
        /// The curve that cannot report.
        curve: CurveId,
        /// Why, from the scheme itself.
        reason: &'static str,
    },
    /// A market input reached the read-back unregistered, so it would contribute
    /// a silent zero. Distinct from [`NonDifferentiable`](Self::NonDifferentiable)
    /// on purpose: this input *could* report and was not lifted, where that one
    /// cannot report at all.
    Unlifted {
        /// The input that was never registered.
        input: MarketInputId,
    },
    /// A par-basis measure reached a curve pinned without the ladder that
    /// calibrated it, so there is no `∂z/∂q` to flip its pillars through.
    ///
    /// A hand-pinned curve, or one a scenario shocked — the shock re-pins bare,
    /// because the original ladder does not reprice the shocked curve. Reporting
    /// a partial ladder over the curves that *do* carry one would be a par
    /// number that silently omits part of the book's exposure.
    NoLadder {
        /// The curve pinned without a ladder.
        curve: CurveId,
    },
    /// A par-basis measure reached a curve solved against an upstream curve
    /// that carried no ladder, so the part of its exposure that would land on
    /// the upstream's quotes has no quotes to land on. Reporting the curve's
    /// own columns alone would be the partial ladder `NoLadder` refuses.
    UpstreamWithoutLadder {
        /// The dependent curve.
        curve: CurveId,
        /// The upstream, as it describes itself.
        upstream: String,
    },
    /// A par-basis measure reached a curve solved against an upstream whose
    /// ladder is pinned under no role of the market being read — the upstream
    /// was re-solved, or never pinned here — so the dependency's columns name
    /// quotes this market does not hold.
    UpstreamNotPinned {
        /// The dependent curve.
        curve: CurveId,
    },
    /// A market input that belongs to no row of any ladder: a step curve's
    /// meeting or turn pillar, which carries no position in a parameter vector,
    /// or an input that names no curve at all.
    ///
    /// The calibration path produces no step curves, so this names an input a
    /// par basis was never able to describe rather than one it lost track of.
    NoLadderRow {
        /// The input with no row.
        input: MarketInputId,
    },
    /// A ladder shorter than the pillar asking for a row.
    ///
    /// Pinning checks the two counts agree, so reaching this means a ladder and
    /// a curve came apart after they were pinned together.
    LadderTooShort {
        /// The curve whose ladder is short.
        curve: CurveId,
        /// The row asked for.
        node_index: usize,
        /// The rows the ladder has.
        rows: usize,
    },
    /// A par-basis measure reached a SABR surface pinned from parameters
    /// rather than fitted, so there are no grid quotes to map its nodes onto.
    NoSabrFit {
        /// The surface pinned without a fit.
        surface: VolSurfaceId,
    },
    /// A tenor-bucketed reading with no date to measure tenors from — a market
    /// holding no curve at all.
    NoValuationDate,
    /// Bucket edges that are not a rising run of month, year, week or day
    /// tenors past zero, so they would leave a bucket empty by construction
    /// or put a date in two; or no edges at all.
    BucketEdges {
        /// The edge that breaks the run, or `None` for no edges.
        edge: Option<Period>,
    },
    /// A measure asked of a report that no single risk pass produces — a
    /// bumped revaluation or a model read-through — so the report refuses it
    /// before taking the pass rather than quietly taking several.
    NotInOnePass {
        /// The measure, by its catalogue name.
        measure: &'static str,
        /// The method that does compute it.
        method: &'static str,
    },
    /// The valuation itself failed, so there is nothing to attribute.
    Pricing(PricingError),
}

impl fmt::Display for RiskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RiskError::NonDifferentiable { curve, reason } => {
                write!(f, "{curve} cannot report parameter sensitivities: {reason}")
            }
            RiskError::Unlifted { input } => write!(
                f,
                "{input} reached the risk read-back unregistered — it would report zero"
            ),
            RiskError::NoLadder { curve } => write!(
                f,
                "{curve} was pinned without the ladder that calibrated it, so its pillars \
                 cannot be flipped onto a par basis"
            ),
            RiskError::UpstreamWithoutLadder { curve, upstream } => write!(
                f,
                "{curve} was solved against {upstream} that carries no ladder, so its \
                 exposure to that curve's quotes cannot be flipped onto a par basis"
            ),
            RiskError::UpstreamNotPinned { curve } => write!(
                f,
                "{curve} was solved against a curve whose ladder this market does not hold, \
                 so the par reading would name quotes the market has no curve for"
            ),
            RiskError::NoLadderRow { input } => write!(
                f,
                "{input} occupies no row of a calibration ladder, so it has no par basis"
            ),
            RiskError::LadderTooShort {
                curve,
                node_index,
                rows,
            } => write!(
                f,
                "{curve} asks for row {node_index} of a ladder with {rows} rows"
            ),
            RiskError::NoSabrFit { surface } => write!(
                f,
                "{surface} is a SABR surface pinned without the fit that built it, so its \
                 nodes cannot be mapped onto grid quotes"
            ),
            RiskError::NoValuationDate => write!(
                f,
                "a tenor-bucketed reading needs a valuation date, and this market holds \
                 no curve to take one from"
            ),
            RiskError::BucketEdges { edge: None } => {
                write!(f, "a bucketed reading needs at least one bucket edge")
            }
            RiskError::BucketEdges { edge: Some(edge) } => write!(
                f,
                "bucket edge {edge} does not follow the one before it: edges must be \
                 day, week, month or year tenors, positive and rising"
            ),
            RiskError::NotInOnePass { measure, method } => write!(
                f,
                "{measure} is not a reduction of one risk pass; compute it with {method}"
            ),
            RiskError::Pricing(e) => write!(f, "{e}"),
        }
    }
}

impl RiskError {
    /// Whether a par basis was asked of an input no calibration ladder has a
    /// row for — a curve pinned without its ladder, a SABR surface pinned
    /// without its fit, or an input no ladder describes — so the caller's
    /// fallback is the zero-rate reading.
    ///
    /// Exhaustive, so a new variant does not compile until someone decides.
    #[must_use]
    pub fn lacks_ladder(&self) -> bool {
        match self {
            RiskError::NoLadder { .. }
            | RiskError::UpstreamWithoutLadder { .. }
            | RiskError::UpstreamNotPinned { .. }
            | RiskError::NoLadderRow { .. }
            | RiskError::NoSabrFit { .. } => true,
            RiskError::NonDifferentiable { .. }
            | RiskError::Unlifted { .. }
            | RiskError::LadderTooShort { .. }
            | RiskError::NoValuationDate
            | RiskError::BucketEdges { .. }
            | RiskError::NotInOnePass { .. }
            | RiskError::Pricing(_) => false,
        }
    }
}

impl std::error::Error for RiskError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            RiskError::Pricing(e) => Some(e),
            _ => None,
        }
    }
}

impl From<PricingError> for RiskError {
    fn from(e: PricingError) -> Self {
        RiskError::Pricing(e)
    }
}

#[cfg(test)]
mod axis_spelling {
    use super::RiskAxis;

    /// Every axis renders and parses back to itself; an unknown spelling is a
    /// parse error naming the known set.
    #[test]
    fn every_axis_round_trips_and_an_unknown_spelling_names_the_set() {
        for axis in RiskAxis::ALL {
            let spelled = axis.to_string();
            assert_eq!(
                spelled.to_ascii_lowercase(),
                spelled,
                "{spelled} is not snake case"
            );
            assert_eq!(spelled.parse::<RiskAxis>().expect("round trips"), axis);
            assert_eq!(
                spelled
                    .to_ascii_uppercase()
                    .parse::<RiskAxis>()
                    .expect("case-insensitive"),
                axis
            );
        }
        let err = "vega".parse::<RiskAxis>().expect_err("not an axis");
        assert_eq!(err.accepted(), RiskAxis::ACCEPTED);
        assert!(err.to_string().contains("security_spread"), "{err}");
    }
}

#[cfg(test)]
mod axis_classes {
    use super::{AssetClass, QuantityKind, RiskAxis};

    /// Every axis is classified as the catalogue lists it, and every class and
    /// kind is reached by some axis — a class nothing reaches would list an
    /// empty desk.
    #[test]
    fn every_axis_has_its_class_and_every_class_is_reached() {
        let expected = [
            (RiskAxis::Rate, AssetClass::Rates),
            (RiskAxis::Repo, AssetClass::Rates),
            (RiskAxis::RateVol, AssetClass::Rates),
            (RiskAxis::FuturePrice, AssetClass::Rates),
            (RiskAxis::Credit, AssetClass::Credit),
            (RiskAxis::Recovery, AssetClass::Credit),
            (RiskAxis::CreditVol, AssetClass::Credit),
            (RiskAxis::Correlation, AssetClass::Credit),
            (RiskAxis::SecuritySpread, AssetClass::Credit),
            (RiskAxis::Fx, AssetClass::Fx),
            (RiskAxis::FxVol, AssetClass::Fx),
            (RiskAxis::Inflation, AssetClass::Inflation),
            (RiskAxis::InflationVol, AssetClass::Inflation),
            (RiskAxis::Equity, AssetClass::Equity),
            (RiskAxis::EquityVol, AssetClass::Equity),
        ];
        assert_eq!(expected.len(), RiskAxis::ALL.len());
        for (axis, class) in expected {
            assert_eq!(axis.asset_class(), class, "{axis}");
        }
        for class in AssetClass::ALL {
            assert!(
                RiskAxis::ALL.iter().any(|a| a.asset_class() == class),
                "{class} is reached by no axis"
            );
        }
        for kind in QuantityKind::ALL {
            assert!(
                RiskAxis::ALL.iter().any(|a| a.quantity_kind() == kind),
                "{kind} is reached by no axis"
            );
        }
    }
}

#[cfg(test)]
mod curve_id_spelling {
    use super::{CollateralSpec, CurveId};

    /// Every identifier renders and parses back to itself — the round trip a
    /// scenario leg naming one curve depends on.
    #[test]
    fn every_curve_id_round_trips_and_an_unknown_spelling_names_the_forms() {
        let usd = "USD".parse().expect("a currency");
        for id in [
            CurveId::Discount(CollateralSpec::Currency(usd)),
            CurveId::Discount(CollateralSpec::Named("EUR-CSA-USD".to_owned())),
            CurveId::Projection("USD-SOFR".to_owned()),
            CurveId::Credit("ACME/SeniorUnSec/XR14/USD".parse().unwrap()),
            CurveId::Repo("UST-5Y".to_owned()),
            CurveId::SecuritySpread("CORP1".to_owned()),
            CurveId::Inflation("USCPI".to_owned()),
        ] {
            let spelled = id.to_string();
            assert_eq!(
                spelled.parse::<CurveId>().expect("round trips"),
                id,
                "{spelled}"
            );
        }
        for bad in ["", "discount", "discount(", "discount()", "vol(USD)", "USD"] {
            let err = bad.parse::<CurveId>().expect_err(bad);
            assert!(err.to_string().contains("security-spread(KEY)"), "{err}");
        }
    }
}
