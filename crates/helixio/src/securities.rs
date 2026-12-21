//! Bond reference data crossed to Python: the specification a bond is stated
//! as, and what a security source is asked.
//!
//! `BondSpec` follows `RecipeSpec` and `CalendarSpec`: a frozen record built
//! from keyword fields, validated by the core's own builder where it is
//! converted, with `of` as the inverse of the conversion. A security source is
//! structural, like every other source: any object with `securities(ask)`.

use jiff::civil::Date;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use helixrs::statics::securities::{CallKind, CallPrice, Callability, CouponType};
use helixrs::{
    BondStatic, DayType, ExDivRule, Frequency, SecurityAnswer, SecurityAsk, SecurityFillError,
};

use crate::named_records::Record;
use crate::records::PyRecords;
use crate::stores::PyFixedRateBond;
use crate::vocab::Named;
use crate::{pickling, value_err};

/// A fixed-coupon bond's reference data stated as data: its identifier and
/// terms, with no market price. `to_bond()` gives the `FixedRateBond` it
/// describes, validated exactly as the core's bond builder validates it;
/// `BondSpec.of(identifier, bond)` is the inverse.
///
/// `identifier` is the security's canonical identifier — the ISIN where it
/// has one — and `aliases` the other identifiers it is known by (a FIGI, a
/// ticker). A market holding the specification finds it by any of them. Every
/// identifier is an opaque string: nothing reads its shape.
///
/// `coupon` is the annual rate as a decimal; `frequency` and `day_count` are
/// spelled as `fixed_rate_bond` spells them. The optional terms: `face`,
/// `settlement_days` (business days), `end_of_month`, `ex_div` as
/// `{"days", "day_type"}`, `calc_method` (a vendor calc-type code, refused where the
/// registry does not hold it), `schedule` (the coupon boundary dates stated
/// whole, superseding generation), `yield_convention` (a street convention:
/// `Default`, `UsStreet`, `UkGilt` or `DeGovt`), `seniority`,
/// `repo_group`, `credit_entity` (spelled `ENTITY/SENIORITY/DOCCLAUSE/CCY`),
/// `coupon_step_days`, `ex_div_dates` as `(coupon_date, ex_div_date)` pairs,
/// `pays_in_kind`, and the two dates that state an irregular period:
/// `first_coupon`, a first coupon more than a period after issue, and
/// `penultimate_coupon`, the last regular coupon before a short or long final
/// period. Either beside a `schedule` is refused by `to_bond`.
///
/// A `calc_method` sets the yield the bond quotes under the `"default"`
/// convention (a bill's simple interest for 990 and 1280, a simple final
/// period for 1014 and 368) and, where the type states one, the day count its
/// accrued interest is counted on (ACT/365 for 368); coupons stay on
/// `day_count`. `coupon_step_days` steps the coupon dates back from maturity
/// in exact days (a Turkish bond's 182) instead of calendar months; a
/// `first_coupon` stated beside it must be the chain's first date.
///
/// `calls` states issuer calls as `(date, clean_price)` pairs, ascending and
/// strictly between issue and maturity. They are data: `to_bond()` is still
/// the bullet to maturity, and only a bond's call yields read them.
///
/// `linker` states an inflation-linked bond's indexation as a record with
/// the keys `index`, `base_index`, `lag_months`, `index_interpolation` and
/// `redemption_floor`, such as `{"index": "US-CPI-U", "base_index": 200.0,
/// "lag_months": 3, "index_interpolation": "Interpolated", "redemption_floor":
/// True}`: the coupon, face and
/// dates are then the real bond's, `to_bond()` is that real twin, and
/// `to_linker()` the inflation-linked bond.
///
/// `accrual_roll` states how the coupon dates roll off non-business days as
/// `{"convention", "calendar"}`, such as `{"convention": "MODFOLLOWING",
/// "calendar": "HKHK"}`: each period
/// accrues between the rolled dates. A specification stating none takes the
/// roll its calculation type implies (1385 rolls modified-following on Hong
/// Kong's calendar), and none otherwise.
///
/// `switch` states a fixed-to-floating bond's switch as `{"date", "index",
/// "margin"}`: the date its fixed coupon ends, callable at par, and the floating
/// index and margin after it. The bond is read to the switch: `to_bond()` is
/// the fixed bullet to the switch date, and `maturity` stays the real one. An
/// index the rate-index registry does not hold raises `ValueError` naming it.
///
/// `coupon_steps` states a step-up (or step-down) coupon as `(date, rate)`
/// pairs, ascending and strictly between issue and maturity: the bond pays
/// `coupon` until the first date, and each rate from its date on. A period
/// accrues at the rate in force when it starts.
///
/// `sinking` states a sinking fund as `(date, amount)` pairs, ascending, each
/// on a coupon date before maturity: `amount` per 100 of the original face is
/// repaid at par on `date`, and the rest at maturity. The bond amortises, and
/// a bond handle's prices are per 100 of the face alive at settlement.
#[pyclass(
    name = "BondSpec",
    frozen,
    eq,
    module = "helixio.bonds",
    from_py_object
)]
#[derive(Clone, PartialEq)]
pub(crate) struct PyBondSpec {
    pub(crate) inner: BondStatic,
}

