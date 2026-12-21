//! Template values, convention overrides and template-bound constructors.

use super::{
    PyProductBuilder, RepoDraft, basis_on, contract_on, family_of, far_date, fra_between, fra_on,
    future_between, future_on, ordered, registered_code, repo_on, stated_dates, template, wrap,
    wrong_family, xccy_on, xccy_quote, zcs_between, zcs_on,
};
use crate::stores::PyFixedRateBond;
use crate::vocab::Named;
use crate::{PyInstrument, currency, err, value_err};
use helixrs::instruments::AnyInstrument;
use helixrs::statics::templates::xccy::IborProjection;
use helixrs::statics::templates::{AnyTemplate, SwapLeg, registry};
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// Whether `leg` names `wanted` on a single-currency swap template, under
/// the core's spelling rule. A spelling that names neither leg is `false`,
/// so the caller's own refusal reports it.
/// A template's leg as a Python caller names it: a member of the vocabulary
/// the template's family reads (`SwapLeg`, or a cross-currency leg), or a
/// spelling, which on a cross-currency template may be the leg's currency.
///
/// Held as the spelling, because which vocabulary reads it depends on the
/// template the method is called on.
#[derive(Clone, Debug)]
pub(crate) struct LegName(pub(crate) String);

impl From<&str> for LegName {
    fn from(spelling: &str) -> Self {
        LegName(spelling.to_owned())
    }
}

impl<'py> FromPyObject<'_, 'py> for LegName {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(spelling) = ob.extract::<String>() {
            return Ok(LegName(spelling));
        }
        if let Ok(leg) = ob.extract::<super::PySwapLeg>() {
            return Ok(LegName(SwapLeg::from(leg).code().to_owned()));
        }
        if let Ok(leg) = ob.extract::<super::PyXccyLegSide>() {
            return Ok(LegName(helixrs::XccyLegSide::from(leg).code().to_owned()));
        }
        let got = ob
            .get_type()
            .name()
            .map_or_else(|_| "an object".to_owned(), |n| n.to_string());
        Err(PyValueError::new_err(format!(
            "a template leg is a SwapLeg, an XccyLegSide or its spelling as a string; got {got}"
        )))
    }
}

fn is_swap_leg(leg: &str, wanted: SwapLeg) -> bool {
    leg.parse::<SwapLeg>() == Ok(wanted)
}

/// A resolved convention template, and the code it resolved from.
///
/// The module-level constructors take a template **code** and resolve
/// conventions from the registry, which is the right default and stays. This is
/// the other path: a template a caller can modify before building from it.
///
/// Frozen. Every `with_*` returns a new `Template` and leaves the receiver
/// alone, as the Rust builders do.
#[pyclass(name = "Template", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub struct PyTemplate {
    pub(super) inner: AnyTemplate,
    pub(super) code: String,
    /// Whether the conventions may differ from the registry's under `code`:
    /// set by every override, and on a template built off the registry.
    pub(super) customised: bool,
}

/// A `template` argument: a `Template`, registered or customised, or the code
/// of a registered one. Every function that takes a template takes either.
pub(crate) struct TemplateArg {
    pub(crate) inner: AnyTemplate,
    pub(crate) code: String,
    /// Whether the conventions differ from the registry's under this code — a
    /// `Template` refined with an override setter, or one built off-registry.
    customised: bool,
}

impl<'py> FromPyObject<'_, 'py> for TemplateArg {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(held) = ob.extract::<PyRef<'_, PyTemplate>>() {
            return Ok(Self {
                inner: held.inner.clone(),
                code: held.code.clone(),
                customised: held.customised,
            });
        }
        let Ok(code) = ob.extract::<String>() else {
            return Err(pyo3::exceptions::PyTypeError::new_err(format!(
                "a template is a Template or the code of a registered one, not a {}",
                ob.get_type().name()?
            )));
        };
        Ok(Self {
            inner: super::template(&code)?,
            code,
            customised: false,
        })
    }
}

impl TemplateArg {
    /// The code, for a function that reads the registered conventions by it.
    /// A customised `Template` is refused rather than read as the registered
    /// one it was refined from, which would drop what the caller changed.
    pub(crate) fn registered_code(&self, function: &str) -> PyResult<&str> {
        if self.customised {
            return Err(crate::value_err(format!(
                "{function} reads the registered template {:?} by its code, and this Template \
                 carries conventions the registry does not; pass the code, or a Template \
                 that has not been customised",
                self.code
            )));
        }
        Ok(&self.code)
    }
}

/// A `template` argument of a function that reads the registered conventions
/// by code: a registered code, or a `Template` that has not been customised.
/// Dereferences to the code.
#[derive(Clone)]
pub(crate) struct TemplateCode(String);

impl<'py> FromPyObject<'_, 'py> for TemplateCode {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        // A code is passed on as written: the function it reaches refuses an
        // unknown one in its own words, naming what it could have been.
        if let Ok(code) = ob.extract::<String>() {
            return Ok(Self(code));
        }
        let template = TemplateArg::extract(ob)?;
        template
            .registered_code("this function")
            .map(|code| Self(code.to_owned()))
    }
}

impl From<&str> for TemplateCode {
    fn from(code: &str) -> Self {
        Self(code.to_owned())
    }
}

impl std::ops::Deref for TemplateCode {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

/// A builder applied to a family that carries the convention but whose
/// constructor here cannot read it.
///
/// Distinct from [`no_such_convention`] because the field is real. Telling a
/// caller their template "carries no spot lag" when it plainly does would send
/// them looking for the wrong thing.
fn inert_convention(code: &str, found: &AnyTemplate, convention_name: &str) -> PyErr {
    PyValueError::new_err(format!(
        "{code} is a {} template: its {convention_name} only sets a default start date, \
         and this constructor takes an explicit one, so the override would change \
         nothing. Pass the dates you want instead.",
        family_of(found)
    ))
}

impl PyTemplate {
    /// This template's rate-future conventions, or the family refusal.
    fn future(&self) -> PyResult<&helixrs::statics::templates::FutureTemplate> {
        match &self.inner {
            AnyTemplate::Future(t) => Ok(t),
            other => Err(wrong_family(&self.code, other, "rate future")),
        }
    }

    /// `inner` under this template's code — every `with_*` rebuilds through
    /// here, so the tail of each override is one line rather than four.
    fn rebuilt(&self, inner: AnyTemplate) -> Self {
        Self {
            inner,
            code: self.code.clone(),
            customised: true,
        }
    }

    /// An override the overnight and vanilla swap families carry and whose
    /// `vanilla_swap` constructor here reads: `ois` and `vanilla` rebuild
    /// their template, a CDS carries the field but has no constructor for it
    /// to reach, and every other family is refused by name. One dispatch for
    /// the whole payment-override family, so adding a family means one arm
    /// here rather than one per method.
    fn swap_override(
        &self,
        what: &str,
        ois: impl FnOnce(
            helixrs::statics::templates::OisTemplate,
        ) -> helixrs::statics::templates::OisTemplate,
        vanilla: impl FnOnce(
            helixrs::statics::templates::SwapTemplate,
        ) -> helixrs::statics::templates::SwapTemplate,
    ) -> PyResult<Self> {
        let inner = match self.inner.clone() {
            AnyTemplate::Ois(t) => AnyTemplate::Ois(ois(t)),
            AnyTemplate::Vanilla(t) => AnyTemplate::Vanilla(vanilla(t)),
            other @ AnyTemplate::Cds(_) => {
                return Err(unreachable_convention(&self.code, &other, what));
            }
            other => return Err(no_such_convention(&self.code, &other, what)),
        };
        Ok(self.rebuilt(inner))
    }

    /// A single-currency swap template's `leg` (`"fixed"` or `"float"`) with
    /// the per-leg terms given; a term the family does not carry on that leg
    /// is refused by name rather than ignored.
    /// A vanilla or zero-coupon template's float leg forwarding over its own
    /// accrual (`"accrual_period"`, par coupons) or its index's window.
    fn with_float_projection(
        self,
        leg: &str,
        projection: Option<IborProjection>,
    ) -> PyResult<Self> {
        let Some(p) = projection else {
            return Ok(self);
        };
        let par = matches!(p, IborProjection::AccrualPeriod);
        match self.inner.clone() {
            AnyTemplate::Vanilla(t) if is_swap_leg(leg, SwapLeg::Float) => {
                Ok(self.rebuilt(AnyTemplate::Vanilla(t.with_par_coupons(par))))
            }
            AnyTemplate::Zcs(t) if is_swap_leg(leg, SwapLeg::Float) => {
                Ok(self.rebuilt(AnyTemplate::Zcs(t.with_par_coupons(par))))
            }
            _ => Err(PyValueError::new_err(format!(
                "{}: only the float leg forwards over a window; its fixed leg takes no \
                 `projection`",
                self.code
            ))),
        }
    }

    /// This vanilla template with its fixed leg rolling under `convention`,
    /// the floating leg keeping the template's: the one schedule term a
    /// vanilla template carries per leg.
    fn with_fixed_business_day(
        self,
        leg: &str,
        convention: Option<helixrs::BusinessDayConvention>,
    ) -> PyResult<Self> {
        let Some(convention) = convention else {
            return Ok(self);
        };
        match self.inner.clone() {
            AnyTemplate::Vanilla(mut t) if is_swap_leg(leg, SwapLeg::Fixed) => {
                t.fixed_business_day_convention = Some(convention);
                Ok(self.rebuilt(AnyTemplate::Vanilla(t)))
            }
            _ => Err(PyValueError::new_err(format!(
                "{}: only a vanilla template's fixed leg rolls on a convention of its own; \
                 set `business_day_convention` on the template as a whole",
                self.code
            ))),
        }
    }

    fn single_currency_leg(
        &self,
        leg: &str,
        frequency: Option<helixrs::Frequency>,
        day_count: Option<helixrs::DayCountFraction>,
        compounding: Option<helixrs::AccrualCompounding>,
    ) -> PyResult<Self> {
        let fixed = match leg.parse::<SwapLeg>() {
            Ok(SwapLeg::Fixed) => true,
            Ok(SwapLeg::Float) => false,
            Err(_) => {
                return Err(PyValueError::new_err(format!(
                    "{}: a {} template's legs are \"fixed\" and \"float\", not {leg:?}",
                    self.code,
                    family_of(&self.inner)
                )));
            }
        };
        let refuse = |term: &str| {
            PyValueError::new_err(format!(
                "{} is a {} template and its {leg} leg carries no `{term}`",
                self.code,
                family_of(&self.inner)
            ))
        };
        let inner = match self.inner.clone() {
            AnyTemplate::Ois(mut t) => {
                if fixed {
                    if compounding.is_some() {
                        return Err(refuse("accrual_compounding"));
                    }
                    t.fixed_frequency = frequency.unwrap_or(t.fixed_frequency);
                    t.fixed_day_count = day_count.unwrap_or(t.fixed_day_count);
                } else {
                    // The float leg's period and day count are the index's.
                    if frequency.is_some() {
                        return Err(refuse("frequency"));
                    }
                    if day_count.is_some() {
                        return Err(refuse("day_count"));
                    }
                    t.accumulation = compounding.unwrap_or(t.accumulation);
                }
                AnyTemplate::Ois(t)
            }
            AnyTemplate::Vanilla(mut t) => {
                if compounding.is_some() {
                    return Err(refuse("accrual_compounding"));
                }
                if fixed {
                    t.fixed_frequency = frequency.unwrap_or(t.fixed_frequency);
                    t.fixed_day_count = day_count.unwrap_or(t.fixed_day_count);
                } else {
                    // The float leg accrues on its index's day count.
                    if day_count.is_some() {
                        return Err(refuse("day_count"));
                    }
                    t.float_frequency = frequency.unwrap_or(t.float_frequency);
                }
                AnyTemplate::Vanilla(t)
            }
            AnyTemplate::Zcs(mut t) => {
                if fixed {
                    // The fixed leg pays once, at maturity.
                    if frequency.is_some() {
                        return Err(refuse("frequency"));
                    }
                    t.fixed_day_count = day_count.unwrap_or(t.fixed_day_count);
                    t.fixed_compounding = compounding.unwrap_or(t.fixed_compounding);
                } else {
                    if compounding.is_some() {
                        return Err(refuse("accrual_compounding"));
                    }
                    t.float_frequency = frequency.unwrap_or(t.float_frequency);
                    t.float_day_count = day_count.unwrap_or(t.float_day_count);
                }
                AnyTemplate::Zcs(t)
            }
            other => return Err(no_such_convention(&self.code, &other, "per-leg terms")),
        };
        Ok(self.rebuilt(inner))
    }

