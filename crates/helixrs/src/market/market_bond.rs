//! A bond on a market: resolved by any of its identifiers, with what its
//! readings need fetched from the market's own data source, and the price,
//! yield, spread and risk readings a desk takes from it.
//!
//! [`MarketContext::bond`] and [`MarketContext::bonds`] are the entry points.
//! What the market lacks is fetched in two steps, in a fixed order: the
//! statics of the securities it does not hold, so each bond's currency is
//! known, then in one fetch the discount curve of every currency it does not
//! hold together with the quote of every bond that has neither a quote nor a
//! pinned spread. The market a call is made on is a value and is not
//! changed; each [`MarketBond`] holds the market it built.
//!
//! Every reading equals the core function it wraps at the handle's price and
//! settlement. The price is the bound quote, read back through the market: the
//! value of the bullet discounted with the spread pinned under the security's
//! identifier, which [`with_bond_quote`](MarketContext::with_bond_quote) makes
//! equal to the quoted price at settlement whatever measure it was quoted in.
//!
//! A specification's issuer calls at a fixed clean price are read by the call
//! yields alone. The bond itself is the bullet to maturity, so the price, the
//! yield to maturity, the z-spread and the yield-space risk are the bullet's.
//!
//! The swap spreads are read against the bond's currency's reference swap
//! ([`REFERENCE_SWAPS`](crate::statics::templates::irs::REFERENCE_SWAPS)) or a
//! swap template a caller names. Resolving a bond fetches the projection curve
//! of its currency's reference index with its discount curve.

use std::sync::Arc;

use jiff::civil::Date;

use crate::instruments::AnyInstrument;
use crate::instruments::asset_swap::AssetSwap;
use crate::instruments::bonds::{
    CallYieldError, Callability, CallableBond, FixedRateBond, YieldSolveError, convexity, dv01,
    macaulay_duration, modified_duration, quoted_yield, yield_from_dirty_price, yield_moments,
};
use crate::market::bond_readings::{BondReadingError, z_spread};
use crate::market::context::{Priceable, PricingError, PricingRiskFactors};
use crate::market::frame::{Column, Records};
use crate::market::source::SnapshotError;
use crate::market::store::{LiftedMarket, MarketContext};
use crate::products::{swap_builder_on_template, swap_index_code};
use crate::statics::conventions::{Compounding, YieldBasis};
use crate::statics::securities::{BondMeasure, BondStatic, CallKind, CallPrice, PriceBasis};
use crate::statics::templates::AnyTemplate;
use crate::statics::templates::irs::reference_swap;
use crate::statics::templates::registry as template_registry;
use crate::statics::time::period::Period;

/// Why a bond on a market could not be resolved or read.
#[derive(Debug)]
#[non_exhaustive]
pub enum MarketBondError {
    /// The market has no date: a bond's price, settlement and readings are
    /// all taken at one.
    Undated,
    /// Fetching the statics, curves or quotes failed: every gap named, or the
    /// source's own failure.
    Fetch(SnapshotError),
    /// The market refused: a missing security or curve, a quote no spread
    /// reprices, a bond the builder refuses.
    Pricing(PricingError),
    /// No yield reprices the bond's price.
    Yield {
        /// The security's canonical identifier.
        id: String,
        /// Why the solve failed.
        error: YieldSolveError,
    },
    /// A yield to call was asked of a bond with no call after settlement.
    NoCall {
        /// The security's canonical identifier.
        id: String,
    },
    /// The yield to a call could not be read.
    CallYield {
        /// The security's canonical identifier.
        id: String,
        /// Why.
        error: CallYieldError,
    },
    /// A swap spread was read with no template, of a bond whose currency has
    /// no reference swap.
    NoReferenceSwap {
        /// The bond's currency.
        currency: String,
    },
    /// A swap spread named a code that is not a registered fixed-versus-
    /// floating swap template.
    UnknownTemplate {
        /// The code given.
        code: String,
    },
    /// An inflation-linked bond's index ratio needs a print the market does
    /// not hold.
    MissingFixing {
        /// The security's canonical identifier.
        id: String,
        /// The price index.
        index: String,
        /// The first of the month whose print is missing.
        month: Date,
    },
    /// A linker reading was asked of a nominal bond.
    NotLinked {
        /// The security's canonical identifier.
        id: String,
    },
}

