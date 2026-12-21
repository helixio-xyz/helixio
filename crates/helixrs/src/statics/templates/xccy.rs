//! Cross-currency swap templates — the `xccy` group.
//!
//! Cross-currency swaps differ structurally from single-currency swaps along
//! four axes: per-leg currency, per-leg calendar (often joint), per-leg roll
//! direction, and a swap-level notional-exchange shape. These do not fit the
//! single-currency [`super::SwapTemplate`], so the group carries its own
//! value-type bundle. Currencies are ISO 4217 codes (as on
//! [`crate::statics::indices::OvernightIndex`]), keeping `statics` free of any
//! `market` dependency.
//!
//! An MTM-resetting template says only that a notional resets
//! ([`NotionalExchange::Mtm`]); the swap built from it carries the dates.

use std::sync::Arc;

use super::nds::FxSource;
use super::{AnyTemplate, TemplateEntry};
use crate::statics::calendars::{Calendar, center};
use crate::statics::conventions::{BusinessDayConvention, DateGenerationRule, Frequency};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::indices::{AnyIndex, OvernightIndex, registry as index_registry};
use crate::statics::time::period::{Period, PeriodUnit};

/// OIS-leg spread-compounding mode. `ExclSprd` adds the spread after compounding
/// the daily index; `InclSprd` folds it into each daily step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AccretionMode {
    /// Spread added after compounding.
    ExclSprd,
    /// Spread folded into each daily compounding step.
    InclSprd,
}

/// The window an IBOR leg's coupon reads its index over.
///
/// A term index quotes a rate for its own tenor from its value date, and a
/// coupon whose accrual period is a different length can read either that
/// rate or the forward over its own period. Where the period's end is rolled
/// past a month end the two differ: a quarter to Saturday 31 October rolled
/// Following accrues to 2 November, while the index's quarter ends Friday
/// 30 October.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum IborProjection {
    /// The index's own tenor from each period's start: the rate the index
    /// fixes at. The registered templates' reading.
    #[default]
    IndexTenor,
    /// The forward over each coupon's own accrual period: a par coupon.
    AccrualPeriod,
}

crate::core::vocabulary::impl_vocabulary! {
    IborProjection, "IBOR projection";
    IndexTenor    => "index_tenor", ["index"];
    AccrualPeriod => "accrual_period", ["accrual", "par"];
}

/// Per-leg rate-projection mechanism. Orthogonal to the swap-level [`CouponMode`].
///
/// The suffix stays because the bare noun
/// `XccyLeg` is already taken by the leg dispatch union.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum XccyLegKind {
    /// Fixed-rate leg.
    Fixed,
    /// Overnight-index-compounded (OIS) leg; structurally In-Arrears.
    OvernightCompounded {
        /// Spread-compounding mode.
        accretion_mode: AccretionMode,
    },
    /// Term-IBOR-projected leg, fixing in advance.
    IborProjected,
}

/// Coupon-payment shape: periodic coupons vs a single payment at maturity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CouponMode {
    /// Coupons at each schedule period boundary.
    Standard,
    /// A single payment at maturity (the paired leg's frequency should be
    /// [`Frequency::Once`]).
    Zero,
}

/// Deliverable vs non-deliverable.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Deliverability {
    /// Both legs settle in their own currency (principal physically exchanged).
    Deliverable,
    /// Every leg not in `settlement` settles in it — each coupon and exchange
    /// converted at an FX fixing its [`LegFx`] dates (an opted-in initial
    /// exchange at the deal rate) — and a leg in `settlement` carries no
    /// source: a non-deliverable cross-currency swap.
    NonDeliverable {
        /// The currency every payment is made in (ISO 4217 code).
        settlement: String,
        /// What a converting leg's coupon fixing is dated from. Exchanges
        /// always fix the lag before they pay.
        coupon_anchor: FixingAnchor,
    },
}

/// Where a non-deliverable leg's FX fixing comes from: a source, as an NDS row
/// names one, and an optional fixing calendar overriding the source's — BRL
/// fixes on Brazil and New York days where its NDF template names Brazil
/// alone.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LegFx {
    /// The NDF template that dates the fixing, or terms stated.
    pub source: FxSource,
    /// The fixing calendar, overriding the source's.
    pub fixing_centers: Option<&'static str>,
}

/// What a non-deliverable coupon's FX fixing is dated from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FixingAnchor {
    /// The lag before the payment date, for value on it — an NDS's coupons.
    PaymentDate,
    /// The lag before the period end, for value on it, paid after — an NDCCS
    /// coupon under EMTA-ISDA MP8 (4 Jan 2022).
    PeriodEnd,
}

/// Which template leg carries the quoted spread / rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum XccyLegSide {
    /// First leg.
    Leg1,
    /// Second leg.
    Leg2,
}

crate::core::vocabulary::impl_vocabulary! {
    XccyLegSide, "cross-currency leg";
    Leg1 => "leg1", ["first"];
    Leg2 => "leg2", ["second"];
}

/// Notional-exchange shape.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum NotionalExchange {
    /// Principal exchanged at start and re-exchanged at maturity.
    AtStartAndEnd,
    /// Principal exchanged at maturity alone — a non-deliverable
    /// cross-currency swap's market default.
    AtEnd,
    /// Mark-to-market resetting notional: the swap built from the template
    /// resets at each period boundary of its schedule.
    Mtm,
}

/// Per-leg conventions for a cross-currency swap leg.
#[derive(Clone)]
pub struct XccyLegTemplate {
    /// Leg currency (ISO 4217 code).
    pub currency: String,
    /// Leg calendar (often a joint calendar).
    pub calendar: Arc<dyn Calendar>,
    /// Leg day-count.
    pub day_count: DayCountFraction,
    /// Coupon frequency ([`Frequency::Once`] for the zero-coupon case).
    pub frequency: Frequency,
    /// Business-day convention.
    pub business_day_convention: BusinessDayConvention,
    /// Per-leg end-of-month rule (can differ between legs).
    pub end_of_month: bool,
    /// Schedule date-generation direction.
    pub date_generation: DateGenerationRule,
    /// Payment delay applied to this leg's coupon payment dates.
    ///
    /// The quoted OIS convention includes a one-business-day rate cut-off.
    /// On overnight legs this is a lockout, which the engine does not apply.
    pub pay_delay: Period,
    /// Per-leg rate-projection mechanism.
    pub kind: XccyLegKind,
    /// The projection key the leg's coupons reset against, by registry code
    /// (`"USD-SOFR"`, `"EUR-EURIBOR-3M"`); empty on a fixed leg, which
    /// projects nothing.
    pub index_code: String,
    /// The index itself where the leg was stated on a value — a
    /// constructed index the registry never carried — and `None` where
    /// `index_code` names the registry. A swap built on the leg reads this
    /// first.
    pub index: Option<AnyIndex>,
    /// The window an IBOR coupon reads its index over; ignored on an
    /// overnight or fixed leg.
    pub projection: IborProjection,
    /// Where this leg's FX fixing comes from, on a non-deliverable template
    /// whose settlement currency is not this leg's; `None` otherwise.
    pub fx: Option<LegFx>,
}

/// Collateral (CSA) specification: collateral currency + its overnight index.
///
/// This is the CSA *definition* used by cross-currency templates — distinct from
/// [`market::context::CollateralSpec`](crate::market::context::CollateralSpec), which
/// is the discount-curve *key* `{cashflow_ccy, collateral_ccy}`.
#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CsaSpec {
    /// Collateral currency (ISO 4217 code).
    pub currency: String,
    /// Overnight index of the collateral CSA.
    pub overnight_index: OvernightIndex,
}

impl CsaSpec {
    /// A CSA collateralised against the overnight index named by
    /// `overnight_index_code` (e.g. `"USD-SOFR"`, `"EUR-ESTR"`). The collateral
    /// currency is the index's currency — an overnight index is currency-specific,
    /// so `"USD-SOFR"` yields USD collateral. Panics if the code names no known
    /// overnight index; the codes are reference data validated at the edge.
    pub fn new(overnight_index_code: &str) -> Self {
        let overnight_index = resolve_overnight(overnight_index_code);
        CsaSpec {
            currency: overnight_index.currency.clone(),
            overnight_index,
        }
    }

