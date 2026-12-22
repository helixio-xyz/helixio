//! The resolved pricing view, the priceable trait, and the mode-free vocabulary
//! a product declares its market data in.

use std::fmt;

use crate::cashflows::legs::OneCurve;
use crate::core::scalar::Scalar;
use crate::curves::discount::{CurveError, YieldCurve, date_of_ordinal, year_fraction_under};
use crate::curves::family::{Curve, CurveView, Family};
use crate::curves::inflation::{Inflation, InflationCurve, InflationView};
use crate::curves::survival::{Survival, SurvivalProbability, SurvivalView};
use crate::market::risk::{AxisSet, CurveId, RiskAxis};
use crate::marketdata::MarketDataError;
use crate::marketdata::base_correlation::BaseCorrelationView;
use crate::marketdata::cms_spread_correlation::CmsSpreadCorrelationView;
use crate::marketdata::fixings::{FixingStore, FixingsView};
use crate::marketdata::fx::CurrencyPair;
use crate::marketdata::fx::{FxRates, FxView};
use crate::marketdata::fx_vol::FxVolView;
use crate::marketdata::rate_vol::RateVolView;
use crate::statics::credit_identity::{CreditCurveId, CreditIndexId};
use crate::statics::listed_future::ListedFutureId;
use crate::statics::money::Currency;
use jiff::civil::Date;

/// What a missing-curve refusal knows beside the key: what the market holds,
/// how the curve would be built, and what the valuation needed.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MissingCurveDetail {
    /// The keys of that same kind the market does hold, so a mismatched
    /// spelling is visible in the message rather than found by inspection.
    pub held: Vec<String>,
    /// The keys the market holds of every other kind, so a market missing
    /// only this kind reads differently from an empty one.
    pub elsewhere: Vec<String>,
    /// How a curve under this key **would** be built, where the market
    /// carries an effective recipe for it.
    ///
    /// The held keys answer *"did I misspell it?"*; this answers *"no — the
    /// key is right and the curve is uncalibrated, and here is the ladder
    /// that would produce it."* `None` where the market carries no recipe
    /// for the key, or where the key names no currency pair.
    pub recipe: Option<String>,
    /// The curves the valuation that met the miss declared it needs —
    /// empty for a bare lookup, which declares nothing.
    pub needs: Vec<String>,
}

/// A pricing call that cannot be answered.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PricingError {
    /// A curve could not answer a query.
    Curve(CurveError),
    /// A market-data lookup could not be answered.
    MarketData(MarketDataError),
    /// The market held no curve under a key the product asked for.
    MissingCurve {
        /// The key that did not resolve.
        key: String,
        /// What the market holds instead, and what the valuation needed —
        /// boxed, as it is read only on this failure and would otherwise
        /// widen every pricing `Result`.
        detail: Box<MissingCurveDetail>,
    },
    /// The market has no date, so it holds no snapshot to value against.
    Undated,
    /// The book carries no market, or none holding a snapshot at the date
    /// asked for; a Rust book fetches only through `fetch_market_data`.
    NoSnapshot {
        /// The date asked for.
        as_of: jiff::civil::Date,
    },
    /// A declared FX vol surface is not carried by the market.
    MissingVolSurface {
        /// The pair asked for.
        pair: String,
    },
    /// A declared swaption vol surface is not carried by the market.
    MissingSwaptionVols {
        /// The currency asked for.
        currency: Currency,
    },
    /// A declared bond yield vol surface is not carried by the market.
    MissingBondYieldVols {
        /// The key asked for: a currency code, or a security's own.
        key: String,
    },
    /// A declared cap vol surface is not carried by the market.
    MissingCapVols {
        /// The currency asked for.
        currency: Currency,
    },
    /// A declared credit vol surface is not carried by the market.
    MissingCreditVols {
        /// The credit identity asked for.
        credit: CreditCurveId,
    },
    /// A declared year-on-year inflation optionlet vol surface is not carried
    /// by the market.
    MissingYoyInflationVols {
        /// The price index asked for.
        index: String,
    },
    /// A declared zero-coupon CPI option vol surface is not carried by the
    /// market.
    MissingCpiInflationVols {
        /// The price index asked for.
        index: String,
    },
    /// Reference data a market was asked for and does not carry: a bank's
    /// meeting schedule, a counterparty, a curve recipe.
    MissingReferenceData {
        /// The kind of data, as a market's listing names it.
        kind: &'static str,
        /// The key asked for.
        key: String,
        /// How to carry it.
        remedy: &'static str,
    },
    /// A declared exogenous market input has no value pinned under its label.
    MissingExogenous {
        /// The canonical label that did not resolve.
        label: String,
    },
    /// A currency's Hull-White volatility is pinned under both spellings —
    /// the flat label and dated per-piece labels — so which one prices is
    /// not the market's to guess.
    AmbiguousHullWhiteSigma {
        /// The flat label, `HW-{CCY}-SIGMA`.
        flat: String,
        /// The first dated label found, `HW-{CCY}-SIGMA-{date}`.
        dated: String,
    },
    /// A repo key's base chain returns to a key already in it, so no base
    /// ends it.
    RepoChainCycle {
        /// The keys walked, in order, ending with the one that repeats.
        keys: Vec<String>,
    },
    /// A triangulated discount key reads a source that is itself
    /// triangulated: one hop is supported.
    TriangulatedChain {
        /// The triangulated key priced.
        key: String,
        /// Its source that is itself triangulated.
        source: String,
    },
    /// A triangulated discount key was asked for its stored curve: it holds
    /// none, being composed from its sources at pricing.
    TriangulatedRead {
        /// The triangulated key.
        key: String,
    },
    /// Two repo spreads in one chain accrue on different bases, so their
    /// simple spreads do not add.
    RepoBasisMismatch {
        /// The first key in the chain.
        first: String,
        /// The key whose basis differs from it.
        second: String,
    },
    /// A product requiring base correlation found no curve under its index.
    MissingBaseCorrelation {
        /// The index asked for.
        index: CreditIndexId,
    },
    /// A basket on a market correlation found none under its key.
    MissingBasketCorrelation {
        /// The key asked for.
        basket: String,
    },
    /// A CMS spread on a market correlation found no mark for its pair of
    /// swap indices.
    MissingCmsSpreadCorrelation {
        /// The first swap-index code of the pair, in the market's order.
        first: String,
        /// The second swap-index code of the pair.
        second: String,
    },
    /// A tranche on a market recovery floor found none for its index.
    MissingRecoveryFloor {
        /// The credit index asked for.
        index: CreditIndexId,
    },
    /// A tranche on market copula degrees of freedom found none for its
    /// index.
    MissingCopulaDof {
        /// The credit index asked for.
        index: CreditIndexId,
    },
    /// A product settling a default at the market recovery found a credit
    /// curve pinned without one.
    MissingRecovery {
        /// The credit curve asked for.
        credit: CreditCurveId,
    },
    /// A grid read asked of a registry that holds a SABR surface.
    GridReadOfSabr {
        /// The surface, as its identity prints.
        surface: String,
    },
    /// A trade asked to value a period that began at a past reset whose struck
    /// price is a fact of the trade the market does not hold.
    SeasonedReset {
        /// The product that refused.
        product: &'static str,
        /// The past reset date.
        reset: Date,
    },
    /// A cross-currency swap's agreed FX rate is not a positive finite
    /// number, or reads as the market's rate inverted: more than ten times
    /// away from it while its reciprocal is within ten times.
    AgreedRate {
        /// The agreed rate: units of `other` per one `quoted`.
        agreed: f64,
        /// The market's spot in the same orientation.
        expected: f64,
        /// The quoted leg's currency.
        quoted: crate::statics::money::Currency,
        /// The other leg's currency.
        other: crate::statics::money::Currency,
    },
    /// A floating funding period under way names no index, so the rate it
    /// fixed at is a fact the market does not hold.
    UnfixedFunding {
        /// The product that refused.
        product: &'static str,
        /// The period's start, before the valuation date.
        start: Date,
    },
    /// An option on a listed future found no quoted price for its contract.
    MissingFuturePrice {
        /// The contract asked for.
        contract: ListedFutureId,
    },
    /// An equity product found no quoted spot for its equity.
    MissingEquitySpot {
        /// The equity asked for.
        name: String,
    },
    /// An equity option found no vol surface for its equity.
    MissingEquityVols {
        /// The equity asked for.
        name: String,
    },
    /// An option on a listed future found no option vol surface for its
    /// contract.
    MissingFutureOptionVols {
        /// The underlying contract asked for.
        contract: ListedFutureId,
    },
    /// A security was read by an identifier the market's master does not hold.
    MissingSecurity {
        /// The identifier asked for.
        id: String,
    },
    /// A bond quote was read for a security the market holds no quote for.
    MissingBondQuote {
        /// The identifier asked for.
        id: String,
    },
    /// A par measure was asked of a trade with no annuity to solve against — a
    /// matured trade, or one whose coupons all pay on or before the valuation
    /// date. Reported rather than divided by: `x / 0.0` is `Ok(NaN)` or
    /// `Ok(±inf)`, a successful-looking result that poisons whatever consumes it.
    DegenerateAnnuity {
        /// The entry point that has no solution.
        entry_point: &'static str,
        /// The product it was asked of.
        product: &'static str,
    },
    /// A book whose trades pay in more than one currency was aggregated
    /// without a declared reporting currency. Amounts in different currencies
    /// do not add, so the sum is refused rather than produced in mixed units.
    MixedCurrencyBook {
        /// The first currency encountered.
        first: Currency,
        /// The first differing currency encountered.
        second: Currency,
    },
    /// The product's market data exceeds what [`RiskFactors`] can express, or
    /// the entry point does not apply to it.
    ///
    /// Named rather than answered: a product that needs two discount curves and
    /// an FX rate cannot report a single-curve shape, and fabricating one would
    /// resolve the wrong data and price successfully against it.
    UnsupportedForProduct {
        /// The entry point that cannot serve this product.
        entry_point: &'static str,
        /// The product declining it.
        product: &'static str,
    },
    /// A product's declaration is internally inconsistent, so the identifiers it
    /// would cross the seam with cannot be decoded as it intends them.
    ///
    /// Distinct from [`UnsupportedForProduct`](Self::UnsupportedForProduct),
    /// which says a product's *needs* exceed an entry point. This says the
    /// declaration itself does not hold together, and it exists because the
    /// alternative is worse than an error: a variadic slot crosses the seam as a
    /// flat list carrying no arity, so a list that does not match the shape its
    /// declarer will decode is read as market data that happens to be absent —
    /// which several slots treat as a documented fall back. Refused where the
    /// declaration is made, it is a typed failure; allowed through, it is a
    /// silent mispricing.
    MalformedDeclaration {
        /// The product whose declaration does not hold together.
        product: &'static str,
        /// What does not hold, in the declarer's own terms.
        detail: String,
    },
    /// A contract term that makes the product degenerate: a maturity not
    /// after its start, a non-finite amount. Refused where the product is
    /// valued, since its builders are infallible.
    MalformedTerms {
        /// The product.
        product: &'static str,
        /// The offending term.
        detail: String,
    },
    /// A callable swap has no regular, identifiable zero-cost fixed rate.
    CallableRateSolve {
        /// Reason the rate could not be reported.
        reason: &'static str,
        /// Trial rate bounds in decimal units.
        bracket: [f64; 2],
        /// Outstanding trade value.
        residual: f64,
        /// Bracket expansions or solver iterations completed.
        iterations: usize,
    },
    /// An implied-spread solve found no root inside its bracket: the quoted
    /// price is outside the range the instrument can reprice.
    UnbracketedSolve {
        /// The lower spread bound tried.
        lo: f64,
        /// The upper spread bound tried.
        hi: f64,
    },
    /// A passive solve reached its iteration cap without meeting tolerance.
    SolverUnconverged {
        /// The solver that gave up.
        solver: &'static str,
        /// The residual at the last iterate, in the target's units.
        residual: f64,
        /// The iterations spent.
        iterations: usize,
    },
    /// A product asked its view for the projection curve of an index it did
    /// not declare. The view answers only from the declaration it was resolved
    /// for, so this names a defect in the product's declaration rather than a
    /// curve the market lacks.
    UndeclaredProjection {
        /// The index no declared projection names.
        index: String,
    },
    /// One trade of a book could not be resolved or valued. Names the trade,
    /// so a caller holding hundreds need not bisect the book to find it;
    /// [`root`](PricingError::root) is the refusal itself.
    InTrade {
        /// The trade's identifier.
        trade: String,
        /// Why it could not be valued.
        source: Box<PricingError>,
    },
}

impl PricingError {
    /// This refusal, as the refusal of the trade `trade`.
    #[must_use]
    pub fn in_trade(self, trade: &str) -> Self {
        PricingError::InTrade {
            trade: trade.to_owned(),
            source: Box::new(self),
        }
    }

    /// The refusal underneath any trade it is reported against — what a
    /// caller matches on.
    #[must_use]
    pub fn root(&self) -> &PricingError {
        match self {
            PricingError::InTrade { source, .. } => source.root(),
            other => other,
        }
    }

    /// The trade this refusal came from, where it came from one.
    #[must_use]
    pub fn trade(&self) -> Option<&str> {
        match self {
            PricingError::InTrade { trade, .. } => Some(trade),
            _ => None,
        }
    }

    /// The market input this refusal found missing, as the `(kind, key)` row
    /// [`MarketContext::contents`](crate::market::store::MarketContext::contents)
    /// lists once it is supplied — so the row reads as the builder call that
    /// would put it back. `None` for a refusal that is not a missing input.
    ///
    /// Read through any trade the refusal is reported against. Exhaustive, so
    /// a new variant does not compile until someone decides; a binding raises
    /// a missing input as its own exception class.
    #[must_use]
    pub fn missing_input(&self) -> Option<(&'static str, String)> {
        let row = match self.root() {
            PricingError::MissingCurve { key, .. } => {
                // A curve key is the `CurveId` spelling `role(key)`; the
                // listing's row is its two halves.
                match key.strip_suffix(')').and_then(|k| k.split_once('(')) {
                    Some((role, inner)) => (curve_role_kind(role), inner.to_owned()),
                    None => ("curve", key.clone()),
                }
            }
            PricingError::MissingVolSurface { pair } => ("fx_vol", pair.clone()),
            PricingError::MissingSwaptionVols { currency } => {
                ("swaption_vol", currency.code().to_owned())
            }
            PricingError::MissingBondYieldVols { key } => ("bond_yield_vol", key.clone()),
            PricingError::MissingCapVols { currency } => ("cap_vol", currency.code().to_owned()),
            PricingError::MissingCreditVols { credit } => ("credit_vol", credit.to_string()),
            PricingError::MissingYoyInflationVols { index } => ("yoy_inflation_vol", index.clone()),
            PricingError::MissingCpiInflationVols { index } => ("cpi_inflation_vol", index.clone()),
            PricingError::MissingExogenous { label } => ("watched", label.clone()),
            PricingError::MissingReferenceData { kind, key, .. } => (*kind, key.clone()),
            PricingError::MissingBaseCorrelation { index } => {
                ("base_correlation", index.to_string())
            }
            PricingError::MissingBasketCorrelation { basket } => {
                ("basket_correlation", basket.clone())
            }
            PricingError::MissingCmsSpreadCorrelation { first, second } => {
                ("cms_spread_correlation", format!("{first}/{second}"))
            }
            PricingError::MissingRecoveryFloor { index } => ("recovery_floor", index.to_string()),
            PricingError::MissingCopulaDof { index } => ("copula_dof", index.to_string()),
            PricingError::MissingRecovery { credit } => ("recovery", credit.to_string()),
            PricingError::MissingFuturePrice { contract } => ("future_price", contract.to_string()),
            PricingError::MissingEquitySpot { name } => ("equity_spot", name.clone()),
            PricingError::MissingEquityVols { name } => ("equity_vol", name.clone()),
            PricingError::MissingFutureOptionVols { contract } => {
                ("future_option_vol", contract.to_string())
            }
            PricingError::MissingSecurity { id } => ("security", id.clone()),
            PricingError::MissingBondQuote { id } => ("bond_quote", id.clone()),
            PricingError::MarketData(e) => return e.missing_input(),
            PricingError::Curve(_)
            | PricingError::Undated
            | PricingError::NoSnapshot { .. }
            | PricingError::DegenerateAnnuity { .. }
            | PricingError::MixedCurrencyBook { .. }
            | PricingError::UnsupportedForProduct { .. }
            | PricingError::MalformedDeclaration { .. }
            | PricingError::MalformedTerms { .. }
            | PricingError::CallableRateSolve { .. }
            | PricingError::UnbracketedSolve { .. }
            | PricingError::SolverUnconverged { .. }
            | PricingError::UndeclaredProjection { .. }
            | PricingError::GridReadOfSabr { .. }
            | PricingError::AmbiguousHullWhiteSigma { .. }
            | PricingError::RepoChainCycle { .. }
            | PricingError::TriangulatedChain { .. }
            | PricingError::TriangulatedRead { .. }
            | PricingError::RepoBasisMismatch { .. }
            | PricingError::SeasonedReset { .. }
            | PricingError::AgreedRate { .. }
            | PricingError::UnfixedFunding { .. }
            | PricingError::InTrade { .. } => return None,
        };
        Some(row)
    }

    /// Whether this refusal is a solve that found no answer — no root in its
    /// bracket, or no convergence within its budget — read through any trade
    /// it is reported against. Exhaustive, as
    /// [`missing_input`](Self::missing_input) is.
    #[must_use]
    pub fn is_unsolved(&self) -> bool {
        match self.root() {
            PricingError::CallableRateSolve { .. }
            | PricingError::UnbracketedSolve { .. }
            | PricingError::SolverUnconverged { .. } => true,
            PricingError::Curve(_)
            | PricingError::Undated
            | PricingError::NoSnapshot { .. }
            | PricingError::MarketData(_)
            | PricingError::MissingCurve { .. }
            | PricingError::MissingVolSurface { .. }
            | PricingError::MissingSwaptionVols { .. }
            | PricingError::MissingBondYieldVols { .. }
            | PricingError::MissingCapVols { .. }
            | PricingError::MissingCreditVols { .. }
            | PricingError::MissingYoyInflationVols { .. }
            | PricingError::MissingCpiInflationVols { .. }
            | PricingError::MissingExogenous { .. }
            | PricingError::MissingReferenceData { .. }
            | PricingError::AmbiguousHullWhiteSigma { .. }
            | PricingError::RepoChainCycle { .. }
            | PricingError::TriangulatedChain { .. }
            | PricingError::TriangulatedRead { .. }
            | PricingError::RepoBasisMismatch { .. }
            | PricingError::MissingBaseCorrelation { .. }
            | PricingError::MissingBasketCorrelation { .. }
            | PricingError::MissingCmsSpreadCorrelation { .. }
            | PricingError::MissingRecoveryFloor { .. }
            | PricingError::MissingCopulaDof { .. }
            | PricingError::MissingRecovery { .. }
            | PricingError::MissingFuturePrice { .. }
            | PricingError::MissingEquitySpot { .. }
            | PricingError::MissingEquityVols { .. }
            | PricingError::MissingFutureOptionVols { .. }
            | PricingError::MissingSecurity { .. }
            | PricingError::MissingBondQuote { .. }
            | PricingError::GridReadOfSabr { .. }
            | PricingError::DegenerateAnnuity { .. }
            | PricingError::MixedCurrencyBook { .. }
            | PricingError::UnsupportedForProduct { .. }
            | PricingError::MalformedDeclaration { .. }
            | PricingError::MalformedTerms { .. }
            | PricingError::UndeclaredProjection { .. }
            | PricingError::SeasonedReset { .. }
            | PricingError::AgreedRate { .. }
            | PricingError::UnfixedFunding { .. }
            | PricingError::InTrade { .. } => false,
        }
    }
}

