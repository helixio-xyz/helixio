//! The index a Python caller names: its conventions, its dates, and its rate.
//!
//! A code such as `"EUR-EURIBOR-3M"` selects a set of conventions — a tenor, a
//! day count, a fixing calendar, a lag, a roll — that every valuation on the
//! index applies. This module hands the caller the object those conventions
//! live on.
//!
//! It follows the calendar module's two rules. **Nothing here computes**: every
//! date and every rate is the core's own, so a rate forecast here is the rate an
//! instrument on that index would have accrued. And **nothing here restates a
//! vocabulary**: an index is resolved by the registry, and an unknown one is
//! refused with the registry's own list.
//!
//! The four Rust index kinds reach Python as this one class. A caller asks an
//! index what it is rather than choosing a type, and an accessor a kind does not
//! carry refuses naming the kind rather than returning `None` — a price index has
//! no tenor, and saying so is more use than a null.

use jiff::civil::Date;
use pyo3::prelude::*;

use helixrs::curves::discount::{UnknownIndexError, YieldCurve};
use helixrs::statics::indices::registry;
use helixrs::{AnyIndex, FxIndex, IborIndex, OvernightIndex, PriceIndex, ProjectionKey};

use crate::calendars::PyCalendar;
use crate::vocab::Named;
use crate::{PyDiscountCurve, currency, value_err};

/// The business-day convention a caller named, or the conventional default.
///
/// Use the core enum variant directly so the default is independent of
/// how the parser spells `MODFOLLOWING`.
fn parse_business_day_convention(
    named: Option<Named<helixrs::BusinessDayConvention>>,
) -> helixrs::BusinessDayConvention {
    named.map_or(
        helixrs::BusinessDayConvention::ModifiedFollowing,
        Named::value,
    )
}

/// The refusal an unknown index earns, carrying the registry's own set.
///
/// Built from [`registry::index_codes`] rather than typed out here, so the message
/// cannot advertise a code the lookup would refuse nor omit one it would take.
fn unknown(spelling: &str) -> PyErr {
    crate::err(helixrs::curves::discount::CurveError::UnknownIndex(
        Box::new(UnknownIndexError {
            index: spelling.to_owned(),
            known: registry::index_codes()
                .into_iter()
                .map(|(_, _, code)| code.to_owned())
                .collect(),
        }),
    ))
}

/// An interest-rate, price or FX index: the conventions it carries and the rate
/// it quotes.
#[pyclass(name = "Index", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub(crate) struct PyIndex {
    inner: AnyIndex,
    /// The registry code this index resolved under, where one could be
    /// determined.
    code: Option<String>,
    /// Whether this index was built from conventions rather than resolved.
    /// A constructed index was never registered, which is the whole point of
    /// being able to build one.
    constructed: bool,
}

impl PyIndex {
    /// The key this index's fixings are published under — what a product
    /// names to read them.
    pub(crate) fn fixing_name(&self) -> String {
        helixrs::FixingKey::from(&self.inner).as_str().to_owned()
    }

    /// The registry code the caller's `spelling` resolved to.
    ///
    /// Matched against the code column first and the name column second — the
    /// order [`PyIndex::new`] resolves in. Matching on the display name alone
    /// would be ambiguous: every EURIBOR tenor is registered under the one name,
    /// so a 3M lookup would report whichever tenor the table lists first.
    fn code_of(spelling: &str) -> Option<String> {
        let table = registry::index_codes();
        table
            .iter()
            .find(|(_, _, code)| code.eq_ignore_ascii_case(spelling))
            .or_else(|| {
                table
                    .iter()
                    .find(|(_, name, _)| name.eq_ignore_ascii_case(spelling))
            })
            .map(|(_, _, code)| (*code).to_owned())
    }

    /// An index kind this reading has **not been taught**, as distinct from one
    /// that carries no such thing.
    ///
    /// `AnyIndex` is an open set, so a kind added after a reading was written
    /// reaches that reading's wildcard arm. Refusing it with the by-design
    /// message would claim a fact about the kind that nobody has established;
    /// this says what is actually true, which is that the reading is behind.
    fn untaught<T>(&self, accessor: &str) -> PyResult<T> {
        Err(value_err(format!(
            "reading {accessor} off a {} index is not implemented",
            self.inner.kind().to_lowercase()
        )))
    }