    /// USD/SOFR collateral — the dominant CSA for cross-currency basis swaps.
    pub fn usd_sofr() -> Self {
        CsaSpec {
            currency: "USD".to_string(),
            overnight_index: resolve_overnight("USD-SOFR"),
        }
    }

    /// EUR/ESTR collateral.
    pub fn eur_estr() -> Self {
        CsaSpec {
            currency: "EUR".to_string(),
            overnight_index: resolve_overnight("EUR-ESTR"),
        }
    }
}

/// Why a customised cross-currency template could not be built.
///
/// Raised where the template is built, not where it is priced: a template
/// that cannot be priced is refused next to its cause.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum XccyTemplateError {
    /// The code names no registered index.
    UnknownIndex {
        /// The code as given.
        code: String,
    },
    /// The index is registered but is neither an overnight nor an IBOR index,
    /// so a leg cannot project on it.
    NotARateIndex {
        /// The code as given.
        code: String,
    },
    /// A collateral must be an overnight index: a CSA pays its overnight rate.
    NotOvernight {
        /// The code as given.
        code: String,
    },
    /// The index's tenor is not one a leg can pay on.
    UnsupportedTenor {
        /// The code as given.
        code: String,
    },
    /// A cross-currency swap's two legs must be in different currencies.
    OneCurrency {
        /// The currency both legs are in.
        currency: String,
    },
    /// A leg was stated by a code that is neither an index nor a currency.
    NotALeg {
        /// The code as given.
        code: String,
    },
    /// A resetting notional is exchanged at every reset, so the initial
    /// exchange is not the template's to switch.
    InitialExchangeOnResetting,
    /// A deliverable template has no settlement currency to change.
    Deliverable {
        /// The template's name.
        template: String,
    },
    /// The template's family settles in its own currency.
    NoSettlement {
        /// Its family.
        family: &'static str,
    },
    /// The template is not a cross-currency one.
    NotCrossCurrency {
        /// Its family.
        family: &'static str,
    },
    /// A CSA argument is neither a collateral currency nor an overnight index.
    NotACsa {
        /// The argument as given.
        given: String,
    },
    /// A CSA was named by a currency that ships no own-collateral recipe on
    /// an overnight index, so there is no default index to read it as.
    NoDefaultCsa {
        /// The currency as given.
        currency: String,
    },
}

impl std::fmt::Display for XccyTemplateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownIndex { code } => write!(f, "no index is registered as {code:?}"),
            Self::NotARateIndex { code } => write!(
                f,
                "{code:?} is not an overnight or IBOR index, so a cross-currency leg cannot project on it"
            ),
            Self::NotACsa { given } => write!(
                f,
                "a CSA is a collateral currency such as \"EUR\" or an overnight index such as \
                 \"EUR-ESTR\", not {given:?}"
            ),
            Self::NoDefaultCsa { currency } => write!(
                f,
                "{currency} has no default CSA: no shipped {currency} curve calibrates on an \
                 overnight index, so name the CSA by its overnight index code"
            ),
            Self::NotOvernight { code } => write!(
                f,
                "{code:?} is not an overnight index, and a collateral pays an overnight rate"
            ),
            Self::UnsupportedTenor { code } => write!(
                f,
                "{code:?} has a tenor no cross-currency leg pays on; state the frequency instead"
            ),
            Self::NotALeg { code } => write!(
                f,
                "no index is registered as {code:?} and it is not a currency; a leg is an Index value, a registry code or a currency code"
            ),
            Self::OneCurrency { currency } => write!(
                f,
                "both legs are in {currency}; a cross-currency swap needs two currencies"
            ),
            Self::InitialExchangeOnResetting => write!(
                f,
                "a resetting notional is exchanged at every reset; its initial exchange cannot be switched"
            ),
            Self::Deliverable { template } => write!(
                f,
                "{template} is deliverable: each leg pays in its own currency, so it has no settlement currency to change"
            ),
            Self::NoSettlement { family } => write!(
                f,
                "a {family} template pays in its own currency; only an NDS or a non-deliverable cross-currency template takes a settlement currency"
            ),
            Self::NotCrossCurrency { family } => write!(
                f,
                "a {family} template exchanges no cross-currency notional"
            ),
        }
    }
}

impl std::error::Error for XccyTemplateError {}

/// The coupon frequency an IBOR index's tenor pays at.
fn frequency_of(tenor: Period) -> Option<Frequency> {
    match tenor.in_months()? {
        1 => Some(Frequency::Monthly),
        2 => Some(Frequency::BiMonthly),
        3 => Some(Frequency::Quarterly),
        6 => Some(Frequency::SemiAnnual),
        12 => Some(Frequency::Annual),
        _ => None,
    }
}

impl XccyLegTemplate {
    /// A floating leg on the registered index `index_code`, in its currency
    /// and on its conventions.
    ///
    /// An overnight index gives a compounded leg: quarterly, Modified
    /// Following, end of month, backward, paying two days late, on the
    /// index's day count and fixing calendar. An IBOR index gives a term leg
    /// paying at its own tenor, on its day count, calendar, business-day
    /// convention, end-of-month rule and fixing lag, with no payment delay.
    /// Every one of these can be overridden afterwards.
    ///
    /// # Errors
    /// [`XccyTemplateError`] for a code no registry entry carries, an index
    /// that is neither overnight nor IBOR, or an IBOR tenor no leg pays on.
    pub fn on_index(index_code: &str) -> Result<Self, XccyTemplateError> {
        match index_registry::lookup(index_code) {
            Some(index) => Self::on(index, index_code),
            None => Err(XccyTemplateError::UnknownIndex {
                code: index_code.to_string(),
            }),
        }
    }

    /// A fixed leg in `currency`: annual, ACT/365.FIXED, Modified Following
    /// with end-of-month on the currency's settlement centre, generated
    /// backward, paying on the period end. Refine it with the builders.
    ///
    /// # Errors
    /// [`XccyTemplateError::NotALeg`] if `currency` is not a currency with a
    /// settlement centre.
    pub fn fixed(currency: &str) -> Result<Self, XccyTemplateError> {
        let code = currency.trim().to_ascii_uppercase();
        let centre = code
            .parse::<crate::statics::money::Currency>()
            .ok()
            .and_then(|c| c.settlement_center())
            .ok_or_else(|| XccyTemplateError::NotALeg {
                code: currency.to_string(),
            })?;
        Ok(fixed_leg(
            &code,
            DayCountFraction::Act365Fixed,
            centre.code(),
            Frequency::Annual,
            true,
            0,
        ))
    }

    /// A floating leg on `index` itself, keyed under `code`: as
    /// [`XccyLegTemplate::on_index`], for an index the caller holds as a
    /// value — one the registry may never have carried.
    ///
    /// # Errors
    /// [`XccyTemplateError`] for an index that is neither overnight nor
    /// IBOR, or an IBOR tenor no leg pays on.
    pub fn on(index: AnyIndex, code: &str) -> Result<Self, XccyTemplateError> {
        let leg = match &index {
            AnyIndex::Overnight(overnight) => XccyLegTemplate {
                currency: overnight.currency.clone(),
                index_code: code.to_string(),
                index: None,
                projection: IborProjection::IndexTenor,
                fx: None,
                calendar: Arc::clone(&overnight.fixing_calendar),
                day_count: overnight.day_count,
                frequency: Frequency::Quarterly,
                business_day_convention: BusinessDayConvention::ModifiedFollowing,
                end_of_month: true,
                date_generation: DateGenerationRule::Backward,
                pay_delay: days(2),
                kind: XccyLegKind::OvernightCompounded {
                    accretion_mode: AccretionMode::ExclSprd,
                },
            },
            AnyIndex::Ibor(ibor) => XccyLegTemplate {
                currency: ibor.currency.clone(),
                index_code: code.to_string(),
                index: None,
                projection: IborProjection::IndexTenor,
                fx: None,
                calendar: Arc::clone(&ibor.fixing_calendar),
                day_count: ibor.day_count,
                frequency: frequency_of(ibor.tenor).ok_or_else(|| {
                    XccyTemplateError::UnsupportedTenor {
                        code: code.to_string(),
                    }
                })?,
                business_day_convention: ibor.business_day_convention,
                end_of_month: ibor.end_of_month,
                date_generation: DateGenerationRule::Backward,
                pay_delay: days(0),
                kind: XccyLegKind::IborProjected,
            },
            _ => {
                return Err(XccyTemplateError::NotARateIndex {
                    code: code.to_string(),
                });
            }
        };
        Ok(XccyLegTemplate {
            index: Some(index),
            ..leg
        })
    }