/// The ex-dividend rule stated as `{"days", "day_type"}`.
fn ex_div_rule(ex_div: &Bound<'_, PyAny>) -> PyResult<ExDivRule> {
    let rule = Record::of(ex_div, "ex_div", &["days", "day_type"], &[])?;
    let day_type: Named<DayType> = rule.field("day_type", |v| v.extract())?;
    Ok(ExDivRule {
        days: rule.field("days", |v| v.extract())?,
        day_type: day_type.value(),
    })
}

/// The switch to floating stated as `{"date", "index", "margin"}`, its index
/// one the rate-index registry holds.
fn float_switch(switch: &Bound<'_, PyAny>) -> PyResult<helixrs::FloatSwitch> {
    use helixrs::statics::indices::{AnyIndex, registry};
    let terms = Record::of(switch, "switch", &["date", "index", "margin"], &[])?;
    let date = terms.field("date", crate::dates_arg::date)?;
    let index: String = terms.field("index", |v| v.extract())?;
    let margin: f64 = terms.field("margin", |v| v.extract())?;
    if !matches!(
        registry::lookup(&index),
        Some(AnyIndex::Overnight(_) | AnyIndex::Ibor(_))
    ) {
        return Err(pyo3::exceptions::PyValueError::new_err(format!(
            "the switch's index {index:?} is not a rate index the registry holds"
        )));
    }
    Ok(helixrs::FloatSwitch::new(date, index, margin))
}

/// The accrual roll stated as `{"convention", "calendar"}`, its calendar one
/// helixio holds.
fn rolled_accrual(accrual_roll: &Bound<'_, PyAny>) -> PyResult<helixrs::AccrualRoll> {
    let terms = Record::of(
        accrual_roll,
        "accrual_roll",
        &["convention", "calendar"],
        &[],
    )?;
    let convention: Named<helixrs::BusinessDayConvention> =
        terms.field("convention", |v| v.extract())?;
    let calendar: String = terms.field("calendar", |v| v.extract())?;
    helixrs::statics::calendars::lookup(&calendar).map_err(|_| {
        pyo3::exceptions::PyValueError::new_err(format!(
            "the accrual roll's calendar {calendar:?} is not one helixio holds"
        ))
    })?;
    Ok(helixrs::AccrualRoll::new(convention.value(), calendar))
}

/// The indexation stated as `{"index", "base_index", "lag_months",
/// "index_interpolation", "redemption_floor"}`, its index a price index the
/// registry holds.
fn linker_terms(linker: &Bound<'_, PyAny>) -> PyResult<helixrs::LinkerTerms> {
    use helixrs::statics::indices::{AnyIndex, registry};
    let terms = Record::of(
        linker,
        "linker",
        &[
            "index",
            "base_index",
            "lag_months",
            "index_interpolation",
            "redemption_floor",
        ],
        &[],
    )?;
    let index: String = terms.field("index", |v| v.extract())?;
    let index_interpolation: Named<helixrs::statics::indices::price::IndexInterpolation> =
        terms.field("index_interpolation", |v| v.extract())?;
    if !matches!(registry::lookup(&index), Some(AnyIndex::Price(_))) {
        return Err(pyo3::exceptions::PyValueError::new_err(format!(
            "the linker's index {index:?} is not a price index the registry holds"
        )));
    }
    Ok(helixrs::LinkerTerms::new(
        index,
        terms.field("base_index", |v| v.extract())?,
        terms.field("lag_months", |v| v.extract())?,
        index_interpolation.value(),
        terms.field("redemption_floor", |v| v.extract())?,
    ))
}