impl std::fmt::Display for MarketBondError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MarketBondError::Undated => {
                f.write_str("a bond's readings need a dated market; this market has no date")
            }
            MarketBondError::Fetch(e) => e.fmt(f),
            MarketBondError::Pricing(e) => e.fmt(f),
            MarketBondError::Yield { id, error } => {
                write!(f, "security {id}: no yield reprices its price: {error:?}")
            }
            MarketBondError::NoCall { id } => {
                write!(f, "security {id}: the bond has no call after settlement")
            }
            MarketBondError::CallYield { id, error } => {
                write!(f, "security {id}: no yield to its call: {error:?}")
            }
            MarketBondError::NoReferenceSwap { currency } => write!(
                f,
                "currency {currency} has no reference swap; name a swap template to read a swap spread against"
            ),
            MarketBondError::UnknownTemplate { code } => write!(
                f,
                "{code} is not a registered fixed-versus-floating swap template"
            ),
            MarketBondError::MissingFixing { id, index, month } => write!(
                f,
                "security {id}: its index ratio needs the {index} print for {}, which the \
                 market does not hold",
                month.strftime("%Y-%m")
            ),
            MarketBondError::NotLinked { id } => {
                write!(f, "security {id}: the bond is not inflation-linked")
            }
        }
    }
}

impl std::error::Error for MarketBondError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Fetch(error) => Some(error),
            Self::Pricing(error) => Some(error),
            Self::Yield { error, .. } => Some(error),
            Self::CallYield { error, .. } => Some(error),
            _ => None,
        }
    }
}

impl From<SnapshotError> for MarketBondError {
    fn from(e: SnapshotError) -> Self {
        MarketBondError::Fetch(e)
    }
}

impl From<PricingError> for MarketBondError {
    fn from(e: PricingError) -> Self {
        MarketBondError::Pricing(e)
    }
}

impl From<BondReadingError> for MarketBondError {
    fn from(e: BondReadingError) -> Self {
        match e {
            BondReadingError::Pricing(p) => MarketBondError::Pricing(p),
            other => MarketBondError::Pricing(PricingError::MalformedDeclaration {
                product: "bond",
                detail: format!("{other:?}"),
            }),
        }
    }
}

impl MarketContext {
    /// The bond held, or fetchable, under `id` — an ISIN, a FIGI, a ticker or
    /// any alias — at this market's date, as [`bonds`](Self::bonds) resolves
    /// it. This market is unchanged; the handle holds the market it built.
    ///
    /// # Errors
    /// As [`bonds`](Self::bonds).
    pub fn bond(&self, id: &str) -> Result<MarketBond, MarketBondError> {
        let mut found = self.bonds(&[id])?;
        Ok(found.remove(0))
    }

    /// One handle per identifier, in the order asked. What this market lacks
    /// is fetched from its own data source in two calls at most, however many
    /// bonds are asked: the statics it does not hold, then one fetch of the
    /// discount curve of every currency it does not hold, the projection curve
    /// of each such currency's reference swap index it does not hold, and the
    /// quote of every bond with neither a quote nor a pinned spread. Where it
    /// holds everything, no source is called.
    ///
    /// # Errors
    /// [`MarketBondError::Undated`] on an undated market, before any call;
    /// [`MarketBondError::Fetch`] naming every unanswered identifier under
    /// the security family, or every unanswered curve and quote, at once;
    /// [`MarketBondError::Pricing`] where a quote binds no spread or a bond
    /// does not value.
    pub fn bonds<I: AsRef<str>>(&self, ids: &[I]) -> Result<Vec<MarketBond>, MarketBondError> {
        let as_of = self.as_of().ok_or(MarketBondError::Undated)?;
        let mut market = self.clone();

        let missing: Vec<(&str, &str)> = ids
            .iter()
            .map(AsRef::as_ref)
            .filter(|id| market.try_security(id).is_none())
            .map(|id| ("security", id))
            .collect();
        if !missing.is_empty() {
            market = market.fetch_keys(&missing)?;
        }

        let stats: Vec<BondStatic> = ids
            .iter()
            .map(|id| market.security(id.as_ref()))
            .collect::<Result<_, _>>()?;
        let mut keys: Vec<(&str, String)> = Vec::new();
        for stat in &stats {
            let curve = ("discount", stat.currency.clone());
            if !market.has(crate::market::store::MarketKind::Discount, &stat.currency)
                && !keys.contains(&curve)
            {
                keys.push(curve);
            }
            if let Some(index) = reference_index(&stat.currency) {
                let curve = ("projection", index);
                if !market.has(crate::market::store::MarketKind::Projection, &curve.1)
                    && !keys.contains(&curve)
                {
                    keys.push(curve);
                }
            }
        }
        // An inflation-linked bond's index ratio at settlement reads the
        // prints of its index the market does not yet hold.
        for stat in &stats {
            for key in linker_fixing_keys(stat, as_of) {
                if market.try_fixing(&key.0, key.1).is_none() {
                    let fixing = ("fixing", format!("{}@{}", key.0, key.1));
                    if !keys.contains(&fixing) {
                        keys.push(fixing);
                    }
                }
            }
        }
        for stat in &stats {
            let id = &stat.instrument_id;
            let quote = ("bond_quote", id.clone());
            if !market.has(crate::market::store::MarketKind::BondQuote, id)
                && !market.has(crate::market::store::MarketKind::SecuritySpread, id)
                && !keys.contains(&quote)
            {
                keys.push(quote);
            }
        }
        if !keys.is_empty() {
            market = market.fetch_keys(&keys)?;
        }

        // One market behind every handle, lifted once to price them all.
        let market = Arc::new(market);
        let lifted = market.lift::<f64>();
        stats
            .into_iter()
            .map(|stat| MarketBond::on(&market, &lifted, stat))
            .collect()
    }
}