    /// As [`swap_override`](Self::swap_override), for the overrides the
    /// schedule-deriving families also read: a zero-coupon swap advances its
    /// start under them, an FRA its spot and forward start. A deposit, an FX
    /// swap and the meeting-dated OIS carry them with no constructor here to
    /// reach, and every other family is refused by name.
    fn schedule_override(
        &self,
        what: &str,
        ois: impl FnOnce(
            helixrs::statics::templates::OisTemplate,
        ) -> helixrs::statics::templates::OisTemplate,
        vanilla: impl FnOnce(
            helixrs::statics::templates::SwapTemplate,
        ) -> helixrs::statics::templates::SwapTemplate,
        zcs: impl FnOnce(
            helixrs::statics::templates::ZcsTemplate,
        ) -> helixrs::statics::templates::ZcsTemplate,
        fra: impl FnOnce(
            helixrs::statics::templates::FraTemplate,
        ) -> helixrs::statics::templates::FraTemplate,
    ) -> PyResult<Self> {
        let inner = match self.inner.clone() {
            AnyTemplate::Ois(t) => AnyTemplate::Ois(ois(t)),
            AnyTemplate::Vanilla(t) => AnyTemplate::Vanilla(vanilla(t)),
            AnyTemplate::Zcs(t) => AnyTemplate::Zcs(zcs(t)),
            AnyTemplate::Fra(t) => AnyTemplate::Fra(fra(t)),
            other @ (AnyTemplate::Cds(_)
            | AnyTemplate::Deposit(_)
            | AnyTemplate::FxSwap(_)
            | AnyTemplate::MeetingOis(_)) => {
                return Err(unreachable_convention(&self.code, &other, what));
            }
            other => return Err(no_such_convention(&self.code, &other, what)),
        };
        Ok(self.rebuilt(inner))
    }
}

/// A builder applied to a family that carries the convention and whose product
/// reads it, but which this class cannot build.
fn unreachable_convention(code: &str, found: &AnyTemplate, convention_name: &str) -> PyErr {
    PyValueError::new_err(format!(
        "{code} is a {} template and carries a {convention_name}, but Template has no \
         constructor for that family, so the override could not reach a product",
        family_of(found)
    ))
}

/// A builder applied to a family whose conventions do not carry it.
///
/// Raised rather than ignored. A convention override that silently does nothing
/// is worse than one that cannot be expressed, because the caller believes the
/// number they get back.
fn no_such_convention(code: &str, found: &AnyTemplate, convention_name: &str) -> PyErr {
    PyValueError::new_err(format!(
        "{code} is a {} template and carries no {convention_name}",
        family_of(found)
    ))
}

/// The cross-currency template `found`, or a refusal naming `convention_name`.
pub(super) fn xccy_of<'a>(
    code: &str,
    found: &'a AnyTemplate,
    convention_name: &str,
) -> PyResult<&'a helixrs::statics::templates::xccy::XccySwapTemplate> {
    match found {
        AnyTemplate::Xccy(t) => Ok(t),
        other => Err(no_such_convention(code, other, convention_name)),
    }
}

/// The side of `t` that `leg` names: `"leg1"`, `"leg2"`, or a leg's currency.
///
/// A cross-currency template's two legs are in different currencies, so a
/// currency names one leg unambiguously; the order is there for a caller who
/// thinks in the template's.
fn xccy_side(
    t: &helixrs::statics::templates::xccy::XccySwapTemplate,
    leg: &str,
) -> PyResult<helixrs::statics::templates::xccy::XccyLegSide> {
    if let Ok(side) = leg.parse::<helixrs::statics::templates::xccy::XccyLegSide>() {
        return Ok(side);
    }
    t.side_in(&leg.to_ascii_uppercase()).ok_or_else(|| {
        PyValueError::new_err(format!(
            "{} has legs in {} and {}; name one as \"leg1\", \"leg2\" or its currency, not {leg:?}",
            t.name, t.leg1.currency, t.leg2.currency
        ))
    })
}

/// The registry code of the rate index a swap template projects off.
///
/// An `IborIndex` spells its own code; an `OvernightIndex` does not, so it is
/// recovered by matching name and currency against the index registry — the
/// same recovery `swap_builder_on_overnight_template` does in the core, and for the same
/// reason: a spelling rule inferred from two examples breaks on the third.
fn swap_index_code(template: &AnyTemplate) -> Option<String> {
    helixrs::swap_index_code(template)
}

#[pymethods]
impl PyTemplate {
    /// Set the annual decimal spread on an overnight leg.
    fn with_spread(&self, spread: f64) -> PyResult<Self> {
        let AnyTemplate::Ois(t) = &self.inner else {
            return Err(wrong_family(&self.code, &self.inner, "OIS"));
        };
        Ok(self.rebuilt(AnyTemplate::Ois(
            t.clone().with_spread(spread).map_err(value_err)?,
        )))
    }

    /// Choose simple or daily spread compounding on an OIS.
    fn with_spread_compounding(
        &self,
        spread_compounding: Named<helixrs::OvernightSpreadCompounding>,
    ) -> PyResult<Self> {
        let AnyTemplate::Ois(t) = &self.inner else {
            return Err(wrong_family(&self.code, &self.inner, "OIS"));
        };
        Ok(self.rebuilt(AnyTemplate::Ois(
            t.clone()
                .with_spread_compounding(spread_compounding.value())
                .map_err(value_err)?,
        )))
    }

    /// Round the final decimal overnight rate to 0 through 16 places. None clears rounding.
    fn with_rounding_precision(&self, rounding_precision: Option<i32>) -> PyResult<Self> {
        let AnyTemplate::Ois(t) = &self.inner else {
            return Err(wrong_family(&self.code, &self.inner, "OIS"));
        };
        Ok(self.rebuilt(AnyTemplate::Ois(
            t.clone()
                .with_rounding_precision(crate::legs::precision(rounding_precision)?)
                .map_err(value_err)?,
        )))
    }

    /// The registry code this template resolved from.
    pub(crate) fn code(&self) -> &str {
        &self.code
    }

    /// A draft of this template's swap on `trade_date`, every term defaulted:
    /// effective at spot, ten years long, 10,000,000, receiving fixed, and no
    /// fixed rate until `with_fixed_rate` or `at_par(market)`. A template
    /// whose family builds no swap raises `ValueError` naming the family.
    fn swap(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
    ) -> PyResult<PyProductBuilder> {
        let inner = self.inner.swap(trade_date).map_err(err)?;
        Ok(PyProductBuilder {
            inner,
            code: self.code.clone(),
        })
    }

    /// The template family's name — the same spelling a wrong-family refusal
    /// uses, so the two cannot drift.
    pub(crate) fn family(&self) -> super::PyTemplateFamily {
        self.inner.template_family().into()
    }

    fn __repr__(&self) -> String {
        format!("Template({}, {})", self.code, family_of(&self.inner))
    }

    /// The calendar this template's schedules are built on — the resolved
    /// calendar itself, not a code that would have to be re-resolved.
    ///
    /// Handing back the engine's own handle is what makes a caller's date
    /// arithmetic the engine's: a code re-resolved on this side could differ
    /// from the one the template holds and nothing would say so. A family that
    /// carries no single schedule calendar is refused by name.
    fn calendar(&self) -> PyResult<crate::calendars::PyCalendar> {
        let (calendar, label) = match &self.inner {
            AnyTemplate::Ois(t) => (t.calendar.clone(), "OIS"),
            AnyTemplate::MeetingOis(t) => (t.calendar.clone(), "meeting OIS"),
            AnyTemplate::Vanilla(t) => (t.calendar.clone(), "vanilla"),
            AnyTemplate::Zcs(t) => (t.calendar.clone(), "zero-coupon swap"),
            AnyTemplate::Cds(t) => (t.calendar.clone(), "CDS"),
            AnyTemplate::Deposit(t) => (t.calendar.clone(), "deposit"),
            AnyTemplate::Future(t) => (t.calendar.clone(), "rate future"),
            AnyTemplate::Fra(t) => (t.calendar.clone(), "FRA"),
            AnyTemplate::FxSwap(t) => (t.calendar.clone(), "FX swap"),
            AnyTemplate::FxVol(t) => (t.calendar.clone(), "FX vol"),
            // Spot and the tenor roll are counted on valuation and settlement
            // days together; the fixing alone on the valuation calendar.
            AnyTemplate::Ndf(t) => (t.joint_calendar(), "NDF"),
            AnyTemplate::Nds(t) => (t.spot_rule().0, "NDS"),
            other => return Err(no_such_convention(&self.code, other, "schedule calendar")),
        };
        Ok(crate::calendars::PyCalendar::of(calendar, label))
    }

    /// The spot lag this template's default effective date is taken at, as a
    /// tenor (`"2D"`). A family that carries none is refused by name.
    fn spot_lag(&self) -> PyResult<String> {
        let lag = match &self.inner {
            AnyTemplate::Ois(t) => t.spot_lag,
            AnyTemplate::Vanilla(t) => t.spot_lag,
            AnyTemplate::Zcs(t) => t.spot_lag,
            AnyTemplate::Cds(t) => t.spot_lag,
            AnyTemplate::Ndf(t) => t.spot_lag,
            AnyTemplate::Nds(t) => t.spot_rule().1,
            AnyTemplate::FxVol(t) => helixrs::statics::time::period::Period::new(
                i32::try_from(t.spot_lag).unwrap_or(i32::MAX),
                helixrs::statics::time::period::PeriodUnit::Day,
            ),
            other => return Err(no_such_convention(&self.code, other, "spot lag")),
        };
        Ok(lag.to_string())
    }

    /// The conventions this template resolves for the products it drafts, one
    /// row per term the family carries: `leg` (`fixed`, `float`, `shared`, or a
    /// family's own leg names — a tenor basis swap's `spread` and `base`),
    /// `term` (`day_count`, `frequency`, `accrual_compounding`, `calendar`,
    /// `business_day_convention`, `roll_convention`, `date_generation`,
    /// `payment_lag`, `spot_lag`; for an FX vol template also
    /// `delta_convention`, `atm`, `butterfly`, `cut` and `max_tenor`) and
    /// `value`, the convention's canonical
    /// code. A term the family does not carry is absent, not blank; a family
    /// carrying no schedule conventions returns an empty table. What the
    /// override setters change, this reads back.
    fn conventions(&self) -> crate::records::PyRecords {
        use helixrs::market::frame::Column;
        let rows = template_conventions(&self.inner);
        crate::records::PyRecords::new(vec![
            (
                "leg",
                Column::Text(rows.iter().map(|r| r.0.to_owned()).collect()),
            ),
            (
                "term",
                Column::Text(rows.iter().map(|r| r.1.to_owned()).collect()),
            ),
            (
                "value",
                Column::Text(rows.into_iter().map(|r| r.2).collect()),
            ),
        ])
    }

    /// The default effective date this template takes for `trade_date` — the one
    /// seam every product builder and calibration helper resolves an effective
    /// date through.
    ///
    /// Exposed so that a caller can check their own date arithmetic against the
    /// engine's rather than assume it: `calendar()`, `spot_lag()` and the
    /// business-day primitives should compose to exactly this.
    fn spot_date(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: jiff::civil::Date,
    ) -> PyResult<jiff::civil::Date> {
        if let AnyTemplate::Ndf(t) = &self.inner {
            return Ok(t.spot_date(trade_date));
        }
        if let AnyTemplate::FxVol(t) = &self.inner {
            return Ok(t.spot_date(trade_date));
        }
        if let AnyTemplate::Nds(t) = &self.inner {
            let (calendar, lag, bdc) = t.spot_rule();
            return Ok(helixrs::statics::templates::spot_effective_date(
                &calendar, trade_date, lag, bdc,
            ));
        }
        let (calendar, lag, bdc) = match &self.inner {
            AnyTemplate::Ois(t) => (&t.calendar, t.spot_lag, t.business_day_convention),
            AnyTemplate::Vanilla(t) => (&t.calendar, t.spot_lag, t.business_day_convention),
            AnyTemplate::Zcs(t) => (&t.calendar, t.spot_lag, t.business_day_convention),
            AnyTemplate::Cds(t) => (&t.calendar, t.spot_lag, t.business_day_convention),
            other => return Err(no_such_convention(&self.code, other, "spot lag")),
        };
        Ok(helixrs::statics::templates::spot_effective_date(
            calendar, trade_date, lag, bdc,
        ))
    }