    /// Refuses an accessor the resolved kind does not carry.
    fn not_on_this_kind<T>(&self, accessor: &str) -> PyResult<T> {
        Err(value_err(format!(
            "a {} index carries no {accessor}",
            self.inner.kind().to_lowercase()
        )))
    }
}

#[pymethods]
impl PyIndex {
    /// Resolves an index from its registry code (`"EUR-EURIBOR-3M"`) or its
    /// display name (`"EURIBOR"`).
    #[new]
    fn new(spelling: &str) -> PyResult<Self> {
        let inner = registry::lookup(spelling)
            .or_else(|| registry::lookup_by_name(spelling))
            .ok_or_else(|| unknown(spelling))?;
        // Resolving by display name is ambiguous across tenors, so the code
        // column may not match. A term index can still render its own code.
        let code = PyIndex::code_of(spelling).or_else(|| match &inner {
            AnyIndex::Ibor(i) => Some(i.code()),
            _ => None,
        });
        Ok(PyIndex {
            inner,
            code,
            constructed: false,
        })
    }

    fn __repr__(&self) -> String {
        match (&self.code, self.constructed) {
            (Some(code), false) => format!("Index({code:?})"),
            (_, true) => format!("Index(<built {:?}>)", self.inner.name()),
            (None, false) => format!("Index(<resolved {:?}>)", self.inner.name()),
        }
    }

    /// Every registered index, as `(kind, name, code)`.
    ///
    /// The set a rejection names, obtainable rather than only readable inside an
    /// error message.
    ///
    /// `name` is the index's **display name** — what `Index.name()` returns and
    /// what its fixings are stored under, so it is a name a caller can match on.
    #[staticmethod]
    fn codes() -> Vec<(crate::products::PyIndexKind, String, String)> {
        registry::index_codes()
            .into_iter()
            .map(|(kind, _accessor, code)| {
                let display =
                    registry::lookup(code).map_or_else(|| code.to_owned(), |i| i.name().to_owned());
                let kind: helixrs::IndexKind = kind
                    .parse()
                    .expect("the registry tags an entry with an index kind");
                (kind.into(), display, code.to_owned())
            })
            .collect()
    }

    /// Builds a term (IBOR-style) index from its conventions.
    ///
    /// **Registers nothing.** The result is a value to pass explicitly; what any
    /// other index resolves to is unchanged, and no other caller can observe
    /// that this was built.
    #[staticmethod]
    #[pyo3(signature = (name, currency, tenor, day_count, fixing_calendar, fixing_lag_days, business_day_convention=None, end_of_month=true))]
    #[allow(clippy::too_many_arguments)]
    fn ibor(
        name: &str,
        currency: &str,
        tenor: crate::Tenor,
        day_count: crate::calendars::DayCount,
        fixing_calendar: &PyCalendar,
        fixing_lag_days: u16,
        business_day_convention: Option<Named<helixrs::BusinessDayConvention>>,
        end_of_month: bool,
    ) -> PyResult<Self> {
        let inner = IborIndex::new(helixrs::IborIndexTerms {
            name: name.into(),
            currency: crate::currency(currency)?,
            tenor: tenor.0,
            day_count: day_count.convention(),
            fixing_calendar: std::sync::Arc::clone(fixing_calendar.handle()),
            fixing_lag_days,
            business_day_convention: parse_business_day_convention(business_day_convention),
            end_of_month,
        });
        Ok(PyIndex {
            inner: AnyIndex::Ibor(inner),
            code: None,
            constructed: true,
        })
    }

    /// Builds a price (inflation) index from its conventions. Registers nothing,
    /// on the same terms as `Index.ibor` and `Index.overnight`.
    ///
    /// Spelled `inflation`, not `price`: the surface already calls this store
    /// by that word — `with_inflation_curve`, `inflation_curve`, and the
    /// `("inflation", "US-CPI-U")` a linked product declares — so a caller who
    /// has seen any of those will guess it.
    ///
    /// `publication_frequency` and `index_interpolation` take exactly the spellings
    /// `Index.publication_frequency()` and `Index.interpolation()` print — that
    /// identity is what makes the round trip one rather than a conversion. The
    /// observation lag is whole months, as the struct holds it and
    /// `Index.observation_lag_months()` reports it.
    #[staticmethod]
    #[pyo3(signature = (name, region, currency, publication_frequency, observation_lag_months, index_interpolation))]
    fn inflation(
        name: &str,
        region: &str,
        currency: &str,
        publication_frequency: Named<helixrs::Frequency>,
        observation_lag_months: u32,
        index_interpolation: Named<helixrs::statics::indices::price::IndexInterpolation>,
    ) -> Self {
        let inner = PriceIndex::new(
            name,
            region,
            currency,
            publication_frequency.value(),
            observation_lag_months,
            index_interpolation.value(),
        );
        PyIndex {
            inner: AnyIndex::Price(inner),
            code: None,
            constructed: true,
        }
    }