/// The `(index, month)` prints an inflation-linked static's index ratio at
/// its settlement from `as_of` reads: the first of the month `lag_months`
/// back, and, interpolated, the next. None for a nominal bond, or one whose
/// real twin cannot be built.
fn linker_fixing_keys(stat: &BondStatic, as_of: Date) -> Vec<(String, Date)> {
    let Some(terms) = &stat.linker else {
        return Vec::new();
    };
    let Ok(bond) = FixedRateBond::from_static(stat) else {
        return Vec::new();
    };
    let settlement = bond.settlement_date(as_of);
    let first = crate::instruments::bonds::linker::lagged_month_start(settlement, terms.lag_months);
    let mut months = vec![(terms.index.clone(), first)];
    if terms.interpolation == crate::statics::indices::price::IndexInterpolation::Interpolated {
        months.push((
            terms.index.clone(),
            crate::instruments::bonds::linker::lagged_month_start(
                settlement,
                terms.lag_months.saturating_sub(1),
            ),
        ));
    }
    months
}

/// The swap a spread is read against: the template, its code and the index
/// its floating leg resets on.
struct Reference {
    code: String,
    template: AnyTemplate,
    index: String,
}

impl Reference {
    /// `template` when named, else `currency`'s reference swap.
    fn of(currency: &str, template: Option<&str>) -> Result<Self, MarketBondError> {
        let code = match template {
            Some(code) => code,
            None => reference_swap(currency).ok_or_else(|| MarketBondError::NoReferenceSwap {
                currency: currency.to_owned(),
            })?,
        };
        let unknown = || MarketBondError::UnknownTemplate {
            code: code.to_owned(),
        };
        let template = template_registry::lookup(code).ok_or_else(unknown)?;
        if !matches!(template, AnyTemplate::Ois(_) | AnyTemplate::Vanilla(_)) {
            return Err(unknown());
        }
        let index = swap_index_code(&template).ok_or_else(unknown)?;
        Ok(Reference {
            code: code.to_owned(),
            template,
            index,
        })
    }

    /// The swap's spot date for a trade on `as_of`: where a quoted swap
    /// starts.
    fn spot(&self, as_of: Date) -> Date {
        match &self.template {
            AnyTemplate::Ois(t) => t.effective_date(as_of),
            AnyTemplate::Vanilla(t) => t.effective_date(as_of),
            _ => unreachable!("a reference is a swap template"),
        }
    }

    /// How many times a year the fixed leg pays: the compounding its par
    /// rate is quoted on.
    fn fixed_per_year(&self) -> f64 {
        match &self.template {
            AnyTemplate::Ois(t) => t.fixed_frequency.periods_per_year(),
            AnyTemplate::Vanilla(t) => t.fixed_frequency.periods_per_year(),
            _ => unreachable!("a reference is a swap template"),
        }
    }

    /// How often the floating leg resets and pays.
    fn float_period(&self) -> Period {
        match &self.template {
            AnyTemplate::Ois(t) => t.fixed_frequency.to_period(),
            AnyTemplate::Vanilla(t) => t.float_frequency.to_period(),
            _ => unreachable!("a reference is a swap template"),
        }
    }
}

/// `rate`, compounded `per_year` times a year, restated on `basis`'s
/// compounding: the same growth over a year, with no change of day count.
fn restated(rate: f64, per_year: f64, basis: YieldBasis) -> f64 {
    let growth = (rate / per_year).ln_1p() * per_year;
    match basis.compounding {
        Compounding::Compounded => basis.per_year * (growth / basis.per_year).exp_m1(),
        Compounding::Continuous => growth,
        Compounding::Simple => rate,
    }
}

/// The index `currency`'s reference swap floats on, if it has one.
fn reference_index(currency: &str) -> Option<String> {
    Reference::of(currency, None).ok().map(|r| r.index)
}