    /// This template with the spot lag overridden, in business days.
    ///
    /// Accepted only where a constructor method on this class **reads** it:
    /// the zero-coupon swap, whose `zero_coupon_swap(valuation, tenor, ...)`
    /// derives its effective date from the lag, and the NDF, whose
    /// `ndf(trade_date, tenor, ...)` counts spot from it.
    ///
    /// Every other family is refused, and the two refusals say different
    /// things. A family that carries no spot lag at all is told so. A family
    /// that carries one whose constructor here takes **explicit** dates is
    /// told *that* — because the field is real and a caller who set it would
    /// otherwise reasonably believe it had done something.
    fn with_spot_lag(&self, days: i32) -> PyResult<Self> {
        let days = lag_days(days)?;
        let inner = match self.inner.clone() {
            AnyTemplate::Zcs(t) => AnyTemplate::Zcs(t.with_spot_lag(days)),
            AnyTemplate::Ndf(t) => AnyTemplate::Ndf(t.with_spot_lag(days)),
            AnyTemplate::Nds(t) => AnyTemplate::Nds(t.with_spot_lag(days)),
            // `swap(trade_date)` drafts both from the template's own spot rule.
            AnyTemplate::Ois(t) => AnyTemplate::Ois(t.with_spot_lag(days)),
            AnyTemplate::Vanilla(t) => AnyTemplate::Vanilla(t.with_spot_lag(days)),
            // Carried, but `cross_currency_swap` here takes explicit dates, so
            // the override could not reach the instrument.
            other @ AnyTemplate::Xccy(_) => {
                return Err(inert_convention(&self.code, &other, "spot lag"));
            }
            other => return Err(no_such_convention(&self.code, &other, "spot lag")),
        };
        Ok(self.rebuilt(inner))
    }

    /// This template generating its schedule under `business_day_convention`, rather than
    /// the registered one.
    ///
    /// Unadjusted, the accrual boundaries stay on their unadjusted dates,
    /// which is what makes `with_payment_convention` observable: a schedule
    /// rolled by its own convention has no weekend boundary left for a payment
    /// to move. The pair — unadjusted accrual, rolled payment — is the one the
    /// street books.
    fn with_business_day_convention(
        &self,
        business_day_convention: Named<helixrs::BusinessDayConvention>,
    ) -> PyResult<Self> {
        let parsed = business_day_convention.value();
        self.schedule_override(
            "business-day convention",
            |t| t.with_business_day_convention(parsed),
            |t| t.with_business_day_convention(parsed),
            |t| t.with_business_day_convention(parsed),
            |t| t.with_business_day_convention(parsed),
        )
    }

    /// This template with the payment date rolled under `business_day_convention`,
    /// separate from the convention its schedule is generated with — a
    /// payment convention, which the street applies with a lag of zero.
    ///
    /// The accrual does not move, so a coupon's amount is unchanged. A payment
    /// lag already lands on a business day, so the convention bites where the
    /// lag is zero and the schedule is unadjusted, which is the pair the
    /// street uses.
    fn with_payment_convention(
        &self,
        business_day_convention: Named<helixrs::BusinessDayConvention>,
    ) -> PyResult<Self> {
        let parsed = business_day_convention.value();
        self.swap_override(
            "payment convention",
            |t| t.with_payment_convention(parsed),
            |t| t.with_payment_convention(parsed),
        )
    }

    /// This meeting-OIS template with its calibration instruments noded at `node`:
    /// `"window_end"` (the default, where each decision's rate takes effect)
    /// or `"payment_date"` (the swap's payment date, for reconciling to a
    /// curve noded there — a turn is refused under it). Any
    /// other family raises `ValueError`.
    fn with_meeting_node(&self, node: Named<helixrs::MeetingNode>) -> PyResult<Self> {
        let parsed = node.value();
        match self.inner.clone() {
            AnyTemplate::MeetingOis(t) => {
                Ok(self.rebuilt(AnyTemplate::MeetingOis(t.with_node(parsed))))
            }
            other => Err(no_such_convention(&self.code, &other, "meeting node")),
        }
    }

    /// This template with the payment lag overridden, in business days.
    ///
    /// Accepted for the overnight and vanilla swap families, whose
    /// `vanilla_swap` here builds the legs the lag dates. A CDS carries one
    /// too, but this class has no CDS constructor for it to reach.
    fn with_payment_lag(&self, days: i32) -> PyResult<Self> {
        let days = lag_days(days)?;
        self.swap_override(
            "payment lag",
            |t| t.with_payment_lag(days),
            |t| t.with_payment_lag(days),
        )
    }

    /// This template with the **floating** leg's payment convention set,
    /// leaving the fixed leg on whatever `with_payment_convention` set.
    ///
    /// A swap's two sides need not follow the same market's agreement. Naming
    /// only the shared convention still sets both, so this is the override for
    /// the side that differs rather than a second way to say the same thing.
    fn with_float_payment_convention(
        &self,
        business_day_convention: Named<helixrs::BusinessDayConvention>,
    ) -> PyResult<Self> {
        let parsed = business_day_convention.value();
        // A CDS has one leg, so there is no second one to name.
        self.swap_override(
            "floating-leg payment convention",
            |t| t.with_float_payment_convention(parsed),
            |t| t.with_float_payment_convention(parsed),
        )
    }

    /// This template with the **floating** leg's payment lag set, in business
    /// days, leaving the fixed leg on the shared one.
    fn with_float_payment_lag(&self, days: i32) -> PyResult<Self> {
        let days = lag_days(days)?;
        self.swap_override(
            "floating-leg payment lag",
            |t| t.with_float_payment_lag(days),
            |t| t.with_float_payment_lag(days),
        )
    }

    /// This template generating on `calendar` — a `Calendar` or its lookup
    /// expression (`"USNY,GBLO"`) — rather than its registered business
    /// centres, FpML's `businessCenters` stated per trade. A payment lag with
    /// no payment calendar of its own rolls on it too.
    fn with_calendar(&self, calendar: crate::calendars::CalendarArg) -> PyResult<Self> {
        let resolved = calendar.0;
        let [for_ois, for_vanilla, for_zcs] =
            std::array::from_fn(|_| std::sync::Arc::clone(&resolved));
        self.schedule_override(
            "calendar",
            move |t| t.with_calendar(for_ois),
            move |t| t.with_calendar(for_vanilla),
            move |t| t.with_calendar(for_zcs),
            move |t| t.with_calendar(resolved),
        )
    }

    /// This template generating its swaps' schedules in `date_generation`'s
    /// direction: `"Backward"` from the termination, any stub at the front,
    /// as every registered G10 template declares, or `"Forward"` from the
    /// effective date, the stub at the back, as the onshore CNY templates do.
    /// An OIS or vanilla swap template takes it; another family raises
    /// `ValueError`.
    fn with_date_generation(
        &self,
        date_generation: Named<helixrs::statics::conventions::DateGenerationRule>,
    ) -> PyResult<Self> {
        let rule = date_generation.value();
        let inner = match self.inner.clone() {
            AnyTemplate::Ois(t) => AnyTemplate::Ois(t.with_date_generation(rule)),
            AnyTemplate::Vanilla(t) => AnyTemplate::Vanilla(t.with_date_generation(rule)),
            other => return Err(no_such_convention(&self.code, &other, "date generation")),
        };
        Ok(self.rebuilt(inner))
    }

    /// This template rolling its interior boundaries under `roll_convention`
    /// — a day of the month (`"20"`), `"EOM"`, `"IMM"` — rather than its
    /// registered roll, FpML's `rollConvention` stated per trade.
    fn with_roll_convention(
        &self,
        roll_convention: Named<helixrs::RollConvention>,
    ) -> PyResult<Self> {
        let roll = roll_convention.value();
        let one_period = || {
            PyValueError::new_err(format!(
                "{} is an {} template paying once over the term: it carries a roll \
                 convention, but one period has no interior boundary to roll, so the \
                 override would change nothing",
                self.code,
                family_of(&self.inner)
            ))
        };
        let inner = match self.inner.clone() {
            // A term-paying OIS (CNY SHIBOR O/N) is one period, as a
            // zero-coupon swap is.
            AnyTemplate::Ois(t)
                if t.fixed_frequency == helixrs::statics::conventions::Frequency::Once =>
            {
                return Err(one_period());
            }
            AnyTemplate::Ois(t) => AnyTemplate::Ois(t.with_roll_convention(roll)),
            AnyTemplate::Vanilla(t) => AnyTemplate::Vanilla(t.with_roll_convention(roll)),
            // Carried, and nothing it builds has a boundary to roll: one
            // period from start to maturity.
            AnyTemplate::Zcs(_) => {
                return Err(PyValueError::new_err(format!(
                    "{} is a zero-coupon swap template: it carries a roll convention, but a \
                     zero-coupon swap is one period with no interior boundary to roll, so the \
                     override would change nothing",
                    self.code
                )));
            }
            other => return Err(no_such_convention(&self.code, &other, "roll convention")),
        };
        Ok(self.rebuilt(inner))
    }

    /// This template with the **floating** leg's payment calendar set, leaving
    /// the fixed leg on the shared one.
    fn with_float_payment_calendar(
        &self,
        calendar: crate::calendars::CalendarArg,
    ) -> PyResult<Self> {
        // The same resolver `with_calendar` uses, so an unknown centre is
        // refused by name here exactly as it is there.
        let resolved = calendar.0;
        let for_ois = std::sync::Arc::clone(&resolved);
        self.swap_override(
            "floating-leg payment calendar",
            move |t| t.with_float_payment_calendar(for_ois),
            move |t| t.with_float_payment_calendar(resolved),
        )
    }