/// A curve role as the market's listing spells its kind. The `CurveId`
/// display and the listing share every role spelling, so this only lends the
/// role a `'static` lifetime; an unknown role lists as a bare curve.
fn curve_role_kind(role: &str) -> &'static str {
    match role {
        "discount" => "discount",
        "projection" => "projection",
        "repo" => "repo",
        "security-spread" => "security-spread",
        "credit" => "credit",
        "inflation" => "inflation",
        _ => "curve",
    }
}

impl PricingError {
    /// The refusal of a CMS spread correlation the market or the view does
    /// not hold for the swap indices `first` and `second`, naming the pair in
    /// the market's order.
    #[must_use]
    pub fn missing_cms_spread_correlation(first: &str, second: &str) -> Self {
        let (first, second) = crate::market::cms::correlation_pair(first, second);
        PricingError::MissingCmsSpreadCorrelation {
            first: first.to_owned(),
            second: second.to_owned(),
        }
    }
}

/// The missing-curve refusal: what the market holds instead, a recipe for
/// the key, and what the valuation needs.
fn fmt_missing_curve(
    f: &mut fmt::Formatter<'_>,
    key: &impl fmt::Display,
    detail: &MissingCurveDetail,
) -> fmt::Result {
    let MissingCurveDetail {
        held,
        elsewhere,
        recipe,
        needs,
    } = detail;
    if !held.is_empty() {
        write!(
            f,
            "no curve resolved under the key {key}; the market holds {}",
            held.join(", ")
        )?;
    } else if !elsewhere.is_empty() {
        write!(
            f,
            "no curve resolved under the key {key}; the market holds no curve \
                 of that kind (it holds {})",
            elsewhere.join(", ")
        )?;
    } else {
        write!(
            f,
            "no curve resolved under the key {key}; the market holds no curve at all"
        )?;
    }
    if let Some(recipe) = recipe {
        write!(f, "; a recipe for it is {recipe}")?;
    }
    if needs.is_empty() {
        Ok(())
    } else {
        write!(f, "; the valuation needs {}", needs.join(", "))
    }
}

impl fmt::Display for PricingError {
    #[allow(clippy::too_many_lines)]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PricingError::Curve(e) => write!(f, "{e}"),
            PricingError::MarketData(e) => write!(f, "{e}"),
            PricingError::MissingCurve { key, detail } => fmt_missing_curve(f, key, detail),
            PricingError::Undated => write!(
                f,
                "the market has no date: move it to one with on(date), or value at an as_of"
            ),
            PricingError::NoSnapshot { as_of } => write!(
                f,
                "the book's market holds no snapshot as of {as_of}: attach one with \
                 attach_market, or fetch it with fetch_market_data({as_of})"
            ),
            PricingError::MissingVolSurface { pair } => {
                write!(
                    f,
                    "no FX vol surface carried for the pair {pair}; pin one with with_fx_vols"
                )
            }
            PricingError::MissingSwaptionVols { currency } => {
                write!(
                    f,
                    "no swaption vol surface carried for {currency}; pin one with with_swaption_vols"
                )
            }
            PricingError::MissingBondYieldVols { key } => {
                write!(
                    f,
                    "no bond yield vol surface carried for {key}; pin one with with_bond_yield_vols"
                )
            }
            PricingError::MissingCapVols { currency } => {
                write!(
                    f,
                    "no cap vol surface carried for {currency}; pin one with with_cap_vols"
                )
            }
            PricingError::MissingCreditVols { credit } => {
                write!(
                    f,
                    "no credit vol surface carried for {credit}; pin one with with_credit_vols"
                )
            }
            PricingError::MissingYoyInflationVols { index } => write!(
                f,
                "no year-on-year inflation vol surface carried for {index}; pin one with with_yoy_vols"
            ),
            PricingError::MissingCpiInflationVols { index } => write!(
                f,
                "no zero-coupon CPI inflation vol surface carried for {index}; pin one with with_cpi_vols"
            ),
            PricingError::MissingReferenceData { kind, key, remedy } => {
                write!(f, "no {kind} carried for {key}; {remedy}")
            }
            PricingError::MissingExogenous { label } => {
                write!(f, "no exogenous scalar pinned under the label {label}")?;
                // A Hull-White label: say how to pin it, and that a repack note
                // reads it under every engine, not only the correlated one.
                if let Some(ccy) = label
                    .strip_prefix("HW-")
                    .and_then(|rest| rest.split('-').next())
                {
                    write!(
                        f,
                        "; pin {ccy}'s Hull-White parameters with with_hull_white({ccy}) — a \
                         repack note needs them under every engine, its gap being a Gaussian bond \
                         call"
                    )?;
                }
                Ok(())
            }
            PricingError::AmbiguousHullWhiteSigma { flat, dated } => write!(
                f,
                "the Hull-White volatility is pinned both flat ({flat}) and as a dated term ({dated}); pin one spelling"
            ),
            PricingError::RepoChainCycle { keys } => write!(
                f,
                "the repo spread chain {} returns to a key already in it; end it at a discount curve",
                keys.join(" -> ")
            ),
            PricingError::TriangulatedChain { key, source } => write!(
                f,
                "the triangulated discount {key} reads {source}, which is itself triangulated: \
                 one hop is supported, so pin {source} as a curve"
            ),
            PricingError::TriangulatedRead { key } => write!(
                f,
                "{key} is derived through a hub (with_discount_via), composed from its sources at \
                 pricing, so it holds no curve to read back; read its discount factors with \
                 discount_factor"
            ),
            PricingError::RepoBasisMismatch { first, second } => write!(
                f,
                "the repo spreads repo({first}) and repo({second}) accrue on different bases, so their spreads do not add"
            ),
            PricingError::MissingBaseCorrelation { index } => {
                write!(
                    f,
                    "no base-correlation curve carried for the index {index}; pin one with with_base_correlation"
                )
            }
            PricingError::MissingBasketCorrelation { basket } => write!(
                f,
                "no basket correlation carried under the key {basket}; pin one with \
                 with_basket_correlation"
            ),
            PricingError::MissingCmsSpreadCorrelation { first, second } => write!(
                f,
                "no CMS spread correlation carried for the pair {first}/{second}; pin one with \
                 with_cms_spread_correlation"
            ),
            PricingError::MissingRecoveryFloor { index } => write!(
                f,
                "no recovery floor carried for the index {index}; pin one with \
                 with_recovery_floor"
            ),
            PricingError::MissingCopulaDof { index } => write!(
                f,
                "no copula degrees of freedom carried for the index {index}; pin them with \
                 with_copula_dof"
            ),
            PricingError::MissingFuturePrice { contract } => {
                missing_future(f, "quoted price", contract, "with_future_price")
            }
            PricingError::MissingEquitySpot { name } => write!(
                f,
                "no spot carried for the equity {name}; pin one with with_equity_spot"
            ),
            PricingError::MissingEquityVols { name } => write!(
                f,
                "no option vol surface carried for the equity {name}; pin one with \
                 with_equity_vols"
            ),
            PricingError::MissingSecurity { id } => write!(
                f,
                "no security held under {id}; bind one with with_securities"
            ),
            PricingError::MissingRecovery { credit } => write!(
                f,
                "no market recovery stated for {credit}; pin its curve with one through \
                 with_credit_curve"
            ),
            PricingError::MissingBondQuote { id } => write!(
                f,
                "no bond quote held for {id}; bind one with with_bond_quote"
            ),
            PricingError::AgreedRate {
                agreed,
                expected,
                quoted,
                other,
            } => {
                write!(
                    f,
                    "the agreed fx_rate {agreed} is {other} per one {quoted}, and the market's is \
                     {expected:.6e}"
                )?;
                if agreed.is_finite() && *agreed > 0.0 {
                    write!(
                        f,
                        "; it reads as the rate inverted — did you mean 1/{agreed} = {:.6e}?",
                        1.0 / agreed
                    )
                } else {
                    f.write_str("; it must be positive and finite")
                }
            }
            PricingError::SeasonedReset { product, reset } => write!(
                f,
                "{product} reset on {reset}, before the valuation date, at a price the market \
                 does not hold; restate it from that reset with the price struck then as its \
                 initial price"
            ),
            PricingError::UnfixedFunding { product, start } => write!(
                f,
                "{product}'s funding period from {start} began before the valuation date and \
                 names no funding index whose fixing it could read; name a funding index and \
                 publish its fixing, or fund at a fixed margin"
            ),
            PricingError::GridReadOfSabr { surface } => write!(
                f,
                "{surface} holds a SABR smile, which has no grid to read; read it as a smile"
            ),
            PricingError::MissingFutureOptionVols { contract } => {
                missing_future(f, "option vol surface", contract, "with_future_option_vols")
            }
            PricingError::CallableRateSolve {
                reason,
                bracket,
                residual,
                iterations,
            } => write!(
                f,
                "CallableSwap par_rate failed ({reason}) after {iterations} iterations in bracket {bracket:?} with residual {residual:e}"
            ),
            PricingError::UnbracketedSolve { lo, hi } => {
                write!(f, "no spread in [{lo}, {hi}] reprices the quoted price")
            }
            PricingError::SolverUnconverged {
                solver,
                residual,
                iterations,
            } => {
                write!(
                    f,
                    "{solver} did not converge in {iterations} iterations (residual {residual:e})"
                )
            }
            PricingError::DegenerateAnnuity {
                entry_point,
                product,
            } => write!(
                f,
                "{entry_point} has no solution for this {product}: its annuity is zero, so no future coupon accrues against the rate"
            ),
            PricingError::MixedCurrencyBook { first, second } => write!(
                f,
                "cannot sum a {} amount with a {} amount: declare a reporting currency for a mixed-currency book",
                first.code(),
                second.code()
            ),
            PricingError::UnsupportedForProduct {
                entry_point,
                product,
            } => write!(f, "{entry_point} does not apply to {product}"),
            PricingError::MalformedDeclaration { product, detail } => write!(
                f,
                "this {product} cannot declare what it is priced against: {detail}"
            ),
            PricingError::MalformedTerms { product, detail } => {
                write!(f, "this {product} is degenerate: {detail}")
            }
            PricingError::UndeclaredProjection { index } => write!(
                f,
                "no projection curve was declared for the index {index}: the product asked its view for a curve it did not declare"
            ),
            PricingError::InTrade { trade, source } => write!(f, "trade {trade}: {source}"),
        }
    }
}

/// A listed future's missing input, named with the verb that pins it.
fn missing_future(
    f: &mut fmt::Formatter<'_>,
    what: &str,
    contract: &ListedFutureId,
    verb: &str,
) -> fmt::Result {
    write!(
        f,
        "no {what} carried for the listed future {contract}; pin one with {verb}"
    )
}

impl std::error::Error for PricingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PricingError::InTrade { source, .. } => Some(source.as_ref()),
            PricingError::Curve(e) => Some(e),
            PricingError::MarketData(e) => Some(e),
            _ => None,
        }
    }
}

impl From<CurveError> for PricingError {
    fn from(e: CurveError) -> Self {
        PricingError::Curve(e)
    }
}

impl From<MarketDataError> for PricingError {
    fn from(e: MarketDataError) -> Self {
        PricingError::MarketData(e)
    }
}

/// The discount-curve key, re-exported from the reference-data layer.
///
/// It lives in [`statics::collateral`](crate::statics::collateral) so the
/// curve-recipe registry can key by the **same** type the pricing seam declares,
/// without `statics` importing the layer above it. Re-exported here because
/// this is where a product's declaration reaches for it.
pub use crate::statics::collateral::CollateralSpec;

/// The credit model a product reads beyond the credit entity's curve.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CreditDynamics {
    /// The curve alone.
    #[default]
    None,
    /// The Gaussian intensity, correlated with the Hull-White factor of
    /// [`RiskFactors::hull_white`]'s currency — resolved from
    /// [`credit_intensity_mean_reversion_label`], [`credit_intensity_vol_label`]
    /// and [`credit_rate_correlation_label`].
    Intensity,
    /// The intensity and its crises, the latter resolved from
    /// [`credit_crisis_rate_label`], [`credit_crisis_jump_mean_label`] and
    /// [`credit_crisis_default_label`].
    IntensityWithCrises,
}

/// What a product declares it is priced against. **Identifiers only.**
///
/// # It is a cache key, not a description
///
/// The type reads like a description of a product's needs, and every one of its
/// properties is better explained the other way round: it is the key a book
/// deduplicates market resolution by. A book resolves each distinct set of
/// declared factors once per pass and price every
/// trade declaring the same factors through that one view, and the rest follows.
///
/// | Property | Because it is a key |
/// |---|---|
/// | `Eq` + `Hash` | two trades declaring the same thing must compare equal |
/// | identifiers, never numbers | a float is not a sane thing to compare on |
/// | no scalar, no type parameter | one key serves `f64`, `FirstOrderForward`, `SecondOrderForward`, `Adjoint` alike, so a book resolves once and prices many ways |
/// | every string borrowed | resolution allocates nothing for keys, however many trades |
/// | flat, fixed arity | comparison is a handful of pointer and slice compares, made once a trade |
///
/// Note that *declaration* and *resolution* are deduplicated differently:
/// `Book::npv` calls `risk_factors()` once a trade, and only the `resolve` that
/// follows is shared across trades that declared alike.
///
/// # The shape, as it is
///
/// The fields are not of equal weight. Across the crate's product
/// implementations a few are read by nearly everything — the discount curve and
/// the projection index here, the fixings and the FX rates on the view — and
/// most of the rest serve one product family each: `fx_vol` an FX option,
/// `swaption_vol` a swaption, `credit_vol` a CDS option, `bond_yield_vol` a bond
/// option, `needs_base_correlation` a tranche, `inflation` an inflation product,
/// `credit_basket` a credit basket, `repo_basket` a bond future position,
/// `second_projection` a two-index swap. Reading this as a narrow shape that
/// refuses anything unusual is the wrong model; it is a small core plus a long
/// tail of narrowly used slots.
///
/// # Growth
///
/// A later input is a **new field**, not a wider signature — the contract stated
/// on [`PricingView`], and kept across every addition so far without one
/// `Priceable` signature changing. What makes it safe rather than merely tidy is that every
/// construction site — [`discounted_by`](Self::discounted_by),
/// [`PricingView::passive`], and the tail of `resolve` — is a full struct
/// literal with no `..Default::default()`. A new field therefore breaks the
/// build in each place it must be handled, instead of defaulting to `None`
/// somewhere nobody looked.
///
/// The one escape from fixed arity is a slice slot — every field whose name
/// ends in `_basket`, and `equity_spots`. A borrowed slice is still `Eq` and
/// `Hash`, so it costs the key nothing structural — but it crosses the
/// seam carrying **no arity**: neither the number of rows nor, where a slot is a
/// flattened cascade, the stride. Only the declaring product can decode such a
/// slot, which is why a product declaring one is responsible for checking its
/// own correspondence before declaring it, and reports
/// [`PricingError::MalformedDeclaration`] when it does not hold.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RiskFactors<'a> {
    /// The discount-curve key, borrowed from the instrument like every other
    /// key here — a named collateral would otherwise cost one allocation per
    /// trade to restate a key the instrument already holds.
    pub discount: &'a CollateralSpec,
    /// The projection index's canonical name, if the product has a floating leg.
    ///
    /// Borrowed from the instrument that reported it, which owns the name and
    /// outlives the pricing call — cloning it would cost one allocation per
    /// trade in a book valuation to restate a name already being held.
    pub projection: Option<&'a str>,
    /// The credit reference entity, if the product is a credit product.
    pub credit_entity: Option<&'a CreditCurveId>,
    /// The security-spread key, if the product is an outright bond.
    pub security_spread: Option<&'a str>,
    /// Whether the product needs the entity's market recovery to price.
    pub needs_market_recovery: bool,
    /// Whether the product needs a base-correlation curve to price.
    pub needs_base_correlation: bool,
    /// The currency whose Hull-White parameters the product prices under, if
    /// it is valued on the short-rate lattice. Resolution reads the canonical
    /// exogenous labels ([`hull_white_mean_reversion_label`],
    /// [`hull_white_sigma_label`]).
    pub hull_white: Option<crate::statics::money::Currency>,
    /// Which of the credit entity's model parameters the product reads beyond
    /// its curve: none, its Gaussian intensity, or the intensity and its
    /// crises.
    pub credit_dynamics: CreditDynamics,
    /// A cross-currency simulation's pair (bond currency per note currency
    /// quoted as `pair`) and the bond currency, whose Hull-White factor and
    /// correlations it reads beyond [`hull_white`](Self::hull_white)'s.
    pub cross_currency: Option<(
        crate::marketdata::fx::CurrencyPair,
        crate::statics::money::Currency,
    )>,
    /// The discount-curve key for the *other* currency of an FX product — the
    /// base currency's collateral-keyed curve, where [`discount`](Self::discount)
    /// is the quote currency's. Borrowed like the first.
    pub foreign_discount: Option<&'a CollateralSpec>,
    /// Discount-curve keys beyond [`foreign_discount`](Self::foreign_discount),
    /// for a product whose legs discount on several collateral keys — a
    /// credit-linked swap with legs in three currencies. Borrowed like every
    /// other key; resolved key by key in this order, strictly, each as
    /// [`discount`](Self::discount) is. [`foreign_discounts`](Self::foreign_discounts)
    /// walks the single key and this basket as one list.
    pub foreign_discount_basket: Option<&'a [CollateralSpec]>,
    /// The pair whose vol surface the product prices under, if it is an
    /// option on FX.
    pub fx_vol: Option<CurrencyPair>,
    /// The currency whose swaption vol surface the product prices under, if
    /// it is an option on a swap quoted off the surface.
    pub swaption_vol: Option<Currency>,
    /// The key of the bond yield vol surface the product prices under — a
    /// currency code, or the security it names — if it is an option on a
    /// bond quoted off yield vols.
    pub bond_yield_vol: Option<&'a str>,
    /// The currency whose cap vol surface the product prices under, if it is
    /// a cap or floor on a term index.
    pub cap_vol: Option<Currency>,
    /// The credit name whose vol surface the product prices under, if it is
    /// an option on a CDS.
    pub credit_vol: Option<&'a CreditCurveId>,
    /// The price index whose year-on-year optionlet vol surface the product
    /// prices under, if it carries an option on a YoY rate.
    pub yoy_vol: Option<&'a str>,
    /// The price index whose zero-coupon CPI option vol surface the product
    /// prices under, if it carries an option on an index ratio.
    pub cpi_vol: Option<&'a str>,
    /// The repo curve a financed product carries its reference bond on, by
    /// key. Borrowed like every other key.
    pub repo: Option<&'a str>,
    /// A second projection index, for a product on two floating indices — a
    /// tenor basis swap's base leg. Borrowed like the first.
    pub second_projection: Option<&'a str>,
    /// The price index an inflation-linked product scales its flows by.
    /// Borrowed like every other key.
    pub inflation: Option<&'a str>,
    /// A bounded basket of credit entities, for a product on several names —
    /// an nth-to-default swap. Borrowed like every other key; resolved entity
    /// by entity in this order.
    pub credit_basket: Option<&'a [CreditCurveId]>,
    /// A bounded basket of repo keys, for a product carrying several bonds on
    /// their own carry curves — a bond future's deliverable basket. Borrowed
    /// like every other key; resolved key by key in this order, and a key the
    /// market does not hold resolves to `None` rather than failing, because a
    /// repo curve's absence is the documented fall back to the discount curve
    /// rather than a missing input.
    pub repo_basket: Option<&'a [String]>,
    /// The market basket correlation a product reads its asset correlation
    /// from, by key — an nth-to-default basket on a market correlation.
    pub basket_correlation: Option<&'a str>,
    /// The pair of swap-index codes whose market CMS spread correlation a
    /// product reads — a CMS spread coupon on a market correlation.
    pub cms_spread_correlation: Option<(&'a str, &'a str)>,
    /// The credit index whose market recovery floor a product reads — a
    /// tranche on a market Amraoui–Hitier floor.
    pub recovery_floor: Option<&'a CreditIndexId>,
    /// The credit index whose market double-t degrees of freedom a product
    /// reads — a tranche on a market copula.
    pub copula_dof: Option<&'a CreditIndexId>,
    /// The listed future whose quoted price a product reads — an option on
    /// the future. Borrowed like every other key.
    pub future_price: Option<&'a ListedFutureId>,
    /// The equities whose quoted spots a product reads, in this order — an
    /// equity TRS's constituents. Borrowed like every other key.
    pub equity_spots: Option<&'a [String]>,
    /// The listed future whose option vol surface a product reads.
    pub future_option_vol: Option<&'a ListedFutureId>,
    /// The equity whose option vol surface a product reads.
    pub equity_vol: Option<&'a str>,
    /// Projection indices beyond the first two, for a product whose legs read
    /// more — a CMS swap against a stubbed leg on two further tenors.
    /// Borrowed like every other key; resolved index by index in this order,
    /// strictly.
    pub projection_basket: Option<&'a [String]>,
}