/// One bond on one dated market: its specification, its bullet, the market
/// holding its curve and its quote, and the readings taken at the market's
/// date. Built by [`MarketContext::bond`] or [`MarketContext::bonds`].
#[derive(Clone, Debug)]
pub struct MarketBond {
    stat: BondStatic,
    bond: FixedRateBond,
    /// Shared by every handle of one [`MarketContext::bonds`] call.
    market: Arc<MarketContext>,
    as_of: Date,
    settlement: Date,
    dirty: f64,
}

impl MarketBond {
    /// The handle of `stat`'s bond on `market`, which holds its curve and
    /// its quote or pinned spread. `lifted` is `market`'s own lift.
    fn on(
        market: &Arc<MarketContext>,
        lifted: &LiftedMarket<f64>,
        stat: BondStatic,
    ) -> Result<Self, MarketBondError> {
        let as_of = market.as_of().ok_or(MarketBondError::Undated)?;
        let bond = FixedRateBond::from_security(&stat).map_err(|e| {
            MarketBondError::Pricing(PricingError::MalformedDeclaration {
                product: "bond",
                detail: e.to_string(),
            })
        })?;
        let settlement = bond.settlement_date(as_of);
        let keyed = AnyInstrument::Callable(Box::new(
            CallableBond::new(bond.clone(), Vec::new()).spread_by(stat.instrument_id.clone()),
        ));
        let view = market.view(lifted)?;
        let resolved = view.resolve(&keyed.risk_factors()?)?;
        let dirty = Priceable::npv(&keyed, &resolved)? * 100.0 / stat.face_amount;
        Ok(MarketBond {
            stat,
            bond,
            market: Arc::clone(market),
            as_of,
            settlement,
            dirty,
        })
    }

    /// The security's canonical identifier.
    #[must_use]
    pub fn identifier(&self) -> &str {
        &self.stat.instrument_id
    }

    /// The security's specification.
    #[must_use]
    pub fn spec(&self) -> &BondStatic {
        &self.stat
    }

    /// The bond: the bullet to maturity.
    #[must_use]
    pub fn bond(&self) -> &FixedRateBond {
        &self.bond
    }

    /// The market the readings are taken on: the one asked of, with
    /// whatever was fetched for this bond.
    #[must_use]
    pub fn market(&self) -> &MarketContext {
        &self.market
    }

    /// The market's date.
    #[must_use]
    pub fn as_of(&self) -> Date {
        self.as_of
    }

    /// The date a trade on the market's date settles on.
    #[must_use]
    pub fn settlement(&self) -> Date {
        self.settlement
    }

    /// An amount per 100 original face restated per 100 of the face alive
    /// at settlement, as the market quotes it; the identity for a bullet.
    fn per_current(&self, per_original: f64) -> f64 {
        self.bond
            .per_current_face(per_original, self.settlement)
            .unwrap_or(per_original)
    }

    /// The coupon accrued at settlement, per 100 of the face then alive.
    #[must_use]
    pub fn accrued(&self) -> f64 {
        self.per_current(self.bond.accrued(self.settlement))
    }

    /// The dirty price at settlement, per 100 of the face then alive: the
    /// quoting basis of a sinking-fund bond, and per 100 face for a bullet.
    #[must_use]
    pub fn dirty(&self) -> f64 {
        self.per_current(self.dirty)
    }

    /// The clean price at settlement, per 100 of the face then alive.
    #[must_use]
    pub fn clean(&self) -> f64 {
        self.dirty() - self.accrued()
    }

    /// An inflation-linked bond's index ratio at settlement: the reference
    /// index over the base index, the reference index the print
    /// [`LinkerTerms::lag_months`](crate::statics::securities::LinkerTerms)
    /// back, interpolated daily to the next where the bond interpolates. Its
    /// price, accrued and yield are real; times this ratio they are nominal.
    ///
    /// # Errors
    /// [`MarketBondError::NotLinked`] for a nominal bond;
    /// [`MarketBondError::MissingFixing`] naming the index and month of a
    /// print the market does not hold.
    pub fn index_ratio(&self) -> Result<f64, MarketBondError> {
        let terms = self
            .stat
            .linker
            .as_ref()
            .ok_or_else(|| MarketBondError::NotLinked {
                id: self.stat.instrument_id.clone(),
            })?;
        let print = |month: Date| {
            self.market.try_fixing(&terms.index, month).ok_or_else(|| {
                MarketBondError::MissingFixing {
                    id: self.stat.instrument_id.clone(),
                    index: terms.index.clone(),
                    month,
                }
            })
        };
        let first = crate::instruments::bonds::linker::lagged_month_start(
            self.settlement,
            terms.lag_months,
        );
        let mut reference = print(first)?;
        if terms.interpolation == crate::statics::indices::price::IndexInterpolation::Interpolated {
            let next = print(crate::instruments::bonds::linker::lagged_month_start(
                self.settlement,
                terms.lag_months.saturating_sub(1),
            ))?;
            let weight = f64::from(self.settlement.day() - 1)
                / crate::instruments::bonds::linker::days_in_month(self.settlement);
            reference += weight * (next - reference);
        }
        Ok(reference / terms.base_index)
    }