    /// A swap on this template's conventions, carrying any override applied:
    /// `tenor` from `trade_date`, or between **stated** dates `effective` and
    /// `termination`, as `contract_dates` reads them back.
    ///
    /// The product follows the template's index, not the verb's name: an
    /// overnight template builds an `OvernightIndexedSwap` and a term one a
    /// `VanillaSwap`, which is what `product()` reads back and `Lens.product`
    /// selects on.
    ///
    /// The quoted form takes the *valuation date* and a tenor such as `"5Y"`
    /// or `"2Y2Y"`: the swap starts at this template's spot date advanced by
    /// the forward start and runs the tenor from there, its termination spot
    /// plus tenor unadjusted for the schedule to roll. The stated form takes
    /// `effective`, the first accrual date, and `termination`, the last, by
    /// keyword. Each date has one name and one meaning; giving both forms, or
    /// half of one, is refused naming what is missing.
    ///
    /// `side` is `"payer"`, which pays fixed, or `"receiver"`, which receives
    /// it — a `Side` or its spelling, as `ProductBuilder.with_side` takes
    /// one — and must be stated: there is no default.
    /// The `notional` is taken as signed, so a negative notional flips every
    /// flow rather than being refused.
    #[pyo3(signature = (trade_date=None, tenor=None, *, effective=None, termination=None, fixed_rate, notional, side=None, accrual_compounding=None))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn vanilla_swap(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] trade_date: Option<Date>,
        tenor: Option<&Bound<'_, PyAny>>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] effective: Option<Date>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] termination: Option<Date>,
        fixed_rate: f64,
        notional: f64,
        side: Option<Named<helixrs::Side>>,
        accrual_compounding: Option<Named<helixrs::AccrualCompounding>>,
    ) -> PyResult<PyInstrument> {
        let pays_fixed = crate::vocab::stated_side(side, "vanilla_swap")? == helixrs::Side::Payer;
        let index = swap_index_code(&self.inner)
            .ok_or_else(|| wrong_family(&self.code, &self.inner, "swap"))?;
        let stated = stated_dates(
            "vanilla_swap",
            trade_date.is_some() || tenor.is_some(),
            "trade_date and tenor",
            [("effective", effective), ("termination", termination)],
        )?;
        let builder = match (stated, trade_date, tenor) {
            (Some([effective, termination]), _, _) => {
                helixrs::swap_builder_on_template(effective, termination, &self.inner, &index)
            }
            (None, Some(trade_date), Some(tenor)) => {
                // A spelling may state a forward start (`"5Y5Y"`); a `Period`
                // is a term from spot.
                let tenor = match tenor.extract::<String>() {
                    Ok(spelling) => spelling
                        .parse::<helixrs::ForwardTenor>()
                        .map_err(value_err)?,
                    Err(_) => helixrs::ForwardTenor::spot(tenor.extract::<crate::Tenor>()?.0),
                };
                helixrs::swap_builder_on_tenor(trade_date, tenor, &self.inner, &index)
            }
            (None, _, _) => {
                return Err(PyValueError::new_err(
                    "vanilla_swap takes a valuation date and a tenor, or the stated dates \
                     effective and termination by keyword",
                ));
            }
        }
        .map_err(err)?;
        crate::swap_from_builder(
            builder,
            &index,
            notional,
            fixed_rate,
            pays_fixed,
            accrual_compounding,
        )
    }

    /// A forward-rate agreement on this template: from `trade_date` and
    /// `forward_start`, or over **stated** contract dates `accrual_start`,
    /// `accrual_end` and `fixing_date`, as `contract_dates` reads them back.
    /// `side` is `"payer"`, the buyer who pays the struck rate, or
    /// `"receiver"` — a `Side` or its spelling — and has no default: the
    /// Rust builder defaults to the payer and a swap to the receiver, so a
    /// Python caller states which rather than inherit either by accident.
    #[pyo3(signature = (trade_date=None, forward_start=None, *, accrual_start=None, accrual_end=None, fixing_date=None, notional, struck_rate, side))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn forward_rate_agreement(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] trade_date: Option<Date>,
        forward_start: Option<crate::Tenor>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] accrual_start: Option<Date>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] accrual_end: Option<Date>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] fixing_date: Option<Date>,
        notional: f64,
        struck_rate: f64,
        side: Named<helixrs::Side>,
    ) -> PyResult<PyInstrument> {
        let receiver = side.value() == helixrs::Side::Receiver;
        let AnyTemplate::Fra(t) = &self.inner else {
            return Err(wrong_family(&self.code, &self.inner, "FRA"));
        };
        let stated = stated_dates(
            "forward_rate_agreement",
            trade_date.is_some() || forward_start.is_some(),
            "trade_date",
            [
                ("accrual_start", accrual_start),
                ("accrual_end", accrual_end),
                ("fixing_date", fixing_date),
            ],
        )?;
        match (stated, trade_date) {
            (Some([start, end, fixing]), _) => {
                fra_between(t, start, end, fixing, notional, struck_rate, receiver)
            }
            (None, Some(trade_date)) => fra_on(
                t,
                trade_date,
                forward_start,
                notional,
                struck_rate,
                receiver,
            ),
            (None, None) => Err(PyValueError::new_err(
                "forward_rate_agreement takes a trade_date with forward_start, or the stated dates",
            )),
        }
    }

    /// A money-market trade on this template, over explicit dates: a
    /// `kind` of `"deposit"` or `"loan"`, the desk `direction="lend"`ing the
    /// cash or `"borrow"`ing it, at the simple `rate`. `interest_dates` pays
    /// the interest on each of those dates as well, strictly inside the term
    /// — a hand-written schedule — where none pays it once, at maturity.
    /// On an IRS template the trade fixes on the floating index and is
    /// valued on that index's curve: the calibration instrument that opens a projection
    /// ladder.
    #[pyo3(signature = (start, end, *, kind, direction, rate, notional, interest_dates=None))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn money_market(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
        kind: Named<helixrs::MoneyMarketKind>,
        direction: Named<helixrs::MoneyMarketDirection>,
        rate: f64,
        notional: f64,
        #[pyo3(from_py_with = crate::dates_arg::optional_dates)] interest_dates: Option<Vec<Date>>,
    ) -> PyResult<PyInstrument> {
        let (kind, direction) = (kind.value(), direction.value());
        let (currency, day_count, index) = match &self.inner {
            AnyTemplate::Deposit(t) => (currency(&t.currency)?, t.day_count, None),
            // On the swap template's floating index, valued on that index's
            // curve.
            AnyTemplate::Vanilla(t) => {
                let index = &t.float_index;
                (
                    currency(&index.currency)?,
                    index.day_count,
                    Some(index.code().clone()),
                )
            }
            other => return Err(wrong_family(&self.code, other, "deposit")),
        };
        ordered("start", start, "end", end)?;
        let trade = match interest_dates {
            None => helixrs::MoneyMarket::over(
                kind, direction, currency, start, end, day_count, notional, rate,
            ),
            Some(inside) => {
                let mut dates = Vec::with_capacity(inside.len() + 2);
                dates.push(start);
                dates.extend(inside);
                dates.push(end);
                let schedule = helixrs::Schedule::from_dates(dates)
                    .map_err(|e| value_err(format!("interest_dates: {e}")))?;
                helixrs::MoneyMarket::fixed(
                    kind, direction, currency, &schedule, day_count, notional, rate,
                )
            }
        };
        let trade = match index {
            Some(index) => trade.valued_on_index(index),
            None => trade,
        };
        Ok(wrap(AnyInstrument::MoneyMarket(Box::new(trade))))
    }

    /// A tri-party repo drafted on this template: `cash` lent (`side`
    /// `"reverse"`) or borrowed (`"repo"`) at `rate` or `spread` under the
    /// collateral `repo_key` (its repo curve key), against `allocation`, each
    /// `(bond, face, haircut)` the agent has allocated. Optional interest
    /// dates split the funding periods. A valuation overrides the book mode.
    #[pyo3(signature = (start, end, *, side, cash, repo_key, allocation, rate=None, spread=None, interest_dates=None, valuation=None))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn tri_party_repo(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        end: &Bound<'_, PyAny>,
        side: Named<helixrs::RepoSide>,
        cash: f64,
        repo_key: &str,
        allocation: Vec<(PyRef<'_, PyFixedRateBond>, f64, f64)>,
        rate: Option<f64>,
        spread: Option<f64>,
        #[pyo3(from_py_with = crate::dates_arg::optional_dates)] interest_dates: Option<Vec<Date>>,
        valuation: Option<Named<helixrs::RepoValuation>>,
    ) -> PyResult<PyInstrument> {
        let AnyTemplate::Repo(t) = &self.inner else {
            return Err(wrong_family(&self.code, &self.inner, "tri-party repo"));
        };
        if allocation.is_empty() {
            return Err(PyValueError::new_err(
                "a tri-party repo needs an allocation",
            ));
        }
        let rate = match (rate, spread) {
            (Some(r), None) => helixrs::RepoRate::Fixed(r),
            (None, Some(s)) => t.floating(s),
            _ => {
                return Err(PyValueError::new_err(
                    "a repo takes exactly one of rate= (fixed) and spread= (floating)",
                ));
            }
        };
        let Some(end) = far_date(t, start, end)? else {
            return Err(PyValueError::new_err(
                "a tri-party repo has a far date, not \"open\"",
            ));
        };
        let allocation = allocation
            .iter()
            .map(|(bond, face, haircut)| helixrs::TriPartyAllocation {
                bond: bond.inner.clone(),
                face: *face,
                haircut: *haircut,
            })
            .collect();
        let mut tri = self
            .inner
            .tri_party_repo(side.value(), start, end, rate, cash, repo_key, allocation)
            .map_err(value_err)?;
        if let Some(dates) = interest_dates {
            tri.cash_leg = tri.cash_leg.with_interest_dates(dates).map_err(value_err)?;
        }
        if let Some(mode) = valuation {
            tri.cash_leg = tri
                .cash_leg
                .with_valuation(mode.value(), false)
                .map_err(value_err)?;
        }
        Ok(wrap(AnyInstrument::TriPartyRepo(Box::new(tri))))
    }

    /// A securities loan drafted on this template: `security` lent (`side`
    /// `"lend"`) or borrowed (`"borrow"`) on `face` face at `price`, for
    /// `fee` a year on its dirty value, accrued daily and paid on each of
    /// `interest_dates` (monthly, say) and at the end. With `rebate`, against
    /// cash at that rate (the repo at the rebate, paid on the same dates);
    /// without, against other securities. Haircut sizes cash collateral.
    /// Fee valuation accepts mtm or accrual, with csa or repo discounting for mtm.
    #[pyo3(signature = (start, end, *, side, security, price, face, fee, rebate=None, margin_ratio=None, haircut=None, fee_valuation=Named::parsed("mtm"), fee_discounting=Named::parsed("csa"), repo_key=None, isin=None, repo_group=None, interest_dates=None))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn securities_loan(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        end: &Bound<'_, PyAny>,
        side: Named<helixrs::LoanSide>,
        security: &PyFixedRateBond,
        price: f64,
        face: f64,
        fee: f64,
        rebate: Option<f64>,
        margin_ratio: Option<f64>,
        haircut: Option<f64>,
        fee_valuation: Named<helixrs::FundingValuation>,
        fee_discounting: Named<helixrs::FundingDiscounting>,
        repo_key: Option<&str>,
        isin: Option<&str>,
        repo_group: Option<&str>,
        #[pyo3(from_py_with = crate::dates_arg::optional_dates)] interest_dates: Option<Vec<Date>>,
    ) -> PyResult<PyInstrument> {
        let AnyTemplate::Repo(t) = &self.inner else {
            return Err(wrong_family(&self.code, &self.inner, "securities loan"));
        };
        let Some(end) = far_date(t, start, end)? else {
            return Err(PyValueError::new_err(if interest_dates.is_some() {
                "an open repo pays its interest when it ends, with no interim dates"
            } else {
                "a securities loan has a far date, not \"open\""
            }));
        };
        let margin_ratio =
            helixrs::RepoTerms::resolve_margin_ratio(margin_ratio, haircut).map_err(value_err)?;
        if haircut.is_some() && rebate.is_none() {
            return Err(PyValueError::new_err(
                "a cash haircut requires rebate, including rebate=0",
            ));
        }
        let mut loan = self
            .inner
            .securities_loan(
                side.value(),
                start,
                end,
                security.inner.clone(),
                face,
                price,
                fee,
                rebate,
                margin_ratio,
            )
            .map_err(value_err)?;
        if let Some(dates) = interest_dates {
            loan = loan.with_interest_dates(dates).map_err(value_err)?;
        }
        loan.fee_valuation = fee_valuation.value();
        loan.fee_discounting = fee_discounting.value();
        loan = match (repo_key, isin) {
            (Some(key), _) => loan.financed_on(key),
            (None, Some(isin)) => loan.financed_on_security(isin, repo_group),
            (None, None) => loan,
        };
        Ok(wrap(AnyInstrument::SecuritiesLoan(Box::new(loan))))
    }

    /// A repo drafted on this template. Supply price per 100 on the margin
    /// basis (default dirty). Set either haircut (a decimal in [0, 1)) or
    /// margin_ratio. A 10% haircut advances 90% of collateral value. Omitting
    /// both advances the full value. The default net_cash includes the opening
    /// exchange. outstanding_cash excludes it. accrual reports principal plus
    /// interest earned since the last payment. The latter two can offset the
    /// dirty collateral mark with include_security_leg=True.
    #[pyo3(signature = (start, end, *, side, collateral, price, rate=None, spread=None, face=None, cash=None, margin_ratio=None, haircut=None, coupons=Named::parsed("classic"), repo_key=None, isin=None, repo_group=None, margin_basis=None, interest_dates=None, fx_rate=None, valuation=None, include_security_leg=false))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn repo(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        end: &Bound<'_, PyAny>,
        side: Named<helixrs::RepoSide>,
        collateral: &PyFixedRateBond,
        price: f64,
        rate: Option<f64>,
        spread: Option<f64>,
        face: Option<f64>,
        cash: Option<f64>,
        margin_ratio: Option<f64>,
        haircut: Option<f64>,
        coupons: Named<helixrs::CouponTreatment>,
        repo_key: Option<&str>,
        isin: Option<&str>,
        repo_group: Option<&str>,
        margin_basis: Option<Named<helixrs::PriceBasis>>,
        #[pyo3(from_py_with = crate::dates_arg::optional_dates)] interest_dates: Option<Vec<Date>>,
        fx_rate: Option<f64>,
        valuation: Option<Named<helixrs::RepoValuation>>,
        include_security_leg: bool,
    ) -> PyResult<PyInstrument> {
        match &self.inner {
            AnyTemplate::Repo(t) => repo_on(
                t,
                RepoDraft {
                    start,
                    side: side.value(),
                    valuation: valuation.map(Named::value),
                    include_security_leg,
                    collateral,
                    price,
                    rate,
                    spread,
                    face,
                    cash,
                    margin_ratio: helixrs::RepoTerms::resolve_margin_ratio(margin_ratio, haircut)
                        .map_err(value_err)?,
                    coupons: coupons.value(),
                    repo_key,
                    isin,
                    repo_group,
                    margin_basis,
                    interest_dates,
                    fx_rate,
                },
                end,
            ),
            other => Err(wrong_family(&self.code, other, "repo")),
        }
    }

    /// A STIR futures position on this template: the front contract from
    /// `trade_date`, or over **stated** contract dates `accrual_start` and
    /// `accrual_end`, as `contract_dates` reads them back.
    #[pyo3(signature = (trade_date=None, *, accrual_start=None, accrual_end=None, contracts, traded_price, position=Named::parsed("long"), convexity_adjustment=None))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rate_future(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] trade_date: Option<Date>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] accrual_start: Option<Date>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] accrual_end: Option<Date>,
        contracts: f64,
        traded_price: f64,
        position: Named<helixrs::Position>,
        convexity_adjustment: Option<f64>,
    ) -> PyResult<PyInstrument> {
        let short = position.value() == helixrs::Position::Short;
        let AnyTemplate::Future(t) = &self.inner else {
            return Err(wrong_family(&self.code, &self.inner, "rate future"));
        };
        let stated = stated_dates(
            "rate_future",
            trade_date.is_some(),
            "trade_date",
            [
                ("accrual_start", accrual_start),
                ("accrual_end", accrual_end),
            ],
        )?;
        match (stated, trade_date) {
            (Some([start, end]), _) => future_between(
                t,
                start,
                end,
                contracts,
                traded_price,
                short,
                convexity_adjustment,
            ),
            (None, Some(trade_date)) => Ok(future_on(
                t,
                trade_date,
                contracts,
                traded_price,
                short,
                convexity_adjustment,
            )),
            (None, None) => Err(PyValueError::new_err(
                "rate_future takes a trade_date, or the stated dates",
            )),
        }
    }

    /// The listed futures contract of this template for a delivery month.
    #[pyo3(signature = (year, month, *, contracts, traded_price, position=Named::parsed("long"), convexity_adjustment=None))]
    pub(crate) fn rate_future_contract(
        &self,
        year: i32,
        month: u32,
        contracts: f64,
        traded_price: f64,
        position: Named<helixrs::Position>,
        convexity_adjustment: Option<f64>,
    ) -> PyResult<PyInstrument> {
        let short = position.value() == helixrs::Position::Short;
        match &self.inner {
            AnyTemplate::Future(t) => contract_on(
                t,
                year,
                month,
                contracts,
                traded_price,
                short,
                convexity_adjustment,
            ),
            other => Err(wrong_family(&self.code, other, "rate future")),
        }
    }

    /// The reference period of this rate-future template's listed contract
    /// for a delivery month: the IMM quarter starting on the month's third
    /// Wednesday, or the calendar month itself.
    pub(crate) fn reference_period(&self, year: i32, month: u32) -> PyResult<(Date, Date)> {
        self.future()?.reference_period(year, month).map_err(err)
    }

    /// The day this template's listed contract for a delivery month stops
    /// trading under the exchange's rule, on the template's calendar standing
    /// in for the exchange's; `None` where the rule is not sourced.
    pub(crate) fn last_trading_day(&self, year: i32, month: u32) -> PyResult<Option<Date>> {
        self.future()?.last_trading_day(year, month).map_err(err)
    }

    /// The listed contract's minimum price fluctuation on `as_of`, in index
    /// points; `None` where the exchange's rule is not sourced.
    #[pyo3(signature = (year, month, *, as_of))]
    pub(crate) fn tick_size(
        &self,
        year: i32,
        month: u32,
        #[pyo3(from_py_with = crate::dates_arg::date)] as_of: Date,
    ) -> PyResult<Option<f64>> {
        self.future()?.tick_size(year, month, as_of).map_err(err)
    }

    /// A zero-coupon swap on this template: `tenor` from `trade_date`, or
    /// between **stated** dates `effective` and `maturity`, as
    /// `contract_dates` reads them back. `side` is `"payer"`, which pays
    /// fixed, or `"receiver"` — a `Side` or its spelling — and has no
    /// default, as `forward_rate_agreement`'s has none.
    #[pyo3(signature = (trade_date=None, tenor=None, *, effective=None, maturity=None, notional, fixed_rate, side))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn zero_coupon_swap(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] trade_date: Option<Date>,
        tenor: Option<crate::Tenor>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] effective: Option<Date>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] maturity: Option<Date>,
        notional: f64,
        fixed_rate: f64,
        side: Named<helixrs::Side>,
    ) -> PyResult<PyInstrument> {
        let receiver = side.value() == helixrs::Side::Receiver;
        let AnyTemplate::Zcs(t) = &self.inner else {
            return Err(wrong_family(&self.code, &self.inner, "zero-coupon swap"));
        };
        let stated = stated_dates(
            "zero_coupon_swap",
            trade_date.is_some() || tenor.is_some(),
            "trade_date and tenor",
            [("effective", effective), ("maturity", maturity)],
        )?;
        match (stated, trade_date, tenor) {
            (Some([effective, maturity]), _, _) => {
                zcs_between(t, effective, maturity, notional, fixed_rate, receiver)
            }
            (None, Some(trade_date), Some(tenor)) => {
                zcs_on(t, trade_date, tenor, notional, fixed_rate, receiver)
            }
            (None, _, _) => Err(PyValueError::new_err(
                "zero_coupon_swap takes a trade_date and a tenor, or the stated dates",
            )),
        }
    }

    /// A non-deliverable swap drafted from this NDS template: the local swap
    /// its market trades, `tenor` long from spot on `trade_date`, on
    /// `notional` at `fixed_rate`, every payment settling in USD at the FX
    /// fixing two business days before it — read back through
    /// `fixings_needed` and `cashflow_records`. `side` is `"payer"`, which
    /// pays fixed, or `"receiver"` — a `Side` or its spelling — and must be
    /// stated: there is no default.
    #[pyo3(signature = (trade_date, tenor, *, notional, fixed_rate, side=None))]
    pub(crate) fn nds(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
        tenor: crate::Tenor,
        notional: f64,
        fixed_rate: f64,
        side: Option<Named<helixrs::Side>>,
    ) -> PyResult<PyInstrument> {
        let pays_fixed = crate::vocab::stated_side(side, "nds")? == helixrs::Side::Payer;
        if !matches!(self.inner, AnyTemplate::Nds(_)) {
            return Err(wrong_family(&self.code, &self.inner, "NDS template"));
        }
        let swap = self
            .inner
            .nds(trade_date, tenor.0, notional, fixed_rate, pays_fixed)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(wrap(swap))
    }

    /// The tenor and the quote an FX vol template's `<tenor>:<quote>` locator
    /// addresses, each as the template spells it: `("3M", "25RR")`. A locator
    /// the template does not read — a tenor beyond its reach, a quote it does
    /// not take — raises `ValueError` naming the template and the locator.
    fn vol_locator(&self, locator: &str) -> PyResult<(String, String)> {
        let AnyTemplate::FxVol(t) = &self.inner else {
            return Err(wrong_family(&self.code, &self.inner, "FX vol template"));
        };
        let (tenor, quote) = t
            .read_locator(locator)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok((tenor.to_string(), quote.to_string()))
    }

    /// The quotes an FX vol template takes per expiry, as the market spells
    /// them: `["ATM", "25RR", "25BF", "10RR", "10BF"]`.
    fn vol_quotes(&self) -> PyResult<Vec<String>> {
        let AnyTemplate::FxVol(t) = &self.inner else {
            return Err(wrong_family(&self.code, &self.inner, "FX vol template"));
        };
        Ok(t.quotes.iter().map(ToString::to_string).collect())
    }

    /// The `(expiry, delivery)` of an option quoted at `tenor` on an FX vol
    /// template, traded on `trade_date`: delivery first for months and years
    /// (spot plus the tenor, the expiry the spot lag before), expiry first
    /// for days and weeks. A tenor beyond the template's reach raises
    /// `ValueError`.
    fn vol_dates(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
        tenor: crate::Tenor,
    ) -> PyResult<(Date, Date)> {
        let AnyTemplate::FxVol(t) = &self.inner else {
            return Err(wrong_family(&self.code, &self.inner, "FX vol template"));
        };
        let tenor = tenor.0;
        t.check_tenor(tenor)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(t.dates(trade_date, tenor))
    }

    /// A non-deliverable forward drafted from this NDF template: `notional`
    /// of the settlement currency bought (sold when `position` is `"short"`) against the
    /// reference currency at `forward_rate`, for a `tenor` forward traded on
    /// `trade_date`. Spot, the value date and the fixing date come from the
    /// template's calendars and lags; the forward is cash-settled on the
    /// pair's FX key (`FX-USDKRW`) in the settlement currency.
    #[pyo3(signature = (trade_date, tenor, *, notional, forward_rate, position=Named::parsed("long")))]
    pub(crate) fn ndf(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
        tenor: crate::Tenor,
        notional: f64,
        forward_rate: f64,
        position: Named<helixrs::Position>,
    ) -> PyResult<PyInstrument> {
        let short = position.value() == helixrs::Position::Short;
        if !matches!(self.inner, AnyTemplate::Ndf(_)) {
            return Err(wrong_family(&self.code, &self.inner, "NDF template"));
        }
        let forward = self
            .inner
            .ndf(trade_date, tenor.0, notional, forward_rate, short)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(wrap(AnyInstrument::FxForward(forward)))
    }

    /// A non-deliverable FX option drafted from this NDO template: a
    /// European `kind` on `notional` of the settlement currency at the
    /// absolute `strike`, expiring on the fixing date the NDF terms give for
    /// a `tenor` settlement from spot on `trade_date`, its payoff paid in cash
    /// in the settlement currency.
    #[pyo3(signature = (trade_date, tenor, *, notional, strike, kind))]
    pub(crate) fn ndo(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
        tenor: crate::Tenor,
        notional: f64,
        strike: f64,
        kind: Named<helixrs::models::analytic::OptionKind>,
    ) -> PyResult<PyInstrument> {
        if !matches!(self.inner, AnyTemplate::Ndo(_)) {
            return Err(wrong_family(&self.code, &self.inner, "NDO template"));
        }
        let option = self
            .inner
            .ndo(trade_date, tenor.0, notional, strike, kind.value())
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(wrap(AnyInstrument::FxOption(option)))
    }

    /// Receive CMS coupons and redeem a fraction of face at maturity.
    #[pyo3(signature = (coupons, *, redemption=1.0))]
    fn cms_rate_bond(
        &self,
        coupons: &crate::legs::PyLeg,
        redemption: f64,
    ) -> PyResult<PyInstrument> {
        let terms = &self.inner;

        terms
            .cms_rate_bond(coupons.parts().0, coupons.parts().1.clone(), redemption)
            .map(wrap)
            .map_err(value_err)
    }
    /// Return CMS principal reductions on the corresponding payment dates.
    #[pyo3(signature = (coupons))]
    fn amortising_cms_rate_bond(&self, coupons: &crate::legs::PyLeg) -> PyResult<PyInstrument> {
        let terms = &self.inner;

        terms
            .amortising_cms_rate_bond(coupons.parts().0, coupons.parts().1.clone())
            .map(wrap)
            .map_err(value_err)
    }
    /// Build a bond from received coupons or explicit payments including principal.
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature=(coupons,*,face=None,issue=None,settlement_days=0,ex_days=0,maturity=None,compounds_per_year=0,include_today=false))]
    fn generic_bond(
        &self,
        coupons: &crate::legs::PyLeg,
        face: Option<f64>,
        #[pyo3(from_py_with=crate::dates_arg::optional_date)] issue: Option<jiff::civil::Date>,
        settlement_days: u16,
        ex_days: u16,
        #[pyo3(from_py_with=crate::dates_arg::optional_date)] maturity: Option<jiff::civil::Date>,
        compounds_per_year: u16,
        include_today: bool,
    ) -> PyResult<PyInstrument> {
        self.inner
            .generic_bond(
                coupons.parts().0,
                coupons.parts().1.clone(),
                face,
                issue,
                settlement_days,
                ex_days,
                maturity,
                compounds_per_year,
                include_today,
            )
            .map(wrap)
            .map_err(value_err)
    }
    /// Pair two floating legs with explicit per-period terms and optional principal exchanges.
    #[pyo3(signature = (leg1, leg2, *, intermediate_exchange=false, final_exchange=false))]
    fn float_float_swap(
        &self,
        leg1: &crate::legs::PyLeg,
        leg2: &crate::legs::PyLeg,
        intermediate_exchange: bool,
        final_exchange: bool,
    ) -> PyResult<PyInstrument> {
        let terms = &self.inner;

        terms
            .float_float_swap(
                leg1.parts().0,
                leg2.parts().0,
                super::scheduled::common(leg1, leg2)?,
                intermediate_exchange,
                final_exchange,
            )
            .map(wrap)
            .map_err(value_err)
    }
    /// Build a swap with explicit per-period terms and optional principal exchanges.
    #[pyo3(signature = (fixed, floating, *, intermediate_exchange=false, final_exchange=false))]
    fn nonstandard_swap(
        &self,
        fixed: &crate::legs::PyLeg,
        floating: &crate::legs::PyLeg,
        intermediate_exchange: bool,
        final_exchange: bool,
    ) -> PyResult<PyInstrument> {
        let terms = &self.inner;

        terms
            .nonstandard_swap(
                fixed.parts().0,
                floating.parts().0,
                super::scheduled::common(fixed, floating)?,
                intermediate_exchange,
                final_exchange,
            )
            .map(wrap)
            .map_err(value_err)
    }
    /// Enter the remaining scheduled swap on exercise. Rebates are signed cash amounts.
    #[pyo3(signature = (swap, exercise_dates, *, rebates=None, rebate_lag=0))]
    fn nonstandard_swaption(
        &self,
        swap: &PyInstrument,
        #[pyo3(from_py_with = crate::dates_arg::dates)] exercise_dates: Vec<Date>,
        rebates: Option<Vec<f64>>,
        rebate_lag: u16,
    ) -> PyResult<PyInstrument> {
        let terms = &self.inner;
        let rebates = rebates.unwrap_or_else(|| vec![0.0; exercise_dates.len()]);
        terms
            .nonstandard_swaption(swap.inner.as_ref(), exercise_dates, rebates, rebate_lag)
            .map(wrap)
            .map_err(value_err)
    }
    /// Exchange indexed real coupons and CPI principal against IBOR funding.
    #[pyo3(signature = (indexed, funding, *, growth_only=true))]
    fn periodic_cpi_swap(
        &self,
        indexed: &crate::legs::PyLeg,
        funding: &crate::legs::PyLeg,
        growth_only: bool,
    ) -> PyResult<PyInstrument> {
        let terms = &self.inner;

        terms
            .periodic_cpi_swap(
                indexed.parts().0,
                funding.parts().0,
                super::scheduled::common(indexed, funding)?,
                growth_only,
            )
            .map(wrap)
            .map_err(value_err)
    }
    /// Exchange a fixed strip against multi-reset coupons with explicit compounding.
    #[pyo3(signature = (fixed, floating))]
    fn multiple_reset_swap(
        &self,
        fixed: &crate::legs::PyLeg,
        floating: &crate::legs::PyLeg,
    ) -> PyResult<PyInstrument> {
        let terms = &self.inner;

        terms
            .multiple_reset_swap(
                fixed.parts().0,
                floating.parts().0,
                super::scheduled::common(fixed, floating)?,
            )
            .map(wrap)
            .map_err(value_err)
    }
    /// European basis option. Annual normal volatility is decimal. By default receive the spread leg.

    #[pyo3(signature = (expiry, effective, termination, *, notional, spread, normal_vol, direction=Named::parsed("receive")))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn float_float_swaption(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] effective: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] termination: Date,
        notional: f64,
        spread: f64,
        normal_vol: f64,
        direction: Named<helixrs::Direction>,
    ) -> PyResult<PyInstrument> {
        let receive_spread = direction.value() == helixrs::Direction::Receive;
        let value = self
            .inner
            .float_float_swaption(
                expiry,
                effective,
                termination,
                notional,
                spread,
                normal_vol,
                receive_spread,
            )
            .map_err(err)?;
        Ok(wrap(AnyInstrument::FloatFloatSwaption(Box::new(value))))
    }

    /// Maturity conversion into conversion_ratio shares per 100 face. Coupons are retained.

    #[pyo3(signature = (issue, maturity, *, coupon, equity, conversion_ratio, face=100.0))]
    pub(crate) fn convertible_bond(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] issue: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
        coupon: f64,
        equity: &str,
        conversion_ratio: f64,
        face: f64,
    ) -> PyResult<PyInstrument> {
        let value = self
            .inner
            .convertible_bond(issue, maturity, coupon, face, equity, conversion_ratio)
            .map_err(err)?;
        Ok(wrap(AnyInstrument::ConvertibleBond(Box::new(value))))
    }

    /// First event reduces remaining payments by loss_fraction. Intensity is annual ACT/365F.

    #[pyo3(signature = (issue, maturity, *, coupon, intensity, loss_fraction, face=100.0))]
    pub(crate) fn catastrophe_bond(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] issue: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
        coupon: f64,
        intensity: f64,
        loss_fraction: f64,
        face: f64,
    ) -> PyResult<PyInstrument> {
        let value = self
            .inner
            .catastrophe_bond(issue, maturity, coupon, face, intensity, loss_fraction)
            .map_err(err)?;
        Ok(wrap(AnyInstrument::CatastropheBond(Box::new(value))))
    }

    /// A tenor basis swap on this template: the leg on `spread_leg` carries
    /// `spread` and is received, against the other index flat, paid.
    /// `spread_leg` defaults to the template's spread index — the first in its
    /// code, `EUR-EURIBOR-6M` for `EUR-EURIBOR-6M-3M-BASIS`; naming the other
    /// index moves the spread there, as a EUR 3s6s basis quoted on the 3M leg
    /// carries it.
    #[pyo3(signature = (effective, termination, *, notional, spread, spread_leg = None))]
    pub(crate) fn tenor_basis_swap(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] effective: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] termination: Date,
        notional: f64,
        spread: f64,
        spread_leg: Option<&str>,
    ) -> PyResult<PyInstrument> {
        match &self.inner {
            AnyTemplate::TenorBasis(t) => match spread_leg {
                None => basis_on(t, effective, termination, notional, spread),
                Some(code) if code == t.spread.index_code => {
                    basis_on(t, effective, termination, notional, spread)
                }
                Some(code) if code == t.base.index_code => {
                    let mut exchanged = t.clone();
                    std::mem::swap(&mut exchanged.spread, &mut exchanged.base);
                    basis_on(&exchanged, effective, termination, notional, spread)
                }
                Some(code) => Err(crate::value_err(format!(
                    "spread_leg {code:?} is neither of {}'s indices: {} or {}",
                    self.code, t.spread.index_code, t.base.index_code
                ))),
            },
            other => Err(wrong_family(&self.code, other, "tenor basis swap")),
        }
    }

    /// This cross-currency template with the leg `leg` projecting on the
    /// registered index `index` instead: its kind and currency follow the
    /// index, every other convention is kept.
    ///
    /// `leg` is `"leg1"`, `"leg2"` or the leg's currency. On an OIS template
    /// `leg` is `"float"` and `index` a registered overnight index in the
    /// template's currency — EONIA on the ESTR template.
    fn with_leg_index(&self, leg: LegName, index: &Bound<'_, PyAny>) -> PyResult<Self> {
        let leg = leg.0.as_str();
        let (index, code) = crate::indices::rate_index(index)?;
        if let AnyTemplate::Ois(t) = &self.inner {
            if !is_swap_leg(leg, SwapLeg::Float) {
                return Err(PyValueError::new_err(format!(
                    "{} is an OIS template: only its \"float\" leg floats on an index, not {leg:?}",
                    self.code
                )));
            }
            let helixrs::statics::indices::AnyIndex::Overnight(overnight) = index else {
                return Err(PyValueError::new_err(format!(
                    "{}: an OIS float leg takes an overnight index, and {code:?} is not one",
                    self.code
                )));
            };
            if overnight.currency != t.index.currency {
                return Err(PyValueError::new_err(format!(
                    "{}: {code} is a {} index, and the template is in {}",
                    self.code, overnight.currency, t.index.currency
                )));
            }
            let mut t = t.clone();
            t.index = overnight;
            return Ok(self.rebuilt(AnyTemplate::Ois(t)));
        }
        let t = xccy_of(&self.code, &self.inner, "leg index")?;
        let side = xccy_side(t, leg)?;
        let replaced = t
            .leg(side)
            .clone()
            .with(index, &code)
            .map_err(crate::value_err)?;
        let inner = t
            .clone()
            .with_leg(side, replaced)
            .map_err(crate::value_err)?;
        Ok(self.rebuilt(AnyTemplate::Xccy(inner)))
    }

    /// This cross-currency template with conventions of the leg `leg`
    /// overridden; every argument left `None` keeps what the leg had.
    ///
    /// `frequency` is a coupon frequency (`"Quarterly"`), `day_count` a day
    /// count, `calendar` a `Calendar`, `business_day_convention` a rolling
    /// rule, `date_generation` `"Backward"` or `"Forward"`, `payment_lag` the
    /// business days a coupon is paid after its period, and `projection`
    /// the window an IBOR coupon reads its index over: `"index_tenor"` (the
    /// index's own tenor, the default) or `"accrual_period"` (the coupon's
    /// own period, a par coupon). They differ where a rolled period
    /// end jumps a month end.
    ///
    /// On an OIS, vanilla or zero-coupon swap template `leg` is `"fixed"` or
    /// `"float"`, and only the terms that template carries per leg apply:
    /// `frequency`, `day_count` and `accrual_compounding` as the family has
    /// them, and on a vanilla or zero-coupon template's float leg `projection`. Those templates share one schedule across both legs, so the
    /// schedule terms are refused there; `with_calendar` and
    /// `with_business_day_convention` set them.
    #[pyo3(signature = (leg, *, frequency = None, day_count = None, calendar = None, business_day_convention = None, end_of_month = None, date_generation = None, payment_lag = None, projection = None, accrual_compounding = None))]
    #[allow(clippy::too_many_arguments)]
    fn with_leg_conventions(
        &self,
        leg: LegName,
        frequency: Option<Named<helixrs::Frequency>>,
        day_count: Option<crate::calendars::DayCount>,
        calendar: Option<crate::calendars::CalendarArg>,
        business_day_convention: Option<Named<helixrs::BusinessDayConvention>>,
        end_of_month: Option<bool>,
        date_generation: Option<Named<helixrs::statics::conventions::DateGenerationRule>>,
        payment_lag: Option<i32>,
        projection: Option<Named<helixrs::statics::templates::xccy::IborProjection>>,
        accrual_compounding: Option<Named<helixrs::AccrualCompounding>>,
    ) -> PyResult<Self> {
        let leg = leg.0.as_str();
        if matches!(
            self.inner,
            AnyTemplate::Ois(_) | AnyTemplate::Vanilla(_) | AnyTemplate::Zcs(_)
        ) {
            let schedule_terms = [
                ("calendar", calendar.is_some()),
                // A vanilla fixed leg's convention is per leg, read below.
                (
                    "business_day_convention",
                    business_day_convention.is_some()
                        && !(matches!(self.inner, AnyTemplate::Vanilla(_))
                            && is_swap_leg(leg, SwapLeg::Fixed)),
                ),
                ("end_of_month", end_of_month.is_some()),
                ("date_generation", date_generation.is_some()),
                ("payment_lag", payment_lag.is_some()),
                // A term float leg's projection is a coupon term, read below.
                (
                    "projection",
                    projection.is_some()
                        && !matches!(self.inner, AnyTemplate::Vanilla(_) | AnyTemplate::Zcs(_)),
                ),
            ];
            if let Some((name, _)) = schedule_terms.iter().find(|(_, given)| *given) {
                return Err(PyValueError::new_err(format!(
                    "{} is a {} template whose legs share one schedule: `{name}` is \
                     not a per-leg term there; set it on the template as a whole",
                    self.code,
                    family_of(&self.inner)
                )));
            }
            return self
                .single_currency_leg(
                    leg,
                    frequency.map(Named::value),
                    day_count.map(crate::calendars::DayCount::convention),
                    accrual_compounding.map(Named::value),
                )?
                .with_float_projection(leg, projection.map(Named::value))?
                .with_fixed_business_day(leg, business_day_convention.map(Named::value));
        }
        let t = xccy_of(&self.code, &self.inner, "leg conventions")?;
        if accrual_compounding.is_some() {
            return Err(PyValueError::new_err(format!(
                "{}: a cross-currency leg's accrual follows its index; it takes no \
                 `accrual_compounding`",
                self.code
            )));
        }
        let side = xccy_side(t, leg)?;
        let mut l = t.leg(side).clone();
        if let Some(f) = frequency {
            l = l.with_frequency(f.value());
        }
        if let Some(dc) = day_count {
            l = l.with_day_count(dc.convention());
        }
        if let Some(c) = calendar {
            l = l.with_calendar(std::sync::Arc::clone(&c.0));
        }
        if let Some(bdc) = business_day_convention {
            l = l.with_business_day_convention(bdc.value());
        }
        if let Some(eom) = end_of_month {
            l = l.with_end_of_month(eom);
        }
        if let Some(rule) = date_generation {
            l = l.with_date_generation(rule.value());
        }
        if let Some(n) = payment_lag {
            l = l.with_pay_delay(n);
        }
        if let Some(p) = projection {
            // Only a term leg reads an index window; setting one on an
            // overnight leg would change nothing, so it is refused.
            if !matches!(
                l.kind,
                helixrs::statics::templates::xccy::XccyLegKind::IborProjected
            ) {
                return Err(PyValueError::new_err(format!(
                    "the {} leg of {} projects on {}, an overnight index, and has no \
                     projection window to set",
                    l.currency, self.code, l.index_code
                )));
            }
            l = l.with_projection(p.value());
        }
        let inner = t.clone().with_leg(side, l).map_err(crate::value_err)?;
        Ok(self.rebuilt(AnyTemplate::Xccy(inner)))
    }

    /// This cross-currency template quoting its spread on the leg `leg`.
    fn with_quoted_leg(&self, leg: LegName) -> PyResult<Self> {
        let leg = leg.0.as_str();
        let t = xccy_of(&self.code, &self.inner, "quoted leg")?;
        let side = xccy_side(t, leg)?;
        Ok(self.rebuilt(AnyTemplate::Xccy(t.clone().with_quoted_spread_leg(side))))
    }

    /// This cross-currency template resetting the notional of the leg `leg`
    /// to the forward FX rate every period, or, with `None`, exchanging a
    /// constant notional at start and end.
    #[pyo3(signature = (leg = None))]
    fn with_resetting_leg(&self, leg: Option<LegName>) -> PyResult<Self> {
        let leg = leg.as_ref().map(|l| l.0.as_str());
        let t = xccy_of(&self.code, &self.inner, "resetting leg")?;
        let side = leg.map(|l| xccy_side(t, l)).transpose()?;
        Ok(self.rebuilt(AnyTemplate::Xccy(t.clone().with_resetting_leg(side))))
    }

    /// This non-deliverable cross-currency template with the leg `leg`
    /// converting into the settlement currency at the fixing the registered
    /// NDF template `ndf` dates, or, with `None`, converting at none.
    ///
    /// `leg` is `"leg1"`, `"leg2"` or the leg's currency. A deliverable
    /// template has nothing to convert into and raises `ValueError`, as does
    /// a code that is not a registered NDF template.
    #[pyo3(signature = (leg, ndf = None))]
    fn with_leg_fx(&self, leg: LegName, ndf: Option<&str>) -> PyResult<Self> {
        use helixrs::statics::templates::xccy::{Deliverability, LegFx};
        let leg = leg.0.as_str();
        let t = xccy_of(&self.code, &self.inner, "leg FX source")?;
        if matches!(t.deliverability, Deliverability::Deliverable) {
            return Err(PyValueError::new_err(format!(
                "{}: a leg's FX source needs a settlement currency to convert into",
                self.code
            )));
        }
        let side = xccy_side(t, leg)?;
        let fx = ndf
            .map(
                |code| match helixrs::statics::templates::registry::lookup(code) {
                    Some(AnyTemplate::Ndf(_)) => Ok(LegFx {
                        source: helixrs::statics::templates::nds::FxSource::Ndf(registered_code(
                            code,
                        )),
                        fixing_centers: None,
                    }),
                    _ => Err(PyValueError::new_err(format!(
                        "{code} is not a registered NDF template, so it dates no fixing"
                    ))),
                },
            )
            .transpose()?;
        Ok(self.rebuilt(AnyTemplate::Xccy(t.clone().with_leg_fx(side, fx))))
    }

    /// This cross-currency template exchanging its notional at the start as
    /// well as the end, or, with `false`, at the end alone; an opted-in
    /// initial exchange on a non-deliverable template converts at the deal
    /// rate.
    fn with_initial_exchange(&self, initial: bool) -> PyResult<Self> {
        let t = self
            .inner
            .clone()
            .with_initial_exchange(initial)
            .map_err(crate::value_err)?;
        Ok(self.rebuilt(t))
    }

    /// This NDS or non-deliverable cross-currency template settling in
    /// `currency`: a fixing sourced against USD crosses through USD into it.
    /// Any other family raises `ValueError` naming it.
    fn with_settlement_currency(&self, currency: &str) -> PyResult<Self> {
        let t = self
            .inner
            .clone()
            .with_settlement_currency(currency)
            .map_err(|e| PyValueError::new_err(format!("{}: {e}", self.code)))?;
        Ok(self.rebuilt(t))
    }

    /// This cross-currency template under the CSA `csa`: its overnight index
    /// (`"EUR-ESTR"`), or a collateral currency (`"EUR"`), read as the index
    /// that currency's shipped own curve calibrates on.
    fn with_csa(&self, csa: &str) -> PyResult<Self> {
        let t = xccy_of(&self.code, &self.inner, "csa")?;
        let spec =
            helixrs::statics::templates::xccy::CsaSpec::named(csa).map_err(crate::value_err)?;
        Ok(self.rebuilt(AnyTemplate::Xccy(t.clone().with_csa(spec))))
    }

    /// The side quoted, `"leg1"` or `"leg2"`, and each leg's currency and
    /// index, so a customised template can be checked.
    fn cross_currency_legs(&self) -> PyResult<Vec<(String, String, String)>> {
        use helixrs::statics::templates::xccy::XccyLegSide;
        let t = xccy_of(&self.code, &self.inner, "cross-currency legs")?;
        Ok([XccyLegSide::Leg1, XccyLegSide::Leg2]
            .into_iter()
            .map(|side| {
                let leg = t.leg(side);
                let role = match (t.quoted_spread_leg == side, t.resetting_leg() == Some(side)) {
                    (true, true) => "quoted, resetting",
                    (true, false) => "quoted",
                    (false, true) => "resetting",
                    (false, false) => "",
                };
                (
                    leg.currency.clone(),
                    leg.index_code.clone(),
                    role.to_owned(),
                )
            })
            .collect())
    }

    /// A cross-currency swap on this template; with `own_curves`, no CSA: each
    /// leg discounted on its own currency's curve.
    #[pyo3(signature = (effective, termination, *, notional, fx_rate, spread=None, fixed_rate=None, direction=Named::parsed("receive"), own_curves=false))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn cross_currency_swap(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] effective: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] termination: Date,
        notional: f64,
        fx_rate: f64,
        spread: Option<f64>,
        fixed_rate: Option<f64>,
        direction: Named<helixrs::Direction>,
        own_curves: bool,
    ) -> PyResult<PyInstrument> {
        let pays_quoted_leg = direction.value() == helixrs::Direction::Pay;
        let swap = match &self.inner {
            AnyTemplate::Xccy(t) => xccy_on(
                t,
                effective,
                termination,
                notional,
                fx_rate,
                xccy_quote(t, spread, fixed_rate)?,
                pays_quoted_leg,
            )?,
            other => return Err(wrong_family(&self.code, other, "cross-currency swap")),
        };
        match &*swap.inner {
            AnyInstrument::CrossCurrency(s) if own_curves => {
                let s = s.as_ref().clone().on_own_curves().map_err(value_err)?;
                Ok(wrap(AnyInstrument::CrossCurrency(Box::new(s))))
            }
            _ => Ok(swap),
        }
    }
}

