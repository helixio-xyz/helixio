//! Interest-rate and FX index **definitions** (conventions) and the index
//! **registry**.
//!
//! Definitions carry only an index's conventions; observed fixings are market
//! state (`market::context`), never stored here. Named definitions are declared
//! through the `index_group!` macro, which emits both a typed accessor and a
//! registry row from one declaration; the [`registry`] unions the per-kind tables
//! and resolves an index by code. Currencies are ISO 4217 codes.

use std::sync::Arc;

use jiff::civil::Date;

use crate::core::scalar::Scalar;
use crate::curves::discount::{CurveError, YieldCurve};
use crate::statics::calendars::Calendar;
use crate::statics::conventions::BusinessDayConvention;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::time::period::Period;

/// A term (IBOR-style) interest-rate index definition.
///
/// A value type carrying only
/// conventions and metadata (it binds no curve; pricing supplies the curve
/// separately). See [`IborIndex::fixing_date`].
#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IborIndex {
    /// Index name (e.g. `"EURIBOR"`).
    pub name: String,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Index tenor.
    pub tenor: Period,
    /// Accrual day-count.
    pub day_count: DayCountFraction,
    /// Calendar on which fixings are published.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub fixing_calendar: Arc<dyn Calendar>,
    /// Fixing lag, in business days (magnitude; the fixing precedes the accrual
    /// anchor by this many good business days — the conventional `−2` IBOR lag).
    pub fixing_lag_days: u16,
    /// Conventional business-day convention (drives value-/maturity-date rolling).
    pub business_day_convention: BusinessDayConvention,
    /// Conventional end-of-month rule (true for the standard month/year IBOR tenors).
    pub end_of_month: bool,
}

impl std::fmt::Debug for IborIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IborIndex")
            .field("name", &self.name)
            .field("currency", &self.currency)
            .field("tenor", &self.tenor)
            .field("day_count", &self.day_count)
            .field("fixing_calendar", &self.fixing_calendar.name())
            .field("fixing_lag_days", &self.fixing_lag_days)
            .field("business_day_convention", &self.business_day_convention)
            .field("end_of_month", &self.end_of_month)
            .finish()
    }
}

/// The conventions of an [`IborIndex`], by name.
///
/// Every field is required; conventions beyond these are set on the built
/// value.
#[derive(Clone)]
pub struct IborIndexTerms {
    /// The index's code.
    pub name: String,
    /// The currency the index is quoted in.
    pub currency: crate::statics::money::Currency,
    /// The index's tenor.
    pub tenor: Period,
    /// The day count the index accrues on.
    pub day_count: DayCountFraction,
    /// The calendar fixings are published on.
    pub fixing_calendar: Arc<dyn Calendar>,
    /// Business days from fixing to value date.
    pub fixing_lag_days: u16,
    /// The convention the index period's end rolls under.
    pub business_day_convention: BusinessDayConvention,
    /// Whether a period from a month end ends on one.
    pub end_of_month: bool,
}

impl IborIndex {
    /// Builds a term index from its conventions, for a market the registry does
    /// not carry.
    ///
    /// **Registers nothing.** The result is a value the caller passes
    /// explicitly; what any other index or calendar resolves to is unchanged.
    /// The resolved form is [`registry::lookup`], and
    /// process-global registration is deliberately not reachable this way.
    #[must_use]
    pub fn new(terms: IborIndexTerms) -> Self {
        let IborIndexTerms {
            name,
            currency,
            tenor,
            day_count,
            fixing_calendar,
            fixing_lag_days,
            business_day_convention,
            end_of_month,
        } = terms;
        Self {
            name,
            currency: currency.code().to_owned(),
            tenor,
            day_count,
            fixing_calendar,
            fixing_lag_days,
            business_day_convention,
            end_of_month,
        }
    }

    /// The period's fixing date: the accrual anchor advanced back by the fixing
    /// lag on the fixing calendar (a `fixing_lag_days` of 2 reads as `−2` good
    /// business days). The handle binds no curve.
    pub fn fixing_date(&self, accrual_start: Date) -> Date {
        self.fixing_calendar
            .add_business_days(accrual_start, -i64::from(self.fixing_lag_days))
    }