impl RiskFactors<'_> {
    /// Every input this declaration names, as `(role, key)` in the
    /// identifier's canonical spelling — the one its vocabulary parses back —
    /// in one walk over every field, so a key added to the declaration is
    /// listed where it is added. A flag is listed as `"true"`.
    #[must_use]
    pub fn needs(&self) -> Vec<(String, String)> {
        let opt = |o: Option<&str>| o.map(ToOwned::to_owned);
        let code = |c: Option<Currency>| c.map(|c| c.code().to_owned());
        let flag = |b: bool| b.then(|| "true".to_owned());
        let list =
            |role: &'static str, keys: Vec<String>| keys.into_iter().map(move |k| (role, Some(k)));
        let names = |s: Option<&[String]>| s.unwrap_or_default().to_vec();
        let entities = self
            .credit_basket
            .unwrap_or_default()
            .iter()
            .map(ToString::to_string)
            .collect();
        let rows = [
            ("projection", opt(self.projection)),
            ("credit_entity", self.credit_entity.map(ToString::to_string)),
            ("security_spread", opt(self.security_spread)),
            ("market_recovery", flag(self.needs_market_recovery)),
            ("base_correlation", flag(self.needs_base_correlation)),
            ("hull_white", code(self.hull_white)),
            (
                "credit_dynamics",
                (self.credit_dynamics != CreditDynamics::None)
                    .then(|| format!("{:?}", self.credit_dynamics)),
            ),
            (
                "cross_currency",
                self.cross_currency
                    .map(|(pair, foreign)| format!("{pair} {}", foreign.code())),
            ),
            (
                "foreign_discount",
                self.foreign_discount.map(ToString::to_string),
            ),
            (
                "fx_vol",
                self.fx_vol
                    .map(|p| format!("{}{}", p.base.code(), p.quote.code())),
            ),
            ("swaption_vol", code(self.swaption_vol)),
            ("bond_yield_vol", opt(self.bond_yield_vol)),
            ("cap_vol", code(self.cap_vol)),
            ("credit_vol", self.credit_vol.map(ToString::to_string)),
            ("yoy_inflation_vol", opt(self.yoy_vol)),
            ("cpi_inflation_vol", opt(self.cpi_vol)),
            ("future_price", self.future_price.map(ToString::to_string)),
            (
                "future_option_vol",
                self.future_option_vol.map(ToString::to_string),
            ),
            ("repo", opt(self.repo)),
            ("second_projection", opt(self.second_projection)),
            ("inflation", opt(self.inflation)),
        ]
        .into_iter()
        .chain(list("credit_basket", entities))
        .chain(list(
            "foreign_discount_basket",
            self.foreign_discount_basket
                .unwrap_or_default()
                .iter()
                .map(ToString::to_string)
                .collect(),
        ))
        .chain(list("repo_basket", names(self.repo_basket)))
        .chain(list("projection_basket", names(self.projection_basket)))
        .chain(list("equity_spot", names(self.equity_spots)))
        .chain(list(
            "equity_vol",
            self.equity_vol.map(ToOwned::to_owned).into_iter().collect(),
        ))
        .chain([
            ("basket_correlation", opt(self.basket_correlation)),
            (
                "cms_spread_correlation",
                self.cms_spread_correlation.map(|(a, b)| format!("{a}/{b}")),
            ),
            (
                "recovery_floor",
                self.recovery_floor.map(ToString::to_string),
            ),
            ("copula_dof", self.copula_dof.map(ToString::to_string)),
        ]);
        std::iter::once(("discount".to_owned(), self.discount.to_string()))
            .chain(rows.filter_map(|(role, key)| key.map(|k| (role.to_owned(), k))))
            .collect()
    }

    /// The risk axes these factors can move the value on — read off the keys,
    /// so the declaration a product already makes to be priced is the one that
    /// says what it can be risked on. A second, hand-kept statement of the same
    /// thing would be the drift `products!` warns about.
    ///
    /// A superset, by design: a key that happens to contribute nothing on a
    /// given trade still names an axis the product can move on.
    #[must_use]
    pub fn axes(&self) -> AxisSet {
        let mut axes = AxisSet::new().with(RiskAxis::Rate);
        let mut add = |present: bool, axis: RiskAxis| {
            if present {
                axes = axes.with(axis);
            }
        };
        add(
            self.credit_entity.is_some() || self.credit_basket.is_some(),
            RiskAxis::Credit,
        );
        add(self.security_spread.is_some(), RiskAxis::SecuritySpread);
        add(
            self.needs_market_recovery || self.recovery_floor.is_some(),
            RiskAxis::Recovery,
        );
        add(
            self.needs_base_correlation
                || self.basket_correlation.is_some()
                || self.cms_spread_correlation.is_some()
                || self.copula_dof.is_some(),
            RiskAxis::Correlation,
        );
        add(
            self.foreign_discount.is_some()
                || self.foreign_discount_basket.is_some()
                || self.fx_vol.is_some(),
            RiskAxis::Fx,
        );
        add(self.fx_vol.is_some(), RiskAxis::FxVol);
        add(
            self.swaption_vol.is_some()
                || self.bond_yield_vol.is_some()
                || self.cap_vol.is_some()
                || self.future_option_vol.is_some(),
            RiskAxis::RateVol,
        );
        add(self.future_price.is_some(), RiskAxis::FuturePrice);
        add(self.equity_spots.is_some(), RiskAxis::Equity);
        add(self.equity_vol.is_some(), RiskAxis::EquityVol);
        add(
            self.repo.is_some() || self.repo_basket.is_some(),
            RiskAxis::Repo,
        );
        add(self.inflation.is_some(), RiskAxis::Inflation);
        add(self.credit_vol.is_some(), RiskAxis::CreditVol);
        add(
            self.yoy_vol.is_some() || self.cpi_vol.is_some(),
            RiskAxis::InflationVol,
        );
        axes
    }

    /// Every curve these factors name, with the axis it is read on — what a
    /// par reading would need a ladder for.
    #[must_use]
    pub fn curves(&self) -> Vec<(RiskAxis, CurveId)> {
        let mut out = vec![(RiskAxis::Rate, CurveId::Discount(self.discount.clone()))];
        for spec in self.foreign_discounts() {
            out.push((RiskAxis::Rate, CurveId::Discount(spec.clone())));
        }
        for index in [self.projection, self.second_projection]
            .into_iter()
            .flatten()
            .chain(
                self.projection_basket
                    .into_iter()
                    .flatten()
                    .map(String::as_str),
            )
        {
            out.push((RiskAxis::Rate, CurveId::Projection(index.to_owned())));
        }
        for credit in self
            .credit_entity
            .into_iter()
            .chain(self.credit_basket.into_iter().flatten())
        {
            out.push((RiskAxis::Credit, CurveId::Credit(credit.clone())));
        }
        if let Some(key) = self.security_spread {
            out.push((
                RiskAxis::SecuritySpread,
                CurveId::SecuritySpread(key.to_owned()),
            ));
        }
        for key in self
            .repo
            .into_iter()
            .chain(self.repo_basket.into_iter().flatten().map(String::as_str))
        {
            out.push((RiskAxis::Repo, CurveId::Repo(key.to_owned())));
        }
        if let Some(index) = self.inflation {
            out.push((RiskAxis::Inflation, CurveId::Inflation(index.to_owned())));
        }
        out
    }
}

impl<'a> RiskFactors<'a> {
    /// The single-curve shape: one discount key and nothing else.
    #[must_use]
    pub fn discounted_by(discount: &'a CollateralSpec) -> Self {
        Self {
            discount,
            projection: None,
            credit_entity: None,
            security_spread: None,
            needs_market_recovery: false,
            needs_base_correlation: false,
            hull_white: None,
            credit_dynamics: CreditDynamics::None,
            cross_currency: None,
            foreign_discount: None,
            foreign_discount_basket: None,
            fx_vol: None,
            swaption_vol: None,
            bond_yield_vol: None,
            cap_vol: None,
            credit_vol: None,
            yoy_vol: None,
            cpi_vol: None,
            repo: None,
            second_projection: None,
            inflation: None,
            credit_basket: None,
            repo_basket: None,
            basket_correlation: None,
            cms_spread_correlation: None,
            recovery_floor: None,
            copula_dof: None,
            future_price: None,
            equity_spots: None,
            future_option_vol: None,
            equity_vol: None,
            projection_basket: None,
        }
    }

    /// This shape with projection indices beyond the first two.
    #[must_use]
    pub fn projecting_basket(mut self, indices: &'a [String]) -> Self {
        self.projection_basket = Some(indices);
        self
    }

    /// This shape with a basket of credit entities.
    #[must_use]
    pub fn in_basket(mut self, credits: &'a [CreditCurveId]) -> Self {
        self.credit_basket = Some(credits);
        self
    }

    /// This shape with a basket of repo keys, one per bond the product carries.
    #[must_use]
    pub fn financed_on_basket(mut self, keys: &'a [String]) -> Self {
        self.repo_basket = Some(keys);
        self
    }

    /// This shape requiring the entity's base-correlation curve.
    #[must_use]
    pub fn under_base_correlation(mut self) -> Self {
        self.needs_base_correlation = true;
        self
    }

    /// This shape with an inflation curve, by index name.
    #[must_use]
    pub fn indexed_on(mut self, index: &'a str) -> Self {
        self.inflation = Some(index);
        self
    }

    /// This shape with a second projection index.
    #[must_use]
    pub fn also_projecting(mut self, index: &'a str) -> Self {
        self.second_projection = Some(index);
        self
    }

    /// This shape with a repo curve to carry a reference bond on.
    #[must_use]
    pub fn financed_on(mut self, repo: &'a str) -> Self {
        self.repo = Some(repo);
        self
    }

    /// This shape with a pair's vol surface.
    #[must_use]
    pub fn with_vol_surface(mut self, pair: CurrencyPair) -> Self {
        self.fx_vol = Some(pair);
        self
    }

    /// This shape with a currency's swaption vol surface.
    #[must_use]
    pub fn with_swaption_vols(mut self, currency: Currency) -> Self {
        self.swaption_vol = Some(currency);
        self
    }

    /// This shape reading the market's CMS spread correlation for the pair
    /// of swap-index codes `first` and `second`, in either order.
    #[must_use]
    pub fn with_cms_spread_correlation(mut self, first: &'a str, second: &'a str) -> Self {
        self.cms_spread_correlation = Some(crate::market::cms::correlation_pair(first, second));
        self
    }

    /// This shape with the bond yield vol surface under `key`.
    #[must_use]
    pub fn with_bond_yield_vols(mut self, key: &'a str) -> Self {
        self.bond_yield_vol = Some(key);
        self
    }

    /// This shape with a currency's cap vol surface.
    #[must_use]
    pub fn with_cap_vols(mut self, currency: Currency) -> Self {
        self.cap_vol = Some(currency);
        self
    }

    /// This shape with a price index's year-on-year optionlet vol surface.
    #[must_use]
    pub fn with_yoy_vols(mut self, index: &'a str) -> Self {
        self.yoy_vol = Some(index);
        self
    }

    /// This shape with a price index's zero-coupon CPI option vol surface.
    #[must_use]
    pub fn with_cpi_vols(mut self, index: &'a str) -> Self {
        self.cpi_vol = Some(index);
        self
    }

    /// This shape reading the quoted spots of the equities `names`.
    #[must_use]
    pub fn on_equities(mut self, names: &'a [String]) -> Self {
        self.equity_spots = Some(names);
        self
    }

    /// This shape reading the equity `name`'s option vol surface.
    #[must_use]
    pub fn with_equity_vols(mut self, name: &'a str) -> Self {
        self.equity_vol = Some(name);
        self
    }

    /// This shape reading a listed future's quoted price and its option vol
    /// surface — an option on the future.
    #[must_use]
    pub fn on_listed_future(mut self, contract: &'a ListedFutureId) -> Self {
        self.future_price = Some(contract);
        self.future_option_vol = Some(contract);
        self
    }

    /// This shape with a credit name's vol surface.
    #[must_use]
    pub fn with_credit_vols(mut self, credit: &'a CreditCurveId) -> Self {
        self.credit_vol = Some(credit);
        self
    }

    /// This shape with a second discount curve, for the other currency of an
    /// FX pair.
    #[must_use]
    pub fn also_discounted_by(mut self, foreign: &'a CollateralSpec) -> Self {
        self.foreign_discount = Some(foreign);
        self
    }

    /// This shape with further discount curves, one per key, for a product
    /// whose legs discount on several collateral keys beyond
    /// [`discount`](Self::discount).
    #[must_use]
    pub fn also_discounted_by_each(mut self, foreign: &'a [CollateralSpec]) -> Self {
        self.foreign_discount_basket = Some(foreign);
        self
    }

    /// Every discount key beyond [`discount`](Self::discount), in declaration
    /// order: the single foreign key where one is declared, then the basket.
    /// The pair of fields read as one list.
    pub fn foreign_discounts(&self) -> impl Iterator<Item = &'a CollateralSpec> {
        self.foreign_discount
            .into_iter()
            .chain(self.foreign_discount_basket.into_iter().flatten())
    }

    /// This shape with per-currency Hull-White model parameters.
    #[must_use]
    pub fn under_hull_white(mut self, currency: crate::statics::money::Currency) -> Self {
        self.hull_white = Some(currency);
        self
    }

    /// This shape with a cross-currency simulation's dynamics: the bond
    /// currency `foreign`'s Hull-White factor, the correlations of the pair
    /// `pair` with both rates and the credit, of the two rates, and of the
    /// foreign rate with the credit, and the pair's vol surface.
    #[must_use]
    pub fn under_cross_currency(
        mut self,
        pair: crate::marketdata::fx::CurrencyPair,
        foreign: crate::statics::money::Currency,
    ) -> Self {
        self.cross_currency = Some((pair, foreign));
        self.fx_vol = Some(pair);
        self
    }

    /// This shape with the credit entity's crisis parameters.
    #[must_use]
    pub fn under_credit_crisis(mut self) -> Self {
        self.credit_dynamics = CreditDynamics::IntensityWithCrises;
        self
    }

    /// This shape with the credit entity's Gaussian intensity, correlated
    /// with the Hull-White factor of `currency` — which it also declares.
    #[must_use]
    pub fn under_credit_intensity(mut self, currency: crate::statics::money::Currency) -> Self {
        self.hull_white = Some(currency);
        if self.credit_dynamics == CreditDynamics::None {
            self.credit_dynamics = CreditDynamics::Intensity;
        }
        self
    }

    /// This shape with a projection index.
    #[must_use]
    pub fn projecting(mut self, index: &'a str) -> Self {
        self.projection = Some(index);
        self
    }

    /// This shape referencing a credit curve — a reference entity in a
    /// currency, or an index.
    #[must_use]
    pub fn referencing(mut self, credit: &'a CreditCurveId) -> Self {
        self.credit_entity = Some(credit);
        self
    }

    /// This shape with a security spread over the discount curve.
    #[must_use]
    pub fn spread_by(mut self, key: &'a str) -> Self {
        self.security_spread = Some(key);
        self
    }
}

/// What a product declares. Not parameterized by the mode, and never will be —
/// a declaration that changed with the pricing mode would not be a declaration.
pub trait PricingRiskFactors {
    /// The market data this product is priced against.
    ///
    /// # Errors
    /// [`PricingError::UnsupportedForProduct`] where the product's market data
    /// exceeds the single-curve shape [`RiskFactors`] can express.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError>;
}

// Construct both fixed-width keys on the stack for borrowed market lookups.
pub(crate) struct HullWhiteLabels {
    mean: [u8; 21],
    sigma: [u8; 12],
}

impl HullWhiteLabels {
    pub(crate) fn new(currency: Currency) -> Self {
        let mut mean = *b"HW-XXX-MEAN-REVERSION";
        let mut sigma = *b"HW-XXX-SIGMA";
        mean[3..6].copy_from_slice(currency.code_bytes());
        sigma[3..6].copy_from_slice(currency.code_bytes());
        Self { mean, sigma }
    }

    pub(crate) fn mean_reversion(&self) -> &str {
        std::str::from_utf8(&self.mean).expect("ASCII currency code")
    }

    pub(crate) fn sigma(&self) -> &str {
        std::str::from_utf8(&self.sigma).expect("ASCII currency code")
    }
}

/// The canonical exogenous label carrying a currency's Hull-White mean
/// reversion: `HW-{CCY}-MEAN-REVERSION`.
#[must_use]
pub fn hull_white_mean_reversion_label(currency: crate::statics::money::Currency) -> String {
    HullWhiteLabels::new(currency).mean_reversion().to_owned()
}

/// The canonical exogenous label carrying a currency's Hull-White volatility:
/// `HW-{CCY}-SIGMA`.
#[must_use]
pub fn hull_white_sigma_label(currency: crate::statics::money::Currency) -> String {
    HullWhiteLabels::new(currency).sigma().to_owned()
}

/// The canonical exogenous label carrying an ATM swaption's normal volatility:
/// `SWAPTION-NVOL-{CCY}-{expiry}x{end}`, both ISO dates — the expiry of the
/// option and the end of the underlying swap. Dates rather than year counts
/// because a strip implied by a call schedule lands on arbitrary dates, and a
/// rounded year count would need a rule and could collide.
#[must_use]
pub fn swaption_normal_vol_label(
    currency: crate::statics::money::Currency,
    expiry: Date,
    end: Date,
) -> String {
    format!("SWAPTION-NVOL-{}-{expiry}x{end}", currency.code())
}

/// The canonical exogenous label carrying one piece of a currency's Hull-White
/// volatility term: `HW-{CCY}-SIGMA-{YYYY-MM-DD}`, the date the piece's
/// interval **ends** on. The last piece extends flat beyond its date.
#[must_use]
pub fn hull_white_sigma_piece_label(currency: Currency, end: Date) -> String {
    format!("{}-{end}", hull_white_sigma_label(currency))
}