    /// An inflation-linked bond's dirty price in nominal terms: the real dirty
    /// price times the [`index_ratio`](Self::index_ratio).
    ///
    /// # Errors
    /// As [`index_ratio`](Self::index_ratio).
    pub fn nominal_dirty(&self) -> Result<f64, MarketBondError> {
        Ok(self.dirty() * self.index_ratio()?)
    }

    /// An inflation-linked bond's accrued interest in nominal terms: the real
    /// accrued times the [`index_ratio`](Self::index_ratio).
    ///
    /// # Errors
    /// As [`index_ratio`](Self::index_ratio).
    pub fn nominal_accrued(&self) -> Result<f64, MarketBondError> {
        Ok(self.accrued() * self.index_ratio()?)
    }

    fn basis(&self) -> YieldBasis {
        self.stat.quoted_yield_basis()
    }

    /// The yield to maturity, on the quote method of the security's
    /// calculation type where it states one that is not plain compounding (a
    /// bill's simple yield, the final-period rule of a Turkish or South
    /// African bond), and on the security's own quoted yield basis otherwise.
    /// For a bond with a switch to floating, the yield to the switch: the
    /// bond is read to it, so this equals [`yield_to_call`](Self::yield_to_call).
    /// The yield the street quotes is [`quoted_yield`](Self::quoted_yield).
    ///
    /// # Errors
    /// [`MarketBondError::Yield`] where no yield reprices the price.
    pub fn yield_to_maturity(&self) -> Result<f64, MarketBondError> {
        if self.bond.quote_method.is_none() {
            return self.basis_yield();
        }
        let kernel = self.bond.kernel_for(
            crate::statics::calc_methods::YieldQuoteConvention::Default,
            None,
        );
        let clean = self.dirty - self.bond.accrued(self.settlement);
        quoted_yield(&self.bond, clean, self.settlement, kernel).map_err(|error| {
            MarketBondError::Yield {
                id: self.stat.instrument_id.clone(),
                error,
            }
        })
    }

    /// The yield to maturity on the security's own quoted yield basis: the
    /// one compounding the risk readings and the swap spreads are taken on,
    /// whatever the calculation type quotes. It equals
    /// [`yield_to_maturity`](Self::yield_to_maturity) for every bond whose
    /// calculation type compounds.
    fn basis_yield(&self) -> Result<f64, MarketBondError> {
        yield_from_dirty_price(&self.bond, self.dirty, self.settlement, self.basis()).map_err(
            |error| MarketBondError::Yield {
                id: self.stat.instrument_id.clone(),
                error,
            },
        )
    }

    /// The yield the street quotes, on the security's own quoted yield basis:
    /// the yield to worst. For a bond with a call after settlement, the
    /// lowest yield over its calls and maturity; for a bond with none, the
    /// yield to maturity. The risk readings and the swap spreads stay at the
    /// yield to maturity.
    ///
    /// # Errors
    /// As [`yield_to_worst`](Self::yield_to_worst).
    pub fn quoted_yield(&self) -> Result<f64, MarketBondError> {
        Ok(self.yield_to_worst()?.1)
    }

    /// The flat continuous spread over the discount curve of the bond's
    /// currency at which its flows reprice its price — the spread its quote
    /// pinned.
    ///
    /// # Errors
    /// [`MarketBondError::Pricing`] where the spread does not solve.
    pub fn z_spread(&self) -> Result<f64, MarketBondError> {
        Ok(z_spread(
            &self.bond,
            &self.market,
            self.dirty,
            PriceBasis::Dirty,
            None,
        )?)
    }

    /// DV01 per 100 face at the yield to maturity.
    ///
    /// # Errors
    /// As [`yield_to_maturity`](Self::yield_to_maturity).
    pub fn dv01(&self) -> Result<f64, MarketBondError> {
        let y = self.basis_yield()?;
        Ok(dv01(&self.bond, y, self.settlement, self.basis()))
    }

    /// Modified duration at the yield to maturity.
    ///
    /// # Errors
    /// As [`yield_to_maturity`](Self::yield_to_maturity).
    pub fn modified_duration(&self) -> Result<f64, MarketBondError> {
        let y = self.basis_yield()?;
        Ok(modified_duration(
            &self.bond,
            y,
            self.settlement,
            self.basis(),
        ))
    }