    /// The value date of the fixing a period starting at `accrual_start`
    /// reads: the fixing date rolled **forward** by the fixing lag on the
    /// fixing calendar — the date the quoted rate's own window starts.
    ///
    /// On a business-day accrual start the round trip is exact and this is
    /// `accrual_start` itself. On an unadjusted boundary that falls on a
    /// weekend or holiday the two part: a Saturday start with a two-day lag
    /// fixes on Thursday for value Monday, and the index window runs from
    /// the Monday — a rate for a window starting on a Saturday is not a rate
    /// anyone publishes. A zero-lag index fixes for same-day value, so its
    /// value date is the start adjusted to the next business day. The handle
    /// binds no curve.
    pub fn value_date(&self, accrual_start: Date) -> Date {
        if self.fixing_lag_days == 0 {
            self.fixing_calendar
                .adjust(accrual_start, BusinessDayConvention::Following)
        } else {
            self.fixing_calendar.add_business_days(
                self.fixing_date(accrual_start),
                i64::from(self.fixing_lag_days),
            )
        }
    }

    /// The registry code (`"EUR-EURIBOR-3M"`): the key a market stores the
    /// index's projection curve and fixings under, and the one a coupon names.
    #[must_use]
    pub fn code(&self) -> String {
        // A tenor in whole months is spelled in months (`3M`, and `12M` for a
        // year); any other tenor as itself, so a one-week repo index is
        // `CNY-FR007-1W` rather than a zero-month code it could never match.
        match self.tenor.in_months() {
            Some(months) => format!("{}-{}-{months}M", self.currency, self.name),
            None => format!("{}-{}-{}", self.currency, self.name, self.tenor),
        }
    }

    /// The maturity of the index's own fixing window for a rate valued on
    /// `value_date`: the value date advanced by the index's **tenor**, rolled by
    /// the index's conventional business-day convention and end-of-month rule on
    /// its fixing calendar.
    ///
    /// This is the window the quoted rate spans, which is *not* the coupon's
    /// accrual period whenever a schedule's business-day convention has moved an
    /// accrual boundary: a 3M EURIBOR coupon accruing over 94 adjusted days
    /// still fixes on the 3M rate, not on the 94-day forward. The handle binds
    /// no curve.
    pub fn maturity_date(&self, value_date: Date) -> Date {
        self.fixing_calendar.advance(
            value_date,
            self.tenor,
            self.business_day_convention,
            self.end_of_month,
        )
    }

    /// The index's conventional business-day convention. Exposed metadata; the
    /// handle binds no curve.
    pub fn business_day_convention(&self) -> BusinessDayConvention {
        self.business_day_convention
    }

    /// The index's end-of-month rule. Exposed metadata; the handle binds no curve.
    pub fn end_of_month(&self) -> bool {
        self.end_of_month
    }