/// The registered template under `code`, as a value.
#[pyfunction]
#[pyo3(name = "get")]
pub(crate) fn template_by_code(code: &str) -> PyResult<PyTemplate> {
    Ok(PyTemplate {
        inner: template(code)?,
        code: code.to_owned(),
        customised: false,
    })
}

/// Every registered template as a table: `code`, the spelling `template`
/// takes; `family`, as `Template.family` reads it; and the registry's own
/// `group` and `name` it is filed under.
///
/// A table, not a triple: the three spellings a triple carried were
/// unlabelled, and only one of them was what `template` takes.
#[pyfunction]
#[pyo3(name = "catalogue")]
pub(crate) fn templates() -> crate::records::PyRecords {
    use helixrs::market::frame::Column;
    let (mut codes, mut families, mut groups, mut names) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (group, name, code) in registry::codes() {
        families.push(
            registry::lookup(code)
                .map_or("", |t| family_of(&t))
                .to_owned(),
        );
        codes.push(code.to_owned());
        groups.push(group.to_owned());
        names.push(name.to_owned());
    }
    crate::records::PyRecords::new(vec![
        ("code", Column::Text(codes)),
        ("family", Column::Text(families)),
        ("group", Column::Text(groups)),
        ("name", Column::Text(names)),
    ])
}