    /// This leg projecting on the registered `index_code` instead, its kind
    /// and currency taken from the new index and every other convention
    /// kept.
    ///
    /// The kind follows the index, so a leg cannot name an overnight index
    /// and project it as a term rate. A payment delay or fixing lag the old
    /// kind implied is not carried across: override it after if it matters.
    ///
    /// # Errors
    /// As [`XccyLegTemplate::on_index`].
    pub fn with_index(self, index_code: &str) -> Result<Self, XccyTemplateError> {
        match index_registry::lookup(index_code) {
            Some(index) => self.with(index, index_code),
            None => Err(XccyTemplateError::UnknownIndex {
                code: index_code.to_string(),
            }),
        }
    }

    /// This leg projecting on `index` itself, keyed under `code`, as
    /// [`XccyLegTemplate::with_index`].
    ///
    /// # Errors
    /// As [`XccyLegTemplate::on`].
    pub fn with(self, index: AnyIndex, code: &str) -> Result<Self, XccyTemplateError> {
        let fresh = Self::on(index, code)?;
        // A source names its currency's fixing: it does not survive a change
        // of currency.
        let fx = if fresh.currency == self.currency {
            self.fx.clone()
        } else {
            None
        };
        Ok(XccyLegTemplate {
            currency: fresh.currency,
            index_code: fresh.index_code,
            index: fresh.index,
            kind: fresh.kind,
            fx,
            ..self
        })
    }

    /// This leg paying at `frequency`.
    #[must_use]
    pub fn with_frequency(mut self, frequency: Frequency) -> Self {
        self.frequency = frequency;
        self
    }

    /// This leg accruing on `day_count`.
    #[must_use]
    pub fn with_day_count(mut self, day_count: DayCountFraction) -> Self {
        self.day_count = day_count;
        self
    }

    /// This leg's schedule and payments on `calendar`.
    #[must_use]
    pub fn with_calendar(mut self, calendar: Arc<dyn Calendar>) -> Self {
        self.calendar = calendar;
        self
    }

    /// This leg's schedule rolled under `convention`.
    #[must_use]
    pub fn with_business_day_convention(mut self, convention: BusinessDayConvention) -> Self {
        self.business_day_convention = convention;
        self
    }

    /// This leg with its end-of-month rule set.
    #[must_use]
    pub fn with_end_of_month(mut self, end_of_month: bool) -> Self {
        self.end_of_month = end_of_month;
        self
    }

    /// This leg's schedule generated in `rule`'s direction.
    #[must_use]
    pub fn with_date_generation(mut self, rule: DateGenerationRule) -> Self {
        self.date_generation = rule;
        self
    }

    /// This leg paying `days` business days after each period ends.
    #[must_use]
    pub fn with_pay_delay(mut self, days_late: i32) -> Self {
        self.pay_delay = days(days_late);
        self
    }

    /// This leg's IBOR coupons reading their index over `projection`.
    #[must_use]
    pub fn with_projection(mut self, projection: IborProjection) -> Self {
        self.projection = projection;
        self
    }
}

impl CsaSpec {
    /// A CSA paying the overnight index `overnight_index_code`, refusing a
    /// code that names none rather than panicking as [`CsaSpec::new`] does
    /// on reference data.
    ///
    /// # Errors
    /// [`XccyTemplateError::UnknownIndex`] or
    /// [`XccyTemplateError::NotOvernight`].
    pub fn on(overnight_index_code: &str) -> Result<Self, XccyTemplateError> {
        match index_registry::lookup(overnight_index_code) {
            Some(AnyIndex::Overnight(index)) => Ok(CsaSpec {
                currency: index.currency.clone(),
                overnight_index: index,
            }),
            Some(_) => Err(XccyTemplateError::NotOvernight {
                code: overnight_index_code.to_string(),
            }),
            None => Err(XccyTemplateError::UnknownIndex {
                code: overnight_index_code.to_string(),
            }),
        }
    }

    /// The collateral currency a CSA argument names, read by its shape: three
    /// letters are a currency, a code with a `-` an overnight index, which
    /// names its currency. What a trade's discount key needs, so a currency
    /// with no default index still serves.
    ///
    /// # Errors
    /// [`XccyTemplateError::NotACsa`] for anything else, and [`on`](Self::on)'s
    /// refusals for an index code that names no overnight index.
    pub fn currency_of(csa: &str) -> Result<crate::statics::money::Currency, XccyTemplateError> {
        if csa.contains('-') {
            let spec = Self::on(csa)?;
            return spec
                .currency
                .parse()
                .map_err(|_| XccyTemplateError::NotACsa {
                    given: csa.to_owned(),
                });
        }
        Self::currency_code(csa)
    }

    /// The CSA a CSA argument names: an overnight index (`"EUR-ESTR"`), or a
    /// collateral currency (`"EUR"`) read as its default index
    /// ([`for_currency`](Self::for_currency)).
    ///
    /// # Errors
    /// As [`currency_of`](Self::currency_of), and
    /// [`XccyTemplateError::NoDefaultCsa`] for a currency with no default.
    pub fn named(csa: &str) -> Result<Self, XccyTemplateError> {
        if csa.contains('-') {
            return Self::on(csa);
        }
        Self::for_currency(Self::currency_code(csa)?)
    }

    fn currency_code(csa: &str) -> Result<crate::statics::money::Currency, XccyTemplateError> {
        let refused = || XccyTemplateError::NotACsa {
            given: csa.to_owned(),
        };
        if csa.len() != 3 {
            return Err(refused());
        }
        csa.parse().map_err(|_| refused())
    }

    /// The CSA a currency names on its own: posting `currency` and paying the
    /// overnight index its shipped own-collateral curve calibrates on — read
    /// from that recipe, so it cannot drift from it.
    ///
    /// # Errors
    /// [`XccyTemplateError::NoDefaultCsa`] where no shipped `currency` recipe
    /// calibrates on an overnight index.
    pub fn for_currency(
        currency: crate::statics::money::Currency,
    ) -> Result<Self, XccyTemplateError> {
        let recipe = crate::statics::recipes::recipe_for(
            &crate::statics::collateral::CollateralSpec::Currency(currency),
        );
        recipe
            .iter()
            .flat_map(|r| r.discount().iter())
            .find_map(
                |segment| match super::registry::lookup(&segment.template)? {
                    AnyTemplate::Ois(t) => {
                        index_registry::index_codes()
                            .into_iter()
                            .find_map(|(_, _, code)| match index_registry::lookup(code)? {
                                AnyIndex::Overnight(i)
                                    if i.name == t.index.name && i.currency == t.index.currency =>
                                {
                                    Some(CsaSpec {
                                        currency: i.currency.clone(),
                                        overnight_index: i,
                                    })
                                }
                                _ => None,
                            })
                    }
                    _ => None,
                },
            )
            .ok_or_else(|| XccyTemplateError::NoDefaultCsa {
                currency: currency.code().to_owned(),
            })
    }
}

impl XccySwapTemplate {
    /// A cross-currency template of the caller's own: `leg1` against `leg2`,
    /// collateralised under `collateral`, the spread quoted on `leg1`, both
    /// notionals exchanged at start and end, spot two days out.
    ///
    /// It never enters the registry, which states market conventions; it
    /// carries `name` so a refusal or a report can say which it is. Override
    /// the quoted leg, the resetting leg, the collateral or the spot lag
    /// with the builders.
    ///
    /// # Errors
    /// [`XccyTemplateError::OneCurrency`] if both legs are in one currency.
    pub fn custom(
        name: impl Into<String>,
        leg1: XccyLegTemplate,
        leg2: XccyLegTemplate,
        collateral: CsaSpec,
    ) -> Result<Self, XccyTemplateError> {
        if leg1.currency == leg2.currency {
            return Err(XccyTemplateError::OneCurrency {
                currency: leg1.currency,
            });
        }
        Ok(XccySwapTemplate {
            name: name.into(),
            leg1,
            leg2,
            spot_lag: days(2),
            notional_exchange: NotionalExchange::AtStartAndEnd,
            coupon_mode: CouponMode::Standard,
            deliverability: Deliverability::Deliverable,
            fx_index: None,
            collateral,
            quoted_spread_leg: XccyLegSide::Leg1,
        })
    }