#[pymethods]
impl PyBondSpec {
    #[new]
    #[pyo3(signature = (
        identifier, currency, issue, maturity, *, coupon, frequency, day_count,
        face = 100.0, aliases = Vec::new(), settlement_days = 0, end_of_month = false,
        ex_div = None, calc_method = None, schedule = None, yield_convention = None,
        seniority = None, repo_group = None, credit_entity = None,
        coupon_step_days = None, ex_div_dates = None, pays_in_kind = false,
        first_coupon = None, penultimate_coupon = None, calls = None, switch = None,
        coupon_steps = None, sinking = None, accrual_roll = None, linker = None,
    ))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        identifier: String,
        currency: &str,
        #[pyo3(from_py_with = crate::dates_arg::date)] issue: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
        coupon: f64,
        frequency: Named<Frequency>,
        day_count: crate::calendars::DayCount,
        face: f64,
        aliases: Vec<String>,
        settlement_days: u16,
        end_of_month: bool,
        ex_div: Option<&Bound<'_, PyAny>>,
        calc_method: Option<u16>,
        #[pyo3(from_py_with = crate::dates_arg::optional_dates)] schedule: Option<Vec<Date>>,
        yield_convention: Option<Named<helixrs::YieldQuoteConvention>>,
        seniority: Option<Named<helixrs::Seniority>>,
        repo_group: Option<String>,
        credit_entity: Option<&str>,
        coupon_step_days: Option<u16>,
        ex_div_dates: Option<&Bound<'_, PyAny>>,
        pays_in_kind: bool,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] first_coupon: Option<Date>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] penultimate_coupon: Option<Date>,
        calls: Option<&Bound<'_, PyAny>>,
        switch: Option<&Bound<'_, PyAny>>,
        coupon_steps: Option<&Bound<'_, PyAny>>,
        sinking: Option<&Bound<'_, PyAny>>,
        accrual_roll: Option<&Bound<'_, PyAny>>,
        linker: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let mut inner = BondStatic::new(helixrs::BondStaticTerms {
            instrument_id: identifier,
            currency: crate::currency(currency)?,
            coupon_rate: coupon,
            coupon_type: CouponType::Fixed,
            day_count: day_count.convention(),
            payment_frequency: frequency.value(),
            face_amount: face,
            issue,
            maturity,
        })
        .with_aliases(aliases)
        .with_settlement_days(settlement_days)
        .with_end_of_month(end_of_month);
        inner.ex_div = ex_div.map(ex_div_rule).transpose()?;
        inner.calc_method = calc_method;
        inner.schedule_override = schedule;
        if let Some(convention) = yield_convention {
            inner.yield_convention = street_convention(convention.value())?;
        }
        inner.seniority = seniority.map(Named::value);
        inner.repo_group = repo_group;
        inner.credit_entity = credit_entity.map(crate::credit_id).transpose()?;
        inner.coupon_step_days = coupon_step_days;
        inner.ex_div_dates = ex_div_dates.map(crate::dates_arg::date_pairs).transpose()?;
        inner.pays_in_kind = pays_in_kind;
        inner.first_coupon = first_coupon;
        inner.penultimate_coupon = penultimate_coupon;
        if let Some(calls) = calls {
            inner.call_put_schedule = crate::dates_arg::dated_values(calls)?
                .into_iter()
                .map(|(date, price)| Callability {
                    kind: CallKind::Call,
                    date,
                    price: CallPrice::Clean(price),
                })
                .collect();
        }
        inner.switch = switch.map(float_switch).transpose()?;
        if let Some(steps) = coupon_steps {
            inner.coupon_steps = crate::dates_arg::dated_values(steps)?
                .into_iter()
                .map(|(date, rate)| helixrs::CouponStep::new(date, rate))
                .collect();
        }
        if let Some(sinking) = sinking {
            inner.sinking = crate::dates_arg::dated_values(sinking)?
                .into_iter()
                .map(|(date, amount)| helixrs::SinkingPayment::new(date, amount))
                .collect();
        }
        inner.accrual_roll = accrual_roll.map(rolled_accrual).transpose()?;
        inner.linker = linker.map(linker_terms).transpose()?;
        Ok(PyBondSpec { inner })
    }

    /// The specification stating `bond` under `identifier` — the inverse of
    /// `to_bond`. A bond carrying a term a specification cannot state (a
    /// payment calendar, a settlement lag on another calendar than its
    /// currency's, a rolled accrual) raises `ValueError` naming `identifier`.
    /// A settlement lag on its currency's calendar is stated as
    /// `settlement_days`, and the calculation type it was booked under as
    /// `calc_method`. A notional profile is stated as a
    /// sinking fund. An irregular first
    /// or final period is stated as `first_coupon` or `penultimate_coupon`.
    #[staticmethod]
    #[pyo3(signature = (identifier, bond, aliases = Vec::new()))]
    fn of(identifier: String, bond: &PyFixedRateBond, aliases: Vec<String>) -> PyResult<Self> {
        Ok(PyBondSpec {
            inner: BondStatic::of(identifier, &bond.inner)
                .map_err(value_err)?
                .with_aliases(aliases),
        })
    }

    /// The bond this specification describes. Terms the bond builder refuses
    /// — a maturity not after issue, an unregistered calc type — raise
    /// `ValueError` naming the specification's identifier.
    fn to_bond(&self) -> PyResult<PyFixedRateBond> {
        Ok(PyFixedRateBond {
            inner: self.inner.to_bond().map_err(value_err)?,
        })
    }

    /// The canonical identifier.
    #[getter]
    fn identifier(&self) -> String {
        self.inner.instrument_id.clone()
    }

    /// The other identifiers the security is known by.
    #[getter]
    fn aliases(&self) -> Vec<String> {
        self.inner.aliases.clone()
    }

    /// The currency code.
    #[getter]
    fn currency(&self) -> String {
        self.inner.currency.clone()
    }

    /// The annual coupon rate, as a decimal.
    #[getter]
    fn coupon(&self) -> f64 {
        self.inner.coupon_rate
    }

    /// The coupon frequency.
    #[getter]
    fn frequency(&self) -> crate::calendars::PyFrequency {
        self.inner.payment_frequency.into()
    }

    /// The accrual day count.
    #[getter]
    fn day_count(&self) -> crate::calendars::PyDayCountFraction {
        self.inner.day_count.into()
    }

    /// The redeemed par.
    #[getter]
    fn face(&self) -> f64 {
        self.inner.face_amount
    }

    /// The first accrual date.
    #[getter]
    fn issue(&self) -> Date {
        self.inner.issue
    }

    /// The maturity date.
    #[getter]
    fn maturity(&self) -> Date {
        self.inner.maturity
    }

    /// The date of an irregular first coupon, where the specification states
    /// one.
    #[getter]
    fn first_coupon(&self) -> Option<Date> {
        self.inner.first_coupon
    }

    /// The date of the last regular coupon before an irregular final period,
    /// where the specification states one.
    #[getter]
    fn penultimate_coupon(&self) -> Option<Date> {
        self.inner.penultimate_coupon
    }

    /// The issuer calls at a fixed clean price, as `(date, clean_price)`
    /// pairs in date order; empty for a bullet.
    #[getter]
    fn calls(&self) -> Vec<(Date, f64)> {
        fixed_calls(&self.inner)
    }

    /// The indexation of an inflation-linked bond, as the record the
    /// constructor takes — `index`, `base_index`, `lag_months`,
    /// `index_interpolation`, `redemption_floor` — or `None` for a nominal bond.
    #[getter]
    fn linker<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyDict>>> {
        let Some(l) = self.inner.linker.as_ref() else {
            return Ok(None);
        };
        {
            let interpolation = l.interpolation.code();
            let terms = PyDict::new(py);
            terms.set_item("index", &l.index)?;
            terms.set_item("base_index", l.base_index)?;
            terms.set_item("lag_months", l.lag_months)?;
            terms.set_item("index_interpolation", interpolation)?;
            terms.set_item("redemption_floor", l.redemption_floor)?;
            Ok(Some(terms))
        }
    }

    /// The inflation-linked bond this specification describes, its real twin
    /// being what `to_bond` returns. Raises `ValueError` naming the
    /// identifier for a specification with no linker terms.
    fn to_linker(&self) -> PyResult<crate::PyInstrument> {
        let linker = self.inner.to_linker().map_err(|e| {
            pyo3::exceptions::PyValueError::new_err(format!(
                "security {}: {e}",
                self.inner.instrument_id
            ))
        })?;
        Ok(crate::products::wrap(
            helixrs::instruments::AnyInstrument::InflationLinkedBond(Box::new(linker)),
        ))
    }

    /// How the coupon dates roll off non-business days, as the record the
    /// constructor takes — `convention`, `calendar` — or `None` where the
    /// specification states no roll (its calculation method may still imply
    /// one).
    #[getter]
    fn accrual_roll<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyDict>>> {
        let Some(roll) = self.inner.accrual_roll.as_ref() else {
            return Ok(None);
        };
        let terms = PyDict::new(py);
        terms.set_item("convention", roll.convention.code())?;
        terms.set_item("calendar", &roll.calendar)?;
        Ok(Some(terms))
    }

    /// The switch to floating, as the record the constructor takes — `date`,
    /// `index`, `margin` — or `None` for a fixed bond to maturity.
    #[getter]
    fn switch<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyDict>>> {
        let Some(switch) = self.inner.switch.as_ref() else {
            return Ok(None);
        };
        let terms = PyDict::new(py);
        terms.set_item("date", switch.date)?;
        terms.set_item("index", &switch.index)?;
        terms.set_item("margin", switch.margin)?;
        Ok(Some(terms))
    }

    /// The coupon steps, as `(date, rate)` pairs in date order; empty for a
    /// bond paying one coupon for its whole life.
    #[getter]
    fn coupon_steps(&self) -> Vec<(Date, f64)> {
        self.inner
            .coupon_steps
            .iter()
            .map(|step| (step.date, step.rate))
            .collect()
    }

    /// The sinking fund, as `(date, amount)` pairs in date order, each amount
    /// per 100 of the original face; empty for a bond redeemed whole at
    /// maturity.
    #[getter]
    fn sinking(&self) -> Vec<(Date, f64)> {
        self.inner
            .sinking
            .iter()
            .map(|payment| (payment.date, payment.amount))
            .collect()
    }

    /// `pickle` support: the specification as the core's saved state.
    fn __reduce__<'py>(
        &self,
        py: Python<'py>,
    ) -> PyResult<(Py<PyAny>, (Bound<'py, pyo3::types::PyBytes>,))> {
        let rebuild = py.get_type::<Self>().getattr("_from_state")?.unbind();
        Ok((rebuild, (pickling::saved(py, &self.inner)?,)))
    }

    /// The specification `__reduce__` saved. Not a constructor a caller writes.
    #[staticmethod]
    fn _from_state(py: Python<'_>, state: &[u8]) -> PyResult<Self> {
        Ok(PyBondSpec {
            inner: pickling::read(py, state)?,
        })
    }

    fn __repr__(&self) -> String {
        use std::fmt::Write;
        let date = |d: Date| format!("datetime.date({}, {}, {})", d.year(), d.month(), d.day());
        let mut out = format!(
            "BondSpec({:?}, {:?}, {}, {}, coupon={:?}, frequency={}, day_count={}",
            self.inner.instrument_id,
            self.inner.currency,
            date(self.inner.issue),
            date(self.inner.maturity),
            self.inner.coupon_rate,
            crate::calendars::frequency_spelling(self.inner.payment_frequency),
            crate::calendars::day_count_spelling(self.inner.day_count),
        );
        if (self.inner.face_amount - 100.0).abs() > 0.0 {
            let _ = write!(out, ", face={:?}", self.inner.face_amount);
        }
        if !self.inner.aliases.is_empty() {
            let _ = write!(out, ", aliases={:?}", self.inner.aliases);
        }
        if let Some(first) = self.inner.first_coupon {
            let _ = write!(out, ", first_coupon={}", date(first));
        }
        if let Some(penultimate) = self.inner.penultimate_coupon {
            let _ = write!(out, ", penultimate_coupon={}", date(penultimate));
        }
        let calls = fixed_calls(&self.inner);
        if !calls.is_empty() {
            let stated: Vec<String> = calls
                .iter()
                .map(|(d, price)| format!("({}, {price:?})", date(*d)))
                .collect();
            let _ = write!(out, ", calls=[{}]", stated.join(", "));
        }
        if let Some(l) = &self.inner.linker {
            let _ = write!(
                out,
                ", linker={{\"index\": {:?}, \"base_index\": {:?}, \"lag_months\": {}, \"index_interpolation\": {:?}, \"redemption_floor\": {}}}",
                l.index,
                l.base_index,
                l.lag_months,
                l.interpolation.code(),
                if l.redemption_floor { "True" } else { "False" }
            );
        }
        if let Some(roll) = &self.inner.accrual_roll {
            let _ = write!(
                out,
                ", accrual_roll={{\"convention\": {:?}, \"calendar\": {:?}}}",
                roll.convention.code(),
                roll.calendar
            );
        }
        if let Some(switch) = &self.inner.switch {
            let _ = write!(
                out,
                ", switch={{\"date\": {}, \"index\": {:?}, \"margin\": {:?}}}",
                date(switch.date),
                switch.index,
                switch.margin
            );
        }
        if !self.inner.coupon_steps.is_empty() {
            let stated: Vec<String> = self
                .inner
                .coupon_steps
                .iter()
                .map(|step| format!("({}, {:?})", date(step.date), step.rate))
                .collect();
            let _ = write!(out, ", coupon_steps=[{}]", stated.join(", "));
        }
        if !self.inner.sinking.is_empty() {
            let stated: Vec<String> = self
                .inner
                .sinking
                .iter()
                .map(|payment| format!("({}, {:?})", date(payment.date), payment.amount))
                .collect();
            let _ = write!(out, ", sinking=[{}]", stated.join(", "));
        }
        out.push(')');
        out
    }
}