    /// The rate this index quotes for a period **valued on** `value_date`,
    /// projected off `curve`.
    ///
    /// The **simple** forward over the index's own window:
    /// `(DF(value_date) / DF(maturity) − 1) / τ`, where `maturity` is
    /// [`maturity_date`](Self::maturity_date) — the index's *tenor* window, not
    /// a coupon's accrual period — and `τ` is measured on the index's own day
    /// count. This is the same expression, over the same two dates, that the
    /// pricing engine applies to an unfixed
    /// [`IborCoupon`](crate::cashflows::coupons::IborCoupon), so the two agree by
    /// construction rather than by coincidence.
    ///
    /// **`value_date` is where the quoted period starts, not where the rate is
    /// published.** The lag runs the other way:
    /// [`fixing_date`](Self::fixing_date) maps an accrual anchor *back* to its
    /// publication date. A floating leg builds its coupon's window from the
    /// accrual start directly, and reports that same date in the `fixing_date`
    /// column of its cashflow records — so that column is what to pass here, and
    /// advancing it by the lag first would land a window too late.
    ///
    /// **Not [`YieldCurve::forward_rate`].** That query is *continuously
    /// compounded* on the crate's ACT/365 anchor and is a property of the curve;
    /// this one is simple on the index's day count over a rolled window. For an
    /// ACT/360 index the two differ, and a test asserts that they do.
    ///
    /// # Errors
    /// Any [`CurveError`] the two discount queries raise, and
    /// [`CurveError::Malformed`] if the window has no length.
    pub fn forecast<R: Scalar>(
        &self,
        curve: &dyn YieldCurve<R>,
        value_date: Date,
    ) -> Result<R, CurveError> {
        let maturity = self.maturity_date(value_date);
        let tau = self.day_count.year_fraction(value_date, maturity);
        if tau <= 0.0 {
            return Err(CurveError::Malformed(
                "an index window of no length has no forward rate",
            ));
        }
        Ok((curve.discount(value_date)? / curve.discount(maturity)? - 1.0) / tau)
    }
}

/// An overnight (RFR) interest-rate index definition.
///
/// A value type carrying
/// only conventions and metadata; it binds no curve.
#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OvernightIndex {
    /// Index name (e.g. `"SOFR"`).
    pub name: String,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Accrual day-count.
    pub day_count: DayCountFraction,
    /// Calendar on which fixings are published.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub fixing_calendar: Arc<dyn Calendar>,
    /// Publication (payment) lag, in business days.
    pub publication_lag_days: u16,
    /// Conventional business-day convention (drives value-/maturity-date rolling).
    pub business_day_convention: BusinessDayConvention,
    /// Conventional end-of-month rule (off for the standard overnight indices).
    pub end_of_month: bool,
}

impl std::fmt::Debug for OvernightIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OvernightIndex")
            .field("name", &self.name)
            .field("currency", &self.currency)
            .field("day_count", &self.day_count)
            .field("fixing_calendar", &self.fixing_calendar.name())
            .field("publication_lag_days", &self.publication_lag_days)
            .field("business_day_convention", &self.business_day_convention)
            .field("end_of_month", &self.end_of_month)
            .finish()
    }
}

impl OvernightIndex {
    /// Builds an overnight index from its conventions, for a market the registry
    /// does not carry.
    ///
    /// **Registers nothing**, on the same terms as [`IborIndex::new`].
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        currency: impl Into<String>,
        day_count: DayCountFraction,
        fixing_calendar: Arc<dyn Calendar>,
        publication_lag_days: u16,
        business_day_convention: BusinessDayConvention,
        end_of_month: bool,
    ) -> Self {
        Self {
            name: name.into(),
            currency: currency.into(),
            day_count,
            fixing_calendar,
            publication_lag_days,
            business_day_convention,
            end_of_month,
        }
    }

    /// The registry code (`"USD-SOFR"`): the key a market stores the index's
    /// projection curve and fixings under, and the one a coupon names.
    ///
    /// The counterpart of [`IborIndex::code`], and built the same way — from the
    /// index's own parts rather than by matching the registry, so an index a
    /// caller *built* has a code too. That is the whole point: an unregistered
    /// index has nothing to match against, and its curve still has to be
    /// pinnable.
    ///
    /// Rebuilding a code from parts is only safe while the rule holds for every
    /// registered index, so it is swept rather than assumed —
    /// `every_overnight_index_code_is_its_registry_code` fails if a future index
    /// is registered under a spelling this does not produce.
    #[must_use]
    pub fn code(&self) -> String {
        format!("{}-{}", self.currency, self.name)
    }

    /// The fixing date for an overnight observation `date`: the date itself (an
    /// overnight rate fixes on its own observation day). The handle binds no
    /// curve.
    pub fn fixing_date(&self, observation_date: Date) -> Date {
        observation_date
    }

    /// The index's conventional business-day convention. Exposed metadata; the
    /// handle binds no curve.
    pub fn business_day_convention(&self) -> BusinessDayConvention {
        self.business_day_convention
    }

    /// The index's end-of-month rule. Exposed metadata; the handle binds no curve.
    pub fn end_of_month(&self) -> bool {
        self.end_of_month
    }

    /// The rate this index quotes for an observation on `date`, projected off
    /// `curve`.
    ///
    /// The one-day simple forward over `[date, next_business_day(date)]` on the
    /// index's own day count — the same per-day projection the overnight coupon
    /// walk applies, so a strip built from this agrees with the engine's.
    ///
    /// **Not [`YieldCurve::forward_rate`]**, on the same terms as
    /// [`IborIndex::forecast`].
    ///
    /// # Errors
    /// Any [`CurveError`] the two discount queries raise, and
    /// [`CurveError::Malformed`] if the day has no length.
    pub fn forecast<R: Scalar>(
        &self,
        curve: &dyn YieldCurve<R>,
        date: Date,
    ) -> Result<R, CurveError> {
        let end = self.fixing_calendar.add_business_days(date, 1);
        let tau = self.day_count.year_fraction(date, end);
        if tau <= 0.0 {
            return Err(CurveError::Malformed(
                "an overnight observation of no length has no forward rate",
            ));
        }
        Ok((curve.discount(date)? / curve.discount(end)? - 1.0) / tau)
    }
}