    /// The leg on `side`.
    #[must_use]
    pub fn leg(&self, side: XccyLegSide) -> &XccyLegTemplate {
        match side {
            XccyLegSide::Leg1 => &self.leg1,
            XccyLegSide::Leg2 => &self.leg2,
        }
    }

    /// The side whose leg is in `currency`, if either is.
    #[must_use]
    pub fn side_in(&self, currency: &str) -> Option<XccyLegSide> {
        if self.leg1.currency == currency {
            Some(XccyLegSide::Leg1)
        } else if self.leg2.currency == currency {
            Some(XccyLegSide::Leg2)
        } else {
            None
        }
    }

    /// This template with `leg` on `side`.
    ///
    /// A resetting template keeps resetting the leg on the side it did, so a
    /// replaced leg in another currency moves the variable notional with it.
    ///
    /// # Errors
    /// [`XccyTemplateError::OneCurrency`] if the new leg is in the other
    /// leg's currency.
    pub fn with_leg(
        mut self,
        side: XccyLegSide,
        leg: XccyLegTemplate,
    ) -> Result<Self, XccyTemplateError> {
        let resetting = self.resetting_leg();
        let other = match side {
            XccyLegSide::Leg1 => &self.leg2,
            XccyLegSide::Leg2 => &self.leg1,
        };
        if other.currency == leg.currency {
            return Err(XccyTemplateError::OneCurrency {
                currency: leg.currency,
            });
        }
        match side {
            XccyLegSide::Leg1 => self.leg1 = leg,
            XccyLegSide::Leg2 => self.leg2 = leg,
        }
        Ok(self.with_resetting_leg(resetting))
    }

    /// This template quoting its spread on `side`.
    #[must_use]
    pub fn with_quoted_spread_leg(mut self, side: XccyLegSide) -> Self {
        self.quoted_spread_leg = side;
        self
    }

    /// This template collateralised under the CSA `csa`.
    #[must_use]
    pub fn with_csa(mut self, csa: CsaSpec) -> Self {
        self.collateral = csa;
        self
    }

    /// This template settling `days` business days after the trade.
    #[must_use]
    pub fn with_spot_lag_days(mut self, days_after: i32) -> Self {
        self.spot_lag = days(days_after);
        self
    }

    /// The side whose notional resets, if one does.
    #[must_use]
    pub fn resetting_leg(&self) -> Option<XccyLegSide> {
        match (&self.notional_exchange, &self.fx_index) {
            (NotionalExchange::Mtm, Some(fx)) => self.side_in(&fx.variable_notional_currency),
            _ => None,
        }
    }

    /// This non-deliverable template settling in `code`: a leg in `code`
    /// pays deliverably, and every other leg must carry an FX source, a
    /// source settling in USD crossing through USD into `code`.
    ///
    /// # Errors
    /// [`XccyTemplateError::Deliverable`] on a deliverable template.
    pub fn with_settlement_currency(mut self, code: &str) -> Result<Self, XccyTemplateError> {
        match &mut self.deliverability {
            Deliverability::NonDeliverable { settlement, .. } => {
                *settlement = code.trim().to_ascii_uppercase();
                Ok(self)
            }
            Deliverability::Deliverable => Err(XccyTemplateError::Deliverable {
                template: self.name.clone(),
            }),
        }
    }

    /// This template with the leg on `side` sourcing its FX fixing from `fx`,
    /// or from none — the per-leg terms a custom non-deliverable template
    /// states.
    #[must_use]
    pub fn with_leg_fx(mut self, side: XccyLegSide, fx: Option<LegFx>) -> Self {
        match side {
            XccyLegSide::Leg1 => self.leg1.fx = fx,
            XccyLegSide::Leg2 => self.leg2.fx = fx,
        }
        self
    }

    /// This template exchanging its notional at the start as well as the
    /// end, or, with `false`, at the end alone. An opted-in initial exchange
    /// on a non-deliverable template converts at the trade's FX rate — the
    /// deal rate.
    ///
    /// # Errors
    /// [`XccyTemplateError::InitialExchangeOnResetting`] on a resetting
    /// template.
    pub fn with_initial_exchange(mut self, initial: bool) -> Result<Self, XccyTemplateError> {
        if matches!(self.notional_exchange, NotionalExchange::Mtm) {
            return Err(XccyTemplateError::InitialExchangeOnResetting);
        }
        self.notional_exchange = if initial {
            NotionalExchange::AtStartAndEnd
        } else {
            NotionalExchange::AtEnd
        };
        Ok(self)
    }

    /// This template resetting the notional on `side` to the forward FX rate
    /// at every period, or, with `None`, exchanging a constant notional — at
    /// start and end coming off a resetting template, as it was otherwise.
    ///
    /// An FX index already on the template keeps its pair, reset lag and
    /// calendar; a new one takes the pair from the two currencies, a two-day
    /// lag and the resetting leg's calendar. Pricing reads which leg resets;
    /// the lag and calendar are carried as the contract's shape.
    #[must_use]
    pub fn with_resetting_leg(mut self, side: Option<XccyLegSide>) -> Self {
        match side {
            None => {
                if matches!(self.notional_exchange, NotionalExchange::Mtm) {
                    self.notional_exchange = NotionalExchange::AtStartAndEnd;
                }
                self.fx_index = None;
            }
            Some(side) => {
                let variable = self.leg(side).currency.clone();
                let fx = match self.fx_index.take() {
                    Some(fx) => FxIndexSpec {
                        variable_notional_currency: variable,
                        ..fx
                    },
                    None => FxIndexSpec {
                        pair: format!("{}{}", self.leg1.currency, self.leg2.currency),
                        reset_lag: days(2),
                        reset_calendar: Arc::clone(&self.leg(side).calendar),
                        variable_notional_currency: variable,
                    },
                };
                self.notional_exchange = mtm();
                self.fx_index = Some(fx);
            }
        }
        self
    }
}

/// FX-index metadata for an MTM-resetting cross-currency swap.
///
/// The lag and calendar here are the pair's **MtM reset (publication)
/// convention** — the ISDA MTM Matrix values dating when the benchmark used to
/// re-fix the notional is published. They are NOT the pair's spot settlement
/// convention and can differ from it in both lag (the matrix is uniformly 2
/// business days, even where spot settles T+1 — e.g. CAD/USD) and calendar
/// (EUR/USD publishes on London, not TARGET).
#[derive(Clone)]
pub struct FxIndexSpec {
    /// FX pair symbol (e.g. `"EURUSD"`).
    pub pair: String,
    /// MtM reset lag: business days between the reset fixing and its value
    /// date (the ISDA MTM Matrix lag).
    pub reset_lag: Period,
    /// Publication calendar governing MtM reset fixing dates (the joint
    /// calendar of the ISDA MTM Matrix's listed centers).
    pub reset_calendar: Arc<dyn Calendar>,
    /// Currency whose notional resets to current FX at each MTM trigger.
    pub variable_notional_currency: String,
}

/// Per-leg conventions for a cross-currency swap: two legs plus swap-level fields.
///
/// `leg1`/`leg2` are neutral names; pay/receive direction is a trade-time concern.
#[derive(Clone)]
pub struct XccySwapTemplate {
    /// Template name (doubles as registry code).
    pub name: String,
    /// First leg.
    pub leg1: XccyLegTemplate,
    /// Second leg.
    pub leg2: XccyLegTemplate,
    /// Spot lag (settlement convention).
    pub spot_lag: Period,
    /// Notional-exchange shape.
    pub notional_exchange: NotionalExchange,
    /// Coupon-payment shape (standard vs zero-coupon at maturity).
    pub coupon_mode: CouponMode,
    /// Deliverable vs non-deliverable.
    pub deliverability: Deliverability,
    /// FX-index metadata. `Some` iff `notional_exchange` is `Mtm`.
    pub fx_index: Option<FxIndexSpec>,
    /// Collateral (CSA) specification. Mandatory — no implicit default.
    pub collateral: CsaSpec,
    /// Which leg carries the quoted spread / rate.
    pub quoted_spread_leg: XccyLegSide,
}