/// The issuer calls at a fixed clean price a static states, in its order.
pub(crate) fn fixed_calls(stat: &BondStatic) -> Vec<(Date, f64)> {
    stat.call_put_schedule
        .iter()
        .filter_map(|entry| match (entry.kind, &entry.price) {
            (CallKind::Call, CallPrice::Clean(price)) => Some((entry.date, *price)),
            _ => None,
        })
        .collect()
}

/// The street convention a specification states. A static carries the
/// market's street convention only; a fixed compounding is a way to quote a
/// yield, chosen where the yield is read.
fn street_convention(
    convention: helixrs::YieldQuoteConvention,
) -> PyResult<helixrs::statics::securities::StreetYieldConvention> {
    use helixrs::YieldQuoteConvention as Quote;
    use helixrs::statics::securities::StreetYieldConvention as Street;
    match convention {
        Quote::Default => Ok(Street::Default),
        Quote::UsStreet => Ok(Street::UsStreet),
        Quote::UkGilt => Ok(Street::UkGilt),
        Quote::DeGovt => Ok(Street::DeGovt),
        other => Err(pyo3::exceptions::PyValueError::new_err(format!(
            "a bond specification states a street yield convention — Default, UsStreet, \
             UkGilt or DeGovt — and {} is a compounding to quote a yield in",
            other.code()
        ))),
    }
}