pub use fx::FxIndex;

/// A price-index (inflation) definition.
///
/// A value type carrying only
/// conventions (region, monthly publication, observation lag, interpolation). It
/// binds no curve; pricing supplies the inflation curve / fixings separately. See
/// [`PriceIndex::reference_month`] and [`PriceIndex::observe`].
/// `PartialEq` compares the whole set of conventions, which is what
/// [`code`](PriceIndex::code) matches a registered index on: two price indices
/// are the same index when they agree on every convention, not merely on a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PriceIndex {
    /// Index name (e.g. `"CPURNSA"`).
    pub name: String,
    /// Region/territory the index covers (e.g. `"US"`).
    pub region: String,
    /// ISO 4217 currency of the linked cashflows.
    pub currency: String,
    /// Publication frequency (monthly for the standard CPIs).
    pub publication_frequency: crate::statics::conventions::Frequency,
    /// Observation (availability) lag, in whole months.
    pub observation_lag_months: u32,
    /// How a coupon date maps onto monthly prints.
    pub interpolation: price::IndexInterpolation,
}

impl PriceIndex {
    /// Builds a price index from its conventions, for a market the registry
    /// does not carry.
    ///
    /// **Registers nothing**, on the same terms as [`IborIndex::new`] and
    /// [`OvernightIndex::new`].
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        region: impl Into<String>,
        currency: impl Into<String>,
        publication_frequency: crate::statics::conventions::Frequency,
        observation_lag_months: u32,
        interpolation: price::IndexInterpolation,
    ) -> Self {
        Self {
            name: name.into(),
            region: region.into(),
            currency: currency.into(),
            publication_frequency,
            observation_lag_months,
            interpolation,
        }
    }

    /// The key a market stores this index's curve under, and the spelling a
    /// linked product declares: the registry code where this index **is** a
    /// registered one, its [`name`](Self::name) otherwise.
    ///
    /// Unlike [`OvernightIndex::code`], this cannot be rebuilt from the
    /// conventions. `US-CPI-U` is registered as
    /// `cpi("CPURNSA", "US", "USD", 3, Interpolated)`, and no combination of
    /// those yields the code — every registered price index has a name that
    /// differs from its code. So the registry is **read**, by value.
    ///
    /// By value, not by name: a constructed index that reuses a registered
    /// name while differing elsewhere is a different index, and borrowing the
    /// registered code would key its curve where a product expects the other
    /// one's.
    ///
    /// Reading the registry is not registering in it — the builder still adds
    /// nothing, which is the invariant the three constructors share.
    #[must_use]
    pub fn code(&self) -> String {
        for (_, _, code) in registry::index_codes() {
            if let Some(AnyIndex::Price(registered)) = registry::lookup(code)
                && registered == *self
            {
                return code.to_owned();
            }
        }
        self.name.clone()
    }
}