/// A template's resolved conventions as `(leg, term, value)` rows — see
/// `Template.conventions`. One arm per family; a family carrying no schedule
/// conventions contributes no rows.
#[allow(clippy::too_many_lines)]
fn template_conventions(template: &AnyTemplate) -> Vec<(&'static str, &'static str, String)> {
    let mut rows: Vec<(&'static str, &'static str, String)> = Vec::new();
    let calendar = |cal: &std::sync::Arc<dyn helixrs::Calendar>, label: &str| {
        crate::calendars::PyCalendar::of(cal.clone(), label)
            .expression()
            .to_owned()
    };
    match template {
        AnyTemplate::Ois(t) => {
            rows.push(("fixed", "day_count", t.fixed_day_count.code().to_string()));
            rows.push(("fixed", "frequency", t.fixed_frequency.code().clone()));
            rows.push((
                "float",
                "accrual_compounding",
                t.accumulation.code().to_string(),
            ));
            if t.spread != 0.0 {
                rows.push(("float", "spread", t.spread.to_string()));
            }
            if t.spread_compounding == helixrs::OvernightSpreadCompounding::Daily {
                rows.push(("float", "spread_compounding", "daily".into()));
            }
            if let Some(p) = t.rounding_precision {
                rows.push(("float", "rounding_precision", p.to_string()));
            }
            rows.push(("shared", "calendar", calendar(&t.calendar, "OIS")));
            rows.push((
                "shared",
                "business_day_convention",
                t.business_day_convention.code().to_string(),
            ));
            rows.push(("shared", "roll_convention", t.roll.code().clone()));
            rows.push((
                "shared",
                "date_generation",
                t.date_generation.code().to_string(),
            ));
            rows.push(("shared", "payment_lag", t.payment_lag.to_string()));
            rows.push(("shared", "spot_lag", t.spot_lag.to_string()));
        }
        AnyTemplate::MeetingOis(t) => {
            rows.push(("fixed", "day_count", t.fixed_day_count.code().to_string()));
            rows.push(("shared", "calendar", calendar(&t.calendar, "meeting OIS")));
            rows.push((
                "shared",
                "business_day_convention",
                t.business_day_convention.code().to_string(),
            ));
            rows.push(("shared", "payment_lag", format!("{}D", t.payment_lag_days)));
        }
        AnyTemplate::Vanilla(t) => {
            rows.push(("fixed", "day_count", t.fixed_day_count.code().to_string()));
            rows.push(("fixed", "frequency", t.fixed_frequency.code().clone()));
            if let Some(convention) = t.fixed_business_day_convention {
                rows.push((
                    "fixed",
                    "business_day_convention",
                    convention.code().to_string(),
                ));
            }
            rows.push((
                "float",
                "day_count",
                t.float_index.day_count.code().to_string(),
            ));
            rows.push(("float", "frequency", t.float_frequency.code().clone()));
            rows.push(("shared", "calendar", calendar(&t.calendar, "vanilla")));
            rows.push((
                "shared",
                "business_day_convention",
                t.business_day_convention.code().to_string(),
            ));
            rows.push(("shared", "roll_convention", t.roll.code().clone()));
            rows.push((
                "shared",
                "date_generation",
                t.date_generation.code().to_string(),
            ));
            rows.push(("shared", "payment_lag", t.payment_lag.to_string()));
            rows.push(("shared", "spot_lag", t.spot_lag.to_string()));
        }
        AnyTemplate::Zcs(t) => {
            rows.push(("fixed", "day_count", t.fixed_day_count.code().to_string()));
            rows.push((
                "fixed",
                "accrual_compounding",
                t.fixed_compounding.code().to_string(),
            ));
            rows.push(("float", "frequency", t.float_frequency.code().clone()));
            rows.push(("float", "day_count", t.float_day_count.code().to_string()));
            rows.push((
                "shared",
                "calendar",
                calendar(&t.calendar, "zero-coupon swap"),
            ));
            rows.push((
                "shared",
                "business_day_convention",
                t.business_day_convention.code().to_string(),
            ));
            rows.push(("shared", "roll_convention", t.roll.code().clone()));
            rows.push(("shared", "spot_lag", t.spot_lag.to_string()));
        }
        AnyTemplate::Cds(t) => {
            rows.push(("shared", "day_count", t.day_count.code().to_string()));
            rows.push(("shared", "frequency", t.frequency.code().clone()));
            rows.push(("shared", "calendar", calendar(&t.calendar, "CDS")));
            rows.push((
                "shared",
                "business_day_convention",
                t.business_day_convention.code().to_string(),
            ));
            rows.push(("shared", "roll_convention", t.roll.code().clone()));
            rows.push((
                "shared",
                "date_generation",
                t.date_generation.code().to_string(),
            ));
            rows.push(("shared", "payment_lag", t.payment_lag.to_string()));
            rows.push(("shared", "spot_lag", t.spot_lag.to_string()));
        }
        AnyTemplate::Deposit(t) => {
            rows.push(("shared", "day_count", t.day_count.code().to_string()));
            rows.push(("shared", "calendar", calendar(&t.calendar, "deposit")));
            rows.push((
                "shared",
                "business_day_convention",
                t.business_day_convention.code().to_string(),
            ));
        }
        AnyTemplate::Future(t) => {
            rows.push(("shared", "day_count", t.day_count.code().to_string()));
            if let Some(accumulation) = t.accumulation {
                rows.push((
                    "float",
                    "accrual_compounding",
                    accumulation.code().to_string(),
                ));
            }
            rows.push(("shared", "calendar", calendar(&t.calendar, "rate future")));
            rows.push((
                "shared",
                "business_day_convention",
                t.business_day_convention.code().to_string(),
            ));
        }
        AnyTemplate::Fra(t) => {
            rows.push(("shared", "calendar", calendar(&t.calendar, "FRA")));
            rows.push((
                "shared",
                "business_day_convention",
                t.business_day_convention.code().to_string(),
            ));
        }
        AnyTemplate::FxSwap(t) => {
            rows.push(("shared", "calendar", calendar(&t.calendar, "FX swap")));
            rows.push((
                "shared",
                "business_day_convention",
                t.business_day_convention.code().to_string(),
            ));
        }
        AnyTemplate::FxVol(t) => {
            rows.push(("shared", "calendar", calendar(&t.calendar, "FX vol")));
            rows.push(("shared", "spot_lag", format!("{}D", t.spot_lag)));
            rows.push(("shared", "day_count", t.day_count.code().to_string()));
            rows.push((
                "shared",
                "delta_convention",
                t.delta_convention.code().to_string(),
            ));
            rows.push(("shared", "atm", t.atm.code().to_string()));
            rows.push(("shared", "butterfly", t.butterfly.code().to_string()));
            rows.push(("shared", "cut", t.cut.to_string()));
            rows.push(("shared", "max_tenor", t.max_tenor.to_string()));
        }
        AnyTemplate::Repo(t) => {
            rows.push(("shared", "day_count", t.day_count.code().to_string()));
            rows.push(("shared", "calendar", calendar(&t.calendar, "repo")));
            rows.push((
                "shared",
                "business_day_convention",
                t.business_day_convention.code().to_string(),
            ));
        }
        AnyTemplate::ConvertibleBond(t) | AnyTemplate::CatastropheBond(t) => {
            rows.push(("shared", "currency", t.currency.to_string()));
            rows.push(("shared", "frequency", t.frequency.code().clone()));
            rows.push(("shared", "day_count", t.day_count.code().to_string()));
        }
        AnyTemplate::FloatFloatSwaption(t) | AnyTemplate::TenorBasis(t) => {
            for (leg, l) in [("spread", &t.spread), ("base", &t.base)] {
                rows.push((leg, "day_count", l.day_count.code().to_string()));
                rows.push((leg, "frequency", l.frequency.code().clone()));
                rows.push((leg, "calendar", calendar(&l.calendar, "tenor basis")));
                rows.push((
                    leg,
                    "business_day_convention",
                    l.business_day_convention.code().to_string(),
                ));
                rows.push((leg, "roll_convention", l.roll.code().clone()));
                rows.push((leg, "payment_lag", l.payment_lag.to_string()));
            }
        }
        AnyTemplate::Ndf(t) => {
            rows.push(("shared", "calendar", calendar(&t.joint_calendar(), "NDF")));
            rows.push((
                "shared",
                "business_day_convention",
                t.business_day_convention.code().to_string(),
            ));
            rows.push(("shared", "spot_lag", t.spot_lag.to_string()));
        }
        // A non-deliverable swap drafts on its deliverable swap's conventions.
        AnyTemplate::Nds(t) => return template_conventions(&t.swap),
        AnyTemplate::Xccy(t) => {
            rows.push(("shared", "spot_lag", t.spot_lag.to_string()));
        }
        // The option, bond, TRS and index families draft on their underlying's
        // conventions, which this template does not carry.
        _ => {}
    }
    rows
}