    // `AnyIndex::Fx` is the fourth kind and has no builder here either. That is
    // recorded rather than left to look like an oversight: the registry holds no
    // FX index at all, so there is nothing for a constructed one to be checked
    // against or resolved beside, and FX fixing keys are checked for *shape*
    // rather than membership until an FX index registry exists. The builder
    // waits on that registry.

    /// Builds an overnight (RFR) index from its conventions. Registers nothing,
    /// on the same terms as `Index.ibor`.
    #[staticmethod]
    #[pyo3(signature = (name, currency, day_count, fixing_calendar, publication_lag_days=0, business_day_convention=None, end_of_month=false))]
    fn overnight(
        name: &str,
        currency: &str,
        day_count: crate::calendars::DayCount,
        fixing_calendar: &PyCalendar,
        publication_lag_days: u16,
        business_day_convention: Option<Named<helixrs::BusinessDayConvention>>,
        end_of_month: bool,
    ) -> Self {
        let inner = OvernightIndex::new(
            name,
            currency,
            day_count.convention(),
            std::sync::Arc::clone(fixing_calendar.handle()),
            publication_lag_days,
            parse_business_day_convention(business_day_convention),
            end_of_month,
        );
        PyIndex {
            inner: AnyIndex::Overnight(inner),
            code: None,
            constructed: true,
        }
    }

    /// Builds an FX index for the pair `base`/`quote` — fixings are quote per
    /// one base — fixing on `fixing_calendar` with `fixing_lag_days` business
    /// days between the fixing date and the value date. Registers nothing,
    /// on the same terms as `Index.ibor`; its name, `FX-BASEQUOTE`, is
    /// the key its fixings are published under and the settlement index a
    /// non-deliverable forward names. `settlement`, when given, is a second
    /// calendar every value date must also be a business day of — the USD
    /// spot rule, `settlement=Calendar("USNY")`.
    #[staticmethod]
    #[pyo3(signature = (base, quote, fixing_calendar, fixing_lag_days, settlement = None))]
    fn fx(
        base: &str,
        quote: &str,
        fixing_calendar: &PyCalendar,
        fixing_lag_days: u8,
        settlement: Option<&PyCalendar>,
    ) -> PyResult<Self> {
        let mut inner = FxIndex::new(
            currency(base)?,
            currency(quote)?,
            std::sync::Arc::clone(fixing_calendar.handle()),
            fixing_lag_days,
        );
        if let Some(settlement) = settlement {
            inner = inner.with_settlement_calendar(std::sync::Arc::clone(settlement.handle()));
        }
        Ok(PyIndex {
            inner: AnyIndex::Fx(inner),
            code: None,
            constructed: true,
        })
    }

    /// The pair an FX index names, as `BASEQUOTE`. FX indices only.
    fn pair(&self) -> PyResult<String> {
        match &self.inner {
            AnyIndex::Fx(i) => Ok(i.pair_code()),
            _ => self.not_on_this_kind("a currency pair"),
        }
    }