#[cfg(test)]
mod price_construction_tests {
    use super::*;

    /// Rebuilt from the six conventions read off it, a registered index reports
    /// all six identically — the constructor drops and defaults nothing.
    #[test]
    fn a_registered_price_index_rebuilds_from_its_own_conventions() {
        let Some(AnyIndex::Price(registered)) = registry::lookup("US-CPI-U") else {
            panic!("US-CPI-U is a registered price index");
        };
        let rebuilt = PriceIndex::new(
            registered.name.clone(),
            registered.region.clone(),
            registered.currency.clone(),
            registered.publication_frequency,
            registered.observation_lag_months,
            registered.interpolation,
        );
        assert_eq!(rebuilt, registered);
        // And it therefore answers the code a linked product declares, not the
        // name — which is the whole reason `code` reads the registry.
        assert_eq!(rebuilt.code(), "US-CPI-U");
        assert_eq!(rebuilt.name, "CPURNSA");
    }

    /// An index the registry does not carry is keyed by its own name.
    #[test]
    fn an_unregistered_price_index_is_keyed_by_its_name() {
        let made = PriceIndex::new(
            "NG-CPI",
            "NG",
            "NGN",
            crate::statics::conventions::Frequency::Monthly,
            2,
            price::IndexInterpolation::Month,
        );
        assert_eq!(made.code(), "NG-CPI");
    }

    /// Reusing a registered name while differing elsewhere does not borrow the
    /// registered code: that index would key its curve where a product expects
    /// a different one's.
    #[test]
    fn a_near_miss_does_not_borrow_a_registered_code() {
        let Some(AnyIndex::Price(registered)) = registry::lookup("US-CPI-U") else {
            panic!("registered");
        };
        let differing = PriceIndex::new(
            registered.name.clone(),
            registered.region.clone(),
            registered.currency.clone(),
            registered.publication_frequency,
            registered.observation_lag_months + 1,
            registered.interpolation,
        );
        assert_ne!(differing.code(), "US-CPI-U");
        assert_eq!(differing.code(), "CPURNSA");
    }

    /// Constructing registers nothing: the registry answers as it did.
    #[test]
    fn constructing_leaves_the_registry_alone() {
        let before = registry::index_codes().len();
        let _ = PriceIndex::new(
            "CPURNSA",
            "US",
            "USD",
            crate::statics::conventions::Frequency::Monthly,
            3,
            price::IndexInterpolation::Interpolated,
        );
        assert_eq!(registry::index_codes().len(), before);
        assert!(matches!(
            registry::lookup("US-CPI-U"),
            Some(AnyIndex::Price(_))
        ));
    }
}

/// A registry-resolved index definition, tagged by kind.
#[derive(Clone)]
#[non_exhaustive]
pub enum AnyIndex {
    /// An overnight (RFR) index.
    Overnight(OvernightIndex),
    /// A term (IBOR) index.
    Ibor(IborIndex),
    /// An FX-pair index.
    Fx(FxIndex),
    /// A price (inflation) index.
    Price(PriceIndex),
}