/// The end date a dated sigma label for `currency` names, or `None` when
/// `label` is not one — the flat label included.
#[must_use]
pub fn parse_hull_white_sigma_piece_label(currency: Currency, label: &str) -> Option<Date> {
    // Read piece by piece rather than against a formatted prefix: resolution
    // runs this over every watched label, and must allocate nothing doing so.
    label
        .strip_prefix("HW-")?
        .strip_prefix(currency.code())?
        .strip_prefix("-SIGMA-")
        .and_then(|date| Date::strptime("%Y-%m-%d", date).ok())
}

/// The canonical exogenous label carrying a credit entity's Gaussian intensity
/// mean reversion: `CR-{credit}-INTENSITY-MEAN-REVERSION`.
#[must_use]
pub fn credit_intensity_mean_reversion_label(credit: &CreditCurveId) -> String {
    format!("CR-{credit}-INTENSITY-MEAN-REVERSION")
}

/// The canonical exogenous label carrying a credit entity's Gaussian intensity
/// volatility: `CR-{credit}-INTENSITY-VOL`.
#[must_use]
pub fn credit_intensity_vol_label(credit: &CreditCurveId) -> String {
    format!("CR-{credit}-INTENSITY-VOL")
}

/// The canonical exogenous label carrying the correlation between a
/// currency's Hull-White factor and a credit entity's intensity:
/// `CORR-IR:{CCY}-CR:{credit}`.
#[must_use]
pub fn credit_rate_correlation_label(currency: Currency, credit: &CreditCurveId) -> String {
    format!("CORR-IR:{}-CR:{credit}", currency.code())
}

/// The canonical exogenous label carrying a credit entity's crisis rate:
/// `CR-{credit}-CRISIS-RATE`.
#[must_use]
pub fn credit_crisis_rate_label(credit: &CreditCurveId) -> String {
    format!("CR-{credit}-CRISIS-RATE")
}

/// The canonical exogenous label carrying a credit entity's mean crisis
/// spread jump: `CR-{credit}-CRISIS-JUMP-MEAN`.
#[must_use]
pub fn credit_crisis_jump_mean_label(credit: &CreditCurveId) -> String {
    format!("CR-{credit}-CRISIS-JUMP-MEAN")
}

/// The canonical exogenous label carrying the probability a credit entity's
/// crisis defaults at once: `CR-{credit}-CRISIS-DEFAULT`.
#[must_use]
pub fn credit_crisis_default_label(credit: &CreditCurveId) -> String {
    format!("CR-{credit}-CRISIS-DEFAULT")
}

/// A credit entity's crises: a Poisson rate `κ`, an exponential spread jump of
/// mean `m` added to the intensity at each, and the probability `p` that a
/// crisis defaults at once. Market inputs, each its own risk row.
#[derive(Clone, Copy, Debug)]
pub struct CrisisParameters<R: Scalar> {
    /// The crisis rate `κ`, non-negative.
    pub rate: R,
    /// The mean spread jump `m`, non-negative.
    pub jump_mean: R,
    /// The probability `p` a crisis defaults at once, in `[0, 1]`.
    pub default_probability: R,
}

impl<R: Scalar> CrisisParameters<R> {
    /// The derivative-free projection of the parameters.
    #[must_use]
    pub fn passive(&self) -> CrisisParameters<f64> {
        CrisisParameters {
            rate: self.rate.value(),
            jump_mean: self.jump_mean.value(),
            default_probability: self.default_probability.value(),
        }
    }
}

/// A credit entity's Gaussian intensity `λ = y + ψ(t)`, `dy = −b·y dt + η dW`,
/// correlated `ρ` with a currency's Hull-White factor, in the pricing mode.
/// `ψ` is never stated: it is implied by the entity's survival curve. Market
/// inputs, resolved from the canonical labels, each its own risk row.
#[derive(Clone, Copy, Debug)]
pub struct GaussianIntensity<R: Scalar> {
    /// The intensity's mean-reversion speed `b`, positive.
    pub mean_reversion: R,
    /// The intensity's volatility `η`, non-negative.
    pub vol: R,
    /// The correlation `ρ` with the Hull-White factor, in `[−1, 1]`.
    pub correlation: R,
}

impl<R: Scalar> GaussianIntensity<R> {
    /// The derivative-free projection of the parameters.
    #[must_use]
    pub fn passive(&self) -> GaussianIntensity<f64> {
        GaussianIntensity {
            mean_reversion: self.mean_reversion.value(),
            vol: self.vol.value(),
            correlation: self.correlation.value(),
        }
    }
}

/// The correlations a cross-currency simulation reads beyond the intensity's:
/// of the FX rate with the note currency's Hull-White factor, with the bond
/// currency's, and with the issuer's intensity; of the two Hull-White factors;
/// and of the bond currency's factor with the intensity. Market inputs from
/// the canonical labels, each its own risk row.
#[derive(Clone, Copy, Debug)]
pub struct CrossCurrencyDynamics<R: Scalar> {
    /// FX with the note currency's rate factor.
    pub fx_domestic_rate: R,
    /// FX with the bond currency's rate factor.
    pub fx_foreign_rate: R,
    /// FX with the issuer's intensity.
    pub fx_credit: R,
    /// The two rate factors.
    pub domestic_foreign_rate: R,
    /// The bond currency's rate factor with the issuer's intensity.
    pub foreign_rate_credit: R,
}

impl<R: Scalar> CrossCurrencyDynamics<R> {
    /// The derivative-free projection.
    #[must_use]
    pub fn passive(&self) -> CrossCurrencyDynamics<f64> {
        CrossCurrencyDynamics {
            fx_domestic_rate: self.fx_domestic_rate.value(),
            fx_foreign_rate: self.fx_foreign_rate.value(),
            fx_credit: self.fx_credit.value(),
            domestic_foreign_rate: self.domestic_foreign_rate.value(),
            foreign_rate_credit: self.foreign_rate_credit.value(),
        }
    }
}

/// The canonical exogenous label carrying the correlation between an FX
/// pair and a currency's Hull-White factor: `CORR-FX:{pair}-IR:{CCY}`.
#[must_use]
pub fn fx_rate_correlation_label(
    pair: crate::marketdata::fx::CurrencyPair,
    currency: Currency,
) -> String {
    format!("CORR-FX:{pair}-IR:{}", currency.code())
}

/// The canonical exogenous label carrying the correlation between an FX
/// pair and a credit entity's intensity: `CORR-FX:{pair}-CR:{credit}`.
#[must_use]
pub fn fx_credit_correlation_label(
    pair: crate::marketdata::fx::CurrencyPair,
    credit: &CreditCurveId,
) -> String {
    format!("CORR-FX:{pair}-CR:{credit}")
}

/// The canonical exogenous label carrying the correlation between two
/// currencies' Hull-White factors, in code order: `CORR-IR:{A}-IR:{B}`.
#[must_use]
pub fn rate_rate_correlation_label(first: Currency, second: Currency) -> String {
    let (a, b) = if first.code() <= second.code() {
        (first, second)
    } else {
        (second, first)
    };
    format!("CORR-IR:{}-IR:{}", a.code(), b.code())
}

/// A Hull-White volatility: one flat value, or a **piecewise-constant term**.
///
/// Piece `k` covers `(ends[k−1], ends[k]]` in years from the valuation date
/// (Act/365F, the metric the affine bond and the lattice share), with
/// `ends[−1] = 0`; the last value extends flat beyond the last end. A flat
/// volatility is kept as its own arm so the constant model's formulas run
/// unchanged — bit for bit — and resolving it allocates nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum SigmaTerm<R: Scalar> {
    /// One volatility for all time.
    Flat(R),
    /// Strictly increasing positive interval ends, one value per interval.
    Pieces {
        /// Interval ends in years, strictly increasing and positive.
        ends: Vec<f64>,
        /// The volatility on each interval, non-negative.
        values: Vec<R>,
    },
}

impl<R: Scalar> SigmaTerm<R> {
    /// A piecewise term over `ends` (years) with one value each.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for no pieces, mismatched lengths, ends that
    /// are not finite, positive and strictly increasing, or a value that is
    /// not finite and non-negative.
    pub fn pieces(ends: Vec<f64>, values: Vec<R>) -> Result<Self, CurveError> {
        if ends.is_empty() {
            return Err(CurveError::Malformed(
                "a Hull-White volatility term needs at least one piece",
            ));
        }
        if ends.len() != values.len() {
            return Err(CurveError::Malformed(
                "a Hull-White volatility term needs one value per interval end",
            ));
        }
        // Every end finite first: a NaN passes any ordering test.
        if ends.iter().any(|e| !e.is_finite())
            || ends[0] <= 0.0
            || ends.windows(2).any(|w| w[1] <= w[0])
        {
            return Err(CurveError::Malformed(
                "a Hull-White volatility term's interval ends must be positive and strictly increasing",
            ));
        }
        if values
            .iter()
            .any(|v| !v.value().is_finite() || v.value() < 0.0)
        {
            return Err(CurveError::Malformed(
                "Hull-White volatility must be finite and non-negative",
            ));
        }
        Ok(SigmaTerm::Pieces { ends, values })
    }

    /// The volatility in force at time `t` (years): the piece whose interval
    /// holds `t`, the last beyond the last end.
    #[must_use]
    pub fn value_at(&self, t: f64) -> R {
        match self {
            SigmaTerm::Flat(sigma) => *sigma,
            SigmaTerm::Pieces { ends, values } => {
                let k = ends.partition_point(|e| *e < t).min(values.len() - 1);
                values[k]
            }
        }
    }

    /// The pieces overlapping `[s, t]`, as `(from, to, σ)` with
    /// `s ≤ from < to ≤ t` — a flat term one piece spanning it all. Walked
    /// in place: the simulation asks this per step and per path, and a list
    /// per question was most of what it allocated.
    pub(crate) fn overlapping(&self, s: f64, t: f64) -> Overlapping<'_, R> {
        match self {
            SigmaTerm::Flat(sigma) => Overlapping::Flat((t > s).then_some((s, t, *sigma))),
            SigmaTerm::Pieces { ends, values } => Overlapping::Pieces {
                ends,
                values,
                k: 0,
                start: 0.0,
                s,
                t,
            },
        }
    }

    /// The derivative-free projection of the term.
    #[must_use]
    pub fn passive(&self) -> SigmaTerm<f64> {
        match self {
            SigmaTerm::Flat(sigma) => SigmaTerm::Flat(sigma.value()),
            SigmaTerm::Pieces { ends, values } => SigmaTerm::Pieces {
                ends: ends.clone(),
                values: values.iter().map(crate::qad::Real::value).collect(),
            },
        }
    }
}

impl SigmaTerm<f64> {
    /// The term in mode `R` — a passive lift, carrying no derivatives.
    #[must_use]
    pub fn lift<R: Scalar>(&self) -> SigmaTerm<R> {
        match self {
            SigmaTerm::Flat(sigma) => SigmaTerm::Flat(R::from(*sigma)),
            SigmaTerm::Pieces { ends, values } => SigmaTerm::Pieces {
                ends: ends.clone(),
                values: values.iter().map(|v| R::from(*v)).collect(),
            },
        }
    }
}

/// Hull-White model parameters resolved from the market, in the pricing mode.
///
/// These are **market inputs**, not contract terms: they arrive through the
/// exogenous-scalar seam under the canonical labels, are lifted with everything
/// else, and their sensitivities — lattice vega, mean-reversion risk, vega per
/// volatility piece — appear on the ordinary exogenous risk axes.
#[derive(Clone, Debug)]
pub struct HullWhiteParameters<R: Scalar> {
    /// The mean-reversion speed `a`.
    pub mean_reversion: R,
    /// The short-rate volatility: flat, or a piecewise-constant term.
    pub sigma: SigmaTerm<R>,
}

impl<R: Scalar> HullWhiteParameters<R> {
    /// Parameters with a flat volatility.
    #[must_use]
    pub fn flat(mean_reversion: R, sigma: R) -> Self {
        HullWhiteParameters {
            mean_reversion,
            sigma: SigmaTerm::Flat(sigma),
        }
    }

    /// The derivative-free projection of the parameters.
    #[must_use]
    pub fn passive(&self) -> HullWhiteParameters<f64> {
        HullWhiteParameters {
            mean_reversion: self.mean_reversion.value(),
            sigma: self.sigma.passive(),
        }
    }
}

/// A stored family lifted into mode `R` for one pricing call — the core the
/// three resolved types share.
///
/// Carries the **storage** alongside the lifted view, which is what makes
/// [`passive`](Self::passive) possible: projecting re-lifts the same borrowed
/// storage rather than going back to the market to resolve a key again, and
/// the passive lift borrows its parameters, so the projection allocates
/// nothing for them. Lifting, substituting and projecting are written here
/// once; what a family adds beyond its curve — a composed spread, a market
/// recovery — lives on the resolved type that adds it.
///
/// Generic over the *view type* rather than written as `F::View<'a, R>`: a
/// projection through an associated type is invariant in its lifetime, and
/// the risk passes rely on a resolved curve shrinking to the lifetime of a
/// closure-local parameter slice, which the concrete views allow.
#[derive(Clone, Debug)]
struct Lifted<'a, F, V> {
    storage: &'a F,
    view: V,
}

impl<'a, F: Family, V> Lifted<'a, F, V> {
    /// The same storage, carrying no derivatives.
    fn passive(&self) -> Lifted<'a, F, F::View<'a, f64>> {
        lift_storage(self.storage)
    }
}

/// `storage` lifted into mode `R`.
fn lift_storage<F: Family, R: Scalar>(storage: &F) -> Lifted<'_, F, F::View<'_, R>> {
    Lifted {
        storage,
        view: storage.view::<R>(),
    }
}

/// `storage` lifted over `params` in place of its stored ones — how a risk
/// pass installs registered handles.
fn substitute_storage<'a, F: Family, R: Scalar>(
    storage: &'a F,
    params: &'a [R],
) -> Result<Lifted<'a, F, F::View<'a, R>>, PricingError> {
    Ok(Lifted {
        storage,
        view: storage.view_with(params)?,
    })
}

/// A curve resolved for one pricing call, lifted into mode `R`.
///
/// Carries the **storage** alongside the lifted view, which is what makes
/// [`passive`](Self::passive) possible: projecting re-lifts the same borrowed
/// storage rather than going back to the market to resolve a key again, and the
/// passive lift borrows its parameters, so the projection allocates nothing for
/// them.
#[derive(Clone, Debug)]
pub struct ResolvedCurve<'a, R: Scalar> {
    inner: Lifted<'a, Curve, CurveView<'a, R>>,
    /// What was composed onto this curve at resolution, if anything.
    overlay: Option<Box<Overlay<'a, R>>>,
    /// The numerator and denominator of a discount ratio this curve is the
    /// base of, `D = D_self · D_num / D_den`, each resolved on its own key.
    /// Beneath any overlay: a security spread composes onto the ratio.
    ratio: Option<Box<[ResolvedCurve<'a, R>; 2]>>,
}

/// What resolution composes onto a curve.
///
/// **Two rules, on purpose.** A security spread multiplies discount factors,
/// so logs add. A repo
/// spread is a desk's simple spread and *adds in simple-rate space*:
/// `1/P = 1/P_base + Σ s_k·τ_k`. Under the product rule a base move with the
/// spread held would drift the spread the desk marked; under this one it holds
/// exactly, and the spreads of a special-over-GC chain simply add. Neither rule
/// is stored: both exist only here, at resolution.
#[derive(Clone, Debug)]
enum Overlay<'a, R: Scalar> {
    /// A security spread: the discount factor is the product of the two.
    Product(ResolvedCurve<'a, R>),
    /// A repo spread chain, each a [`RepoSpread`](crate::curves::spread::RepoSpread)
    /// resolved on its own key, so its parameters keep their own risk rows.
    Simple(Vec<ResolvedCurve<'a, R>>),
}

impl<'a, R: Scalar> Overlay<'a, R> {
    fn passive(&self) -> Overlay<'a, f64> {
        match self {
            Overlay::Product(s) => Overlay::Product(s.passive()),
            Overlay::Simple(spreads) => {
                Overlay::Simple(spreads.iter().map(ResolvedCurve::passive).collect())
            }
        }
    }
}

impl<'a, R: Scalar> ResolvedCurve<'a, R> {
    /// `storage` lifted into mode `R`.
    #[must_use]
    pub fn lift(storage: &'a Curve) -> Self {
        Self {
            inner: lift_storage(storage),
            overlay: None,
            ratio: None,
        }
    }

    /// `storage` lifted over `params` in place of its stored ones — how a risk
    /// pass installs registered handles.
    ///
    /// # Errors
    /// [`PricingError::Curve`] if `params` is the wrong length for `storage`.
    pub fn substituted(storage: &'a Curve, params: &'a [R]) -> Result<Self, PricingError> {
        Ok(Self {
            inner: substitute_storage(storage, params)?,
            overlay: None,
            ratio: None,
        })
    }

    /// This curve as the base of a discount ratio, `D = D_self · D_numerator /
    /// D_denominator` — how resolution composes a triangulated discount key.
    /// Each piece stays its own resolved curve, so its parameters keep their
    /// own risk axis.
    #[must_use]
    pub(crate) fn with_ratio(mut self, numerator: Self, denominator: Self) -> Self {
        self.ratio = Some(Box::new([numerator, denominator]));
        self
    }

    /// The log discount factor beneath any overlay: the curve's own, plus a
    /// ratio's numerator less its denominator.
    fn core_log_discount(&self, date: Date) -> Result<R, CurveError> {
        let own = self.inner.view.log_discount(date)?;
        match self.ratio.as_deref() {
            Some([num, den]) => Ok(own + num.log_discount(date)? - den.log_discount(date)?),
            None => Ok(own),
        }
    }