    /// Macaulay duration at the yield to maturity.
    ///
    /// # Errors
    /// As [`yield_to_maturity`](Self::yield_to_maturity).
    pub fn macaulay_duration(&self) -> Result<f64, MarketBondError> {
        let y = self.basis_yield()?;
        Ok(macaulay_duration(
            &self.bond,
            y,
            self.settlement,
            self.basis(),
        ))
    }

    /// Convexity at the yield to maturity.
    ///
    /// # Errors
    /// As [`yield_to_maturity`](Self::yield_to_maturity).
    pub fn convexity(&self) -> Result<f64, MarketBondError> {
        let y = self.basis_yield()?;
        Ok(convexity(&self.bond, y, self.settlement, self.basis()))
    }

    /// The issuer calls at a fixed clean price falling after settlement.
    fn calls(&self) -> Vec<Callability> {
        self.stat
            .call_put_schedule
            .iter()
            .filter(|entry| entry.date > self.settlement)
            .filter_map(|entry| match (entry.kind, &entry.price) {
                (CallKind::Call, CallPrice::Clean(price)) => {
                    Some(Callability::call(entry.date, *price))
                }
                _ => None,
            })
            .collect()
    }

    /// The earliest call after settlement, or `None` for a bond with none.
    /// A bond with a switch to floating is callable at par on its switch,
    /// so its call date is the switch date where no earlier call remains.
    #[must_use]
    pub fn call_date(&self) -> Option<Date> {
        self.calls()
            .first()
            .map(|call| call.date)
            .or_else(|| self.switch_date())
    }

    /// The switch to floating's date, for a bond read to its switch.
    fn switch_date(&self) -> Option<Date> {
        self.stat
            .switch
            .as_ref()
            .map(|switch| switch.date)
            .filter(|date| *date > self.settlement)
    }

    /// The yield to the earliest call after settlement, on the security's
    /// own quoted yield basis.
    ///
    /// # Errors
    /// [`MarketBondError::NoCall`] for a bond with no call after settlement;
    /// [`MarketBondError::CallYield`] where the yield does not solve.
    pub fn yield_to_call(&self) -> Result<f64, MarketBondError> {
        let calls = self.calls();
        let Some(first) = calls.first().cloned() else {
            // The bond is the bullet to its switch, so the yield to the
            // switch is its yield.
            if self.switch_date().is_some() {
                return self.yield_to_maturity();
            }
            return Err(MarketBondError::NoCall {
                id: self.stat.instrument_id.clone(),
            });
        };
        CallableBond::new(self.bond.clone(), calls)
            .yield_to_call(self.dirty, &first, self.settlement, self.basis())
            .map_err(|error| MarketBondError::CallYield {
                id: self.stat.instrument_id.clone(),
                error,
            })
    }

    /// The lowest yield over maturity and every call after settlement, with
    /// the date reaching it. For a bond with no call, the yield to maturity
    /// dated on the maturity.
    ///
    /// # Errors
    /// [`MarketBondError::Yield`] where a scenario's yield does not solve.
    pub fn yield_to_worst(&self) -> Result<(Date, f64), MarketBondError> {
        let calls = self.calls();
        if calls.is_empty() {
            // The bond's own maturity: the switch, for a bond read to it.
            return Ok((self.bond.maturity(), self.yield_to_maturity()?));
        }
        CallableBond::new(self.bond.clone(), calls)
            .yield_to_worst(self.dirty, self.settlement, self.basis())
            .map_err(|error| MarketBondError::Yield {
                id: self.stat.instrument_id.clone(),
                error,
            })
    }

    /// The I-spread: the yield to maturity less the par rate of the reference
    /// swap from its spot date to the bond's maturity, priced on the handle's
    /// market. The swap starts on spot, as a quoted swap curve does, so no
    /// fixing before the market's date is needed. The par rate is first
    /// restated at the bond's yield frequency. For example, a semi-annual USD
    /// yield is set against the annual SOFR OIS rate restated semi-annually,
    /// `2 * ((1 + r)^(1/2) - 1)`. The day count is not converted. A
    /// continuous yield takes the rate's continuous equivalent, and a simple
    /// one the rate as quoted. The swap is `template` when named, else the
    /// reference swap of the bond's currency.
    ///
    /// Not [`i_spread`](crate::instruments::bonds::i_spread), which subtracts
    /// the swap curve's zero rate at maturity.
    ///
    /// # Errors
    /// [`MarketBondError::NoReferenceSwap`] or
    /// [`MarketBondError::UnknownTemplate`] for the swap;
    /// [`MarketBondError::Yield`] as the yield to maturity;
    /// [`MarketBondError::Pricing`] where the market cannot price the swap.
    pub fn i_spread(&self, template: Option<&str>) -> Result<f64, MarketBondError> {
        let par = self.restated_par(template)?;
        Ok(self.basis_yield()? - par)
    }