impl AnyIndex {
    /// The kind tag this index carries in the registry.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        self.index_kind().label()
    }

    /// Which kind of index this is.
    #[must_use]
    pub fn index_kind(&self) -> IndexKind {
        match self {
            AnyIndex::Overnight(_) => IndexKind::Overnight,
            AnyIndex::Ibor(_) => IndexKind::Ibor,
            AnyIndex::Fx(_) => IndexKind::Fx,
            AnyIndex::Price(_) => IndexKind::Price,
        }
    }

    /// The index's display name — the fixing-store key.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            AnyIndex::Overnight(i) => &i.name,
            AnyIndex::Ibor(i) => &i.name,
            AnyIndex::Fx(i) => &i.name,
            AnyIndex::Price(i) => &i.name,
        }
    }

    /// The rate this index quotes for `date`, projected off `curve`.
    ///
    /// Defined for the two **rate** kinds only. A price index projects off an
    /// inflation curve under an observation lag and an interpolation rule, and
    /// an FX index off a covered-interest-parity relation; each is a
    /// separate seam. Asking either for a rate here is **refused naming the
    /// kind** rather than answered under a rule that is not theirs — a number
    /// computed by the wrong rule is worse than no number.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for a price or FX index; otherwise as
    /// [`IborIndex::forecast`] and [`OvernightIndex::forecast`].
    pub fn forecast<R: Scalar>(
        &self,
        curve: &dyn YieldCurve<R>,
        date: Date,
    ) -> Result<R, CurveError> {
        match self {
            AnyIndex::Ibor(i) => i.forecast(curve, date),
            AnyIndex::Overnight(i) => i.forecast(curve, date),
            AnyIndex::Fx(_) => Err(CurveError::Malformed(
                "an FX index forecasts through covered interest parity, not off a discount curve",
            )),
            AnyIndex::Price(_) => Err(CurveError::Malformed(
                "a price index forecasts off an inflation curve, not off a discount curve",
            )),
        }
    }
}

/// One registry row: the index's kind tag, accessor name, code, and constructor.
pub struct IndexEntry {
    /// Kind tag: the name of the row's [`AnyIndex`] variant (e.g. `"Overnight"`).
    pub kind: &'static str,
    /// Accessor name (e.g. `"usd_sofr"`).
    pub name: &'static str,
    /// Resolution code (e.g. `"USD-SOFR"`).
    pub code: &'static str,
    /// Constructs the index, wrapped in its [`AnyIndex`].
    pub make: fn() -> AnyIndex,
}

/// Declares a kind-group of indices: per entry, emits a typed accessor
/// `pub fn <name>() -> <ty>` and a row in the kind's `static` table. The schema
/// lives in the per-kind builder the entry's expression calls; this macro only
/// wires `name`/`code` to the builder and tags the kind.
macro_rules! index_group {
    (
        table = $table:ident,
        kind = $kind:ident,
        ty = $ty:ty,
        { $( $name:ident = $code:literal => $build:expr ),* $(,)? }
    ) => {
        $(
            #[doc = concat!("`", $code, "` index definition.")]
            pub fn $name() -> $ty { $build }
        )*

        /// Registry rows for this index kind.
        pub static $table: &[$crate::statics::indices::IndexEntry] = &[
            $(
                $crate::statics::indices::IndexEntry {
                    kind: stringify!($kind),
                    name: stringify!($name),
                    code: $code,
                    make: || $crate::statics::indices::AnyIndex::$kind($name()),
                },
            )*
        ];
    };
}