    fn core_log_discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        let own = self.inner.view.log_discount_at_ordinal(ordinal)?;
        match self.ratio.as_deref() {
            Some([num, den]) => Ok(own + num.log_discount_at_ordinal(ordinal)?
                - den.log_discount_at_ordinal(ordinal)?),
            None => Ok(own),
        }
    }

    /// The discount factor beneath any overlay.
    fn core_discount(&self, date: Date) -> Result<R, CurveError> {
        match self.ratio {
            Some(_) => Ok(self.core_log_discount(date)?.exponential()),
            None => self.inner.view.discount(date),
        }
    }

    /// This curve with `spread` composed onto it — how [`resolve`] honours a
    /// declared security spread. The spread stays its own resolved curve, so
    /// its parameters keep their own risk axis.
    ///
    /// [`resolve`]: crate::market::store::MarketView::resolve
    #[must_use]
    pub fn with_spread(mut self, spread: ResolvedCurve<'a, R>) -> Self {
        self.overlay = Some(Box::new(Overlay::Product(spread)));
        self
    }

    /// This curve as the base of a repo spread chain: `1/P = 1/P_self +
    /// Σ s_k(t)·τ_k(t)`, each spread resolved on its own repo key — how
    /// resolution composes a repo key declared over a base. Each spread must
    /// be a [`RepoSpread`](crate::curves::spread::RepoSpread); resolution
    /// checks that, and that they share one basis.
    #[must_use]
    pub(crate) fn with_repo_spreads(mut self, spreads: Vec<ResolvedCurve<'a, R>>) -> Self {
        self.overlay = Some(Box::new(Overlay::Simple(spreads)));
        self
    }

    /// The spread and its accrual at `date`, for a curve resolved over a
    /// [`RepoSpread`](crate::curves::spread::RepoSpread) leaf.
    fn repo_spread_term(&self, date: Date) -> Result<R, CurveError> {
        match &self.inner.view {
            CurveView::RepoSpread(v) => Ok(v.spread_at(date)? * v.accrual(date)?),
            _ => Err(CurveError::Malformed(
                "a repo spread chain holds a curve that is not a repo spread",
            )),
        }
    }

    /// `1/P(date)` under the simple overlay: the base's inverse discount factor
    /// plus every spread's accrued spread, refused where it is not positive.
    fn simple_inverse(
        &self,
        spreads: &[ResolvedCurve<'a, R>],
        date: Date,
    ) -> Result<R, CurveError> {
        let mut inverse = R::multiplicative_identity() / self.core_discount(date)?;
        for spread in spreads {
            inverse = inverse + spread.repo_spread_term(date)?;
        }
        if inverse.value() <= 0.0 {
            return Err(CurveError::NonPositiveRepoFactor { at: date });
        }
        Ok(inverse)
    }

    /// The stored curve this resolved against.
    #[must_use]
    pub fn storage(&self) -> &'a Curve {
        self.inner.storage
    }

    /// The lifted view, for a caller that wants the curve itself.
    #[must_use]
    pub fn view(&self) -> &CurveView<'a, R> {
        &self.inner.view
    }

    /// This curve without the security spread composed at resolution — the
    /// risk-free curve a spread-marked product's coupons still project off.
    #[must_use]
    pub fn without_spread(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            overlay: None,
            ratio: self.ratio.clone(),
        }
    }

    /// Whether a security spread or a repo spread chain was composed onto
    /// this curve.
    #[must_use]
    pub fn has_spread(&self) -> bool {
        self.overlay.is_some()
    }

    /// The same curve, carrying no derivatives — spread included, so a
    /// passive kernel over a spread-composed curve prices what the active
    /// valuation prices.
    #[must_use]
    pub fn passive(&self) -> ResolvedCurve<'a, f64> {
        ResolvedCurve {
            inner: self.inner.passive(),
            overlay: self.overlay.as_ref().map(|o| Box::new(o.passive())),
            ratio: self
                .ratio
                .as_ref()
                .map(|r| Box::new([r[0].passive(), r[1].passive()])),
        }
    }
}

impl<R: Scalar> YieldCurve<R> for ResolvedCurve<'_, R> {
    fn reference_date(&self) -> Date {
        self.inner.view.reference_date()
    }
    fn discount(&self, date: Date) -> Result<R, CurveError> {
        match self.overlay.as_deref() {
            // Logs add, one exponentiation for the composed factor.
            Some(Overlay::Product(s)) => {
                Ok((self.core_log_discount(date)? + s.log_discount(date)?).exponential())
            }
            Some(Overlay::Simple(spreads)) => {
                Ok(R::multiplicative_identity() / self.simple_inverse(spreads, date)?)
            }
            None => self.core_discount(date),
        }
    }
    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        match self.overlay.as_deref() {
            Some(Overlay::Product(s)) => Ok(self.core_log_discount(date)? + s.log_discount(date)?),
            Some(Overlay::Simple(spreads)) => Ok(-self.simple_inverse(spreads, date)?.ln()),
            None => self.core_log_discount(date),
        }
    }
    fn discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        match self.overlay.as_deref() {
            Some(Overlay::Product(s)) => Ok((self.core_log_discount_at_ordinal(ordinal)?
                + s.log_discount_at_ordinal(ordinal)?)
            .exponential()),
            // The simple overlay reads spreads by date; the ordinal is the
            // same day, so both paths answer identically.
            Some(Overlay::Simple(_)) => self.discount(date_of_ordinal(ordinal)),
            None if self.ratio.is_some() => {
                Ok(self.core_log_discount_at_ordinal(ordinal)?.exponential())
            }
            None => self.inner.view.discount_at_ordinal(ordinal),
        }
    }
    fn log_discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        match self.overlay.as_deref() {
            Some(Overlay::Product(s)) => {
                Ok(self.core_log_discount_at_ordinal(ordinal)?
                    + s.log_discount_at_ordinal(ordinal)?)
            }
            Some(Overlay::Simple(_)) => self.log_discount(date_of_ordinal(ordinal)),
            None => self.core_log_discount_at_ordinal(ordinal),
        }
    }
    fn zero_rate(&self, date: Date) -> Result<R, CurveError> {
        match self.overlay.as_deref() {
            // Discount factors multiply, so continuously-compounded zeros add.
            Some(Overlay::Product(s)) if self.ratio.is_none() => {
                Ok(self.inner.view.zero_rate(date)? + s.zero_rate(date)?)
            }
            None if self.ratio.is_none() => self.inner.view.zero_rate(date),
            // Simple spreads, and a ratio's pieces on their own day counts,
            // do not add in zero rates: read it off the log.
            _ => {
                let tau = year_fraction_under(self.rate_day_count(), self.reference_date(), date)?;
                if tau <= 0.0 {
                    return Ok(R::additive_identity());
                }
                Ok(-self.log_discount(date)? / tau)
            }
        }
    }
    fn forward_rate(&self, start: Date, end: Date) -> Result<R, CurveError> {
        match self.overlay.as_deref() {
            Some(Overlay::Product(s)) if self.ratio.is_none() => {
                Ok(self.inner.view.forward_rate(start, end)? + s.forward_rate(start, end)?)
            }
            None if self.ratio.is_none() => self.inner.view.forward_rate(start, end),
            _ => {
                let day_count = self.rate_day_count();
                let t0 = year_fraction_under(day_count, self.reference_date(), start)?;
                let t1 = year_fraction_under(day_count, self.reference_date(), end)?;
                if (t1 - t0).abs() < f64::EPSILON {
                    return Ok(R::additive_identity());
                }
                Ok((self.log_discount(start)? - self.log_discount(end)?) / (t1 - t0))
            }
        }
    }
}

/// The inflation curve resolved for one pricing call.
#[derive(Clone, Debug)]
pub struct ResolvedInflation<'a, R: Scalar> {
    inner: Lifted<'a, Inflation, InflationView<'a, R>>,
}

impl<'a, R: Scalar> ResolvedInflation<'a, R> {
    /// `storage` lifted into mode `R`.
    #[must_use]
    pub fn lift(storage: &'a Inflation) -> Self {
        Self {
            inner: lift_storage(storage),
        }
    }

    /// `storage` lifted over `params` in place of its stored ones — how a risk
    /// pass installs registered handles on the inflation side.
    ///
    /// # Errors
    /// [`PricingError::Curve`] if `params` is the wrong length for `storage`.
    pub fn substituted(storage: &'a Inflation, params: &'a [R]) -> Result<Self, PricingError> {
        Ok(Self {
            inner: substitute_storage(storage, params)?,
        })
    }

    /// The stored curve this resolved against.
    #[must_use]
    pub fn storage(&self) -> &'a Inflation {
        self.inner.storage
    }

    /// The same curve, carrying no derivatives.
    #[must_use]
    pub fn passive(&self) -> ResolvedInflation<'a, f64> {
        ResolvedInflation {
            inner: self.inner.passive(),
        }
    }
}

impl<R: Scalar> InflationCurve<R> for ResolvedInflation<'_, R> {
    fn reference_date(&self) -> Date {
        self.inner.view.reference_date()
    }
    fn index_level(&self, date: Date) -> Result<R, CurveError> {
        self.inner.view.index_level(date)
    }
    fn base_date(&self) -> Date {
        self.inner.view.base_date()
    }
}

/// The credit data resolved for one pricing call.
#[derive(Clone, Debug)]
pub struct ResolvedCredit<'a, R: Scalar> {
    inner: Lifted<'a, Survival, SurvivalView<'a, R>>,
    recovery: Option<R>,
    /// The identity it was resolved under; `None` on a view built by hand.
    id: Option<&'a CreditCurveId>,
}

impl<'a, R: Scalar> ResolvedCredit<'a, R> {
    /// `storage` lifted into mode `R`, with an optional market recovery
    /// lifted as a constant.
    #[must_use]
    pub fn lift(storage: &'a Survival, recovery: Option<f64>) -> Self {
        Self {
            inner: lift_storage(storage),
            recovery: recovery.map(R::from),
            id: None,
        }
    }

    /// `storage` lifted over `params` in place of its stored ones — how a risk
    /// pass installs registered handles on the credit side — with the market
    /// recovery in the mode, so a sensitivity can be taken to it.
    ///
    /// # Errors
    /// [`PricingError::Curve`] if `params` is the wrong length for `storage`.
    pub fn substituted(
        storage: &'a Survival,
        params: &'a [R],
        recovery: Option<R>,
    ) -> Result<Self, PricingError> {
        Ok(Self {
            inner: substitute_storage(storage, params)?,
            recovery,
            id: None,
        })
    }

    /// These data as resolved under `id`, so a refusal can name it.
    #[must_use]
    pub(crate) fn under(mut self, id: &'a CreditCurveId) -> Self {
        self.id = Some(id);
        self
    }

    /// Rebuild completed hazard integrals for this trial's substituted parameters.
    pub(crate) fn prepare_hazard_prefix(&mut self, scratch: &'a mut [R]) {
        if let SurvivalView::Isda(view) = &mut self.inner.view {
            view.prepare_prefix(scratch);
        }
    }

    /// The stored curve this resolved against.
    #[must_use]
    pub fn storage(&self) -> &'a Survival {
        self.inner.storage
    }

    /// The entity's survival curve in this mode.
    #[must_use]
    pub fn curve(&self) -> &SurvivalView<'a, R> {
        &self.inner.view
    }

    /// The entity's market recovery in the mode, when one was resolved.
    #[must_use]
    pub fn recovery(&self) -> Option<R> {
        self.recovery
    }

    /// The market recovery `product` settles a default at.
    ///
    /// # Errors
    /// [`PricingError::MissingRecovery`] naming the curve pinned without one;
    /// on a view built by hand, which knows no identity,
    /// [`PricingError::UnsupportedForProduct`] naming `product`.
    pub(crate) fn stated_recovery(&self, product: &'static str) -> Result<R, PricingError> {
        self.recovery.ok_or_else(|| match self.id {
            Some(credit) => PricingError::MissingRecovery {
                credit: credit.clone(),
            },
            None => PricingError::UnsupportedForProduct {
                entry_point: "npv without a market recovery",
                product,
            },
        })
    }

    /// The same credit data, carrying no derivatives.
    #[must_use]
    pub fn passive(&self) -> ResolvedCredit<'a, f64> {
        ResolvedCredit {
            inner: self.inner.passive(),
            recovery: self.recovery.map(|r| r.value()),
            id: self.id,
        }
    }
}

impl<R: Scalar> SurvivalProbability<R> for ResolvedCredit<'_, R> {
    fn reference_date(&self) -> Date {
        self.inner.view.reference_date()
    }
    fn survival_probability(&self, date: Date) -> Result<R, CurveError> {
        self.inner.view.survival_probability(date)
    }
    fn log_survival(&self, date: Date) -> Result<R, CurveError> {
        self.inner.view.log_survival(date)
    }
    fn survival_probability_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        self.inner.view.survival_probability_at_ordinal(ordinal)
    }
    fn log_survival_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        self.inner.view.log_survival_at_ordinal(ordinal)
    }
    fn hazard_rate(&self, date: Date) -> Result<R, CurveError> {
        self.inner.view.hazard_rate(date)
    }
}

/// The collateral key a view that resolved nothing declares.
///
/// A calibration ladder holds the curves it prices against directly — the curve
/// under solve, and a fixed discount where the form has one — so there is no key
/// it looked anything up by. Rather than make the declaration optional (an
/// optional declaration is not a declaration, and every pricer would have to
/// handle a view that cannot say what it is), such a view names this: a spelling
/// no market pins, so a view built over it cannot be mistaken for one that
/// resolved a real curve.
pub(crate) fn unresolved_collateral() -> &'static CollateralSpec {
    static KEY: std::sync::OnceLock<CollateralSpec> = std::sync::OnceLock::new();
    KEY.get_or_init(|| CollateralSpec::Named("<held directly>".to_owned()))
}

/// The market data one valuation is priced against, resolved once and passed
/// whole across the [`Priceable`] seam.
///
/// A later input is a **new field**, not a wider signature.
#[derive(Clone, Debug)]
pub struct PricingView<'a, R: Scalar> {
    /// The declaration this view was resolved for.
    ///
    /// The view carries its own key. A book's table of resolved views is keyed
    /// by exactly this, and holding it beside the view rather than inside it
    /// would make two things that must agree into two kept in step by hand.
    ///
    /// Borrowed on the same terms as the keys within it, and **cloned** rather
    /// than referenced: every field is a borrow or a `Copy` scalar, so a clone
    /// is a memcpy and resolution still allocates nothing. Carrying it does not
    /// make the declaration mode-parameterized — the type has no `R`, and one
    /// trade resolved at two modes yields two views carrying equal declarations.
    pub factors: RiskFactors<'a>,
    /// The date this valuation prices as of — the market's, not a property of
    /// whichever curve happened to be resolved for discounting.
    pub as_of: Date,
    /// The discount curve resolved for the product's collateral.
    pub disc: ResolvedCurve<'a, R>,
    /// The projection curve for the product's floating index, when it has one.
    pub fwd: Option<ResolvedCurve<'a, R>>,
    /// The credit data, resolved only when the product reported an entity.
    pub credit: Option<ResolvedCredit<'a, R>>,
    /// The observed fixings this valuation may read.
    ///
    /// Always present. An **empty** store and **no** store are different things:
    /// a coupon consults it only for a reset already past, so an empty store
    /// leaves every projected reset untouched while making a missing historical
    /// one observable instead of invisible.
    pub fixings: FixingsView<'a, R>,
    /// The FX spot rates this valuation may read.
    pub fx: FxView<'a, R>,
    /// The Hull-White parameters, resolved only when the product declared a
    /// lattice currency.
    pub hull_white: Option<HullWhiteParameters<R>>,
    /// The credit entity's Gaussian intensity, resolved only when the product
    /// declared it.
    pub credit_intensity: Option<GaussianIntensity<R>>,
    /// The credit entity's crisis parameters, resolved only when the product
    /// declared them.
    pub credit_crisis: Option<CrisisParameters<R>>,
    /// The bond currency's Hull-White parameters, resolved only when the
    /// product declared a cross-currency simulation.
    pub hull_white_foreign: Option<HullWhiteParameters<R>>,
    /// The cross-currency correlations, resolved with them.
    pub cross_currency: Option<CrossCurrencyDynamics<R>>,
    /// The other currency's discount curve, resolved only when the product
    /// declared a foreign discount key — an FX product's base-currency leg.
    pub foreign: Option<ResolvedCurve<'a, R>>,
    /// The further discount curves, one per declared foreign discount key in
    /// the basket's order; empty when none was declared.
    pub foreign_basket: Vec<ResolvedCurve<'a, R>>,
    /// The pair's vol surface, resolved only when the product declared one.
    pub fx_vol: Option<FxVolView<'a, R>>,
    /// The currency's swaption vol surface, resolved only when the product
    /// declared one.
    pub swaption_vol: Option<crate::marketdata::rate_vol::RateSmileView<'a, R>>,
    /// The currency's bond yield vol surface, resolved only when the product
    /// declared one.
    pub bond_yield_vol: Option<RateVolView<'a, R>>,
    /// The currency's cap vol surface, resolved only when the product
    /// declared one.
    pub cap_vol: Option<crate::marketdata::rate_vol::RateSmileView<'a, R>>,
    /// The credit name's vol surface, resolved only when the product
    /// declared one.
    pub credit_vol: Option<crate::marketdata::credit_vol::CreditVolView<'a, R>>,
    /// The price index's year-on-year optionlet vol surface, resolved only
    /// when the product declared one.
    pub yoy_vol: Option<crate::marketdata::inflation_vol::InflationVolView<'a, R>>,
    /// The price index's zero-coupon CPI option vol surface, resolved only
    /// when the product declared one.
    pub cpi_vol: Option<crate::marketdata::inflation_vol::InflationVolView<'a, R>>,
    /// The quoted price of the listed future an option reads, in the mode.
    pub future_price: Option<R>,
    /// The quoted spots of the equities a product reads, in declaration
    /// order, in the mode.
    pub equity_spots: Vec<R>,
    /// The listed future's option vol surface, if the product reads one.
    pub future_option_vol: Option<crate::marketdata::future_option_vol::FutureOptionVolView<'a, R>>,
    /// The equity's option vol surface, if the product reads one.
    pub equity_vol: Option<crate::marketdata::future_option_vol::FutureOptionVolView<'a, R>>,
    /// The repo curve, resolved only when the product declared one — the
    /// carry curve a financing trade forwards its reference bond on.
    pub repo: Option<ResolvedCurve<'a, R>>,
    /// The second projection curve, resolved only when the product declared
    /// a second index.
    pub second_fwd: Option<ResolvedCurve<'a, R>>,
    /// The inflation curve, resolved only when the product declared a price
    /// index.
    pub inflation: Option<ResolvedInflation<'a, R>>,
    /// The base-correlation curve of the declared entity, resolved only when
    /// the product requires one, its correlations lifted with the market.
    pub base_correlation: Option<BaseCorrelationView<'a, R>>,
    /// The basket's credit data, one per declared entity in the basket's
    /// order; empty when no basket was declared.
    pub basket: Vec<ResolvedCredit<'a, R>>,
    /// The basket's carry curves, one per declared repo key in the basket's
    /// order; empty when no repo basket was declared. An entry is `None` where
    /// the market holds no curve under that key, which the pricer reads as the
    /// fall back to the discount curve rather than as a missing input.
    pub repo_basket: Vec<Option<ResolvedCurve<'a, R>>>,
    /// The market basket correlation, lifted with the market, resolved only
    /// when the product declared a key.
    pub basket_correlation: Option<R>,
    /// The market CMS spread correlation for the declared pair — a flat mark
    /// or a term structure by expiry — lifted with the market, resolved only
    /// when the product declared one.
    pub cms_spread_correlation: Option<CmsSpreadCorrelationView<'a, R>>,
    /// The market recovery floor for the declared credit index, lifted with
    /// the market, resolved only when the product declared one.
    pub recovery_floor: Option<R>,
    /// The market double-t degrees of freedom `(factor, idiosyncratic)` for
    /// the declared credit index, lifted with the market, resolved only when
    /// the product declared them.
    pub copula_dof: Option<(R, R)>,
    /// The projection curves beyond the first two, one per declared basket
    /// index in its order; empty when none was declared.
    pub projection_basket: Vec<ResolvedCurve<'a, R>>,
}

impl<'a, R: Scalar> PricingView<'a, R> {
    /// The market's CMS spread correlation for the swap indices `first` and
    /// `second`, in either order, at an option expiry of `expiry` years — the
    /// mark this view resolved for its declared pair, read from its lifted
    /// parameters (linear between pillars, flat beyond them).
    ///
    /// # Errors
    /// [`PricingError::MissingCmsSpreadCorrelation`] naming the pair where
    /// the view was not resolved with it.
    pub fn cms_spread_correlation_for(
        &self,
        first: &str,
        second: &str,
        expiry: f64,
        strike: Option<f64>,
    ) -> Result<R, PricingError> {
        let wanted = crate::market::cms::correlation_pair(first, second);
        match (
            self.factors.cms_spread_correlation,
            self.cms_spread_correlation.as_ref(),
        ) {
            (Some(declared), Some(curve)) if declared == wanted => {
                // A surface reads at the option's strike, a flat mark or term
                // structure at no strike: the kind decides the read form.
                let strike = if curve.is_surface() { strike } else { None };
                curve
                    .correlation(expiry, strike)
                    .map_err(PricingError::from)
            }
            _ => Err(PricingError::missing_cms_spread_correlation(first, second)),
        }
    }