impl XccySwapTemplate {
    /// Overrides the spot lag (business days) — builder-style, as
    /// [`OisTemplate::with_spot_lag`](crate::statics::templates::OisTemplate::with_spot_lag)
    /// does. The cross-currency constructor takes a template value, so the
    /// override reaches the instrument.
    #[must_use]
    pub fn with_spot_lag(mut self, days: i32) -> Self {
        self.spot_lag = Period::new(days, crate::statics::time::period::PeriodUnit::Day);
        self
    }
}

// --- builder helpers --------------------------------------------------------

fn resolve_overnight(code: &str) -> OvernightIndex {
    match index_registry::lookup(code) {
        Some(AnyIndex::Overnight(i)) => i,
        _ => panic!("xccy template references unknown overnight index code: {code}"),
    }
}

fn days(n: i32) -> Period {
    Period::new(n, PeriodUnit::Day)
}

/// Overnight-compounded (OIS) cross-currency leg: Quarterly, EOM, Backward,
/// `ExclSprd`, `pay_delay = 2 BD`; the market's 1 BD
/// rate cut-off is deliberately not modelled (see `XccyLegTemplate`).
fn ois_leg(
    currency: &str,
    index_code: &str,
    day_count: DayCountFraction,
    calendar_center: &str,
) -> XccyLegTemplate {
    XccyLegTemplate {
        currency: currency.to_string(),
        index_code: index_code.to_string(),
        index: None,
        projection: IborProjection::IndexTenor,
        fx: None,
        calendar: center(calendar_center),
        day_count,
        frequency: Frequency::Quarterly,
        business_day_convention: BusinessDayConvention::ModifiedFollowing,
        end_of_month: true,
        date_generation: DateGenerationRule::Backward,
        pay_delay: days(2),
        kind: XccyLegKind::OvernightCompounded {
            accretion_mode: AccretionMode::ExclSprd,
        },
    }
}

/// Term-IBOR-projected cross-currency leg: Quarterly, EOM, Backward,
/// In-Advance, fixing as its index does. `pay_delay` varies by market.
fn ibor_leg(
    currency: &str,
    index_code: &str,
    day_count: DayCountFraction,
    calendar_center: &str,
    pay_delay_days: i32,
) -> XccyLegTemplate {
    XccyLegTemplate {
        currency: currency.to_string(),
        index_code: index_code.to_string(),
        index: None,
        projection: IborProjection::IndexTenor,
        fx: None,
        calendar: center(calendar_center),
        day_count,
        frequency: Frequency::Quarterly,
        business_day_convention: BusinessDayConvention::ModifiedFollowing,
        end_of_month: true,
        date_generation: DateGenerationRule::Backward,
        pay_delay: days(pay_delay_days),
        kind: XccyLegKind::IborProjected,
    }
}

/// Fixed-rate cross-currency leg. `frequency`, `end_of_month`, and `pay_delay`
/// vary per template.
fn fixed_leg(
    currency: &str,
    day_count: DayCountFraction,
    calendar_center: &str,
    frequency: Frequency,
    end_of_month: bool,
    pay_delay_days: i32,
) -> XccyLegTemplate {
    XccyLegTemplate {
        currency: currency.to_string(),
        index_code: String::new(),
        index: None,
        projection: IborProjection::IndexTenor,
        fx: None,
        calendar: center(calendar_center),
        day_count,
        frequency,
        business_day_convention: BusinessDayConvention::ModifiedFollowing,
        end_of_month,
        date_generation: DateGenerationRule::Backward,
        pay_delay: days(pay_delay_days),
        kind: XccyLegKind::Fixed,
    }
}

fn mtm() -> NotionalExchange {
    NotionalExchange::Mtm
}

/// An MtM reset FX-index spec. The reset lag is uniformly 2 business days and
/// `reset_center` is the joint publication calendar, both per the pair's row in
/// the **ISDA MTM Matrix for Mark-to-market Currency Swaps** (2006 ISDA
/// Definitions edition, published 2017-09-07), which reads: EUR/USD and
/// GBP/USD fix "two London Business Days prior"; CAD/USD "two Toronto, New
/// York and London"; EUR/CZK "two Prague Business Days and two TARGET
/// Settlement Days"; USD/DKK "two Copenhagen Business Days".
fn fx(pair: &str, reset_center: &str, variable_notional: &str) -> FxIndexSpec {
    FxIndexSpec {
        pair: pair.to_string(),
        reset_lag: days(2),
        reset_calendar: center(reset_center),
        variable_notional_currency: variable_notional.to_string(),
    }
}

// --- templates --------------------------------------------------------------

/// TRY fixed / USD SOFR OIS cross-currency swap. `AtStartAndEnd`, USD/SOFR
/// collateral, quoted on the TRY (fixed) leg.
pub fn try_usd_ccs() -> XccySwapTemplate {
    XccySwapTemplate {
        name: "TRY-USD-CCS".to_string(),
        leg1: fixed_leg(
            "TRY",
            DayCountFraction::Act360,
            "TRIS,USNY",
            Frequency::Annual,
            false,
            2,
        ),
        leg2: ois_leg("USD", "USD-SOFR", DayCountFraction::Act360, "TRIS,USNY"),
        spot_lag: days(2),
        notional_exchange: NotionalExchange::AtStartAndEnd,
        coupon_mode: CouponMode::Standard,
        deliverability: Deliverability::Deliverable,
        fx_index: None,
        collateral: CsaSpec::usd_sofr(),
        quoted_spread_leg: XccyLegSide::Leg1,
    }
}

/// USD fixed / BRL CDI zero-coupon non-deliverable cross-currency swap — the
/// offshore *DI × dólar* swap. Each leg pays once at termination: the BRL leg
/// compounds the CDI over Brazilian business days, `∏(1 + CDI_j)^(1/252) − 1`
/// (the `BRL-CDI-NDS` leg's arithmetic), and the USD leg accrues its fixed rate
/// simply on ACT/360. Quoted on the USD fixed rate — the *cupom cambial* —
/// against CDI flat. The BRL leg, its final exchange included, settles in USD
/// at BRL PTAX (BRL09), fixing two Brazil-and-New-York business days before
/// payment (USNY and any of BR{SP,RJ,BR}).
/// Principal is exchanged at the end alone; USD SOFR
/// collateral. Payment on termination is inferred: the CME rule's "+1 BD" is
/// for the NDIRS, and no source states the CCS's.
pub fn usd_brl_simple_zero() -> XccySwapTemplate {
    XccySwapTemplate {
        name: "USD-BRL-ZERO".to_string(),
        leg1: fixed_leg(
            "USD",
            DayCountFraction::Act360,
            "BRBD,USNY",
            Frequency::Once,
            false,
            0,
        ),
        leg2: XccyLegTemplate {
            frequency: Frequency::Once,
            pay_delay: days(0),
            fx: Some(LegFx {
                source: FxSource::Ndf("BRL-USD-NDF"),
                fixing_centers: Some("BRBD,USNY"),
            }),
            ..ois_leg("BRL", "BRL-CDI", DayCountFraction::Bus252, "BRBD,USNY")
        },
        spot_lag: days(2),
        notional_exchange: NotionalExchange::AtEnd,
        coupon_mode: CouponMode::Zero,
        deliverability: Deliverability::NonDeliverable {
            settlement: "USD".to_owned(),
            coupon_anchor: FixingAnchor::PaymentDate,
        },
        fx_index: None,
        collateral: CsaSpec::usd_sofr(),
        quoted_spread_leg: XccyLegSide::Leg1,
    }
}