    /// The value date an FX fixing on `fixing_date` settles on: the fixing
    /// date advanced by the index's lag on its calendar. FX indices only.
    fn value_date(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] fixing_date: Date,
    ) -> PyResult<Date> {
        match &self.inner {
            AnyIndex::Fx(i) => Ok(i.value_date(fixing_date)),
            _ => self.not_on_this_kind("a settlement value date"),
        }
    }

    /// Which kind of index this is: `"Overnight"`, `"Ibor"`, `"Fx"` or `"Price"`.
    fn kind(&self) -> crate::products::PyIndexKind {
        self.inner.index_kind().into()
    }

    /// The index's display name — the key its fixings are stored under.
    fn name(&self) -> &str {
        self.inner.name()
    }

    /// The registry code this index resolved under.
    ///
    /// A constructed index has none, and says so rather than inventing one.
    fn code(&self) -> PyResult<String> {
        match (&self.code, &self.inner) {
            (Some(code), _) => Ok(code.clone()),
            // A constructed term index can still render the code a leg on it
            // would carry; nothing else can.
            (None, AnyIndex::Ibor(i)) => Ok(i.code()),
            (None, _) => Err(value_err(format!(
                "this {} index was built rather than resolved, so it has no registry code",
                self.inner.kind().to_lowercase()
            ))),
        }
    }

    /// The ISO 4217 currency the index quotes in.
    fn currency(&self) -> PyResult<String> {
        match &self.inner {
            AnyIndex::Ibor(i) => Ok(i.currency.clone()),
            AnyIndex::Overnight(i) => Ok(i.currency.clone()),
            AnyIndex::Price(i) => Ok(i.currency.clone()),
            AnyIndex::Fx(_) => self.not_on_this_kind("single currency — it names a pair"),
            // An index kind added after this reading was written refuses by
            // name rather than answering wrongly. `AnyIndex` is an open set,
            // so the compiler does not make this arm compulsory — and a
            // refusal is what the three kinds that cannot answer already do.
            _ => self.untaught("a currency"),
        }
    }

    /// The index's tenor, as a tenor string (`"3M"`). Term indices only.
    fn tenor(&self) -> PyResult<crate::calendars::PyPeriod> {
        match &self.inner {
            AnyIndex::Ibor(i) => Ok(crate::calendars::PyPeriod { inner: i.tenor }),
            _ => self.not_on_this_kind("tenor"),
        }
    }

    /// The index's accrual day count.
    fn day_count(&self) -> PyResult<crate::calendars::PyDayCountFraction> {
        match &self.inner {
            AnyIndex::Ibor(i) => Ok(i.day_count.into()),
            AnyIndex::Overnight(i) => Ok(i.day_count.into()),
            _ => self.not_on_this_kind("day count"),
        }
    }

    /// The calendar the index's fixings are published on.
    ///
    /// The same calendar object the engine resolves, so a caller stepping dates
    /// on it steps them the way the index's own arithmetic does.
    fn fixing_calendar(&self) -> PyResult<PyCalendar> {
        let handle = match &self.inner {
            AnyIndex::Ibor(i) => &i.fixing_calendar,
            AnyIndex::Overnight(i) => &i.fixing_calendar,
            AnyIndex::Fx(i) => &i.fixing_calendar,
            AnyIndex::Price(_) => return self.not_on_this_kind("fixing calendar"),
            _ => return self.untaught("fixing calendar"),
        };
        Ok(PyCalendar::of(
            std::sync::Arc::clone(handle),
            self.inner.name(),
        ))
    }

    /// The fixing lag, in good business days.
    fn fixing_lag_days(&self) -> PyResult<u16> {
        match &self.inner {
            AnyIndex::Ibor(i) => Ok(i.fixing_lag_days),
            AnyIndex::Overnight(i) => Ok(i.publication_lag_days),
            AnyIndex::Fx(i) => Ok(u16::from(i.fixing_lag_days)),
            AnyIndex::Price(_) => self.not_on_this_kind("fixing lag in days"),
            _ => self.untaught("fixing lag in days"),
        }
    }

    /// The index's conventional business-day convention.
    fn business_day_convention(&self) -> PyResult<crate::calendars::PyBusinessDayConvention> {
        match &self.inner {
            AnyIndex::Ibor(i) => Ok(i.business_day_convention().into()),
            AnyIndex::Overnight(i) => Ok(i.business_day_convention().into()),
            _ => self.not_on_this_kind("business-day convention"),
        }
    }

    /// The index's conventional end-of-month rule.
    fn end_of_month(&self) -> PyResult<bool> {
        match &self.inner {
            AnyIndex::Ibor(i) => Ok(i.end_of_month()),
            AnyIndex::Overnight(i) => Ok(i.end_of_month()),
            _ => self.not_on_this_kind("end-of-month rule"),
        }
    }

    /// The region a price index covers.
    fn region(&self) -> PyResult<String> {
        match &self.inner {
            AnyIndex::Price(i) => Ok(i.region.clone()),
            _ => self.not_on_this_kind("region"),
        }
    }

    /// The first day of the lagged reference month for `date` — that date's
    /// month shifted back by this index's observation lag, snapped to the
    /// first.
    ///
    /// **The date `calibration.inflation` names.** Its instruction puts each
    /// calibration instrument's pillar at the swap's lagged observation, and this is how a
    /// caller finds one: the lag rule lives here, so computing it in caller
    /// code would be this library's knowledge written down a second time.
    ///
    /// A zero-coupon inflation swap helper turns the same date into a
    /// choice: it takes the inflation period containing the lagged maturity
    /// and places its pillar at one of that period's two ends. This is the
    /// first of them; `dates.last_day_of_month` reaches the other.
    fn reference_month(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    ) -> PyResult<Date> {
        match &self.inner {
            AnyIndex::Price(i) => Ok(i.reference_month(date)),
            _ => self.not_on_this_kind("a lagged reference month"),
        }
    }

    /// How often a price index publishes, as a frequency code (`1M` for a
    /// monthly CPI). Refused for a rate index, which fixes daily.
    fn publication_frequency(&self) -> PyResult<crate::calendars::PyFrequency> {
        match &self.inner {
            AnyIndex::Price(i) => Ok(i.publication_frequency.into()),
            _ => self.not_on_this_kind("publication frequency"),
        }
    }

    /// A price index's availability lag, in whole months.
    fn observation_lag_months(&self) -> PyResult<u32> {
        match &self.inner {
            AnyIndex::Price(i) => Ok(i.observation_lag_months),
            _ => self.not_on_this_kind("observation lag"),
        }
    }

    /// How a price index maps a coupon date onto its monthly prints.
    fn interpolation(&self) -> PyResult<crate::products::PyIndexInterpolation> {
        match &self.inner {
            AnyIndex::Price(i) => Ok(i.interpolation.into()),
            _ => self.not_on_this_kind("index interpolation"),
        }
    }

    /// The publication date for a rate observed against `accrual_start`.
    ///
    /// The accrual anchor stepped **back** by the index's lag. The inverse
    /// direction to `forecast`, which takes the date a quoted
    /// period starts.
    fn fixing_date(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] accrual_start: Date,
    ) -> PyResult<Date> {
        match &self.inner {
            AnyIndex::Ibor(i) => Ok(i.fixing_date(accrual_start)),
            AnyIndex::Overnight(i) => Ok(i.fixing_date(accrual_start)),
            // For an FX index the date given is the value date, and the
            // answer is the spot fixing date the lag counts back to.
            AnyIndex::Fx(i) => Ok(i.spot_fixing_date(accrual_start)),
            AnyIndex::Price(_) => self.not_on_this_kind("fixing-date arithmetic"),
            _ => self.untaught("fixing-date arithmetic"),
        }
    }

    /// The end of the window a rate valued on `value_date` covers: the value
    /// date advanced by the index's **tenor** under its own conventions.
    ///
    /// Not the coupon's accrual end: a schedule's business-day convention may
    /// have moved a boundary, and the index still quotes its tenor.
    fn maturity_date(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] value_date: Date,
    ) -> PyResult<Date> {
        match &self.inner {
            AnyIndex::Ibor(i) => Ok(i.maturity_date(value_date)),
            _ => self.not_on_this_kind("quoted window"),
        }
    }

    /// The rate this index quotes for a period **starting** on `value_date`,
    /// projected off `curve`.
    ///
    /// The simple forward over the index's own window, on the index's own day
    /// count — the same expression the engine applies to an unfixed coupon, so
    /// this reproduces the rate a priced instrument reports.
    ///
    /// **Not `DiscountCurve.forward_rate`**, which is continuously compounded on
    /// ACT/365 and is a property of the curve rather than of any index. For an
    /// ACT/360 index the two differ.
    ///
    /// A price or FX index refuses: each forecasts through a different seam.
    fn forecast(
        &self,
        curve: &PyDiscountCurve,
        #[pyo3(from_py_with = crate::dates_arg::date)] value_date: Date,
    ) -> PyResult<f64> {
        let view = curve.curve().view::<f64>();
        self.inner
            .forecast(&view as &dyn YieldCurve<f64>, value_date)
            .map_err(crate::err)
    }
}