    /// A view over `disc`, with everything else absent or empty.
    #[must_use]
    pub fn discounted_by(
        collateral: &'a CollateralSpec,
        disc: &'a Curve,
        fixings: &'a FixingStore,
        fx: &'a FxRates,
    ) -> PricingView<'a, R> {
        let lifted = ResolvedCurve::lift(disc);
        PricingView {
            factors: RiskFactors::discounted_by(collateral),
            as_of: lifted.reference_date(),
            disc: lifted,
            fwd: None,
            credit: None,
            fixings: fixings.view::<R>(),
            fx: fx.view::<R>(),
            hull_white: None,
            credit_intensity: None,
            credit_crisis: None,
            hull_white_foreign: None,
            cross_currency: None,
            foreign: None,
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
            second_fwd: None,
            inflation: None,
            base_correlation: None,
            basket: Vec::new(),
            repo_basket: Vec::new(),
            basket_correlation: None,
            cms_spread_correlation: None,
            recovery_floor: None,
            copula_dof: None,
            projection_basket: Vec::new(),
        }
    }

    /// This view with a second projection curve.
    #[must_use]
    pub fn also_projecting(mut self, fwd: &'a Curve) -> Self {
        self.second_fwd = Some(ResolvedCurve::lift(fwd));
        self
    }

    /// The discount curve this view resolved for `collateral`: the product's
    /// own, its foreign one, or one of the basket's — by the declaration the
    /// view carries, so a key the product did not declare is `None`.
    #[must_use]
    pub fn discount_for(&self, collateral: &CollateralSpec) -> Option<&ResolvedCurve<'a, R>> {
        if self.factors.discount == collateral {
            return Some(&self.disc);
        }
        if self.factors.foreign_discount == Some(collateral) {
            return self.foreign.as_ref();
        }
        self.factors
            .foreign_discount_basket
            .and_then(|basket| basket.iter().position(|k| k == collateral))
            .and_then(|i| self.foreign_basket.get(i))
    }

    /// The credit data this view resolved for `credit`: the product's entity,
    /// or one of the basket's — by the declaration the view carries, so an
    /// identity the product did not declare is `None`.
    #[must_use]
    pub fn credit_for(&self, credit: &CreditCurveId) -> Option<&ResolvedCredit<'a, R>> {
        if self.factors.credit_entity == Some(credit) {
            return self.credit.as_ref();
        }
        self.factors
            .credit_basket
            .and_then(|basket| basket.iter().position(|k| k == credit))
            .and_then(|i| self.basket.get(i))
    }

    /// This view with a projection curve.
    #[must_use]
    pub fn projecting(mut self, fwd: &'a Curve) -> Self {
        self.fwd = Some(ResolvedCurve::lift(fwd));
        self
    }

    /// This view with credit data.
    #[must_use]
    pub fn referencing(mut self, credit: &'a Survival, recovery: Option<f64>) -> Self {
        self.credit = Some(ResolvedCredit::lift(credit, recovery));
        self
    }

    /// The projection curve, falling back to the discount curve.
    ///
    /// The single-curve case is not a special case: a product with no separate
    /// projection curve projects off the curve it discounts on.
    #[must_use]
    pub fn projection(&self) -> &ResolvedCurve<'a, R> {
        self.fwd.as_ref().unwrap_or(&self.disc)
    }

    /// The projection curve declared for `index`, by name.
    ///
    /// The view carries the declaration it was resolved for, so this is the
    /// lookup a pricer makes instead of reading a slot by position: the index
    /// declared as `projection` answers with the first curve, the one declared
    /// as `second_projection` with the second. A product that declared no
    /// projection at all projects every index off the curve it discounts on,
    /// as [`projection`](Self::projection) does.
    ///
    /// # Errors
    /// [`PricingError::UndeclaredProjection`] naming `index` where the product
    /// declared projections and none is this one: the product asked for a
    /// curve it did not declare, which is a defect in the product rather than
    /// a gap in the market.
    pub fn projection_of(&self, index: &str) -> Result<&ResolvedCurve<'a, R>, PricingError> {
        self.declared_projection(index)
            .ok_or_else(|| PricingError::UndeclaredProjection {
                index: index.to_owned(),
            })
    }

    /// [`projection_of`](Self::projection_of) as a single-curve source for a
    /// leg whose every coupon names `index`.
    ///
    /// A single-index leg looks its curve up **once**, here, by name, and then
    /// projects every coupon off it through [`OneCurve`] — rather than asking
    /// the view per coupon, which is a string compare or more a coupon that a
    /// thousand-swap book measures. A leg on more than one index passes the
    /// view itself.
    ///
    /// # Errors
    /// As [`projection_of`](Self::projection_of).
    pub fn curve_for(&self, index: &str) -> Result<OneCurve<'_, R>, PricingError> {
        Ok(OneCurve(self.projection_of(index)?))
    }

    /// The slot `index` was declared under: the first projection, the second,
    /// then a scan of the projection basket. String compares only; no
    /// allocation.
    ///
    /// A view declaring neither a first nor a second projection answers every
    /// index its basket does not name with
    /// [`projection`](Self::projection): the first projection slot where one
    /// was filled, else the discount curve. That is the single-curve fallback,
    /// and it is also what a view built by hand rather than resolved — a
    /// calibration ladder's, which fills the slots by role and carries no
    /// declaration — means by its first slot.
    fn declared_projection(&self, index: &str) -> Option<&ResolvedCurve<'a, R>> {
        if self.factors.projection == Some(index) {
            return Some(self.projection());
        }
        if self.factors.second_projection == Some(index) {
            return self.second_fwd.as_ref();
        }
        if let Some(i) = self
            .factors
            .projection_basket
            .and_then(|basket| basket.iter().position(|k| k == index))
        {
            return self.projection_basket.get(i);
        }
        if self.factors.projection.is_none() && self.factors.second_projection.is_none() {
            return Some(self.projection());
        }
        None
    }
}

impl<R: Scalar> crate::cashflows::legs::CurveByIndex<R> for PricingView<'_, R> {
    /// By the declaration this view was resolved for; see
    /// [`PricingView::projection_of`].
    fn curve(&self, index: &str) -> Option<&dyn YieldCurve<R>> {
        self.declared_projection(index)
            .map(|curve| curve as &dyn YieldCurve<R>)
    }

    /// Only a view resolved for a declaration tells indices apart; one built
    /// by hand answers every index with its first slot.
    fn distinguishes_indices(&self) -> bool {
        self.factors.projection.is_some()
            || self.factors.second_projection.is_some()
            || self.factors.projection_basket.is_some()
    }

    /// A CMS coupon's rate by [`cms_coupon_rate`](crate::market::cms::cms_coupon_rate),
    /// when this view was resolved with its currency's swaption vols: the
    /// discount curve, the swaption smile and the projection are all here.
    fn cms_rate(
        &self,
        coupon: &crate::cashflows::coupons::CmsCoupon,
        _as_of: Date,
    ) -> Option<Result<R, crate::cashflows::primitives::CashflowError>> {
        use crate::cashflows::primitives::CashflowError;
        if self.factors.swaption_vol != Some(coupon.currency) {
            return None;
        }
        let resolve = |template: &str, tenor| {
            crate::market::cms::SwapIndex::new(template, tenor).map_err(|e| {
                CashflowError::CmsRefused {
                    detail: e.to_string(),
                }
            })
        };
        let index = match resolve(&coupon.template, coupon.tenor) {
            Ok(index) => index.holding(coupon.fixing_date, coupon.underlying.as_ref()),
            Err(e) => return Some(Err(e)),
        };
        let rate = match &coupon.spread_against {
            None => crate::market::cms::cms_coupon_rate(
                &index,
                coupon.fixing_date,
                coupon.payment_date,
                coupon.mean_reversion,
                coupon.gearing,
                coupon.spread,
                coupon.payoff.as_ref(),
                self,
            ),
            Some(minus) => {
                let minus_index = match resolve(&minus.template, minus.tenor) {
                    Ok(index) => index.holding(coupon.fixing_date, minus.underlying.as_ref()),
                    Err(e) => return Some(Err(e)),
                };
                crate::market::cms::cms_spread_coupon_rate(
                    &index,
                    &minus_index,
                    coupon.fixing_date,
                    coupon.payment_date,
                    coupon.mean_reversion,
                    minus.correlation,
                    coupon.gearing,
                    coupon.spread,
                    coupon.payoff.as_ref(),
                    self,
                )
            }
        };
        Some(rate.map_err(|e| match e {
            PricingError::Curve(e) => CashflowError::Curve(e),
            PricingError::MarketData(e) => CashflowError::MarketData(e),
            PricingError::MissingSwaptionVols { currency } => {
                CashflowError::CmsWithoutSwaptionVols { currency }
            }
            other => CashflowError::CmsRefused {
                detail: other.to_string(),
            },
        }))
    }

    /// The YoY vols this view was resolved for, when they are `index`'s.
    fn yoy_vol(
        &self,
        index: &str,
    ) -> Option<&crate::marketdata::inflation_vol::InflationVolView<'_, R>> {
        if self.factors.yoy_vol == Some(index) {
            self.yoy_vol.as_ref()
        } else {
            None
        }
    }

    /// The zero-coupon CPI vols this view was resolved for, when they are
    /// `index`'s.
    fn cpi_vol(
        &self,
        index: &str,
    ) -> Option<&crate::marketdata::inflation_vol::InflationVolView<'_, R>> {
        if self.factors.cpi_vol == Some(index) {
            self.cpi_vol.as_ref()
        } else {
            None
        }
    }

    /// The cap vols this view was resolved for, when they are `currency`'s.
    fn cap_vol(
        &self,
        currency: Currency,
    ) -> Option<&crate::marketdata::rate_vol::RateSmileView<'_, R>> {
        if self.factors.cap_vol == Some(currency) {
            self.cap_vol.as_ref()
        } else {
            None
        }
    }

    /// The index level through [`observed_index_level`](Self::observed_index_level),
    /// when this view was resolved for `index`: the one observation every
    /// indexed product makes.
    fn index_level(
        &self,
        index: &str,
        lag_months: u32,
        date: Date,
    ) -> Result<Option<R>, crate::cashflows::primitives::CashflowError> {
        use crate::cashflows::primitives::CashflowError;
        if self.factors.inflation != Some(index) {
            return Ok(None);
        }
        match self.observed_index_level(index, lag_months, date, "CpiCoupon") {
            Ok(level) => Ok(Some(level)),
            Err(PricingError::Curve(e)) => Err(CashflowError::Curve(e)),
            Err(PricingError::MarketData(e)) => Err(CashflowError::MarketData(e)),
            Err(_) => Ok(None),
        }
    }
}

impl<'a, R: Scalar> PricingView<'a, R> {
    /// The price-index level a flow paying on `date` is scaled by: the level at
    /// the lagged observation, a **published fixing first** and the projected
    /// curve otherwise. A month before the curve's first node is history the
    /// curve does not hold: without its print the read is refused.
    ///
    /// **One implementation, for every product that indexes.** A linker's
    /// coupons, a zero-coupon inflation swap's single ratio and a year-on-year
    /// swap's annual strip all read the index through this, so the lag rule and
    /// the fixings-before-curve precedence cannot come to mean one thing on a
    /// bond and another on a swap. `product` names the caller in the refusal,
    /// which is the only thing that differs between them.
    ///
    /// # Errors
    /// [`PricingError::UnsupportedForProduct`] where no inflation curve was
    /// resolved and no fixing covers the observation;
    /// [`MarketDataError::MissingFixing`]
    /// for an unpublished month before the curve's first node; otherwise
    /// whatever the curve reports.
    pub fn observed_index_level(
        &self,
        index: &str,
        lag_months: u32,
        date: Date,
        product: &'static str,
    ) -> Result<R, PricingError> {
        self.observed_index_level_under(index, lag_months, None, date, product)
    }

    /// [`observed_index_level`](Self::observed_index_level) under
    /// `interpolation` where a product states its own, and the index's
    /// registered one where it is `None`.
    ///
    /// # Errors
    /// As [`observed_index_level`](Self::observed_index_level).
    pub fn observed_index_level_under(
        &self,
        index: &str,
        lag_months: u32,
        interpolation: Option<crate::statics::indices::price::IndexInterpolation>,
        date: Date,
        product: &'static str,
    ) -> Result<R, PricingError> {
        use crate::curves::inflation::{InflationCurve, lagged_observation};
        use crate::statics::indices::registry;

        // A month-keyed read: the published print first, the curve otherwise.
        // Both are asked for a **first of a month**, which is how a price index
        // publishes and how a fixing store is keyed.
        let at_month = |month: Date| -> Result<R, PricingError> {
            if let Some(published) = self.fixings.try_fixing(index, month) {
                return Ok(published);
            }
            let curve = self
                .inflation
                .as_ref()
                .ok_or(PricingError::UnsupportedForProduct {
                    entry_point: "npv without a resolved inflation curve",
                    product,
                })?;
            // A month before the curve's first node was published before the
            // curve begins. The curve holds its first node flat there, which
            // is not what the index printed, so the print is required.
            if month < curve.base_date().first_of_month() {
                return Err(PricingError::MarketData(
                    crate::marketdata::MarketDataError::MissingFixing {
                        index: index.into(),
                        date: month,
                    },
                ));
            }
            Ok(curve.index_level(month)?)
        };

        // The index's own observation convention decides which months are read
        // and how they blend. Lagging the date by whole months — keeping the
        // day — and looking *that* up would miss: 11 May less three months is
        // 11 February, which no monthly print is keyed at, so a published
        // observation would fall through to the curve. For a zero-coupon
        // inflation swap, whose value is a ratio of two observations, that
        // would leave both ends on the curve and the value invariant to it —
        // an inflation swap with no inflation sensitivity, for every trade not
        // dated on a first.
        match registry::price_months(index, date, lag_months, interpolation) {
            Some((m0, None)) => at_month(m0),
            // On the first of a month the following month carries no weight,
            // and is not read: it may not be published yet.
            Some((m0, Some((m1, weight)))) => {
                let l0 = at_month(m0)?;
                if weight == 0.0 {
                    return Ok(l0);
                }
                let l1 = at_month(m1)?;
                Ok(l0 + (l1 - l0) * weight)
            }
            // An index the registry does not carry cannot state a convention,
            // so the lagged date is read as given. `with_fixings` refuses an
            // unregistered key by name, so a market cannot reach here with one.
            _ => at_month(lagged_observation(date, lag_months)),
        }
    }

    /// This view with the security spread its discounting carries taken off
    /// again: the risk-free market a spread-marked product's coupons project
    /// through. A CMS coupon's annuity and a collar's caplets read the view's
    /// discount curve, and the issuer's spread is no part of either — it marks
    /// what the issuer's promise is worth, not where the index fixes.
    #[must_use]
    pub fn spread_free(&self) -> Self {
        Self {
            disc: self.disc.without_spread(),
            ..self.clone()
        }
    }

    /// **The derivative-free projection.** The same market data, carrying no
    /// derivatives.
    ///
    /// Every component re-lifts from the storage this view already borrows —
    /// nothing is resolved again, and the passive lift borrows its parameters,
    /// so no allocation is made for them. `&self` is taken by reference and
    /// unchanged, so the caller keeps pricing through the original afterwards
    /// with its risk attribution intact.
    ///
    /// This stands in for suspending the recording at runtime. An iterative
    /// kernel evaluated through the result records nothing, because there is
    /// nothing active in it to record — a property, not a mechanism, and one the
    /// tests assert by statement count.
    #[must_use]
    pub fn passive(&self) -> PricingView<'a, f64> {
        PricingView {
            factors: self.factors.clone(),
            as_of: self.as_of,
            disc: self.disc.passive(),
            fwd: self.fwd.as_ref().map(ResolvedCurve::passive),
            credit: self.credit.as_ref().map(ResolvedCredit::passive),
            fixings: self.fixings.passive(),
            fx: self.fx.passive(),
            hull_white: self.hull_white.as_ref().map(HullWhiteParameters::passive),
            credit_intensity: self
                .credit_intensity
                .as_ref()
                .map(GaussianIntensity::passive),
            credit_crisis: self.credit_crisis.as_ref().map(CrisisParameters::passive),
            hull_white_foreign: self
                .hull_white_foreign
                .as_ref()
                .map(HullWhiteParameters::passive),
            cross_currency: self
                .cross_currency
                .as_ref()
                .map(CrossCurrencyDynamics::passive),
            foreign: self.foreign.as_ref().map(ResolvedCurve::passive),
            foreign_basket: self
                .foreign_basket
                .iter()
                .map(ResolvedCurve::passive)
                .collect(),
            fx_vol: self.fx_vol.as_ref().map(FxVolView::passive),
            swaption_vol: self
                .swaption_vol
                .as_ref()
                .map(crate::marketdata::rate_vol::RateSmileView::passive),
            bond_yield_vol: self.bond_yield_vol.as_ref().map(RateVolView::passive),
            future_price: self.future_price.map(|p| p.value()),
            equity_spots: self
                .equity_spots
                .iter()
                .map(crate::qad::Real::value)
                .collect(),
            future_option_vol: self
                .future_option_vol
                .as_ref()
                .map(crate::marketdata::future_option_vol::FutureOptionVolView::passive),
            equity_vol: self
                .equity_vol
                .as_ref()
                .map(crate::marketdata::future_option_vol::FutureOptionVolView::passive),
            cap_vol: self
                .cap_vol
                .as_ref()
                .map(crate::marketdata::rate_vol::RateSmileView::passive),
            credit_vol: self
                .credit_vol
                .as_ref()
                .map(crate::marketdata::credit_vol::CreditVolView::passive),
            yoy_vol: self
                .yoy_vol
                .as_ref()
                .map(crate::marketdata::inflation_vol::InflationVolView::passive),
            cpi_vol: self
                .cpi_vol
                .as_ref()
                .map(crate::marketdata::inflation_vol::InflationVolView::passive),
            repo: self.repo.as_ref().map(ResolvedCurve::passive),
            second_fwd: self.second_fwd.as_ref().map(ResolvedCurve::passive),
            inflation: self.inflation.as_ref().map(ResolvedInflation::passive),
            base_correlation: self
                .base_correlation
                .as_ref()
                .map(BaseCorrelationView::passive),
            basket: self.basket.iter().map(ResolvedCredit::passive).collect(),
            basket_correlation: self.basket_correlation.map(|r| r.value()),
            cms_spread_correlation: self
                .cms_spread_correlation
                .as_ref()
                .map(CmsSpreadCorrelationView::passive),
            recovery_floor: self.recovery_floor.map(|r| r.value()),
            copula_dof: self.copula_dof.map(|(f, i)| (f.value(), i.value())),
            repo_basket: self
                .repo_basket
                .iter()
                .map(|c| c.as_ref().map(ResolvedCurve::passive))
                .collect(),
            projection_basket: self
                .projection_basket
                .iter()
                .map(ResolvedCurve::passive)
                .collect(),
        }
    }
}

/// A product priced through the seam, in one mode.
///
/// One implementation per product, generic over `R` — never one per mode. A
/// pricing body written against the mode is the whole point of the seam.
pub trait Priceable<R: Scalar>: PricingRiskFactors {
    /// Present value against the resolved market view.
    ///
    /// # Errors
    /// [`PricingError`] for a missing curve, an unresolvable key, an
    /// out-of-range query, or a product arm the entry point does not serve.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError>;