/// An EM fixed / USD SOFR non-deliverable cross-currency swap row: the EM
/// leg fixed, quoted, paying two business days after each period end; the
/// SOFR leg compounding on ACT/360 at the same frequency and lag; principal
/// exchanged at the end alone; the EM leg settling in USD on `ndf`'s fixing,
/// each coupon fixing two business days before its period end for value on
/// it (EMTA-ISDA MP8, 4 Jan 2022); USD SOFR collateral.
fn ndccs(
    name: &str,
    currency: &str,
    day_count: DayCountFraction,
    calendar: &str,
    frequency: Frequency,
    ndf: &'static str,
) -> XccySwapTemplate {
    XccySwapTemplate {
        name: name.to_string(),
        leg1: XccyLegTemplate {
            fx: Some(LegFx {
                source: FxSource::Ndf(ndf),
                fixing_centers: None,
            }),
            ..fixed_leg(currency, day_count, calendar, frequency, false, 2)
        },
        leg2: XccyLegTemplate {
            frequency,
            ..ois_leg("USD", "USD-SOFR", DayCountFraction::Act360, calendar)
        },
        spot_lag: days(2),
        notional_exchange: NotionalExchange::AtEnd,
        coupon_mode: CouponMode::Standard,
        deliverability: Deliverability::NonDeliverable {
            settlement: "USD".to_owned(),
            coupon_anchor: FixingAnchor::PeriodEnd,
        },
        fx_index: None,
        collateral: CsaSpec::usd_sofr(),
        quoted_spread_leg: XccyLegSide::Leg1,
    }
}

/// CLP fixed / USD SOFR NDCCS. Settlement: USD on CLP DOLAR.OBS (CLP10),
/// Payment − 2 BD on CLSA and USNY;
/// timeline MP8. Coupon terms — semi-annual ACT/360 on Santiago and New York
/// — are **inferred** from the CLP NDS template.
pub fn clp_usd_ndccs() -> XccySwapTemplate {
    ndccs(
        "CLP-USD-NDCCS",
        "CLP",
        DayCountFraction::Act360,
        "CLSA,USNY",
        Frequency::SemiAnnual,
        "CLP-USD-NDF",
    )
}

/// COP fixed / USD SOFR NDCCS. Settlement: USD on COP TRM (COP02), Payment −
/// 2 BD on USNY and COBO; timeline MP8.
/// Coupon terms — quarterly ACT/360 on Bogotá and New York — are
/// **inferred** from the COP NDS template.
pub fn cop_usd_ndccs() -> XccySwapTemplate {
    ndccs(
        "COP-USD-NDCCS",
        "COP",
        DayCountFraction::Act360,
        "COBO,USNY",
        Frequency::Quarterly,
        "COP-USD-NDF",
    )
}

/// ARS fixed / USD SOFR NDCCS — fixed leg only. Settlement:
/// USD on the ARS NDF template's fixing, Payment − 2 BD on ARBA and USNY
/// (ARS05, the registered NDF template's fixing); timeline MP8. Coupon terms — semi-annual
/// ACT/360 — are **UNVERIFIED**: no source states them.
pub fn ars_usd_ndccs() -> XccySwapTemplate {
    ndccs(
        "ARS-USD-NDCCS",
        "ARS",
        DayCountFraction::Act360,
        "ARBA,USNY",
        Frequency::SemiAnnual,
        "ARS-USD-NDF",
    )
}

/// PEN fixed / USD SOFR NDCCS — fixed leg only. Settlement:
/// USD on PEN05, Payment − 2 BD on USNY and PELI; timeline MP8. Coupon
/// terms — semi-annual ACT/360 — are
/// **UNVERIFIED**: no source states them.
pub fn pen_usd_ndccs() -> XccySwapTemplate {
    ndccs(
        "PEN-USD-NDCCS",
        "PEN",
        DayCountFraction::Act360,
        "PELI,USNY",
        Frequency::SemiAnnual,
        "PEN-USD-NDF",
    )
}

/// INR fixed / USD SOFR NDCCS. Settlement: USD on INR FBIL (INR01) under the
/// Asian Terms.
/// Coupon terms — semi-annual ACT/365F on Mumbai and New York — are
/// **inferred** from the INR NDS template (CME
/// Rule 901 F(c)). The period-end fixing and the two-day payment lag follow
/// MP8 by inference: MP8 is a LatAm practice.
pub fn inr_usd_ndccs() -> XccySwapTemplate {
    ndccs(
        "INR-USD-NDCCS",
        "INR",
        DayCountFraction::Act365Fixed,
        "INMU,USNY",
        Frequency::SemiAnnual,
        "INR-USD-NDF",
    )
}

/// EUR ESTR / USD SOFR OIS-OIS basis swap. MTM-resetting (EURUSD on London),
/// USD/SOFR collateral, quoted on the EUR leg.
pub fn eur_usd_estr_sofr_basis_q() -> XccySwapTemplate {
    XccySwapTemplate {
        name: "EUR-USD-ESTR-SOFR-BASIS".to_string(),
        leg1: ois_leg("EUR", "EUR-ESTR", DayCountFraction::Act360, "EUTA,USNY"),
        leg2: ois_leg("USD", "USD-SOFR", DayCountFraction::Act360, "EUTA,USNY"),
        spot_lag: days(2),
        notional_exchange: mtm(),
        coupon_mode: CouponMode::Standard,
        deliverability: Deliverability::Deliverable,
        fx_index: Some(fx("EURUSD", "GBLO", "USD")),
        collateral: CsaSpec::usd_sofr(),
        quoted_spread_leg: XccyLegSide::Leg1,
    }
}

/// EUR ESTR / USD SOFR OIS-OIS basis swap without notional resets: principal
/// is exchanged at start and end at the struck FX, with no FX index. Otherwise
/// the conventions of [`eur_usd_estr_sofr_basis_q`].
pub fn eur_usd_estr_sofr_basis_nr() -> XccySwapTemplate {
    XccySwapTemplate {
        name: "EUR-USD-ESTR-SOFR-BASIS-NR".to_string(),
        notional_exchange: NotionalExchange::AtStartAndEnd,
        fx_index: None,
        ..eur_usd_estr_sofr_basis_q()
    }
}

/// GBP SONIA / USD SOFR OIS-OIS basis swap (GBP ACT/365F vs USD ACT/360). MTM
/// (GBPUSD on London), USD/SOFR collateral, quoted on the GBP leg.
pub(crate) fn gbp_usd_sonia_sofr_basis_q() -> XccySwapTemplate {
    XccySwapTemplate {
        name: "GBP-USD-SONIA-SOFR-BASIS".to_string(),
        leg1: ois_leg(
            "GBP",
            "GBP-SONIA",
            DayCountFraction::Act365Fixed,
            "GBLO,USNY",
        ),
        leg2: ois_leg("USD", "USD-SOFR", DayCountFraction::Act360, "GBLO,USNY"),
        spot_lag: days(2),
        notional_exchange: mtm(),
        coupon_mode: CouponMode::Standard,
        deliverability: Deliverability::Deliverable,
        fx_index: Some(fx("GBPUSD", "GBLO", "USD")),
        collateral: CsaSpec::usd_sofr(),
        quoted_spread_leg: XccyLegSide::Leg1,
    }
}

/// CAD CORRA / USD SOFR OIS-OIS basis swap. MTM (CADUSD on a 3-way
/// Canada ∪ US ∪ London fixing calendar), USD/SOFR collateral, quoted on the CAD leg.
pub(crate) fn cad_usd_corra_sofr_basis_q() -> XccySwapTemplate {
    XccySwapTemplate {
        name: "CAD-USD-CORRA-SOFR-BASIS".to_string(),
        leg1: ois_leg(
            "CAD",
            "CAD-CORRA",
            DayCountFraction::Act365Fixed,
            "CATO,USNY",
        ),
        leg2: ois_leg("USD", "USD-SOFR", DayCountFraction::Act360, "CATO,USNY"),
        spot_lag: days(2),
        notional_exchange: mtm(),
        coupon_mode: CouponMode::Standard,
        deliverability: Deliverability::Deliverable,
        fx_index: Some(fx("CADUSD", "CATO,USNY,GBLO", "USD")),
        collateral: CsaSpec::usd_sofr(),
        quoted_spread_leg: XccyLegSide::Leg1,
    }
}

/// CNH fixed / USD SOFR OIS cross-currency swap on a 3-way
/// China-Interbank ∪ Hong Kong ∪ US calendar. Non-MTM, USD/SOFR collateral,
/// quoted on the CNH leg.
pub fn cnh_usd_ccs_q() -> XccySwapTemplate {
    XccySwapTemplate {
        name: "CNH-USD-CCS".to_string(),
        leg1: fixed_leg(
            "CNH",
            DayCountFraction::Act360,
            "CNSH.IB,HKHK,USNY",
            Frequency::Quarterly,
            true,
            2,
        ),
        leg2: ois_leg(
            "USD",
            "USD-SOFR",
            DayCountFraction::Act360,
            "CNSH.IB,HKHK,USNY",
        ),
        spot_lag: days(2),
        notional_exchange: NotionalExchange::AtStartAndEnd,
        coupon_mode: CouponMode::Standard,
        deliverability: Deliverability::Deliverable,
        fx_index: None,
        collateral: CsaSpec::usd_sofr(),
        quoted_spread_leg: XccyLegSide::Leg1,
    }
}