/// The projection key a Python argument names.
///
/// A `str` is a code the caller typed, and is checked against the registry. An
/// `Index` is a value already in hand, and is taken at its word — there is no
/// typo to catch in an object. Anything else is refused naming what the two
/// accepted shapes are, rather than failing later as a missing curve.
/// The term index a template is stated on: an `Index` value, constructed or
/// resolved, or a registry code. Any other kind of index is refused by name.
pub(crate) fn term_index(argument: &Bound<'_, PyAny>) -> PyResult<helixrs::IborIndex> {
    let (inner, spelling) = if let Ok(spelling) = argument.extract::<String>() {
        (
            helixrs::statics::indices::registry::lookup(&spelling),
            spelling,
        )
    } else if let Ok(index) = argument.extract::<PyIndex>() {
        let spelling = index.fixing_name();
        (Some(index.inner), spelling)
    } else {
        return Err(value_err(
            "a term index is an Index value or its registry code as a string",
        ));
    };
    match inner {
        Some(AnyIndex::Ibor(index)) => Ok(index),
        _ => Err(value_err(format!(
            "{spelling:?} is not a term index; a swap template floats on one"
        ))),
    }
}

/// A rate index as a cross-currency leg takes it: an `Index` value, keyed
/// under its code, or a registry code as a string, keyed under the spelling
/// given. Whether it is a rate index at all is the leg's own refusal.
pub(crate) fn rate_index(argument: &Bound<'_, PyAny>) -> PyResult<(AnyIndex, String)> {
    if let Ok(spelling) = argument.extract::<String>() {
        return match helixrs::statics::indices::registry::lookup(&spelling) {
            Some(index) => Ok((index, spelling)),
            None => Err(value_err(format!(
                "{spelling:?} is not a registered index; give an Index value for one the registry does not carry"
            ))),
        };
    }
    if let Ok(index) = argument.extract::<PyIndex>() {
        let code = index.code.clone().unwrap_or_else(|| match &index.inner {
            AnyIndex::Ibor(i) => i.code(),
            AnyIndex::Overnight(i) => i.code(),
            other => other.name().to_owned(),
        });
        return Ok((index.inner, code));
    }
    Err(value_err(
        "a leg's index is an Index value or its registry code as a string",
    ))
}