    /// The par rate — the fixed rate at which the product is worth nothing.
    ///
    /// # Errors
    /// As [`npv`](Self::npv).
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError>;

    /// The par (breakeven) floating-leg spread. Zero for a product with no
    /// floating leg.
    ///
    /// # Errors
    /// As [`npv`](Self::npv).
    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Ok(R::additive_identity())
    }
}

// --- a leg against a market ---------------------------------------------------

/// What a bare leg reads, and its value against a market. Written here, beside
/// the declaration it builds, so the edge points from the market layer down to
/// the cashflow layer and not back.
impl crate::cashflows::legs::Leg {
    /// The distinct indices this leg's coupons name, in first-seen order —
    /// an interpolated stub's two tenors among them.
    #[must_use]
    pub fn projections(&self) -> Vec<String> {
        Self::projections_of(self.coupons())
    }

    /// The distinct indices `coupons` name, in first-seen order: what
    /// [`projections`](Self::projections) reads off a leg's own coupons.
    #[must_use]
    pub fn projections_of(coupons: &[crate::cashflows::coupons::AnyCoupon]) -> Vec<String> {
        let mut found: Vec<&str> = Vec::new();
        for coupon in coupons {
            for index in coupon.indices() {
                if !found.contains(&index) {
                    found.push(index);
                }
            }
        }
        found.into_iter().map(ToOwned::to_owned).collect()
    }

    /// What this leg declares it is priced against, discounted on `discount`:
    /// the first of `projections` (this leg's [`projections`](Self::projections))
    /// as the projection, the second as the second projection, the rest as the
    /// projection basket — each coupon is priced off the curve its own index
    /// names — and the cap vols, swaption vols, CMS spread correlation, price
    /// index and inflation vols its coupons read.
    #[must_use]
    pub fn risk_factors<'a>(
        &'a self,
        discount: &'a CollateralSpec,
        projections: &'a [String],
    ) -> RiskFactors<'a> {
        let mut factors = RiskFactors::discounted_by(discount);
        if let Some(first) = projections.first() {
            factors = factors.projecting(first);
        }
        if let Some(second) = projections.get(1) {
            factors = factors.also_projecting(second);
        }
        if let Some(basket) = projections.get(2..).filter(|rest| !rest.is_empty()) {
            factors = factors.projecting_basket(basket);
        }
        if let Some(currency) = self.option_currency() {
            factors = factors.with_cap_vols(currency);
        }
        if let Some(currency) = self.swaption_currency() {
            factors = factors.with_swaption_vols(currency);
        }
        if let Some((first, second)) = self.cms_spread_correlation() {
            factors = factors.with_cms_spread_correlation(first, second);
        }
        if let Some(index) = self.price_index() {
            factors = factors.indexed_on(index);
        }
        if let Some(index) = self.yoy_vol_index() {
            factors = factors.with_yoy_vols(index);
        }
        if let Some(index) = self.cpi_vol_index() {
            factors = factors.with_cpi_vols(index);
        }
        factors
    }

    /// Unpaid overnight coupons. Effective spread is the change in the
    /// geared rate caused by the spread, before any payoff or rounding.
    ///
    /// # Errors
    /// Requires overnight coupons and their fixing and projection inputs.
    pub fn overnight_rates(
        &self,
        market: &crate::market::store::MarketContext,
        discount: &CollateralSpec,
    ) -> Result<crate::market::frame::Records, PricingError> {
        use crate::cashflows::legs::CurveByIndex;
        use crate::market::frame::{Column, Records};
        let projections = self.projections();
        market.priced(&self.risk_factors(discount, &projections), |v| {
            let mut dates = Vec::new();
            let mut raw = Vec::new();
            let mut spreads = Vec::new();
            let mut settled = Vec::new();
            for coupon in self.coupons() {
                let crate::AnyCoupon::Overnight(c) = coupon else {
                    return Err(PricingError::UnsupportedForProduct {
                        entry_point: "overnight_rates",
                        product: "non-overnight coupon",
                    });
                };
                if c.payment_date <= v.as_of {
                    continue;
                }
                let fwd = v.curve_of(Some(&c.index));
                let effective = if c.spread_compounding == crate::OvernightSpreadCompounding::Daily
                    && c.spread != 0.0
                {
                    let mut base = c.clone();
                    base.spread = 0.0;
                    c.rate(fwd, &v.fixings, v.as_of)? - base.rate(fwd, &v.fixings, v.as_of)?
                } else {
                    c.spread
                };
                let rate = coupon.rate_with(v, &v.fixings, v.as_of)?;
                dates.push(Some(c.payment_date));
                spreads.push(effective);
                raw.push(rate);
                settled.push(c.settled(rate));
            }
            Ok(Records::new(vec![
                ("payment_date", Column::Date(dates)),
                ("raw_rate", Column::Number(raw)),
                ("effective_spread", Column::Number(spreads)),
                ("settlement_rate", Column::Number(settled)),
            ]))
        })
    }

    /// This leg's present value against `market`, discounted on `discount`:
    /// its own declaration resolved through
    /// [`MarketContext::priced`](crate::market::store::MarketContext::priced).
    ///
    /// # Errors
    /// Whatever the resolution refuses, and whatever a coupon reports.
    pub fn npv_on(
        &self,
        market: &crate::market::store::MarketContext,
        discount: &CollateralSpec,
    ) -> Result<f64, PricingError> {
        let projections = self.projections();
        market.priced(&self.risk_factors(discount, &projections), |v| {
            self.npv::<f64, _>(&v.disc, v, &v.fixings)
                .map_err(Into::into)
        })
    }

    /// This leg's cashflow schedule against `market`, discounted on
    /// `discount`: the table, with its columns in their order, that
    /// [`AnyInstrument::cashflow_records`](crate::instruments::AnyInstrument::cashflow_records)
    /// produces for an instrument holding it, as of the discount curve's date.
    ///
    /// # Errors
    /// Whatever the resolution refuses, and whatever a coupon reports.
    pub fn cashflow_records(
        &self,
        market: &crate::market::store::MarketContext,
        discount: &CollateralSpec,
    ) -> Result<crate::market::frame::Records, PricingError> {
        use crate::curves::discount::YieldCurve;
        let projections = self.projections();
        market.priced(&self.risk_factors(discount, &projections), |v| {
            let as_of = YieldCurve::<f64>::reference_date(&v.disc);
            crate::cashflows::records::leg_cashflow_records(self, &v.disc, v, &v.fixings, as_of)
                .map_err(Into::into)
        })
    }

    /// This leg's basis-point sensitivity against `market`: one basis point of
    /// every accruing coupon's rate, discounted — `Σ notional · year_fraction
    /// · discount_factor · 1e-4` over the rows [`cashflow_records`] gives.
    /// A redemption accrues nothing; a paid leg's
    /// BPS is negative. The sum of [`bps_by_flow`](Self::bps_by_flow).
    ///
    /// [`cashflow_records`]: Self::cashflow_records
    ///
    /// # Errors
    /// Whatever [`cashflow_records`](Self::cashflow_records) refuses.
    pub fn bps(
        &self,
        market: &crate::market::store::MarketContext,
        discount: &CollateralSpec,
    ) -> Result<f64, PricingError> {
        Ok(self.bps_by_flow(market, discount)?.iter().sum())
    }

    /// [`bps`](Self::bps) flow by flow: one figure per row of
    /// [`cashflow_records`](Self::cashflow_records), in its order, each flow
    /// alone. A row that accrues
    /// nothing, a redemption, gives zero.
    ///
    /// # Errors
    /// Whatever [`cashflow_records`](Self::cashflow_records) refuses.
    pub fn bps_by_flow(
        &self,
        market: &crate::market::store::MarketContext,
        discount: &CollateralSpec,
    ) -> Result<Vec<f64>, PricingError> {
        use crate::market::frame::Column;
        // A real coupon's basis point is indexed too. Read its unit rate
        // even when the booked rate is zero. Redemptions accrue no interest.
        let indexed;
        let leg = if self
            .coupons()
            .iter()
            .any(|c| matches!(c, crate::AnyCoupon::Cpi(_)))
        {
            indexed = self.clone().with_fixed_rate(1.0);
            &indexed
        } else {
            self
        };
        let records = leg.cashflow_records(market, discount)?;
        let numbers = |name: &str| match records.column(name) {
            Some(Column::Number(values)) => values.clone(),
            _ => Vec::new(),
        };
        let (notional, year_fraction, discount_factor) = (
            numbers("notional"),
            numbers("year_fraction"),
            numbers("discount_factor"),
        );
        let sign = match self.direction() {
            crate::cashflows::coupons::Direction::Pay => -1.0,
            crate::cashflows::coupons::Direction::Receive => 1.0,
        };
        let indexed_rates = match (records.column("kind"), records.column("rate")) {
            (Some(Column::Text(kinds)), Some(Column::Number(rates))) => Some((kinds, rates)),
            _ => None,
        };
        Ok(notional
            .iter()
            .zip(&year_fraction)
            .zip(&discount_factor)
            .enumerate()
            .map(|(i, ((n, t), df))| {
                let ratio = match indexed_rates {
                    Some((names, rates)) if names[i] == "Cpi" => rates[i],
                    _ => 1.0,
                };
                let bps = n * t * df * 1e-4 * ratio;
                if bps.is_finite() { sign * bps } else { 0.0 }
            })
            .collect())
    }
}

/// [`SigmaTerm::overlapping`]'s pieces, in order.
#[derive(Clone, Debug)]
pub(crate) enum Overlapping<'a, R> {
    /// A flat term: one piece, or none for an empty span.
    Flat(Option<(f64, f64, R)>),
    /// A piecewise term: the pieces from `k` on, the next starting at
    /// `start`, each clipped to `[s, t]` and kept where anything is left.
    Pieces {
        ends: &'a [f64],
        values: &'a [R],
        k: usize,
        start: f64,
        s: f64,
        t: f64,
    },
}