/// CZK PRIBOR-3M / EUR EURIBOR-3M IBOR-IBOR basis swap. MTM (EURCZK),
/// EUR/ESTR-collateralized, quoted on the CZK leg.
pub(crate) fn czk_eur_pribor_euribor_basis_q() -> XccySwapTemplate {
    XccySwapTemplate {
        name: "CZK-EUR-PRIBOR-EURIBOR-BASIS".to_string(),
        leg1: ibor_leg(
            "CZK",
            "CZK-PRIBOR-3M",
            DayCountFraction::Act360,
            "CZPR,EUTA",
            0,
        ),
        leg2: ibor_leg(
            "EUR",
            "EUR-EURIBOR-3M",
            DayCountFraction::Act360,
            "CZPR,EUTA",
            0,
        ),
        spot_lag: days(2),
        notional_exchange: mtm(),
        coupon_mode: CouponMode::Standard,
        deliverability: Deliverability::Deliverable,
        fx_index: Some(fx("EURCZK", "CZPR,EUTA", "EUR")),
        collateral: CsaSpec::eur_estr(),
        quoted_spread_leg: XccyLegSide::Leg1,
    }
}

/// DKK CIBOR-3M / USD SOFR mixed IBOR-OIS basis swap. MTM (USDDKK), USD/SOFR
/// collateral, quoted on the DKK leg.
pub fn dkk_usd_cibor_sofr_basis_q() -> XccySwapTemplate {
    XccySwapTemplate {
        name: "DKK-USD-CIBOR-SOFR-BASIS".to_string(),
        leg1: ibor_leg(
            "DKK",
            "DKK-CIBOR-3M",
            DayCountFraction::Act360,
            "DKCO,USNY",
            2,
        ),
        leg2: ois_leg("USD", "USD-SOFR", DayCountFraction::Act360, "DKCO,USNY"),
        spot_lag: days(2),
        notional_exchange: mtm(),
        coupon_mode: CouponMode::Standard,
        deliverability: Deliverability::Deliverable,
        // ISDA MTM Matrix: USD/DKK fixes "two Copenhagen Business Days prior" —
        // Copenhagen only, no New York.
        fx_index: Some(fx("USDDKK", "DKCO", "USD")),
        collateral: CsaSpec::usd_sofr(),
        quoted_spread_leg: XccyLegSide::Leg1,
    }
}

/// HKD HIBOR-3M / USD SOFR mixed IBOR-OIS basis swap. HIBOR fixes same-day
/// (its index's own lag). Non-MTM, USD/SOFR collateral, quoted on the HKD leg.
pub(crate) fn hkd_usd_hibor_sofr_basis_q() -> XccySwapTemplate {
    XccySwapTemplate {
        name: "HKD-USD-HIBOR-SOFR-BASIS".to_string(),
        leg1: ibor_leg(
            "HKD",
            "HKD-HIBOR-3M",
            DayCountFraction::Act365Fixed,
            "HKHK,USNY",
            2,
        ),
        leg2: ois_leg("USD", "USD-SOFR", DayCountFraction::Act360, "HKHK,USNY"),
        spot_lag: days(2),
        notional_exchange: NotionalExchange::AtStartAndEnd,
        coupon_mode: CouponMode::Standard,
        deliverability: Deliverability::Deliverable,
        fx_index: None,
        collateral: CsaSpec::usd_sofr(),
        quoted_spread_leg: XccyLegSide::Leg1,
    }
}

/// RON fixed / EUR EURIBOR-3M cross-currency swap. `AtStartAndEnd`, EUR/ESTR
/// collateral, quoted on the RON (fixed) leg as the fixed rate.
///
/// Uses ACT/360. The annual fixed leg, T+2 spot and joint Bucharest
/// and TARGET calendar remain unverified.
pub(crate) fn ron_eur_ccs() -> XccySwapTemplate {
    XccySwapTemplate {
        name: "RON-EUR-CCS".to_string(),
        leg1: fixed_leg(
            "RON",
            DayCountFraction::Act360,
            "ROBU,EUTA",
            Frequency::Annual,
            false,
            0,
        ),
        leg2: ibor_leg(
            "EUR",
            "EUR-EURIBOR-3M",
            DayCountFraction::Act360,
            "ROBU,EUTA",
            0,
        ),
        spot_lag: days(2),
        notional_exchange: NotionalExchange::AtStartAndEnd,
        coupon_mode: CouponMode::Standard,
        deliverability: Deliverability::Deliverable,
        fx_index: None,
        collateral: CsaSpec::eur_estr(),
        quoted_spread_leg: XccyLegSide::Leg1,
    }
}

/// Registry rows for the cross-currency group.
pub static XCCY: &[TemplateEntry] = &[
    TemplateEntry {
        group: "xccy",
        name: "try_usd_ccs",
        code: "TRY-USD-CCS",
        make: || AnyTemplate::Xccy(try_usd_ccs()),
    },
    TemplateEntry {
        group: "xccy",
        name: "usd_brl_simple_zero",
        code: "USD-BRL-ZERO",
        make: || AnyTemplate::Xccy(usd_brl_simple_zero()),
    },
    TemplateEntry {
        group: "xccy",
        name: "clp_usd_ndccs",
        code: "CLP-USD-NDCCS",
        make: || AnyTemplate::Xccy(clp_usd_ndccs()),
    },
    TemplateEntry {
        group: "xccy",
        name: "cop_usd_ndccs",
        code: "COP-USD-NDCCS",
        make: || AnyTemplate::Xccy(cop_usd_ndccs()),
    },
    TemplateEntry {
        group: "xccy",
        name: "ars_usd_ndccs",
        code: "ARS-USD-NDCCS",
        make: || AnyTemplate::Xccy(ars_usd_ndccs()),
    },
    TemplateEntry {
        group: "xccy",
        name: "pen_usd_ndccs",
        code: "PEN-USD-NDCCS",
        make: || AnyTemplate::Xccy(pen_usd_ndccs()),
    },
    TemplateEntry {
        group: "xccy",
        name: "inr_usd_ndccs",
        code: "INR-USD-NDCCS",
        make: || AnyTemplate::Xccy(inr_usd_ndccs()),
    },
    TemplateEntry {
        group: "xccy",
        name: "eur_usd_estr_sofr_basis_q",
        code: "EUR-USD-ESTR-SOFR-BASIS",
        make: || AnyTemplate::Xccy(eur_usd_estr_sofr_basis_q()),
    },
    TemplateEntry {
        group: "xccy",
        name: "eur_usd_estr_sofr_basis_nr",
        code: "EUR-USD-ESTR-SOFR-BASIS-NR",
        make: || AnyTemplate::Xccy(eur_usd_estr_sofr_basis_nr()),
    },
    TemplateEntry {
        group: "xccy",
        name: "gbp_usd_sonia_sofr_basis_q",
        code: "GBP-USD-SONIA-SOFR-BASIS",
        make: || AnyTemplate::Xccy(gbp_usd_sonia_sofr_basis_q()),
    },
    TemplateEntry {
        group: "xccy",
        name: "cad_usd_corra_sofr_basis_q",
        code: "CAD-USD-CORRA-SOFR-BASIS",
        make: || AnyTemplate::Xccy(cad_usd_corra_sofr_basis_q()),
    },
    TemplateEntry {
        group: "xccy",
        name: "cnh_usd_ccs_q",
        code: "CNH-USD-CCS",
        make: || AnyTemplate::Xccy(cnh_usd_ccs_q()),
    },
    TemplateEntry {
        group: "xccy",
        name: "czk_eur_pribor_euribor_basis_q",
        code: "CZK-EUR-PRIBOR-EURIBOR-BASIS",
        make: || AnyTemplate::Xccy(czk_eur_pribor_euribor_basis_q()),
    },
    TemplateEntry {
        group: "xccy",
        name: "ron_eur_ccs",
        code: "RON-EUR-CCS",
        make: || AnyTemplate::Xccy(ron_eur_ccs()),
    },
    TemplateEntry {
        group: "xccy",
        name: "dkk_usd_cibor_sofr_basis_q",
        code: "DKK-USD-CIBOR-SOFR-BASIS",
        make: || AnyTemplate::Xccy(dkk_usd_cibor_sofr_basis_q()),
    },
    TemplateEntry {
        group: "xccy",
        name: "hkd_usd_hibor_sofr_basis_q",
        code: "HKD-USD-HIBOR-SOFR-BASIS",
        make: || AnyTemplate::Xccy(hkd_usd_hibor_sofr_basis_q()),
    },
];