pub(crate) fn projection_key(argument: &Bound<'_, PyAny>) -> PyResult<ProjectionKey> {
    if let Ok(spelling) = argument.extract::<String>() {
        return Ok(ProjectionKey::from(spelling));
    }
    if let Ok(index) = argument.extract::<PyIndex>() {
        return Ok(ProjectionKey::from(&index.inner));
    }
    Err(value_err(
        "a projection key is an index code as a string, or an Index",
    ))
}

/// The inflation key a Python market pin names — the same two shapes as
/// [`projection_key`], and the same rule.
///
/// A `str` is the caller's own spelling, taken as given: the inflation key is
/// drawn from no registry, so there is nothing to look it up against. An `Index` value answers its
/// [`code`](helixrs::PriceIndex::code) — the registry code where it is a
/// registered index, its name otherwise — because that is the spelling a linked
/// product declares in `market_data_needs`. Keying under the bare `name` would
/// pin `CPURNSA` where a product asks for `US-CPI-U`, and the curve would never
/// be found.
///
/// An index of another kind is refused by name: a projection index binds through
/// `with_projection`, and silently accepting one here would pin a curve nothing
/// reads.
pub(crate) fn inflation_key(argument: &Bound<'_, PyAny>) -> PyResult<String> {
    if let Ok(spelling) = argument.extract::<String>() {
        return Ok(spelling);
    }
    if let Ok(index) = argument.extract::<PyIndex>() {
        return match &index.inner {
            AnyIndex::Price(price) => Ok(price.code()),
            other => Err(value_err(format!(
                "an inflation key names a price index; this is a {} index",
                other.kind()
            ))),
        };
    }
    Err(value_err(
        "an inflation key is a price-index code as a string, or an Index",
    ))
}

/// The fixing key a Python observation names — the same two shapes as
/// [`projection_key`], for the same namespace: a `str` is checked where it is
/// published, an `Index` value is taken at its word.
pub(crate) fn fixing_key(argument: &Bound<'_, PyAny>) -> PyResult<helixrs::FixingKey> {
    if let Ok(spelling) = argument.extract::<String>() {
        return Ok(helixrs::FixingKey::from(spelling));
    }
    if let Ok(index) = argument.extract::<PyIndex>() {
        return Ok(helixrs::FixingKey::from(&index.inner));
    }
    Err(value_err(
        "a fixing key is an index code as a string, or an Index",
    ))
}