    /// The reference swap's par rate, restated at the bond's yield frequency:
    /// what the I-spread takes from the yield.
    fn restated_par(&self, template: Option<&str>) -> Result<f64, MarketBondError> {
        let reference = Reference::of(&self.stat.currency, template)?;
        let swap = swap_builder_on_template(
            reference.spot(self.as_of),
            self.bond.maturity(),
            &reference.template,
            &reference.index,
        )
        .map_err(PricingError::Curve)?
        .with_notional(1.0)
        .with_fixed_rate(0.0)
        .build()
        .map_err(PricingError::Curve)?;
        let par = swap.par_rate(&self.market)?;
        Ok(restated(par, reference.fixed_per_year(), self.basis()))
    }

    /// The par-par asset-swap spread of the bullet, bought at the handle's
    /// clean price plus the coupon accrued to the reference swap's spot date:
    /// the spread over that swap's floating index, reset at its floating
    /// frequency from the spot date to maturity, that values the package at
    /// zero on the handle's market. The bond's flows
    /// are discounted on the currency's discount curve, not at the z-spread.
    /// The swap is `template` when named, else the reference swap of the
    /// bond's currency.
    ///
    /// # Errors
    /// [`MarketBondError::NoReferenceSwap`] or
    /// [`MarketBondError::UnknownTemplate`] for the swap;
    /// [`MarketBondError::Pricing`] where the package cannot be built or
    /// the market cannot price it.
    pub fn asset_swap_spread(&self, template: Option<&str>) -> Result<f64, MarketBondError> {
        let reference = Reference::of(&self.stat.currency, template)?;
        let spot = reference.spot(self.as_of);
        let package = AssetSwap::new(
            CallableBond::new(self.bond.clone(), Vec::new()),
            spot,
            reference.index.clone(),
            reference.float_period(),
            100.0,
            self.dirty - self.bond.accrued(self.settlement) + self.bond.accrued(spot),
            0.0,
        )
        .map_err(|e| {
            MarketBondError::Pricing(PricingError::MalformedDeclaration {
                product: "asset swap",
                detail: format!("{} on {}: {e:?}", self.stat.instrument_id, reference.code),
            })
        })?;
        Ok(AnyInstrument::AssetSwap(Box::new(package)).par_spread(&self.market)?)
    }

    /// The same bond at `clean`: its market holding `clean` as the quote,
    /// and every reading taken from it. This handle is unchanged.
    ///
    /// # Errors
    /// [`MarketBondError::Pricing`] where no spread reprices `clean`.
    pub fn with_price(&self, clean: f64) -> Result<MarketBond, MarketBondError> {
        let market = MarketContext::clone(&self.market).with_bond_quote(
            &self.stat.instrument_id,
            clean,
            BondMeasure::CleanPrice,
        )?;
        let lifted = market.lift::<f64>();
        MarketBond::on(&Arc::new(market), &lifted, self.stat.clone())
    }

    /// Every reading as one table row: `id`, `as_of`, `settlement`, `clean`,
    /// `dirty`, `accrued` (the three prices per 100 of the face alive at
    /// settlement, so dirty is clean plus accrued), `yield` (the [quoted yield](Self::quoted_yield),
    /// to worst), `yield_to_maturity`, `z_spread`, `dv01`, `modified_duration`,
    /// `macaulay_duration`, `convexity`, `call_date`, `yield_to_call`,
    /// `worst_date`, `yield_to_worst`, `i_spread` and `asset_swap_spread`. A
    /// bond with no call has an empty `call_date` and a `yield_to_call` of
    /// NaN; a bond whose currency has no reference swap has both swap
    /// spreads NaN.
    ///
    /// # Errors
    /// As the readings it takes.
    pub fn readings(&self) -> Result<Records, MarketBondError> {
        readings(std::slice::from_ref(self))
    }
}