/// A cross-currency template of the caller's own: a leg on the registered
/// index `leg1` against one on `leg2`, collateralised under the overnight
/// index `collateral`.
///
/// Each leg takes its index's conventions: an overnight index a compounded
/// leg, quarterly and paying two days late; an IBOR index a term leg at its
/// own tenor, day count, calendar and fixing lag. `quoted_leg` carries the
/// spread; `resetting_leg`, if given, has its notional reset to the forward
/// FX rate every period, and none resets otherwise. Refine any convention
/// with `with_leg_conventions`. The template never enters the registry; it
/// carries `name`.
#[pyfunction]
#[pyo3(name = "cross_currency")]
#[pyo3(signature = (name, leg1, leg2, *, collateral, quoted_leg = LegName::from("leg1"), resetting_leg = None, spot_lag = 2, settlement = None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cross_currency_template(
    name: &str,
    leg1: &Bound<'_, PyAny>,
    leg2: &Bound<'_, PyAny>,
    collateral: &str,
    quoted_leg: LegName,
    resetting_leg: Option<LegName>,
    spot_lag: i32,
    settlement: Option<&str>,
) -> PyResult<PyTemplate> {
    use helixrs::statics::templates::xccy::{CsaSpec, XccyLegTemplate, XccySwapTemplate};
    let leg = |argument: &Bound<'_, PyAny>| -> PyResult<XccyLegTemplate> {
        // A string the registry does not know is read as a currency: the leg
        // is then fixed in it. The core names a code that is neither.
        if let Ok(code) = argument.extract::<String>()
            && helixrs::statics::indices::registry::lookup(&code).is_none()
        {
            return XccyLegTemplate::fixed(&code).map_err(crate::value_err);
        }
        let (index, code) = crate::indices::rate_index(argument)?;
        XccyLegTemplate::on(index, &code).map_err(crate::value_err)
    };
    let t = XccySwapTemplate::custom(
        name,
        leg(leg1)?,
        leg(leg2)?,
        CsaSpec::on(collateral).map_err(crate::value_err)?,
    )
    .map_err(crate::value_err)?
    .with_spot_lag_days(spot_lag);
    let quoted = xccy_side(&t, &quoted_leg.0)?;
    let resetting = resetting_leg.map(|l| xccy_side(&t, &l.0)).transpose()?;
    let mut t = t
        .with_quoted_spread_leg(quoted)
        .with_resetting_leg(resetting);
    // A non-deliverable template: its settlement currency. Each converting
    // leg names its FX source with `Template.with_leg_fx`.
    if let Some(settlement) = settlement {
        use helixrs::statics::templates::xccy::{Deliverability, FixingAnchor};
        t.deliverability = Deliverability::NonDeliverable {
            settlement: settlement.trim().to_ascii_uppercase(),
            coupon_anchor: FixingAnchor::PeriodEnd,
        };
    }
    Ok(PyTemplate {
        inner: AnyTemplate::Xccy(t),
        code: name.to_owned(),
        customised: true,
    })
}