/// What a security source is asked about: the identifiers a market does not
/// hold, and whether their quotes are wanted with them. The reference data
/// has no date — it is always the latest the source holds; `quotes_as_of`
/// dates the quotes alone, and `names_as_of` which security a name that
/// moves, such as a government benchmark, means.
#[pyclass(name = "SecurityAsk", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub(crate) struct PySecurityAsk {
    pub(crate) inner: SecurityAsk,
}

#[pymethods]
impl PySecurityAsk {
    /// The identifiers asked for, in the order they were named, each once.
    /// Opaque strings — an ISIN, a FIGI, a ticker: the source decides.
    #[getter]
    fn ids(&self) -> Vec<String> {
        self.inner.ids.clone()
    }

    /// The date quotes are wanted at — the market's own — or `None` where
    /// only reference data is asked for. A source that serves prices answers
    /// them in a `SecurityAnswer`; one that does not may ignore this.
    #[getter]
    fn quotes_as_of(&self) -> Option<Date> {
        self.inner.quotes_as_of
    }

    /// The date a name that moves is read at — the market's own, whether or
    /// not quotes are wanted — or `None` on an undated market. A government
    /// benchmark is another bond a year on: this says which day's. It dates
    /// which security a name means, never the reference data. A source whose
    /// identifiers are all securities ignores it.
    #[getter]
    fn names_as_of(&self) -> Option<Date> {
        self.inner.names_as_of
    }