pub mod fx;
pub mod overnight;
pub mod price;
pub mod registry;
pub mod term;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_expose_bdc_and_eom() {
        let sofr = overnight::usd_sofr();
        let euribor = term::eur_euribor_3m();
        assert_eq!(
            sofr.business_day_convention(),
            BusinessDayConvention::ModifiedFollowing
        );
        // Overnight indices do not roll end-of-month.
        assert!(!sofr.end_of_month());
        assert_eq!(
            euribor.business_day_convention(),
            BusinessDayConvention::ModifiedFollowing
        );
        // The index registry supplies the EURIBOR end-of-month rule.
        assert!(euribor.end_of_month());
        let start = jiff::civil::Date::new(2026, 6, 1).unwrap();
        assert_eq!(
            euribor.fixing_date(start),
            euribor.fixing_calendar.add_business_days(start, -2)
        );
    }

    #[test]
    fn overnight_index_exposes_conventions() {
        let sofr = overnight::usd_sofr();
        assert_eq!(sofr.currency, "USD");
        assert_eq!(sofr.day_count, DayCountFraction::Act360);
        // SOFR fixes on its own publication calendar, not the US settlement
        // one: the two disagree every Good Friday and on the Friday before a
        // Saturday New Year.
        assert_eq!(sofr.fixing_calendar.name(), "USNY.SOFR");
        let day = |y, m, d| jiff::civil::Date::new(y, m, d).expect("a date");
        // No SOFR is published on Good Friday, though New York settles...
        assert!(!sofr.fixing_calendar.is_business_day(day(2024, 3, 29)));
        // ...and it is published on the Friday before a Saturday New Year,
        // which New York settlement closes.
        assert!(sofr.fixing_calendar.is_business_day(day(2021, 12, 31)));
    }

    #[test]
    fn starter_set_resolves() {
        assert_eq!(overnight::gbp_sonia().currency, "GBP");
        assert_eq!(overnight::eur_estr().day_count, DayCountFraction::Act360);
        assert_eq!(term::eur_euribor_3m().tenor.to_string(), "3M");
    }

    #[test]
    fn added_indices_resolve_by_code() {
        // An added RFR index resolves with its currency and day-count.
        match registry::lookup("JPY-TONA") {
            Some(AnyIndex::Overnight(i)) => {
                assert_eq!(i.currency, "JPY");
                assert_eq!(i.day_count, DayCountFraction::Act365Fixed);
                // The index's own fixing calendar, not a weekend-only one.
                assert_eq!(i.fixing_calendar.name(), "JPTO");
            }
            _ => panic!("JPY-TONA did not resolve to an overnight index"),
        }
        // An added term index resolves with its tenor and (joint) fixing calendar.
        match registry::lookup("CNH-HIBOR-3M") {
            Some(AnyIndex::Ibor(i)) => {
                assert_eq!(i.currency, "CNH");
                assert_eq!(i.tenor.to_string(), "3M");
                // Joint China-Interbank ∪ Hong Kong fixing calendar.
                assert!(
                    !i.fixing_calendar
                        .is_business_day(jiff::civil::Date::new(2024, 10, 1).unwrap())
                );
            }
            _ => panic!("CNH-HIBOR-3M did not resolve to a term index"),
        }
    }

    #[test]
    fn per_index_bdc_and_eom_resolve_through_registry() {
        // EURIBOR's end-of-month rule is carried as per-index data and survives
        // a registry round-trip (it is not the blanket default).
        match registry::lookup("EUR-EURIBOR-3M") {
            Some(AnyIndex::Ibor(i)) => {
                assert!(i.end_of_month);
                assert_eq!(
                    i.business_day_convention,
                    BusinessDayConvention::ModifiedFollowing
                );
            }
            _ => panic!("EUR-EURIBOR-3M did not resolve to a term index"),
        }
        // An overnight index keeps end-of-month off.
        match registry::lookup("USD-SOFR") {
            Some(AnyIndex::Overnight(i)) => {
                assert!(!i.end_of_month);
                assert_eq!(
                    i.business_day_convention,
                    BusinessDayConvention::ModifiedFollowing
                );
            }
            _ => panic!("USD-SOFR did not resolve to an overnight index"),
        }
    }

    #[test]
    fn registry_lookup_matches_accessor() {
        // Every code is unique and round-trips through the registry.
        let codes = registry::index_codes();
        let mut seen = std::collections::HashSet::new();
        for (_, _, code) in &codes {
            assert!(seen.insert(*code), "duplicate index code: {code}");
            assert!(
                registry::lookup(code).is_some(),
                "code does not resolve: {code}"
            );
        }
        // The resolved index equals its named accessor.
        match registry::lookup("USD-SOFR") {
            Some(AnyIndex::Overnight(i)) => assert_eq!(i.currency, overnight::usd_sofr().currency),
            _ => panic!("USD-SOFR did not resolve to an overnight index"),
        }
        assert!(registry::lookup("NOPE").is_none());
    }

    /// A term index built from a registry entry's own conventions dates
    /// identically to the resolved one. Swept over a grid rather than one date:
    /// the fixing lag and the end-of-month roll only diverge on particular days,
    /// so a single sample proves nothing.
    #[test]
    fn a_constructed_term_index_dates_like_the_resolved_one() {
        let resolved = term::eur_euribor_3m();
        let built = IborIndex::new(crate::IborIndexTerms {
            name: resolved.name.clone(),
            currency: crate::Currency::EUR,
            tenor: resolved.tenor,
            day_count: resolved.day_count,
            fixing_calendar: Arc::clone(&resolved.fixing_calendar),
            fixing_lag_days: resolved.fixing_lag_days,
            business_day_convention: resolved.business_day_convention,
            end_of_month: resolved.end_of_month,
        });
        assert_eq!(
            built.business_day_convention(),
            resolved.business_day_convention()
        );
        assert_eq!(built.end_of_month(), resolved.end_of_month());
        assert_eq!(built.code(), resolved.code());

        let mut day = jiff::civil::Date::new(2026, 1, 1).unwrap();
        let last = jiff::civil::Date::new(2027, 12, 31).unwrap();
        let mut checked = 0;
        while day <= last {
            assert_eq!(built.fixing_date(day), resolved.fixing_date(day), "{day}");
            assert_eq!(
                built.maturity_date(day),
                resolved.maturity_date(day),
                "{day}"
            );
            day += jiff::Span::new().days(1);
            checked += 1;
        }
        assert!(
            checked > 700,
            "the sweep must cover two years, not a sample"
        );
    }

    /// An overnight index built from a registry entry's conventions likewise.
    #[test]
    fn a_constructed_overnight_index_dates_like_the_resolved_one() {
        let resolved = overnight::usd_sofr();
        let built = OvernightIndex::new(
            resolved.name.clone(),
            resolved.currency.clone(),
            resolved.day_count,
            Arc::clone(&resolved.fixing_calendar),
            resolved.publication_lag_days,
            resolved.business_day_convention,
            resolved.end_of_month,
        );
        let day = jiff::civil::Date::new(2026, 6, 1).unwrap();
        assert_eq!(built.fixing_date(day), resolved.fixing_date(day));
        assert_eq!(
            built.business_day_convention(),
            resolved.business_day_convention()
        );
        assert_eq!(built.end_of_month(), resolved.end_of_month());
    }

    /// Construction registers nothing: the registry resolves and enumerates
    /// exactly what it did before. This is the half of "construction yes,
    /// mutation no" that a type signature cannot state.
    #[test]
    fn constructing_an_index_registers_nothing() {
        let before = registry::index_codes();
        let probe = "AAA-NOTANINDEX-3M";
        assert!(registry::lookup(probe).is_none());

        let built = IborIndex::new(crate::IborIndexTerms {
            name: "NOTANINDEX".into(),
            currency: "AAA".parse().expect("three letters"),
            tenor: Period::new(3, crate::statics::time::period::PeriodUnit::Month),
            day_count: DayCountFraction::Act360,
            fixing_calendar: Arc::clone(&term::eur_euribor_3m().fixing_calendar),
            fixing_lag_days: 2,
            business_day_convention: BusinessDayConvention::ModifiedFollowing,
            end_of_month: true,
        });
        // The value exists and answers for itself...
        assert_eq!(built.code(), probe);
        // ...and the registry has not heard of it.
        assert!(registry::lookup(probe).is_none());
        assert!(registry::lookup_by_name("NOTANINDEX").is_none());
        assert_eq!(registry::index_codes(), before);
    }
}

/// Which kind of index a registry entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IndexKind {
    /// An overnight rate, compounded or averaged over a period.
    Overnight,
    /// A term rate fixed for its own tenor.
    Ibor,
    /// An FX fixing.
    Fx,
    /// A price (inflation) index.
    Price,
}

crate::core::vocabulary::impl_vocabulary! {
    IndexKind, "index kind";
    Overnight => "overnight";
    Ibor      => "ibor", ["term"];
    Fx        => "fx";
    Price     => "price", ["inflation"];
}

impl IndexKind {
    /// The kind tag an index carries in the registry.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Overnight => "Overnight",
            Self::Ibor => "Ibor",
            Self::Fx => "Fx",
            Self::Price => "Price",
        }
    }
}