/// A vanilla swap template of the caller's own: fixed at `frequency`
/// on `fixed_day_count` against the term `index` — an `Index` value or a
/// registry code — paying on the index's tenor and accruing on its day
/// count, scheduled on `calendar` under `business_day_convention` from
/// `spot_lag` business days after valuation. Refine it with the template's
/// `with_*` methods — `with_leg_conventions("float", frequency=)` where the
/// floating leg pays otherwise — and draft on it with `vanilla_swap`, as on
/// a registered template. It never enters the registry; it carries `name`.
#[pyfunction]
#[pyo3(name = "swap")]
#[pyo3(signature = (name, index, *, frequency, fixed_day_count, calendar, business_day_convention = Named::parsed("ModFollowing"), spot_lag = 2))]
pub(crate) fn swap_template(
    name: &str,
    index: &Bound<'_, PyAny>,
    frequency: Named<helixrs::Frequency>,
    fixed_day_count: crate::calendars::DayCount,
    calendar: &crate::calendars::PyCalendar,
    business_day_convention: Named<helixrs::BusinessDayConvention>,
    spot_lag: i32,
) -> PyResult<PyTemplate> {
    use helixrs::statics::templates::SwapTemplate;
    let float_index = crate::indices::term_index(index)?;
    // The floating leg pays on the index's tenor; `with_leg_conventions`
    // restates it where a market pays otherwise.
    let float_frequency = helixrs::Frequency::from_period(float_index.tenor).ok_or_else(|| {
        value_err(format!(
            "the index's tenor {} is no coupon frequency",
            float_index.tenor
        ))
    })?;
    let t = SwapTemplate {
        name: name.to_owned(),
        fixed_day_count: fixed_day_count.convention(),
        fixed_frequency: frequency.value(),
        float_index,
        float_frequency,
        calendar: std::sync::Arc::clone(calendar.handle()),
        business_day_convention: business_day_convention.value(),
        roll: helixrs::RollConvention::Unadjusted,
        spot_lag: helixrs::Period::new(spot_lag, helixrs::PeriodUnit::Day),
        payment_lag: helixrs::Period::new(0, helixrs::PeriodUnit::Day),
        payment_calendar: None,
        payment_convention: None,
        float_payment_convention: None,
        float_payment_lag: None,
        float_payment_calendar: None,
        end_of_month: false,
        date_generation: helixrs::statics::conventions::DateGenerationRule::Backward,
        float_reset: None,
        float_par_coupons: false,
        fixed_business_day_convention: None,
    };
    Ok(PyTemplate {
        inner: AnyTemplate::Vanilla(t),
        code: name.to_owned(),
        customised: true,
    })
}

/// A lag in business days as a template takes it: forward, and within a year.
fn lag_days(days: i32) -> PyResult<i32> {
    if (0..=366).contains(&days) {
        Ok(days)
    } else {
        Err(PyValueError::new_err(format!(
            "a lag is 0 to 366 business days, not {days}"
        )))
    }
}