    fn __repr__(&self) -> String {
        let dated = |name: &str, date: Option<Date>| {
            date.map_or_else(String::new, |date| format!(", {name}={date}"))
        };
        format!(
            "SecurityAsk(ids={:?}{}{})",
            self.inner.ids,
            dated("quotes_as_of", self.inner.quotes_as_of),
            dated("names_as_of", self.inner.names_as_of),
        )
    }
}

/// What a security source answers when it serves quotes with its reference
/// data: `securities`, a mapping of each identifier exactly as asked to the
/// `bonds.BondSpec` that answers it, and `bond_quotes`, a list of
/// `(id, observed, value, measure)` at the ask's `quotes_as_of` — the measure
/// `"clean"`, `"dirty"`, `"yield"` or `"spread"`. A source with no prices
/// returns the plain mapping instead.
#[pyclass(name = "SecurityAnswer", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub(crate) struct PySecurityAnswer {
    pub(crate) inner: SecurityAnswer,
}

#[pymethods]
impl PySecurityAnswer {
    #[new]
    #[pyo3(signature = (securities, bond_quotes=Vec::new()))]
    fn new(
        securities: &Bound<'_, PyDict>,
        #[pyo3(from_py_with = crate::dates_arg::named_tagged_values_dated)] bond_quotes: Vec<(
            String,
            f64,
            String,
            Date,
        )>,
    ) -> PyResult<Self> {
        // not-a-core-error: the argument's Python type is wrong; the core never saw it.
        let securities = statics_of(securities).ok_or_else(|| {
            pyo3::exceptions::PyTypeError::new_err(
                "securities is a mapping of each asked identifier to a helixio.bonds.BondSpec",
            )
        })?;
        Ok(PySecurityAnswer {
            inner: SecurityAnswer {
                securities,
                bond_quotes: crate::sources::bond_quote_marks(bond_quotes)?,
            },
        })
    }

    /// The specifications, by the identifier each answers as it was asked.
    #[getter]
    fn securities(&self) -> std::collections::BTreeMap<String, PyBondSpec> {
        self.inner
            .securities
            .iter()
            .map(|(asked, stat)| {
                (
                    asked.clone(),
                    PyBondSpec {
                        inner: stat.clone(),
                    },
                )
            })
            .collect()
    }

    /// The quotes: `id`, `observed`, `value`, `measure`.
    #[getter]
    fn bond_quotes(&self) -> PyRecords {
        crate::sources::bond_quote_records(&self.inner.bond_quotes)
    }

    fn __repr__(&self) -> String {
        format!(
            "SecurityAnswer(securities={}, bond_quotes={})",
            self.inner.securities.len(),
            self.inner.bond_quotes.len()
        )
    }
}