/// The readings of every bond in `bonds`, one row each, in order, as
/// [`MarketBond::readings`] spells a row.
///
/// # Errors
/// The first reading that fails.
pub fn readings(bonds: &[MarketBond]) -> Result<Records, MarketBondError> {
    let mut id = Vec::new();
    let mut as_of = Vec::new();
    let mut settlement = Vec::new();
    let mut clean = Vec::new();
    let mut dirty = Vec::new();
    let mut accrued = Vec::new();
    let mut yields = Vec::new();
    let mut to_maturity = Vec::new();
    let mut z = Vec::new();
    let mut dv = Vec::new();
    let mut modified = Vec::new();
    let mut macaulay = Vec::new();
    let mut convex = Vec::new();
    let mut call_date = Vec::new();
    let mut to_call = Vec::new();
    let mut worst_date = Vec::new();
    let mut worst = Vec::new();
    let mut i = Vec::new();
    let mut asw = Vec::new();
    for bond in bonds {
        id.push(bond.identifier().to_owned());
        as_of.push(Some(bond.as_of));
        settlement.push(Some(bond.settlement));
        clean.push(bond.clean());
        dirty.push(bond.dirty());
        accrued.push(bond.accrued());
        // Each yield is solved once and every reading taken at it. A bond
        // with no call reads its yield to maturity as its yield to worst.
        let called = !bond.calls().is_empty();
        let ((date, y_worst), y_maturity) = if called {
            (bond.yield_to_worst()?, bond.yield_to_maturity()?)
        } else {
            let y = bond.yield_to_maturity()?;
            ((bond.bond.maturity(), y), y)
        };
        yields.push(y_worst);
        to_maturity.push(y_maturity);
        z.push(bond.z_spread()?);
        let y = if bond.bond.quote_method.is_none() {
            y_maturity
        } else {
            bond.basis_yield()?
        };
        let moments = yield_moments(&bond.bond, y, bond.settlement, bond.basis());
        dv.push(moments.dv01());
        modified.push(moments.modified_duration());
        macaulay.push(macaulay_duration(
            &bond.bond,
            y,
            bond.settlement,
            bond.basis(),
        ));
        convex.push(moments.convexity());
        let call = bond.call_date();
        call_date.push(call);
        to_call.push(match call {
            Some(_) if called => bond.yield_to_call()?,
            // Its call is its switch to floating, which it is read to.
            Some(_) => y_maturity,
            None => f64::NAN,
        });
        worst_date.push(Some(date));
        worst.push(y_worst);
        let referenced = reference_swap(&bond.stat.currency).is_some();
        i.push(if referenced {
            y - bond.restated_par(None)?
        } else {
            f64::NAN
        });
        asw.push(if referenced {
            bond.asset_swap_spread(None)?
        } else {
            f64::NAN
        });
    }
    Ok(Records::new(vec![
        ("id", Column::Text(id)),
        ("as_of", Column::Date(as_of)),
        ("settlement", Column::Date(settlement)),
        ("clean", Column::Number(clean)),
        ("dirty", Column::Number(dirty)),
        ("accrued", Column::Number(accrued)),
        ("yield", Column::Number(yields)),
        ("yield_to_maturity", Column::Number(to_maturity)),
        ("z_spread", Column::Number(z)),
        ("dv01", Column::Number(dv)),
        ("modified_duration", Column::Number(modified)),
        ("macaulay_duration", Column::Number(macaulay)),
        ("convexity", Column::Number(convex)),
        ("call_date", Column::Date(call_date)),
        ("yield_to_call", Column::Number(to_call)),
        ("worst_date", Column::Date(worst_date)),
        ("yield_to_worst", Column::Number(worst)),
        ("i_spread", Column::Number(i)),
        ("asset_swap_spread", Column::Number(asw)),
    ]))
}

#[cfg(test)]
mod reference_tests {
    use super::{MarketBondError, Reference};

    #[test]
    fn a_currency_reads_its_default() {
        let eur = Reference::of("EUR", None).unwrap();
        assert_eq!(eur.code, "EUR-EURIBOR-6M-IRS");
        assert_eq!(eur.index, "EUR-EURIBOR-6M");
        assert_eq!(Reference::of("USD", None).unwrap().index, "USD-SOFR");
    }

    #[test]
    fn a_named_template_overrides_the_default() {
        let named = Reference::of("EUR", Some("EUR-EURIBOR-3M-IRS")).unwrap();
        assert_eq!(named.code, "EUR-EURIBOR-3M-IRS");
        assert_eq!(named.index, "EUR-EURIBOR-3M");
    }

    #[test]
    fn an_unknown_template_is_named() {
        for code in ["EUR-NOPE-IRS", "EUR-EURIBOR-3M-ZCS"] {
            match Reference::of("EUR", Some(code)) {
                Err(MarketBondError::UnknownTemplate { code: named }) => assert_eq!(named, code),
                other => panic!("{code}: {:?}", other.map(|r| r.code)),
            }
        }
    }

    #[test]
    fn a_currency_with_no_reference_is_named() {
        match Reference::of("GBP", None) {
            Err(e @ MarketBondError::NoReferenceSwap { .. }) => {
                assert!(e.to_string().contains("GBP"), "{e}");
            }
            other => panic!("{:?}", other.map(|r| r.code)),
        }
    }
}