#[cfg(test)]
mod tests {
    /// Every floating leg names the index it projects against; a fixed leg
    /// names none — what `CrossCurrencySwap::from_template` builds from.
    #[test]
    fn every_registered_leg_names_its_index_or_is_fixed() {
        for entry in super::XCCY {
            let super::AnyTemplate::Xccy(t) = (entry.make)() else {
                panic!("{} is not a cross-currency template", entry.code)
            };
            for leg in [&t.leg1, &t.leg2] {
                let fixed = matches!(leg.kind, super::XccyLegKind::Fixed);
                assert_eq!(
                    fixed,
                    leg.index_code.is_empty(),
                    "{}: the {} leg's index code is {:?}",
                    entry.code,
                    leg.currency,
                    leg.index_code
                );
                if !fixed {
                    assert!(
                        leg.index_code.starts_with(&leg.currency),
                        "{}: {} is not a {} index",
                        entry.code,
                        leg.index_code,
                        leg.currency
                    );
                }
            }
        }
    }

    use super::*;
    use crate::statics::templates::registry;

    /// A fixed leg stated by its currency takes the stated defaults on the
    /// currency's settlement centre, and a code that is no currency is refused
    /// naming it.
    #[test]
    fn a_fixed_leg_is_stated_by_its_currency() {
        let leg = XccyLegTemplate::fixed("usd").expect("a currency");
        assert!(matches!(leg.kind, XccyLegKind::Fixed));
        assert_eq!(leg.currency, "USD");
        assert!(leg.index_code.is_empty());
        assert_eq!(leg.frequency, Frequency::Annual);
        assert_eq!(leg.day_count, DayCountFraction::Act365Fixed);
        assert_eq!(
            leg.business_day_convention,
            BusinessDayConvention::ModifiedFollowing
        );
        assert!(leg.end_of_month);
        assert_eq!(leg.pay_delay, days(0));
        // Independence Day 2026 falls on a Saturday and New York observes the Friday.
        let observed = jiff::civil::Date::new(2026, 7, 3).expect("a date");
        assert!(!leg.calendar.is_business_day(observed));
        let Err(err) = XccyLegTemplate::fixed("XXX") else {
            panic!("XXX is not a currency")
        };
        assert!(err.to_string().contains("\"XXX\""), "{err}");
        let sofr = index_registry::lookup("USD-SOFR").expect("registered");
        let same = XccySwapTemplate::custom(
            "USD-USD",
            XccyLegTemplate::fixed("USD").expect("a currency"),
            XccyLegTemplate::on(sofr, "USD-SOFR").expect("a rate index"),
            CsaSpec::on("USD-SOFR").expect("overnight"),
        );
        assert!(matches!(same, Err(XccyTemplateError::OneCurrency { .. })));
    }

    #[test]
    fn xccy_accessor_agrees_with_registry() {
        match registry::lookup("TRY-USD-CCS") {
            Some(AnyTemplate::Xccy(t)) => assert_eq!(t.name, try_usd_ccs().name),
            _ => panic!("TRY-USD-CCS did not resolve to an xccy template"),
        }
    }

    #[test]
    fn legs_carry_distinct_currencies_and_calendars() {
        let t = try_usd_ccs();
        assert_eq!(t.leg1.currency, "TRY");
        assert_eq!(t.leg2.currency, "USD");
        // Both legs share the joint TRIS∪USNY calendar here; it is not the
        // weekend-only placeholder.
        assert_ne!(t.leg1.calendar.name(), "WeekendsOnly");
        assert_eq!(t.collateral.currency, "USD");
        assert_eq!(t.collateral.overnight_index.currency, "USD");
    }

    #[test]
    fn mtm_templates_carry_fx_shape_non_mtm_do_not() {
        // EUR/USD basis is MTM-resetting with an FX index.
        let eur = eur_usd_estr_sofr_basis_q();
        assert!(matches!(eur.notional_exchange, NotionalExchange::Mtm));
        assert!(eur.fx_index.is_some());
        // CNH/USD is AtStartAndEnd with no FX index.
        let cnh = cnh_usd_ccs_q();
        assert_eq!(cnh.notional_exchange, NotionalExchange::AtStartAndEnd);
        assert!(cnh.fx_index.is_none());
    }

    #[test]
    fn mtm_specs_match_the_isda_mtm_matrix() {
        // The reset lag is uniformly 2 business days (even CAD/USD, whose spot
        // is T+1) and the publication calendars are the matrix's listed
        // centers, verbatim from the ISDA MTM Matrix (2017-09-07 edition).
        let expect = [
            ("EUR-USD-ESTR-SOFR-BASIS", "EURUSD", "GBLO"),
            ("GBP-USD-SONIA-SOFR-BASIS", "GBPUSD", "GBLO"),
            ("CAD-USD-CORRA-SOFR-BASIS", "CADUSD", "CATO,USNY,GBLO"),
            ("CZK-EUR-PRIBOR-EURIBOR-BASIS", "EURCZK", "CZPR,EUTA"),
            ("DKK-USD-CIBOR-SOFR-BASIS", "USDDKK", "DKCO"),
        ];
        for (code, pair, cal) in expect {
            let Some(AnyTemplate::Xccy(t)) = registry::lookup(code) else {
                panic!("{code} did not resolve to an xccy template");
            };
            let spec = t.fx_index.expect("MtM template must declare an FX index");
            assert_eq!(spec.pair, pair, "{code}");
            assert_eq!(spec.reset_lag.in_days(), Some(2), "{code}");
            assert_eq!(
                spec.reset_calendar.name(),
                center(cal).name(),
                "{code} publication calendar"
            );
        }
    }

    #[test]
    fn the_leu_swap_is_fixed_against_euribor_under_eur_collateral() {
        let Some(AnyTemplate::Xccy(t)) = registry::lookup("RON-EUR-CCS") else {
            panic!("RON-EUR-CCS did not resolve to an xccy template");
        };
        assert_eq!(t.leg1.currency, "RON");
        assert!(matches!(t.leg1.kind, XccyLegKind::Fixed));
        assert_eq!(t.leg1.frequency, Frequency::Annual);
        assert_eq!(t.leg1.day_count, DayCountFraction::Act360);
        assert_eq!(t.leg2.currency, "EUR");
        assert_eq!(t.leg2.index_code, "EUR-EURIBOR-3M");
        assert!(matches!(t.leg2.kind, XccyLegKind::IborProjected));
        assert_eq!(t.leg2.frequency, Frequency::Quarterly);
        assert_eq!(t.leg1.calendar.name(), center("ROBU,EUTA").name());
        assert_eq!(t.notional_exchange, NotionalExchange::AtStartAndEnd);
        assert!(t.fx_index.is_none());
        assert_eq!(t.collateral.currency, "EUR");
        assert_eq!(t.collateral.overnight_index.name, "ESTR");
        assert_eq!(t.quoted_spread_leg, XccyLegSide::Leg1);
    }

    #[test]
    fn czk_template_is_eur_estr_collateralized() {
        // An EUR/ESTR-collateralized template; a USD default would
        // mis-discount it.
        assert_eq!(czk_eur_pribor_euribor_basis_q().collateral.currency, "EUR");
    }

    #[test]
    fn zero_coupon_template_pays_once() {
        let t = usd_brl_simple_zero();
        assert_eq!(t.coupon_mode, CouponMode::Zero);
        assert_eq!(t.leg1.frequency, Frequency::Once);
        assert_eq!(t.leg2.frequency, Frequency::Once);
    }
}