/// A mapping of each identifier, exactly as asked, to the `BondSpec` that
/// answers it.
fn statics_of(mapping: &Bound<'_, PyDict>) -> Option<Vec<(String, BondStatic)>> {
    mapping
        .iter()
        .map(|(asked, spec)| {
            let asked: String = asked.extract().ok()?;
            let spec = spec.extract::<PyRef<'_, PyBondSpec>>().ok()?;
            Some((asked, spec.inner.clone()))
        })
        .collect()
}

/// A source's `securities(ask)` answer: a `SecurityAnswer`, or the plain
/// mapping of identifiers to specifications, which carries no quote.
pub(crate) fn answered(out: &Bound<'_, PyAny>) -> Option<SecurityAnswer> {
    if let Ok(answer) = out.extract::<PyRef<'_, PySecurityAnswer>>() {
        return Some(answer.inner.clone());
    }
    let mapping = out.cast::<PyDict>().ok()?;
    statics_of(mapping).map(SecurityAnswer::from)
}

/// A fill's refusal: unanswered identifiers as `SnapshotError` carrying a
/// `gaps` table (`family` `security`, `key` the identifier), a source's
/// failure as `SourceError` with the source's own exception as its cause, and
/// an invalid or conflicting specification as `ValueError` naming it.
pub(crate) fn fill_err(py: Python<'_>, e: &SecurityFillError) -> PyErr {
    use helixrs::market::frame::{Column, Records};
    match e {
        SecurityFillError::Unanswered(ids) => {
            let raised = crate::SnapshotError::new_err(e.to_string());
            let table = PyRecords::new(Records::new(vec![
                (
                    "family",
                    Column::Text(ids.iter().map(|_| "security".to_owned()).collect()),
                ),
                ("key", Column::Text(ids.clone())),
            ]));
            let _ = raised.value(py).setattr("gaps", table);
            raised
        }
        SecurityFillError::Source(source) => crate::sources::source_err(source),
        _ => value_err(e),
    }
}