impl<R: Copy> Iterator for Overlapping<'_, R> {
    type Item = (f64, f64, R);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Overlapping::Flat(piece) => piece.take(),
            Overlapping::Pieces {
                ends,
                values,
                k,
                start,
                s,
                t,
            } => {
                while *k < values.len() {
                    let end = if *k + 1 == values.len() {
                        f64::INFINITY
                    } else {
                        ends[*k]
                    };
                    let (lo, hi) = (start.max(*s), end.min(*t));
                    let value = values[*k];
                    *start = end;
                    *k += 1;
                    if hi > lo {
                        return Some((lo, hi, value));
                    }
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod overlapping_tests {
    use super::SigmaTerm;

    /// The list `overlapping` built before it walked in place.
    fn listed(term: &SigmaTerm<f64>, s: f64, t: f64) -> Vec<(f64, f64, f64)> {
        match term {
            SigmaTerm::Flat(sigma) => {
                if t > s {
                    vec![(s, t, *sigma)]
                } else {
                    Vec::new()
                }
            }
            SigmaTerm::Pieces { ends, values } => {
                let mut out = Vec::new();
                let mut start = 0.0_f64;
                for (k, value) in values.iter().enumerate() {
                    let end = if k + 1 == values.len() {
                        f64::INFINITY
                    } else {
                        ends[k]
                    };
                    let (lo, hi) = (start.max(s), end.min(t));
                    if hi > lo {
                        out.push((lo, hi, *value));
                    }
                    start = end;
                }
                out
            }
        }
    }

    #[test]
    fn the_walk_is_the_list_bit_for_bit() {
        let bits = |v: Vec<(f64, f64, f64)>| {
            v.into_iter()
                .map(|(a, b, c)| (a.to_bits(), b.to_bits(), c.to_bits()))
                .collect::<Vec<_>>()
        };
        let terms = [
            SigmaTerm::Flat(0.011),
            SigmaTerm::pieces(vec![1.0, 2.5, 7.0, 10.0], vec![0.01, 0.012, 0.009, 0.0105])
                .expect("pieces"),
            SigmaTerm::pieces(vec![5.0], vec![0.013]).expect("one piece"),
        ];
        let points = [-1.0, 0.0, 0.5, 1.0, 1.7, 2.5, 3.0, 7.0, 9.5, 40.0];
        let mut checked = 0;
        for term in &terms {
            for &s in &points {
                for &t in &points {
                    let walked: Vec<_> = term.overlapping(s, t).collect();
                    assert_eq!(bits(walked), bits(listed(term, s, t)), "[{s}, {t}]");
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 300);
    }
}

#[cfg(test)]
mod tests {
    /// A missing surface says which setter supplies it: the message names
    /// the method a caller reaches for, one per surface kind.
    #[test]
    fn a_missing_surface_names_the_setter_that_supplies_it() {
        use super::PricingError;
        let usd: crate::statics::money::Currency = "USD".parse().expect("a currency");
        let credit: crate::statics::credit_identity::CreditCurveId =
            "ACME/SeniorUnSec/XR14/USD".parse().expect("a credit");
        let index: crate::statics::credit_identity::CreditIndexId =
            "CDX.NA.IG.45v1".parse().expect("an index");
        let cases = [
            (
                PricingError::MissingVolSurface {
                    pair: "EUR/USD".to_owned(),
                },
                "with_fx_vols",
            ),
            (
                PricingError::MissingSwaptionVols { currency: usd },
                "with_swaption_vols",
            ),
            (
                PricingError::MissingBondYieldVols {
                    key: "USD".to_owned(),
                },
                "with_bond_yield_vols",
            ),
            (
                PricingError::MissingCapVols { currency: usd },
                "with_cap_vols",
            ),
            (
                PricingError::MissingCreditVols { credit },
                "with_credit_vols",
            ),
            (
                PricingError::MissingYoyInflationVols {
                    index: "UKRPI".to_owned(),
                },
                "with_yoy_vols",
            ),
            (
                PricingError::MissingCpiInflationVols {
                    index: "UKRPI".to_owned(),
                },
                "with_cpi_vols",
            ),
            (
                PricingError::MissingBaseCorrelation { index },
                "with_base_correlation",
            ),
        ];
        for (error, setter) in cases {
            let text = error.to_string();
            assert!(text.ends_with(setter), "{text} does not name {setter}");
        }
    }

    /// A parametric form takes a shock and a security
    /// spread like any other family — each evaluates in every mode,
    /// bit-identically, and the form keeps its own parameters.
    #[test]
    fn a_parametric_curve_takes_a_shock_and_a_security_spread() {
        use crate::curves::discount::YieldCurve;
        use crate::curves::family::Curve;
        use crate::curves::parametric::NelsonSiegel;
        use crate::curves::spread::FlatSpread;
        use crate::curves::transform::Shocked;
        use crate::qad::{Adjoint, FirstOrderForward, SecondOrderForward, Tape};
        use jiff::civil::Date;

        fn both<R: Scalar>(ns: &Curve, spread: &Curve, shocked: &Curve, at: Date) -> [R; 2] {
            [
                shocked.view::<R>().discount(at).expect("prices"),
                ResolvedCurve::<R>::lift(ns)
                    .with_spread(ResolvedCurve::lift(spread))
                    .discount(at)
                    .expect("prices"),
            ]
        }

        let d = |y, m, day| Date::new(y, m, day).expect("valid date");
        let r = d(2026, 1, 1);
        let ns = Curve::NelsonSiegel(
            NelsonSiegel::new(r, 0.04, -0.01, 0.005, 1.5).expect("well formed"),
        );
        let spread = Curve::FlatSpread(FlatSpread::new(r, 0.003).expect("well formed"));
        let shocked = Curve::Shocked(Shocked::new(ns.clone(), spread.clone(), "PARALLEL_30BP"));

        // The shock owns nothing; the form underneath keeps its four.
        let owners = shocked.parameter_owners();
        assert_eq!(owners.len(), 1);
        assert_eq!(owners[0], &ns);
        assert_eq!(owners[0].parameters().len(), 4);

        let at = d(2031, 7, 1);
        let shocked_df: f64 = shocked.view::<f64>().discount(at).expect("prices");
        let spread_df: f64 = ResolvedCurve::<f64>::lift(&ns)
            .with_spread(ResolvedCurve::lift(&spread))
            .discount(at)
            .expect("prices");
        let product: f64 = ns.view::<f64>().discount(at).expect("prices")
            * spread.view::<f64>().discount(at).expect("prices");
        assert!(
            (spread_df - product).abs() < 1e-15,
            "{spread_df} vs {product}"
        );
        assert!(
            (shocked_df - product).abs() < 1e-15,
            "{shocked_df} vs {product}"
        );

        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let passive = [shocked_df, spread_df];
        let reverse = both::<Adjoint<f64>>(&ns, &spread, &shocked, at).map(|x| x.value());
        let forward1 =
            both::<FirstOrderForward<f64>>(&ns, &spread, &shocked, at).map(|x| x.value());
        let forward2 =
            both::<SecondOrderForward<f64>>(&ns, &spread, &shocked, at).map(|x| x.value());
        for (mode, active) in [
            ("reverse", reverse),
            ("first_order_forward", forward1),
            ("second_order_forward", forward2),
        ] {
            assert_eq!(passive, active, "{mode} disagreed with the passive mode");
        }
    }

    use super::{
        CollateralSpec, Priceable, PricingError, PricingRiskFactors, PricingView, ResolvedCredit,
        ResolvedCurve, ResolvedInflation, RiskFactors,
    };
    use crate::core::scalar::Scalar;
    use crate::curves::discount::{CurveError, PiecewiseDiscount, YieldCurve};
    use crate::curves::family::{Curve, CurveView};
    use crate::curves::inflation::{
        Inflation, InflationCurve, LevelInterpolation, PiecewiseInflation,
    };
    use crate::curves::survival::{FlatHazard, Survival, SurvivalProbability};
    use crate::marketdata::fixings::FixingStore;
    use crate::marketdata::fx::FxRates;
    use crate::qad::{Adjoint, Tape};
    use crate::statics::daycounts::DayCountFraction;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }

    // --- the simple (repo) overlay ---------------------------------------------

    fn sofr_curve() -> Curve {
        Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(
                d(2026, 1, 1),
                &[(d(2026, 7, 1), 0.98), (d(2028, 1, 1), 0.92)],
            )
            .expect("curve"),
        )
    }
    fn repo_spread(pillars: &[(Date, f64)], basis: DayCountFraction) -> Curve {
        Curve::RepoSpread(
            crate::curves::spread::RepoSpread::new(d(2026, 1, 1), pillars, basis).expect("spread"),
        )
    }

    #[test]
    fn a_zero_repo_spread_is_the_base() {
        let base = sofr_curve();
        let zero = repo_spread(&[(d(2026, 4, 1), 0.0)], DayCountFraction::Act360);
        let plain = ResolvedCurve::<f64>::lift(&base);
        let over =
            ResolvedCurve::<f64>::lift(&base).with_repo_spreads(vec![ResolvedCurve::lift(&zero)]);
        for date in [d(2026, 1, 2), d(2026, 3, 1), d(2027, 6, 30), d(2031, 1, 1)] {
            let (a, b) = (
                plain.discount(date).expect("base"),
                over.discount(date).expect("repo"),
            );
            assert!((a - b).abs() < 1e-15, "{date}: {a} vs {b}");
        }
    }

    #[test]
    fn chained_repo_spreads_add() {
        let base = sofr_curve();
        let gc = repo_spread(
            &[(d(2026, 2, 1), 0.0003), (d(2026, 7, 1), 0.0005)],
            DayCountFraction::Act360,
        );
        let special = repo_spread(
            &[(d(2026, 2, 1), -0.0220), (d(2026, 7, 1), -0.0150)],
            DayCountFraction::Act360,
        );
        let summed = repo_spread(
            &[(d(2026, 2, 1), -0.0217), (d(2026, 7, 1), -0.0145)],
            DayCountFraction::Act360,
        );
        let chain = ResolvedCurve::<f64>::lift(&base).with_repo_spreads(vec![
            ResolvedCurve::lift(&gc),
            ResolvedCurve::lift(&special),
        ]);
        let single =
            ResolvedCurve::<f64>::lift(&base).with_repo_spreads(vec![ResolvedCurve::lift(&summed)]);
        for date in [d(2026, 1, 15), d(2026, 4, 1), d(2026, 12, 31)] {
            let (a, b) = (
                chain.discount(date).expect("chain"),
                single.discount(date).expect("one"),
            );
            assert!((a - b).abs() < 1e-15, "{date}: {a} vs {b}");
            // And the definition itself: the simple rates differ by the spread.
            let tau = DayCountFraction::Act360.year_fraction(d(2026, 1, 1), date);
            let base_df = ResolvedCurve::<f64>::lift(&base)
                .discount(date)
                .expect("base");
            let s = ResolvedCurve::<f64>::lift(&summed)
                .repo_spread_term(date)
                .expect("spread")
                / tau;
            let gap = (1.0 / a - 1.0) / tau - (1.0 / base_df - 1.0) / tau;
            assert!((gap - s).abs() < 1e-14, "{date}: {gap} vs {s}");
        }
    }

    #[test]
    fn the_simple_overlay_answers_by_ordinal_as_by_date() {
        let base = sofr_curve();
        let gc = repo_spread(
            &[(d(2026, 2, 1), 0.0003), (d(2026, 7, 1), -0.0040)],
            DayCountFraction::Act360,
        );
        let repo =
            ResolvedCurve::<f64>::lift(&base).with_repo_spreads(vec![ResolvedCurve::lift(&gc)]);
        let start = d(2026, 1, 1);
        for k in 0..400 {
            let date = start + jiff::Span::new().days(k * 3);
            let ordinal = crate::dates::ordinal(date);
            assert_eq!(
                repo.discount(date).expect("date"),
                repo.discount_at_ordinal(ordinal).expect("ordinal")
            );
            assert_eq!(
                repo.log_discount(date).expect("date"),
                repo.log_discount_at_ordinal(ordinal).expect("ordinal")
            );
        }
    }

    #[test]
    fn a_repo_spread_beyond_the_base_is_refused_at_the_date() {
        let base = sofr_curve();
        let deep = repo_spread(&[(d(2026, 2, 1), -3.0)], DayCountFraction::Act360);
        let repo =
            ResolvedCurve::<f64>::lift(&base).with_repo_spreads(vec![ResolvedCurve::lift(&deep)]);
        let at = d(2027, 1, 1);
        let err = repo.discount(at).expect_err("no accrual left");
        assert!(matches!(err, CurveError::NonPositiveRepoFactor { at: a } if a == at));
    }
    fn r() -> Date {
        d(2026, 1, 1)
    }
    fn curve() -> Curve {
        Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(
                r(),
                &[(d(2027, 1, 1), 0.97), (d(2031, 1, 1), 0.84)],
            )
            .expect("well formed"),
        )
    }
    fn usd() -> crate::statics::money::Currency {
        "USD".parse().expect("a currency")
    }

    /// The stored parameters of a piecewise view, for pointer-identity checks.
    fn params_ptr<R: Scalar>(v: &CurveView<'_, R>) -> *const R {
        match v {
            CurveView::Piecewise(p) => p.parameters().as_ptr(),
            other => panic!("wrong variant: {other:?}"),
        }
    }

    /// The declaration carries no scalar and no numeric market value.
    #[test]
    fn a_risk_factor_declaration_is_identifiers_only() {
        let cash = CollateralSpec::Currency(usd());
        let acme: crate::statics::credit_identity::CreditCurveId =
            "ACME/SeniorUnSec/XR14/USD".parse().unwrap();
        let rf = RiskFactors::discounted_by(&cash)
            .projecting("USD-SOFR")
            .referencing(&acme);
        assert_eq!(rf.projection, Some("USD-SOFR"));
        assert_eq!(rf.credit_entity, Some(&acme));
        assert!(!rf.needs_market_recovery);
    }

    /// Several foreign discount keys are listed, curve by curve: the single
    /// key first, then the basket, each on the Rate axis and each in `needs`.
    #[test]
    fn a_declaration_lists_every_foreign_discount() {
        use crate::market::risk::{CurveId, RiskAxis};
        let cash = CollateralSpec::Currency(usd());
        let eur = CollateralSpec::Named("EUR-CSA-USD".to_owned());
        let more = [
            CollateralSpec::Named("GBP-CSA-USD".to_owned()),
            CollateralSpec::Named("JPY-CSA-USD".to_owned()),
        ];
        let rf = RiskFactors::discounted_by(&cash)
            .also_discounted_by(&eur)
            .also_discounted_by_each(&more);
        assert_eq!(rf.foreign_discount, Some(&eur));
        let listed: Vec<&CollateralSpec> = rf.foreign_discounts().collect();
        assert_eq!(listed, vec![&eur, &more[0], &more[1]]);
        let curves = rf.curves();
        for spec in [&cash, &eur, &more[0], &more[1]] {
            assert!(
                curves.contains(&(RiskAxis::Rate, CurveId::Discount(spec.clone()))),
                "{spec} is not listed in {curves:?}"
            );
        }
        let needs = rf.needs();
        assert!(needs.contains(&("foreign_discount".to_owned(), "EUR-CSA-USD".to_owned())));
        assert!(needs.contains(&(
            "foreign_discount_basket".to_owned(),
            "GBP-CSA-USD".to_owned()
        )));
        assert!(needs.contains(&(
            "foreign_discount_basket".to_owned(),
            "JPY-CSA-USD".to_owned()
        )));
        assert!(rf.axes().contains(RiskAxis::Fx));
        // A basket alone, with no single foreign key, is still an FX exposure.
        let only_basket = RiskFactors::discounted_by(&cash).also_discounted_by_each(&more);
        assert_eq!(only_basket.foreign_discount, None);
        assert_eq!(only_basket.foreign_discounts().count(), 2);
        assert!(only_basket.axes().contains(RiskAxis::Fx));
    }

    fn active_view<'a>(
        disc: ResolvedCurve<'a, Adjoint<f64>>,
        store: &'a FixingStore,
        fx: &'a FxRates,
    ) -> PricingView<'a, Adjoint<f64>> {
        PricingView {
            factors: RiskFactors::discounted_by(super::unresolved_collateral()),
            as_of: disc.reference_date(),
            disc,
            fwd: None,
            credit: None,
            fixings: store.view::<Adjoint<f64>>(),
            fx: fx.view::<Adjoint<f64>>(),
            hull_white: None,
            credit_intensity: None,
            credit_crisis: None,
            hull_white_foreign: None,
            cross_currency: None,
            foreign: None,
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
            second_fwd: None,
            inflation: None,
            base_correlation: None,
            basket: Vec::new(),
            repo_basket: Vec::new(),
            basket_correlation: None,
            cms_spread_correlation: None,
            recovery_floor: None,
            copula_dof: None,
            projection_basket: Vec::new(),
        }
    }

    /// The projection allocates nothing for its parameters.
    #[test]
    fn a_passive_projection_allocates_nothing() {
        let c = curve();
        let store = FixingStore::new();
        let fx = FxRates::new();
        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();

        let mut params: Vec<Adjoint<f64>> =
            c.parameters().iter().copied().map(Adjoint::from).collect();
        Adjoint::ensure_recorded_all(&mut params, &mut tape);
        let disc = super::ResolvedCurve::substituted(&c, &params).expect("the curve's count");
        let active = active_view(disc, &store, &fx);

        let passive = active.passive();
        // The projected parameters *are* the stored ones, borrowed.
        assert!(std::ptr::eq(
            params_ptr(passive.disc.view()),
            c.parameters().as_ptr()
        ));
    }

    /// The active view survives the projection unchanged.
    #[test]
    fn the_active_view_survives_the_projection() {
        let c = curve();
        let store = FixingStore::new();
        let fx = FxRates::new();
        let at = d(2029, 6, 1);

        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let mut params: Vec<Adjoint<f64>> =
            c.parameters().iter().copied().map(Adjoint::from).collect();
        Adjoint::ensure_recorded_all(&mut params, &mut tape);
        let disc = super::ResolvedCurve::substituted(&c, &params).expect("the curve's count");
        let active = active_view(disc, &store, &fx);

        let before = active.disc.discount(at).expect("prices").value();
        let ptr_before = params_ptr(active.disc.view());
        {
            let passive = active.passive();
            let _: f64 = passive.disc.discount(at).expect("prices");
        }
        let after = active.disc.discount(at).expect("prices").value();
        assert_eq!(before, after);
        assert!(std::ptr::eq(ptr_before, params_ptr(active.disc.view())));
    }

    /// A passive projection contains no active variables, so evaluating its
    /// kernel during recording leaves the statement count unchanged.
    #[test]
    fn a_passive_kernel_records_nothing() {
        let c = curve();
        let store = FixingStore::new();
        let fx = FxRates::new();

        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let mut params: Vec<Adjoint<f64>> =
            c.parameters().iter().copied().map(Adjoint::from).collect();
        Adjoint::ensure_recorded_all(&mut params, &mut tape);
        let disc = super::ResolvedCurve::substituted(&c, &params).expect("the curve's count");
        let active = active_view(disc, &store, &fx);

        // An iterative kernel: a bisection yield solve.
        let solve = |view: &PricingView<'_, f64>| -> f64 {
            let target = 0.90_f64;
            let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
            for _ in 0..60 {
                let mid = f64::midpoint(lo, hi);
                let df: f64 = view.disc.discount(d(2029, 6, 1)).expect("prices");
                if df * (1.0 + mid) > target {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            f64::midpoint(lo, hi)
        };

        let before = tape.statement_count();
        let passive = active.passive();
        let solved = solve(&passive);
        let after = tape.statement_count();

        assert_eq!(
            before,
            after,
            "the passive kernel recorded {} statements",
            after - before
        );
        assert!(solved.is_finite());

        // And the active view still records when used.
        let _ = active.disc.discount(d(2030, 1, 1)).expect("prices");
        assert!(
            tape.statement_count() > after,
            "the active view stopped recording"
        );
    }

    /// A passive result reattaches analytically, using only arithmetic in
    /// the pricing mode.
    #[test]
    fn a_passive_result_reattaches_with_its_own_derivative() {
        // The kernel: y solves DF(t)·(1 + y) = target, so y = target/DF − 1 and
        // dy/dDF = −target/DF². Solved passively, reattached by arithmetic.
        let c = curve();
        let at = d(2029, 6, 1);
        let target = 0.90_f64;

        let mut tape = Tape::<f64>::empty();
        let (value, adjoint) = {
            let _rec = tape.record();
            let mut params: Vec<Adjoint<f64>> =
                c.parameters().iter().copied().map(Adjoint::from).collect();
            Adjoint::ensure_recorded_all(&mut params, &mut tape);
            let view = c.view_with(&params).expect("the curve's count");
            let df_active = view.discount(at).expect("prices");

            // Solve with no derivatives.
            let df_passive: f64 = c.view::<f64>().discount(at).expect("prices");
            let y = target / df_passive - 1.0;
            let dy_ddf = -target / (df_passive * df_passive);

            // Reattach: arithmetic in the pricing mode, nothing tape-spliced.
            let mut reattached =
                Adjoint::from(y) + (df_active - Adjoint::from(df_passive)) * Adjoint::from(dy_ddf);
            Adjoint::ensure_recorded_all(std::slice::from_mut(&mut reattached), &mut tape);
            reattached.set_adjoint(&mut tape, 1.0);
            tape.sweep();
            (
                reattached.value(),
                params.iter().map(|p| p.adjoint(&tape)).collect::<Vec<_>>(),
            )
        };

        let df: f64 = c.view::<f64>().discount(at).expect("prices");
        assert!((value - (target / df - 1.0)).abs() < 1e-12);

        // The reattached sensitivity is dy/dDF times each pillar's dDF/dp.
        let dy_ddf = -target / (df * df);
        for (i, got) in adjoint.iter().enumerate() {
            let h = 1e-7;
            let mut p = c.parameters().to_vec();
            p[i] += h;
            let up: f64 = match &c {
                Curve::Piecewise(pw) => pw
                    .with_parameters(&p)
                    .expect("same shape")
                    .view::<f64>()
                    .discount(at)
                    .expect("prices"),
                _ => unreachable!(),
            };
            p[i] -= 2.0 * h;
            let down: f64 = match &c {
                Curve::Piecewise(pw) => pw
                    .with_parameters(&p)
                    .expect("same shape")
                    .view::<f64>()
                    .discount(at)
                    .expect("prices"),
                _ => unreachable!(),
            };
            let ddf_dp = (up - down) / (2.0 * h);
            let expected = dy_ddf * ddf_dp;
            assert!(
                (got - expected).abs() / expected.abs().max(1e-6) < 1e-5,
                "pillar {i}: {got} vs {expected}"
            );
        }
    }

    /// One generic implementation serves every mode.
    #[test]
    fn a_pricer_is_written_once_and_serves_every_mode() {
        struct Zero {
            date: Date,
            notional: f64,
            collateral: CollateralSpec,
        }
        impl PricingRiskFactors for Zero {
            fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
                Ok(RiskFactors::discounted_by(&self.collateral))
            }
        }
        // One impl block, generic over the mode. Not one per mode.
        impl<R: Scalar> Priceable<R> for Zero {
            fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
                Ok(view.disc.discount(self.date)? * self.notional)
            }
            fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
                Err(PricingError::UnsupportedForProduct {
                    entry_point: "par_rate",
                    product: "Zero",
                })
            }
        }

        let c = curve();
        let store = FixingStore::new();
        let fx = FxRates::new();
        let z = Zero {
            date: d(2029, 6, 1),
            notional: 1_000_000.0,
            collateral: CollateralSpec::Currency(usd()),
        };

        let passive_view =
            PricingView::<f64>::discounted_by(super::unresolved_collateral(), &c, &store, &fx);
        let passive = z.npv(&passive_view).expect("prices");

        let mut tape = Tape::<f64>::empty();
        let active = {
            let _rec = tape.record();
            let v = PricingView::<Adjoint<f64>>::discounted_by(
                super::unresolved_collateral(),
                &c,
                &store,
                &fx,
            );
            z.npv(&v).expect("prices").value()
        };
        assert_eq!(passive, active);

        // And the unsupported entry point is typed, not a panic.
        assert!(matches!(
            z.par_rate(&passive_view),
            Err(PricingError::UnsupportedForProduct { .. })
        ));
    }

    /// A pre-reference query is a typed error naming both dates, through the seam.
    #[test]
    fn a_pre_reference_query_is_typed_through_the_seam() {
        let c = curve();
        let store = FixingStore::new();
        let fx = FxRates::new();
        let v = PricingView::<f64>::discounted_by(super::unresolved_collateral(), &c, &store, &fx);
        let err = v
            .disc
            .discount(d(2025, 1, 1))
            .expect_err("before reference");
        let wrapped: PricingError = err.into();
        assert!(matches!(wrapped, PricingError::Curve(_)));
        assert!(wrapped.to_string().contains("2025-01-01"));
        assert!(wrapped.to_string().contains("2026-01-01"));
    }

    /// The single-curve case is not a special case.
    #[test]
    fn projection_falls_back_to_the_discount_curve() {
        let c = curve();
        let store = FixingStore::new();
        let fx = FxRates::new();
        let v = PricingView::<f64>::discounted_by(super::unresolved_collateral(), &c, &store, &fx);
        let at = d(2029, 1, 1);
        assert_eq!(
            v.projection().discount(at).expect("prices"),
            v.disc.discount(at).expect("prices")
        );
    }

    fn inflation() -> Inflation {
        Inflation::Piecewise(
            PiecewiseInflation::new(
                r(),
                &[(d(2027, 1, 1), 103.0), (d(2031, 1, 1), 115.0)],
                LevelInterpolation::Linear,
                DayCountFraction::Act365Fixed,
            )
            .expect("well formed"),
        )
    }
    fn survival() -> Survival {
        Survival::FlatHazard(
            FlatHazard::new(r(), 0.02, DayCountFraction::Act365Fixed).expect("well formed"),
        )
    }
    fn mismatch(e: PricingError) -> (usize, usize) {
        match e {
            PricingError::Curve(CurveError::ParameterCountMismatch { expected, given }) => {
                (expected, given)
            }
            other => panic!("expected a parameter-count refusal, got {other:?}"),
        }
    }

    /// One core behind three resolved types: a wrong parameter count is the
    /// same refusal for each family, naming what it expected and what it got.
    #[test]
    fn a_wrong_parameter_count_is_refused_the_same_way_for_every_family() {
        let (c, i, s) = (curve(), inflation(), survival());
        let none: [f64; 0] = [];
        assert_eq!(
            mismatch(ResolvedCurve::substituted(&c, &none).expect_err("refuses")),
            (c.parameter_count(), 0)
        );
        assert_eq!(
            mismatch(ResolvedInflation::substituted(&i, &none).expect_err("refuses")),
            (i.parameter_count(), 0)
        );
        assert_eq!(
            mismatch(ResolvedCredit::substituted(&s, &none, Some(0.4)).expect_err("refuses")),
            (s.parameter_count(), 0)
        );
    }

    /// The passive projection re-lifts the **stored** parameters, whichever
    /// family was substituted, and keeps what the resolved type added.
    #[test]
    fn the_passive_projection_re_lifts_the_stored_parameters() {
        let at = d(2029, 6, 1);
        let c = curve();
        let shifted: Vec<f64> = c.parameters().iter().map(|z| z * 2.0).collect();
        let substituted = ResolvedCurve::substituted(&c, &shifted).expect("lifts");
        let stored = ResolvedCurve::<f64>::lift(&c);
        assert_ne!(
            substituted.discount(at).expect("reads"),
            stored.discount(at).expect("reads")
        );
        assert_eq!(
            substituted.passive().discount(at).expect("reads"),
            stored.discount(at).expect("reads")
        );

        let i = inflation();
        let shifted: Vec<f64> = i.parameters().iter().map(|l| l * 1.1).collect();
        let substituted = ResolvedInflation::substituted(&i, &shifted).expect("lifts");
        let stored = ResolvedInflation::<f64>::lift(&i);
        assert_ne!(
            substituted.index_level(at).expect("reads"),
            stored.index_level(at).expect("reads")
        );
        assert_eq!(
            substituted.passive().index_level(at).expect("reads"),
            stored.index_level(at).expect("reads")
        );

        let s = survival();
        let shifted: Vec<f64> = s.parameters().iter().map(|h| h * 3.0).collect();
        let substituted = ResolvedCredit::substituted(&s, &shifted, Some(0.4)).expect("lifts");
        let stored = ResolvedCredit::<f64>::lift(&s, Some(0.4));
        assert_ne!(
            substituted.survival_probability(at).expect("reads"),
            stored.survival_probability(at).expect("reads")
        );
        let passive = substituted.passive();
        assert_eq!(
            passive.survival_probability(at).expect("reads"),
            stored.survival_probability(at).expect("reads")
        );
        assert_eq!(passive.recovery(), Some(0.4));
        assert!(std::ptr::eq(passive.storage(), std::ptr::from_ref(&s)));
    }
}
