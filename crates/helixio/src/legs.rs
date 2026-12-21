//! The leg and coupon layer, crossed.
//!
//! A leg is the finest thing this library values. Below an instrument and above
//! a cashflow, it is what a desk actually reasons about — *the fixed side is
//! worth this, the floating side that* — and a Python caller composes one here
//! as well as reading it back through `Instrument.cashflow_records`.
//!
//! Two rules shape everything here.
//!
//! - **The leg a caller composes is the leg the instrument prices.** Not a
//!   parallel implementation that agrees to a tolerance: the same [`Leg::npv`],
//!   over the same resolved view, through the same record writer. A second
//!   valuation path that nearly agrees is worse than no leg surface, because it
//!   invites risk to be built on it.
//! - **The closed coupon set stays closed.** [`AnyCoupon`] is a fixed set of kinds and
//!   this module carries a constructor for each. A
//!   caller cannot introduce another, and one added to the core fails the
//!   census in `every_variant_of_the_closed_set_reaches_python` rather than
//!   being silently absent here.
//!
//! A leg carries no discount curve of its own — an instrument's collateral is
//! the instrument's — so the class takes the discount key at construction and
//! declares it the way every product does. The projection index is read off the
//! coupons, because they are the things that name one.

use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use helixrs::cashflows::coupons::FixingWindow;
use helixrs::cashflows::legs::ObservationConventions;
use helixrs::statics::calendars::lookup;
use helixrs::{
    AnyCoupon, CollateralSpec, FixedRateCoupon, IborCoupon, Leg, OvernightCoupon, Redemption,
    RiskFactors, accumulated_fixed_leg as core_accumulated_fixed_leg,
    accumulated_float_leg as core_accumulated_float_leg,
};

use crate::vocab::Named;
use crate::{PyMarket, err, value_err};

// --- the closed coupon set ----------------------------------------------------

/// One coupon of the closed set.
///
/// Opaque: it carries no constructor of its own, so the only way to hold one is
/// through the coupon constructors below. That is where the closed set is enforced —
/// in the core's own enumeration, reached through named constructors, rather
/// than in a kind string this class would have to validate.
#[pyclass(name = "AnyCoupon", frozen, module = "helixio.legs", from_py_object)]
#[derive(Clone)]
pub(crate) struct PyAnyCoupon {
    pub(crate) inner: AnyCoupon,
}

/// The variant's name — the same string the cashflow table's `kind` column
/// carries, read off the core rather than spelled again here.
fn kind_of(coupon: &AnyCoupon) -> &'static str {
    coupon.kind()
}

#[pymethods]
impl PyAnyCoupon {
    /// Structural equality: the same coupon shape with the same terms.
    fn __eq__(&self, other: &Self) -> bool {
        self.inner == other.inner
    }

    /// Which kind of coupon this is: the `kind` column's spelling.
    fn kind(&self) -> &'static str {
        kind_of(&self.inner)
    }

    /// The payment date.
    fn payment_date(&self) -> Date {
        self.inner.payment_date()
    }

    /// Accrual start, or `None` for a coupon that accrues over nothing.
    fn accrual_start(&self) -> Option<Date> {
        self.inner.accrual_start()
    }

    /// Accrual end, or `None` for a coupon that accrues over nothing.
    fn accrual_end(&self) -> Option<Date> {
        self.inner.accrual_end()
    }

    /// The reset date, for a coupon that has one.
    fn fixing_date(&self) -> Option<Date> {
        self.inner.fixing_date()
    }

    /// The notional the coupon accrues on.
    ///
    /// Zero for a redemption, which accrues on nothing. Its *amount* is
    /// `amount`.
    fn notional(&self) -> f64 {
        self.inner.notional()
    }

    /// The amount this flow pays, where the contract alone fixes it.
    ///
    /// A redemption's stated amount, and a fixed coupon's notional times rate
    /// times year fraction. `None` for a coupon whose rate must be fixed or
    /// projected — zero would be indistinguishable from a coupon that pays
    /// nothing, and the reading that projects is `cashflow_records`, which
    /// takes a market.
    fn amount(&self) -> Option<f64> {
        self.inner.amount()
    }

    /// The accrual year fraction under the coupon's own day count.
    fn year_fraction(&self) -> f64 {
        self.inner.year_fraction()
    }

    /// The basis the coupon accrues on, or `None` for one that accrues over
    /// nothing — the code the core's own vocabulary round-trips.
    fn day_count(&self) -> Option<crate::calendars::PyDayCountFraction> {
        self.inner.day_count().map(Into::into)
    }

    /// The currency the coupon pays in.
    fn currency(&self) -> String {
        self.inner.currency().to_string()
    }

    /// The rate written into the contract, for a coupon that carries one — a
    /// fixed rate, never a projection.
    fn contract_rate(&self) -> Option<f64> {
        self.inner.contract_rate()
    }

    fn __repr__(&self) -> String {
        format!(
            "AnyCoupon({}, pays {})",
            self.kind(),
            self.inner.payment_date()
        )
    }
}

/// A fixed-rate coupon: `notional · rate · tau`, paid on `payment_date`.
///
/// The accrual year fraction is computed from the dates under `day_count`, so a
/// caller cannot set it inconsistently with them.
/// The payment dates a strip pays on, checked against the periods it accrues over.
///
/// A strip states its payment dates rather than deriving them. `Schedule` does
/// not carry them — [`Schedule::payment_dates`](crate::calendars::PySchedule) computes
/// them from a lag, a calendar and a convention, which are terms of the leg
/// rather than of the schedule — so a strip that defaulted them to the accrual
/// ends would silently price a leg the caller did not describe. It refuses
/// instead, naming both counts.
fn payment_dates(periods: &[(Date, Date)], payment_dates: &[Date]) -> PyResult<()> {
    if periods.len() == payment_dates.len() {
        return Ok(());
    }
    Err(crate::value_err(format!(
        "the schedule has {} periods and {} payment dates were given; a strip \
         states one payment date per period — Schedule.payment_dates(lag, calendar) \
         computes them",
        periods.len(),
        payment_dates.len()
    )))
}

/// A strip's notional: one for every period, or one per period in schedule
/// order — an amortising leg.
#[derive(FromPyObject)]
pub(crate) enum StripNotional {
    One(f64),
    PerPeriod(Vec<f64>),
}

impl StripNotional {
    fn values(self, n: usize, name: &str) -> PyResult<Vec<f64>> {
        let v = match self {
            Self::One(x) => vec![x; n],
            Self::PerPeriod(xs) => xs,
        };
        if v.len() != n || v.iter().any(|x| !x.is_finite()) {
            return Err(value_err(format!(
                "{name} requires one finite value or {n} period values"
            )));
        }
        Ok(v)
    }

    /// The notional of each of `periods` periods, or a `ValueError` naming
    /// both counts where a ladder does not cover the schedule.
    fn per_period(self, periods: usize) -> PyResult<Vec<f64>> {
        match self {
            StripNotional::One(n) => Ok(vec![n; periods]),
            StripNotional::PerPeriod(ladder) => {
                if ladder.len() != periods {
                    return Err(value_err(format!(
                        "the schedule has {periods} periods and {} notionals were given; an \
                         amortising strip states one notional per period",
                        ladder.len()
                    )));
                }
                if !ladder.iter().all(|n| n.is_finite()) {
                    return Err(value_err("every notional in the ladder must be finite"));
                }
                Ok(ladder)
            }
        }
    }
}

/// A strip compiled into a leg: `discount` defaults to the currency the
/// coupons pay in, which is what cash collateral in that currency means.
fn compiled_leg(
    coupons: Vec<PyAnyCoupon>,
    direction: Named<helixrs::Direction>,
    discount: Option<&str>,
) -> PyResult<PyLeg> {
    let own = coupons
        .first()
        .map(|coupon| coupon.inner.currency().to_string());
    let discount = match (discount, own.as_deref()) {
        (Some(discount), _) => discount,
        (None, Some(currency)) => currency,
        (None, None) => {
            return Err(value_err(
                "a leg with no coupons states no currency to discount in; pass discount=",
            ));
        }
    };
    PyLeg::new(coupons, direction, discount)
}

/// A fixed-rate coupon strip over `schedule`, one coupon per calculation period.
///
/// The edge that makes `Schedule` load-bearing: a schedule reaches a valued leg
/// with no date written down by the caller in between. Composes
/// `fixed_rate_coupon` and computes nothing it does not.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, fixed_rate, day_count))]
pub(crate) fn fixed_rate_coupons(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: StripNotional,
    fixed_rate: StripNotional,
    day_count: crate::calendars::DayCount,
) -> PyResult<Vec<PyAnyCoupon>> {
    let periods = schedule.calculation_periods();
    self::payment_dates(&periods, &payment_dates)?;
    let fixed_rates = fixed_rate.values(periods.len(), "fixed_rate")?;
    let notionals = notional.per_period(periods.len())?;
    periods
        .into_iter()
        .zip(payment_dates)
        .zip(notionals)
        .enumerate()
        .map(|(i, (((start, end), pay), notional))| {
            let fixed_rate = fixed_rates[i];

            fixed_rate_coupon(currency, start, end, pay, notional, fixed_rate, day_count)
        })
        .collect()
}

/// A fixed-rate leg: the coupons [`fixed_rate_coupons`] builds, compiled into a
/// `Leg` on `direction` and discounted on `discount`.
///
/// Every argument before `direction` is `fixed_rate_coupons`'s own. `direction`
/// is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
/// under — a currency code for cash collateral in that currency, or a named
/// curve — and defaults to the currency the coupons pay in. The result goes
/// straight where a product takes a leg.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, fixed_rate, day_count, direction=Named::parsed("receive"), discount=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn fixed_rate_leg(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: StripNotional,
    fixed_rate: StripNotional,
    day_count: crate::calendars::DayCount,
    direction: Named<helixrs::Direction>,
    discount: Option<&str>,
) -> PyResult<PyLeg> {
    let coupons = fixed_rate_coupons(
        schedule,
        payment_dates,
        currency,
        notional,
        fixed_rate,
        day_count,
    )?;
    compiled_leg(coupons, direction, discount)
}

/// An IBOR coupon strip over `schedule`, one coupon per calculation period.
///
/// On a registered term index each coupon is the one Rust's
/// `ibor_leg_on_index` builds: it fixes on the index's own lag before its
/// accrual start (EURIBOR two TARGET days), and a regular period projects over
/// the index's own window, a stub over its accrual. On a name the registry
/// does not hold, a coupon fixes on its accrual start and projects over its
/// accrual.
///
/// `stub_rate=` elects how a stub reads the index: `"own_accrual"` (the default),
/// `"index_tenor"`, or a `(shorter, longer)` pair of registered term indices
/// electing ISDA 2006 §8.3 Linear Interpolation.
///
/// `projection=` is the window every coupon forwards over: `"index_tenor"`
/// (the default, the reading above) or `"accrual_period"` (`"par"`), each
/// coupon's own accrual period, fixing on the same date: a par coupon. A par coupon reads its own accrual whatever its
/// length, so an elected `stub_rate=` is refused beside it.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, index, day_count, gearing=StripNotional::One(1.0), spread=StripNotional::One(0.0), stub_rate=StubArg::own_accrual(), projection=Named::parsed("index_tenor")))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn ibor_coupons(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: StripNotional,
    index: &str,
    day_count: crate::calendars::DayCount,
    gearing: StripNotional,
    spread: StripNotional,
    stub_rate: StubArg,
    projection: Named<helixrs::statics::templates::xccy::IborProjection>,
) -> PyResult<Vec<PyAnyCoupon>> {
    use helixrs::statics::templates::xccy::IborProjection;
    let periods = schedule.calculation_periods();
    self::payment_dates(&periods, &payment_dates)?;
    let rule = stub_rate.rule()?;
    let par = matches!(projection.value(), IborProjection::AccrualPeriod);
    if par && !matches!(rule, helixrs::StubRule::OwnAccrual) {
        return Err(value_err(
            "a par coupon forwards over its own accrual, so a stub rule has nothing to elect; \
             drop `stub_rate=` or project on the index tenor",
        ));
    }
    let registered = match helixrs::statics::indices::registry::lookup(index) {
        Some(helixrs::statics::indices::AnyIndex::Ibor(registered)) => Some(registered),
        _ => None,
    };
    // A stub rule reads the index's own window, which only a registered term
    // index states; on any other name an elected rule is refused, not dropped.
    if registered.is_none() && !matches!(rule, helixrs::StubRule::OwnAccrual) {
        registered_ibor(index)?;
    }
    let ccy = crate::currency(currency)?;
    let gearings = gearing.values(periods.len(), "gearing")?;
    let spreads = spread.values(periods.len(), "spread")?;
    let notionals = notional.per_period(periods.len())?;
    periods
        .into_iter()
        .zip(payment_dates)
        .zip(notionals)
        .enumerate()
        .map(|(i, (((start, end), pay), notional))| {
            let gearing = gearings[i];
            let spread = spreads[i];

            let mut coupon = match &registered {
                // A registered term index: Rust's `ibor_leg_on_index` coupon.
                Some(on) => PyAnyCoupon {
                    inner: AnyCoupon::Ibor(IborCoupon::on_index(
                        on,
                        start,
                        end,
                        pay,
                        notional,
                        day_count.convention(),
                        ccy,
                        gearing,
                        spread,
                    )),
                },
                // A name the registry does not hold: Rust `ibor_leg`'s rule,
                // fixing on the accrual start.
                None => ibor_coupon(
                    currency,
                    start,
                    end,
                    pay,
                    notional,
                    index,
                    day_count,
                    gearing,
                    spread,
                    Some(start),
                    None,
                )?,
            };
            if let (Some(leg), AnyCoupon::Ibor(c)) = (&registered, &mut coupon.inner) {
                *c = c.clone().with_stub(leg, &rule).map_err(crate::err)?;
            }
            // A par coupon forwards between its index's value dates, as the
            // template legs' `AccrualPeriod` reads it; an unregistered index
            // leaves it over the raw accrual.
            if let (true, AnyCoupon::Ibor(c)) = (par, &mut coupon.inner) {
                c.fixing_window = registered.as_ref().map(|leg| {
                    helixrs::cashflows::legs::par_fixing_window(leg, c.accrual_start, c.accrual_end)
                });
            }
            Ok(coupon)
        })
        .collect()
}

/// An IBOR leg: the coupons [`ibor_coupons`] builds, compiled into a
/// `Leg` on `direction` and discounted on `discount`.
///
/// Every argument before `direction` is `ibor_coupons`'s own. `direction`
/// is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
/// under — a currency code for cash collateral in that currency, or a named
/// curve — and defaults to the currency the coupons pay in. The result goes
/// straight where a product takes a leg.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, index, day_count, gearing=StripNotional::One(1.0), spread=StripNotional::One(0.0), stub_rate=StubArg::own_accrual(), projection=Named::parsed("index_tenor"), direction=Named::parsed("receive"), discount=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn ibor_leg(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: StripNotional,
    index: &str,
    day_count: crate::calendars::DayCount,
    gearing: StripNotional,
    spread: StripNotional,
    stub_rate: StubArg,
    projection: Named<helixrs::statics::templates::xccy::IborProjection>,
    direction: Named<helixrs::Direction>,
    discount: Option<&str>,
) -> PyResult<PyLeg> {
    let coupons = ibor_coupons(
        schedule,
        payment_dates,
        currency,
        notional,
        index,
        day_count,
        gearing,
        spread,
        stub_rate,
        projection,
    )?;
    compiled_leg(coupons, direction, discount)
}

/// A registered term index by code, or a `ValueError` naming it.
fn registered_ibor(code: &str) -> PyResult<helixrs::IborIndex> {
    match helixrs::statics::indices::registry::lookup(code) {
        Some(helixrs::statics::indices::AnyIndex::Ibor(index)) => Ok(index),
        _ => Err(value_err(format!(
            "stub interpolation reads registered term indices, and {code:?} is not one"
        ))),
    }
}

/// One range accrual: `notional × fixed_rate × accrual fraction × (days in
/// range) / (days)`, every calendar day from `accrual_start` to `accrual_end`
/// observing the fixing of `index` (a registered term index) on the latest
/// business day on or before it, in range when it lies in `[lower, upper]` (a
/// bound left `None` is open).
///
/// A day still to fix is in range with the probability two digitals give,
/// each a call spread `gap` wide off the currency's cap vol surface, which a
/// leg holding the coupon declares; a fixed day reads its print.
#[pyfunction]
#[pyo3(signature = (currency, accrual_start, accrual_end, payment_date, *, notional, fixed_rate, day_count, index, lower=None, upper=None, gap=helixrs::Digital::DEFAULT_GAP))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn range_accrual_coupon(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_end: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: Date,
    notional: f64,
    fixed_rate: f64,
    day_count: crate::calendars::DayCount,
    index: &str,
    lower: Option<f64>,
    upper: Option<f64>,
    gap: f64,
) -> PyResult<PyAnyCoupon> {
    let Some(helixrs::statics::indices::AnyIndex::Ibor(term)) =
        helixrs::statics::indices::registry::lookup(index)
    else {
        return Err(value_err(format!(
            "a range accrual observes a registered term index, and {index:?} is not one"
        )));
    };
    let coupon = helixrs::RangeAccrualCoupon::on_index(
        &term,
        accrual_start,
        accrual_end,
        payment_date,
        notional,
        fixed_rate,
        day_count.convention(),
        crate::currency(currency)?,
        lower,
        upper,
        gap,
    )
    .map_err(value_err)?;
    Ok(PyAnyCoupon {
        inner: AnyCoupon::RangeAccrual(coupon),
    })
}

/// A range accrual strip over `schedule`, one coupon per calculation period:
/// `range_accrual_coupon` per period, computing nothing it does not.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, fixed_rate, day_count, index, lower=None, upper=None, gap=helixrs::Digital::DEFAULT_GAP))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn range_accrual_coupons(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: f64,
    fixed_rate: f64,
    day_count: crate::calendars::DayCount,
    index: &str,
    lower: Option<f64>,
    upper: Option<f64>,
    gap: f64,
) -> PyResult<Vec<PyAnyCoupon>> {
    let periods = schedule.calculation_periods();
    self::payment_dates(&periods, &payment_dates)?;
    periods
        .into_iter()
        .zip(payment_dates)
        .map(|((start, end), pay)| {
            range_accrual_coupon(
                currency, start, end, pay, notional, fixed_rate, day_count, index, lower, upper,
                gap,
            )
        })
        .collect()
}

/// A range-accrual leg: the coupons [`range_accrual_coupons`] builds, compiled into a
/// `Leg` on `direction` and discounted on `discount`.
///
/// Every argument before `direction` is `range_accrual_coupons`'s own. `direction`
/// is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
/// under — a currency code for cash collateral in that currency, or a named
/// curve — and defaults to the currency the coupons pay in. The result goes
/// straight where a product takes a leg.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, fixed_rate, day_count, index, lower=None, upper=None, gap=helixrs::Digital::DEFAULT_GAP, direction=Named::parsed("receive"), discount=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn range_accrual_leg(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: f64,
    fixed_rate: f64,
    day_count: crate::calendars::DayCount,
    index: &str,
    lower: Option<f64>,
    upper: Option<f64>,
    gap: f64,
    direction: Named<helixrs::Direction>,
    discount: Option<&str>,
) -> PyResult<PyLeg> {
    let coupons = range_accrual_coupons(
        schedule,
        payment_dates,
        currency,
        notional,
        fixed_rate,
        day_count,
        index,
        lower,
        upper,
        gap,
    )?;
    compiled_leg(coupons, direction, discount)
}

/// A CMS coupon: `notional · τ · (gearing · CMS + spread)`, the CMS rate of
/// the swap index `template` at `tenor` fixing in advance of `accrual_start`
/// by the index's fixing lag, convexity-adjusted by linear TSR at
/// `mean_reversion` and paid on `payment_date`. A
/// leg holding it declares the currency's swaption vols; a published print
/// under the swap index's key settles it.
#[pyfunction]
#[pyo3(signature = (template, tenor, accrual_start, accrual_end, payment_date, *, notional, day_count, gearing=1.0, spread=0.0, mean_reversion=0.01))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cms_coupon(
    template: crate::products::TemplateCode,
    tenor: crate::Tenor,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_end: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: Date,
    notional: f64,
    day_count: crate::calendars::DayCount,
    gearing: f64,
    spread: f64,
    mean_reversion: f64,
) -> PyResult<PyAnyCoupon> {
    let tenor = tenor.0;
    let index = helixrs::market::cms::SwapIndex::new(&template, tenor).map_err(crate::err)?;
    Ok(PyAnyCoupon {
        inner: AnyCoupon::Cms(helixrs::CmsCoupon::on_index(
            &index,
            accrual_start,
            accrual_end,
            payment_date,
            notional,
            gearing,
            spread,
            day_count.convention(),
            mean_reversion,
        )),
    })
}

/// A CMS coupon strip over `schedule`, one coupon per calculation period:
/// `cms_coupon` per period.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, template, tenor, *, notional, day_count, gearing=StripNotional::One(1.0), spread=StripNotional::One(0.0), mean_reversion=0.01))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cms_coupons(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    template: crate::products::TemplateCode,
    tenor: crate::Tenor,
    notional: StripNotional,
    day_count: crate::calendars::DayCount,
    gearing: StripNotional,
    spread: StripNotional,
    mean_reversion: f64,
) -> PyResult<Vec<PyAnyCoupon>> {
    let periods = schedule.calculation_periods();
    self::payment_dates(&periods, &payment_dates)?;
    let gearings = gearing.values(periods.len(), "gearing")?;
    let spreads = spread.values(periods.len(), "spread")?;
    let notionals = notional.per_period(periods.len())?;
    periods
        .into_iter()
        .zip(payment_dates)
        .zip(notionals)
        .enumerate()
        .map(|(i, (((start, end), pay), notional))| {
            let gearing = gearings[i];
            let spread = spreads[i];

            cms_coupon(
                template.clone(),
                tenor,
                start,
                end,
                pay,
                notional,
                day_count,
                gearing,
                spread,
                mean_reversion,
            )
        })
        .collect()
}

/// A CMS leg: the coupons [`cms_coupons`] builds, compiled into a
/// `Leg` on `direction` and discounted on `discount`.
///
/// Every argument before `direction` is `cms_coupons`'s own. `direction`
/// is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
/// under — a currency code for cash collateral in that currency, or a named
/// curve — and defaults to the currency the coupons pay in. The result goes
/// straight where a product takes a leg.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, template, tenor, *, notional, day_count, gearing=StripNotional::One(1.0), spread=StripNotional::One(0.0), mean_reversion=0.01, direction=Named::parsed("receive"), discount=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cms_leg(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    template: crate::products::TemplateCode,
    tenor: crate::Tenor,
    notional: StripNotional,
    day_count: crate::calendars::DayCount,
    gearing: StripNotional,
    spread: StripNotional,
    mean_reversion: f64,
    direction: Named<helixrs::Direction>,
    discount: Option<&str>,
) -> PyResult<PyLeg> {
    let coupons = cms_coupons(
        schedule,
        payment_dates,
        template,
        tenor,
        notional,
        day_count,
        gearing,
        spread,
        mean_reversion,
    )?;
    compiled_leg(coupons, direction, discount)
}

/// Where a CMS spread's correlation comes from, as a Python caller names it:
/// a number, the contract's correlation, or `"Market"`, the market's mark for
/// the coupon's pair of swap indices — Rust's `CmsSpreadCorrelation`.
#[derive(Clone, Copy)]
pub(crate) struct SpreadCorrelationArg(pub(crate) helixrs::CmsSpreadCorrelation);

impl<'py> FromPyObject<'_, 'py> for SpreadCorrelationArg {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(spelling) = ob.extract::<String>() {
            return spelling
                .parse::<helixrs::CmsSpreadCorrelation>()
                .map(Self)
                .map_err(value_err);
        }
        Ok(Self(helixrs::CmsSpreadCorrelation::Contract(
            ob.extract::<f64>()?,
        )))
    }
}

/// A CMS spread coupon: `notional · τ · (gearing · (CMS(tenor) −
/// CMS(minus_tenor)) + spread)` on the swap index `template`, both rates
/// fixing in advance and joined by `correlation` — a number, the contract's,
/// with no risk row, or `"Market"`, the market's mark for the pair of swap
/// indices, with one.
#[pyfunction]
#[pyo3(signature = (template, tenor, minus_tenor, accrual_start, accrual_end, payment_date, *, notional, day_count, correlation, gearing=1.0, spread=0.0, mean_reversion=0.01))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cms_spread_coupon(
    template: crate::products::TemplateCode,
    tenor: crate::Tenor,
    minus_tenor: crate::Tenor,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_end: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: Date,
    notional: f64,
    day_count: crate::calendars::DayCount,
    correlation: SpreadCorrelationArg,
    gearing: f64,
    spread: f64,
    mean_reversion: f64,
) -> PyResult<PyAnyCoupon> {
    let index = |tenor: crate::Tenor| -> PyResult<helixrs::market::cms::SwapIndex> {
        let tenor = tenor.0;
        helixrs::market::cms::SwapIndex::new(&template, tenor).map_err(crate::err)
    };
    Ok(PyAnyCoupon {
        inner: AnyCoupon::Cms(helixrs::CmsCoupon::on_spread(
            &index(tenor)?,
            &index(minus_tenor)?,
            correlation.0,
            accrual_start,
            accrual_end,
            payment_date,
            notional,
            gearing,
            spread,
            day_count.convention(),
            mean_reversion,
        )),
    })
}

/// A CMS spread coupon strip over `schedule`, one coupon per calculation
/// period, as Rust's `cms_spread_leg` builds it; `correlation` as
/// `cms_spread_coupon` takes it.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, template, tenor, minus_tenor, *, notional, day_count, correlation, gearing=1.0, spread=0.0, mean_reversion=0.01))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cms_spread_coupons(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    template: crate::products::TemplateCode,
    tenor: crate::Tenor,
    minus_tenor: crate::Tenor,
    notional: f64,
    day_count: crate::calendars::DayCount,
    correlation: SpreadCorrelationArg,
    gearing: f64,
    spread: f64,
    mean_reversion: f64,
) -> PyResult<Vec<PyAnyCoupon>> {
    let periods = schedule.calculation_periods();
    self::payment_dates(&periods, &payment_dates)?;
    periods
        .into_iter()
        .zip(payment_dates)
        .map(|((start, end), pay)| {
            cms_spread_coupon(
                template.clone(),
                tenor,
                minus_tenor,
                start,
                end,
                pay,
                notional,
                day_count,
                correlation,
                gearing,
                spread,
                mean_reversion,
            )
        })
        .collect()
}

/// A CMS-spread leg: the coupons [`cms_spread_coupons`] builds, compiled into a
/// `Leg` on `direction` and discounted on `discount`.
///
/// Every argument before `direction` is `cms_spread_coupons`'s own. `direction`
/// is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
/// under — a currency code for cash collateral in that currency, or a named
/// curve — and defaults to the currency the coupons pay in. The result goes
/// straight where a product takes a leg.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, template, tenor, minus_tenor, *, notional, day_count, correlation, gearing=1.0, spread=0.0, mean_reversion=0.01, direction=Named::parsed("receive"), discount=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cms_spread_leg(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    template: crate::products::TemplateCode,
    tenor: crate::Tenor,
    minus_tenor: crate::Tenor,
    notional: f64,
    day_count: crate::calendars::DayCount,
    correlation: SpreadCorrelationArg,
    gearing: f64,
    spread: f64,
    mean_reversion: f64,
    direction: Named<helixrs::Direction>,
    discount: Option<&str>,
) -> PyResult<PyLeg> {
    let coupons = cms_spread_coupons(
        schedule,
        payment_dates,
        template,
        tenor,
        minus_tenor,
        notional,
        day_count,
        correlation,
        gearing,
        spread,
        mean_reversion,
    )?;
    compiled_leg(coupons, direction, discount)
}

/// An overnight coupon strip over `schedule`, one coupon per calculation period.
///
/// `lookback`, `observation_shift`, `lockout`, `observation_cap` and
/// `observation_floor` are the observation conventions `overnight_coupon`
/// takes, applied to every period.
/// `spread_compounding="daily"` includes margin in each growth factor.
/// `rounding_precision` rounds only the payment rate (0 to 16 decimal places).
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, index, day_count, calendar, index_day_count, accrual_compounding=Named::parsed("Compounded"), gearing=1.0, spread=0.0, lookback=0, observation_shift=0, lockout=0, observation_cap=None, observation_floor=None, spread_compounding=Named::parsed("simple"), rounding_precision=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn overnight_coupons(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: StripNotional,
    index: &str,
    day_count: crate::calendars::DayCount,
    calendar: &str,
    index_day_count: crate::calendars::DayCount,
    accrual_compounding: Named<helixrs::AccrualCompounding>,
    gearing: f64,
    spread: f64,
    lookback: u32,
    observation_shift: u32,
    lockout: u32,
    observation_cap: Option<f64>,
    observation_floor: Option<f64>,
    spread_compounding: Named<helixrs::OvernightSpreadCompounding>,
    rounding_precision: Option<i32>,
) -> PyResult<Vec<PyAnyCoupon>> {
    let periods = schedule.calculation_periods();
    self::payment_dates(&periods, &payment_dates)?;
    let notionals = notional.per_period(periods.len())?;
    periods
        .into_iter()
        .zip(payment_dates)
        .zip(notionals)
        .map(|(((start, end), pay), notional)| {
            overnight_coupon(
                currency,
                start,
                end,
                pay,
                notional,
                index,
                day_count,
                calendar,
                index_day_count,
                accrual_compounding,
                gearing,
                spread,
                lookback,
                observation_shift,
                lockout,
                observation_cap,
                observation_floor,
                spread_compounding,
                rounding_precision,
            )
        })
        .collect()
}

/// An overnight leg: the coupons [`overnight_coupons`] builds, compiled into a
/// `Leg` on `direction` and discounted on `discount`.
///
/// Every argument before `direction` is `overnight_coupons`'s own. `direction`
/// is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
/// under — a currency code for cash collateral in that currency, or a named
/// curve — and defaults to the currency the coupons pay in. The result goes
/// straight where a product takes a leg.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, index, day_count, calendar, index_day_count, accrual_compounding=Named::parsed("Compounded"), gearing=1.0, spread=0.0, lookback=0, observation_shift=0, lockout=0, observation_cap=None, observation_floor=None, spread_compounding=Named::parsed("simple"), rounding_precision=None, direction=Named::parsed("receive"), discount=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn overnight_leg(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: StripNotional,
    index: &str,
    day_count: crate::calendars::DayCount,
    calendar: &str,
    index_day_count: crate::calendars::DayCount,
    accrual_compounding: Named<helixrs::AccrualCompounding>,
    gearing: f64,
    spread: f64,
    lookback: u32,
    observation_shift: u32,
    lockout: u32,
    observation_cap: Option<f64>,
    observation_floor: Option<f64>,
    spread_compounding: Named<helixrs::OvernightSpreadCompounding>,
    rounding_precision: Option<i32>,
    direction: Named<helixrs::Direction>,
    discount: Option<&str>,
) -> PyResult<PyLeg> {
    let coupons = overnight_coupons(
        schedule,
        payment_dates,
        currency,
        notional,
        index,
        day_count,
        calendar,
        index_day_count,
        accrual_compounding,
        gearing,
        spread,
        lookback,
        observation_shift,
        lockout,
        observation_cap,
        observation_floor,
        spread_compounding,
        rounding_precision,
    )?;
    compiled_leg(coupons, direction, discount)
}

/// One fixed-rate coupon: `notional × fixed_rate × accrual fraction`, accruing
/// from `accrual_start` to `accrual_end` under `day_count` and paid on
/// `payment_date` in `currency`.
#[pyfunction]
#[pyo3(signature = (currency, accrual_start, accrual_end, payment_date, *, notional, fixed_rate, day_count))]
pub(crate) fn fixed_rate_coupon(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_end: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: Date,
    notional: f64,
    fixed_rate: f64,
    day_count: crate::calendars::DayCount,
) -> PyResult<PyAnyCoupon> {
    let day_count = day_count.convention();
    Ok(PyAnyCoupon {
        inner: AnyCoupon::Fixed(FixedRateCoupon {
            accrual_start,
            accrual_end,
            payment_date,
            notional,
            fixed_rate,
            day_count,
            accrual: day_count.year_fraction(accrual_start, accrual_end),
            payment_ordinal: helixrs::dates::ordinal(payment_date),
            currency: crate::currency(currency)?,
        }),
    })
}

/// The registered price index `code` names, refused by name otherwise.
fn registered_price(code: &str) -> PyResult<helixrs::statics::indices::PriceIndex> {
    match helixrs::statics::indices::registry::lookup(code) {
        Some(helixrs::AnyIndex::Price(index)) => Ok(index),
        _ => Err(crate::value_err(format!(
            "`{code}` is not a registered price index; a CPI coupon is scaled by one \
             (`hlx.indices` lists them)"
        ))),
    }
}

/// One CPI coupon: `notional × fixed_rate × accrual fraction × I(end)/base_index`,
/// accruing from `accrual_start` to `accrual_end` under `day_count` and paid
/// on `payment_date` in `currency`.
///
/// `index` is a registered price index; its level is observed for the accrual
/// end `lag_months` back (the index's own lag when `None`) under its own
/// interpolation, a published print first and the inflation curve otherwise.
/// `base_index` is the contract's base level. A leg holding CPI coupons
/// declares the index as its inflation curve.
#[pyfunction]
#[pyo3(signature = (currency, accrual_start, accrual_end, payment_date, *, notional, fixed_rate, day_count, index, base_index, lag_months=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cpi_coupon(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_end: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: Date,
    notional: f64,
    fixed_rate: f64,
    day_count: crate::calendars::DayCount,
    index: &str,
    base_index: f64,
    lag_months: Option<u32>,
) -> PyResult<PyAnyCoupon> {
    let registered = registered_price(index)?;
    if !(base_index.is_finite() && base_index > 0.0) {
        return Err(crate::value_err(format!(
            "a CPI coupon's base index level must be positive and finite, got {base_index}"
        )));
    }
    let day_count = day_count.convention();
    Ok(PyAnyCoupon {
        inner: AnyCoupon::Cpi(helixrs::CpiCoupon {
            accrual_start,
            accrual_end,
            payment_date,
            notional,
            fixed_rate,
            day_count,
            accrual: day_count.year_fraction(accrual_start, accrual_end),
            payment_ordinal: helixrs::dates::ordinal(payment_date),
            currency: crate::currency(currency)?,
            index: registered.code(),
            lag_months: lag_months.unwrap_or(registered.observation_lag_months),
            base_index,
        }),
    })
}

/// One year-on-year inflation coupon: `notional × accrual fraction ×
/// (gearing × (I(end)/I(start) − 1) + spread)`, accruing from `accrual_start`
/// to `accrual_end` under `day_count` and paid on `payment_date` in
/// `currency`, on a ratio of index levels.
///
/// `index` is a registered price index; each level is observed `lag_months`
/// back (the index's own lag when `None`) under its own interpolation, a
/// published print first and the inflation curve otherwise. Cap, floor or
/// digitise it with `Leg.with_collar` / `Leg.with_digital`: each option is a
/// YoY optionlet off the index's YoY vol surface.
#[pyfunction]
#[pyo3(signature = (currency, accrual_start, accrual_end, payment_date, *, notional, day_count, index, gearing=1.0, spread=0.0, lag_months=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn yoy_inflation_coupon(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_end: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: Date,
    notional: f64,
    day_count: crate::calendars::DayCount,
    index: &str,
    gearing: f64,
    spread: f64,
    lag_months: Option<u32>,
) -> PyResult<PyAnyCoupon> {
    let registered = registered_price(index)?;
    Ok(PyAnyCoupon {
        inner: AnyCoupon::YoyInflation(
            helixrs::YoyInflationCoupon::new(
                accrual_start,
                accrual_end,
                payment_date,
                notional,
                crate::currency(currency)?,
                registered.code(),
                lag_months.unwrap_or(registered.observation_lag_months),
                day_count.convention(),
            )
            .geared(gearing, spread),
        ),
    })
}

/// A year-on-year inflation coupon strip over `schedule`, one coupon per
/// calculation period: `yoy_inflation_coupon` per period.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, day_count, index, gearing=1.0, spread=0.0, lag_months=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn yoy_inflation_coupons(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: f64,
    day_count: crate::calendars::DayCount,
    index: &str,
    gearing: f64,
    spread: f64,
    lag_months: Option<u32>,
) -> PyResult<Vec<PyAnyCoupon>> {
    let periods = schedule.calculation_periods();
    self::payment_dates(&periods, &payment_dates)?;
    periods
        .into_iter()
        .zip(payment_dates)
        .map(|((start, end), pay)| {
            yoy_inflation_coupon(
                currency, start, end, pay, notional, day_count, index, gearing, spread, lag_months,
            )
        })
        .collect()
}

/// A year-on-year inflation leg: the coupons [`yoy_inflation_coupons`] builds, compiled into a
/// `Leg` on `direction` and discounted on `discount`.
///
/// Every argument before `direction` is `yoy_inflation_coupons`'s own. `direction`
/// is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
/// under — a currency code for cash collateral in that currency, or a named
/// curve — and defaults to the currency the coupons pay in. The result goes
/// straight where a product takes a leg.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, day_count, index, gearing=1.0, spread=0.0, lag_months=None, direction=Named::parsed("receive"), discount=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn yoy_inflation_leg(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: f64,
    day_count: crate::calendars::DayCount,
    index: &str,
    gearing: f64,
    spread: f64,
    lag_months: Option<u32>,
    direction: Named<helixrs::Direction>,
    discount: Option<&str>,
) -> PyResult<PyLeg> {
    let coupons = yoy_inflation_coupons(
        schedule,
        payment_dates,
        currency,
        notional,
        day_count,
        index,
        gearing,
        spread,
        lag_months,
    )?;
    compiled_leg(coupons, direction, discount)
}

/// A CPI leg's indexed notional paid on `payment_date`: `notional ×
/// (I/base_index − 1)` where only the growth is paid (the default) or `notional × I/base_index`, `I` the index
/// observed for `observation` (the payment date when `None`) `lag_months`
/// back (the index's own lag when `None`) under its own interpolation.
/// `base_date` is the date the base level stands for: a collar on the
/// notional (`Leg.with_collar`) is struck in annualised zero-coupon rates from
/// it, so a floor at 0 is a linker's deflation floor.
#[pyfunction]
#[pyo3(signature = (currency, payment_date, *, notional, index, base_index, observation=None, lag_months=None, growth_only=true, base_date=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cpi_redemption(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: Date,
    notional: f64,
    index: &str,
    base_index: f64,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] observation: Option<Date>,
    lag_months: Option<u32>,
    growth_only: bool,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] base_date: Option<Date>,
) -> PyResult<PyAnyCoupon> {
    let registered = registered_price(index)?;
    if !(base_index.is_finite() && base_index > 0.0) {
        return Err(crate::value_err(format!(
            "a CPI notional's base index level must be positive and finite, got {base_index}"
        )));
    }
    Ok(PyAnyCoupon {
        inner: AnyCoupon::CpiRedemption(helixrs::CpiRedemption {
            payment_date,
            payment_ordinal: helixrs::dates::ordinal(payment_date),
            notional,
            currency: crate::currency(currency)?,
            index: registered.code(),
            lag_months: lag_months.unwrap_or(registered.observation_lag_months),
            base_index,
            observation: observation.unwrap_or(payment_date),
            growth_only,
            base_date,
            payoff: None,
        }),
    })
}

/// A CPI coupon strip over `schedule`, one coupon per calculation period:
/// `cpi_coupon` per period, computing nothing it does not.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, fixed_rate, day_count, index, base_index, lag_months=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cpi_coupons(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: f64,
    fixed_rate: f64,
    day_count: crate::calendars::DayCount,
    index: &str,
    base_index: f64,
    lag_months: Option<u32>,
) -> PyResult<Vec<PyAnyCoupon>> {
    let periods = schedule.calculation_periods();
    self::payment_dates(&periods, &payment_dates)?;
    periods
        .into_iter()
        .zip(payment_dates)
        .map(|((start, end), pay)| {
            cpi_coupon(
                currency, start, end, pay, notional, fixed_rate, day_count, index, base_index,
                lag_months,
            )
        })
        .collect()
}

/// A CPI leg: the coupons [`cpi_coupons`] builds, compiled into a
/// `Leg` on `direction` and discounted on `discount`.
///
/// Every argument before `direction` is `cpi_coupons`'s own. `direction`
/// is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
/// under — a currency code for cash collateral in that currency, or a named
/// curve — and defaults to the currency the coupons pay in. The result goes
/// straight where a product takes a leg.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, fixed_rate, day_count, index, base_index, lag_months=None, direction=Named::parsed("receive"), discount=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cpi_leg(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: f64,
    fixed_rate: f64,
    day_count: crate::calendars::DayCount,
    index: &str,
    base_index: f64,
    lag_months: Option<u32>,
    direction: Named<helixrs::Direction>,
    discount: Option<&str>,
) -> PyResult<PyLeg> {
    let coupons = cpi_coupons(
        schedule,
        payment_dates,
        currency,
        notional,
        fixed_rate,
        day_count,
        index,
        base_index,
        lag_months,
    )?;
    compiled_leg(coupons, direction, discount)
}

/// An IBOR-style coupon: one fixing of `index` per period, geared and spread.
///
/// `fixing_date` of `None` leaves the period always projected. The coupon holds
/// which index it references and when it resets — never what the index printed,
/// which is a market observation with its own risk axis.
///
/// `fixing_window` is the `(start, end)` the index's own rate spans, where that
/// is not the accrual period: a coupon whose accrual boundary is a holiday on
/// the index's calendar fixes on the index's value dates, not on the boundary.
/// The forward is read between those dates over the registered index's own
/// day count, and the amount still accrues over the accrual period. `None`
/// projects over the accrual period. `"value_dates"` takes the window from the
/// index: its value date for each boundary, the fixing two index business days
/// back carried two forward.
/// `"index_tenor"` spans the index's own tenor instead: from the accrual
/// start's value date to that date's maturity. A window needs a registered IBOR index, because only one
/// says what day count its rate is quoted on.
#[pyfunction]
#[pyo3(signature = (currency, accrual_start, accrual_end, payment_date, *, notional, index, day_count, gearing=1.0, spread=0.0, fixing_date=None, fixing_window=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn ibor_coupon(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_end: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: Date,
    notional: f64,
    index: &str,
    day_count: crate::calendars::DayCount,
    gearing: f64,
    spread: f64,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] fixing_date: Option<Date>,
    fixing_window: Option<WindowArg>,
) -> PyResult<PyAnyCoupon> {
    let day_count = day_count.convention();
    let fixing_window = match fixing_window {
        None => None,
        Some(window) => {
            let Some(helixrs::statics::indices::AnyIndex::Ibor(registered)) =
                helixrs::statics::indices::registry::lookup(index)
            else {
                return Err(value_err(format!(
                    "a fixing window needs a registered IBOR index to take its day \
                     count from, and {index:?} is not one"
                )));
            };
            let (start, end) = match window {
                WindowArg::Dates(dates) => dates,
                WindowArg::Named(helixrs::FixingWindowRule::ValueDates) => (
                    registered.value_date(accrual_start),
                    registered.value_date(accrual_end),
                ),
                WindowArg::Named(helixrs::FixingWindowRule::IndexTenor) => {
                    let value = registered.value_date(accrual_start);
                    (value, registered.maturity_date(value))
                }
            };
            if end <= start {
                return Err(value_err(format!(
                    "a fixing window must end after it starts, not {start} to {end}"
                )));
            }
            Some(FixingWindow {
                start,
                end,
                tau: registered.day_count.year_fraction(start, end),
            })
        }
    };
    Ok(PyAnyCoupon {
        inner: AnyCoupon::Ibor(IborCoupon {
            accrual_start,
            accrual_end,
            payment_date,
            notional,
            gearing,
            spread,
            index: index.to_owned(),
            fixing_date,
            day_count,
            accrual: day_count.year_fraction(accrual_start, accrual_end),
            accrual_start_ordinal: helixrs::dates::ordinal(accrual_start),
            accrual_end_ordinal: helixrs::dates::ordinal(accrual_end),
            payment_ordinal: helixrs::dates::ordinal(payment_date),
            currency: crate::currency(currency)?,
            fixing_window,
            interpolation: None,
            payoff: None,
        }),
    })
}

/// The window an IBOR coupon's rate spans: explicit dates, or a window the
/// registered index states, as a `FixingWindow` or its spelling.
#[derive(Clone)]
pub(crate) enum WindowArg {
    /// An explicit `(start, end)`.
    Dates((Date, Date)),
    /// A window the index states.
    Named(helixrs::FixingWindowRule),
}

impl<'py> FromPyObject<'_, 'py> for WindowArg {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(rule) = ob.extract::<crate::products::PyFixingWindowRule>() {
            return Ok(Self::Named(rule.into()));
        }
        if let Ok(name) = ob.extract::<String>() {
            return name.parse().map(Self::Named).map_err(|e| {
                value_err(format!(
                    "fixing_window is a (start, end) pair or a named window: {e}"
                ))
            });
        }
        if let Ok(dates) = ob.extract::<(Bound<'py, PyAny>, Bound<'py, PyAny>)>() {
            return Ok(Self::Dates((
                crate::dates_arg::date(&dates.0)?,
                crate::dates_arg::date(&dates.1)?,
            )));
        }
        Err(value_err(
            "fixing_window is a (start, end) pair, a FixingWindowRule or its spelling as a string",
        ))
    }
}

/// How a multi-reset coupon's final short sub-period reads the index: a
/// `StubRule`, a name (`"index_tenor"`, `"own_accrual"`) or the
/// `(shorter, longer)` pair of registered term indices an ISDA 2006 §8.3
/// interpolated stub blends.
#[derive(Clone)]
pub(crate) struct StubArg(helixrs::StubRule);

impl StubArg {
    /// A stub projecting over its own accrual.
    pub(crate) fn own_accrual() -> Self {
        Self(helixrs::StubRule::OwnAccrual)
    }

    /// A stub reading the index's full tenor.
    pub(crate) fn index_tenor() -> Self {
        Self(helixrs::StubRule::IndexTenor)
    }

    /// The core's rule.
    #[allow(clippy::unnecessary_wraps, reason = "its callers chain it with `?`")]
    fn rule(&self) -> PyResult<helixrs::StubRule> {
        Ok(self.0.clone())
    }
}

impl<'py> FromPyObject<'_, 'py> for StubArg {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(rule) = ob.extract::<PyStubRule>() {
            return Ok(Self(rule.inner));
        }
        if let Ok(name) = ob.extract::<String>() {
            return name.parse().map(Self).map_err(crate::value_err);
        }
        if let Ok((shorter, longer)) = ob.extract::<(String, String)>() {
            return Ok(Self(helixrs::StubRule::Interpolated {
                shorter: registered_ibor(&shorter)?,
                longer: registered_ibor(&longer)?,
            }));
        }
        Err(value_err(
            "a stub rule is a StubRule, its spelling as a string, or a (shorter, longer) pair of \
             term index codes",
        ))
    }
}

/// How a stub period reads its index: `StubRule.OwnAccrual` (over its own
/// accrual), `StubRule.IndexTenor` (the index's full tenor from its start),
/// or `StubRule.interpolated(shorter, longer)` between two registered term
/// indices (ISDA 2006 §8.3).
///
/// Written by hand rather than generated, because an interpolated stub
/// carries its two indices.
#[pyclass(name = "StubRule", frozen, module = "helixio.legs", from_py_object)]
#[derive(Clone)]
pub(crate) struct PyStubRule {
    inner: helixrs::StubRule,
}

impl PyStubRule {
    /// The two index codes of an interpolated stub.
    fn tenors(&self) -> Option<(String, String)> {
        match &self.inner {
            helixrs::StubRule::Interpolated { shorter, longer } => {
                Some((shorter.code(), longer.code()))
            }
            _ => None,
        }
    }

    fn word(&self) -> &'static str {
        self.inner.code()
    }
}

#[pymethods]
impl PyStubRule {
    /// A rule from its spelling: `own_accrual` or `index_tenor`. An
    /// interpolated stub names two indices; build it with `interpolated`.
    #[new]
    fn new(spelling: &str) -> PyResult<Self> {
        spelling
            .parse()
            .map(|inner| Self { inner })
            .map_err(crate::value_err)
    }

    /// The rule a spelling names, or `ValueError` listing the accepted ones.
    #[staticmethod]
    fn parse(spelling: &str) -> PyResult<Self> {
        Self::new(spelling)
    }

    /// Every rule a word names, in the core's declaration order.
    #[staticmethod]
    fn members() -> Vec<Self> {
        vec![Self::own_accrual(), Self::index_tenor()]
    }

    #[classattr]
    #[pyo3(name = "OwnAccrual")]
    fn own_accrual() -> Self {
        Self {
            inner: helixrs::StubRule::OwnAccrual,
        }
    }

    #[classattr]
    #[pyo3(name = "IndexTenor")]
    fn index_tenor() -> Self {
        Self {
            inner: helixrs::StubRule::IndexTenor,
        }
    }

    /// A stub paying the day-weighted blend of two registered term indices,
    /// the designated maturities next shorter and next longer than the stub.
    #[staticmethod]
    fn interpolated(shorter: &str, longer: &str) -> PyResult<Self> {
        Ok(Self {
            inner: helixrs::StubRule::Interpolated {
                shorter: registered_ibor(shorter)?,
                longer: registered_ibor(longer)?,
            },
        })
    }

    /// The rule's code: `own_accrual`, `index_tenor` or `interpolated`.
    fn code(&self) -> &'static str {
        self.word()
    }

    fn __str__(&self) -> &'static str {
        self.word()
    }

    fn __repr__(&self) -> String {
        match (&self.inner, self.tenors()) {
            (helixrs::StubRule::OwnAccrual, _) => "StubRule.OwnAccrual".to_owned(),
            (helixrs::StubRule::IndexTenor, _) => "StubRule.IndexTenor".to_owned(),
            (_, Some((shorter, longer))) => {
                format!("StubRule.interpolated({shorter:?}, {longer:?})")
            }
            (_, None) => "StubRule".to_owned(),
        }
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other
            .extract::<PyStubRule>()
            .is_ok_and(|o| o.word() == self.word() && o.tenors() == self.tenors())
    }

    fn __hash__(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.word().hash(&mut hasher);
        self.tenors().hash(&mut hasher);
        hasher.finish()
    }
}

/// A multi-reset coupon: `index` resets every `reset_tenor` over the accrual
/// and the resets combine into one payment under `compounding` — `"straight"`,
/// `"flat"`, `"spread_exclusive"` (the ISDA 2006 methods) or `"averaged"`.
///
/// A final sub-period the reset tenor leaves short reads the index as `stub_rate`
/// says: `"index_tenor"` (its full Designated Maturity),
/// `"own_accrual"` (projected over the sub-period itself), or a
/// `(shorter, longer)` pair of registered term indices blended by ISDA 2006
/// §8.3 Linear Interpolation.
#[pyfunction]
#[pyo3(signature = (currency, accrual_start, accrual_end, payment_date, *, notional, index, day_count, reset_tenor, compounding=Named::parsed("straight"), gearing=1.0, spread=0.0, stub_rate=StubArg::index_tenor()))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn multi_reset_coupon(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_end: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: Date,
    notional: f64,
    index: &str,
    day_count: crate::calendars::DayCount,
    reset_tenor: crate::Tenor,
    compounding: Named<helixrs::ResetCompounding>,
    gearing: f64,
    spread: f64,
    stub_rate: StubArg,
) -> PyResult<PyAnyCoupon> {
    let Some(helixrs::statics::indices::AnyIndex::Ibor(term)) =
        helixrs::statics::indices::registry::lookup(index)
    else {
        return Err(PyValueError::new_err(format!(
            "{index} is not a registered term index; a multi-reset coupon resets on one"
        )));
    };
    let method: helixrs::ResetCompounding = compounding.value();
    let coupon = helixrs::MultiResetCoupon::on_index(
        &term,
        accrual_start,
        accrual_end,
        payment_date,
        notional,
        day_count.convention(),
        crate::currency(currency)?,
        reset_tenor.0,
        gearing,
        spread,
        method,
        &stub_rate.rule()?,
    )
    .map_err(crate::err)?;
    Ok(PyAnyCoupon {
        inner: AnyCoupon::MultiReset(coupon),
    })
}

/// A multi-reset coupon strip over `schedule`, one coupon per calculation
/// period, each resetting every `reset_tenor` and each final short
/// sub-period reading the index as `stub_rate` says (see `multi_reset_coupon`).
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, index, day_count, reset_tenor, compounding=Named::parsed("straight"), gearing=1.0, spread=0.0, stub_rate=StubArg::index_tenor()))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn multi_reset_coupons(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: f64,
    index: &str,
    day_count: crate::calendars::DayCount,
    reset_tenor: crate::Tenor,
    compounding: Named<helixrs::ResetCompounding>,
    gearing: f64,
    spread: f64,
    stub_rate: StubArg,
) -> PyResult<Vec<PyAnyCoupon>> {
    let periods = schedule.calculation_periods();
    self::payment_dates(&periods, &payment_dates)?;
    periods
        .into_iter()
        .zip(payment_dates)
        .map(|((start, end), pay)| {
            multi_reset_coupon(
                currency,
                start,
                end,
                pay,
                notional,
                index,
                day_count,
                reset_tenor,
                compounding,
                gearing,
                spread,
                stub_rate.clone(),
            )
        })
        .collect()
}

/// A multi-reset leg: the coupons [`multi_reset_coupons`] builds, compiled into a
/// `Leg` on `direction` and discounted on `discount`.
///
/// Every argument before `direction` is `multi_reset_coupons`'s own. `direction`
/// is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
/// under — a currency code for cash collateral in that currency, or a named
/// curve — and defaults to the currency the coupons pay in. The result goes
/// straight where a product takes a leg.
#[pyfunction]
#[pyo3(signature = (schedule, payment_dates, currency, *, notional, index, day_count, reset_tenor, compounding=Named::parsed("straight"), gearing=1.0, spread=0.0, stub_rate=StubArg::index_tenor(), direction=Named::parsed("receive"), discount=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn multi_reset_leg(
    schedule: &crate::calendars::PySchedule,
    #[pyo3(from_py_with = crate::dates_arg::dates)] payment_dates: Vec<Date>,
    currency: &str,
    notional: f64,
    index: &str,
    day_count: crate::calendars::DayCount,
    reset_tenor: crate::Tenor,
    compounding: Named<helixrs::ResetCompounding>,
    gearing: f64,
    spread: f64,
    stub_rate: StubArg,
    direction: Named<helixrs::Direction>,
    discount: Option<&str>,
) -> PyResult<PyLeg> {
    let coupons = multi_reset_coupons(
        schedule,
        payment_dates,
        currency,
        notional,
        index,
        day_count,
        reset_tenor,
        compounding,
        gearing,
        spread,
        stub_rate,
    )?;
    compiled_leg(coupons, direction, discount)
}

/// A compounded overnight coupon on `index`, observed over `calendar`.
///
/// The daily strip is built by the same function an overnight leg builds its
/// own with — one observation per business day, each spanning to the next and
/// capped at the accrual end — so a coupon composed here observes exactly what
/// the same period inside a swap observes. `accrual_compounding` is the core's own
/// vocabulary: `"Compounded"` is the SOFR and ESTR convention, `"Simple"` (or
/// `"averaged"`) the Fed Funds one, and `"Continuous"` is refused by the core,
/// because no market accrues an overnight leg that way.
///
/// `lookback`, `observation_shift` and `lockout` are the RFR observation
/// conventions in business days of `calendar`: each interest day reads the
/// rate `lookback` days earlier on its own weight; the whole observation
/// period moves `observation_shift` days earlier, weighted on its own days;
/// the last `lockout` days repeat the rate of the first of them.
/// `observation_cap` and `observation_floor` bound each daily rate, as
/// decimals. The defaults are the plain strip with no bounds.
/// `spread_compounding="daily"` includes margin in each growth factor.
/// `rounding_precision` rounds only the payment rate (0 to 16 decimal places).
#[pyfunction]
#[pyo3(signature = (currency, accrual_start, accrual_end, payment_date, *, notional, index, day_count, calendar, index_day_count, accrual_compounding=Named::parsed("Compounded"), gearing=1.0, spread=0.0, lookback=0, observation_shift=0, lockout=0, observation_cap=None, observation_floor=None, spread_compounding=Named::parsed("simple"), rounding_precision=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn overnight_coupon(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] accrual_end: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: Date,
    notional: f64,
    index: &str,
    day_count: crate::calendars::DayCount,
    calendar: &str,
    index_day_count: crate::calendars::DayCount,
    accrual_compounding: Named<helixrs::AccrualCompounding>,
    gearing: f64,
    spread: f64,
    lookback: u32,
    observation_shift: u32,
    lockout: u32,
    observation_cap: Option<f64>,
    observation_floor: Option<f64>,
    spread_compounding: Named<helixrs::OvernightSpreadCompounding>,
    rounding_precision: Option<i32>,
) -> PyResult<PyAnyCoupon> {
    let day_count = day_count.convention();
    let index_day_count = index_day_count.convention();
    let accrual_compounding = accrual_compounding.value();
    let calendar = lookup(calendar).map_err(value_err)?;
    let conventions = ObservationConventions {
        lookback,
        shift: observation_shift,
        cutoff: lockout,
        cap: observation_cap,
        floor: observation_floor,
    };
    let observations = conventions.observations(
        calendar.as_ref(),
        accrual_start,
        accrual_end,
        index_day_count,
    );
    let mut coupon = OvernightCoupon::new(helixrs::OvernightCouponTerms {
        accrual_start,
        accrual_end,
        payment_date,
        notional,
        gearing,
        spread,
        day_count,
        currency: crate::currency(currency)?,
        index: index.to_owned(),
        observations,
        accumulation: accrual_compounding,
    })
    .map_err(value_err)?;
    coupon.spread_compounding = spread_compounding.value();
    coupon.rounding_precision = precision(rounding_precision)?;
    coupon
        .spread_compounding
        .validate(accrual_compounding, spread, coupon.rounding_precision)
        .map_err(value_err)?;
    coupon.observation_cap = conventions.cap;
    coupon.observation_floor = conventions.floor;
    Ok(PyAnyCoupon {
        inner: AnyCoupon::Overnight(coupon),
    })
}

/// A dated payment of a known amount — a redemption, a fee, a notional
/// exchange. It accrues over nothing and pays no rate.
#[pyfunction]
#[pyo3(signature = (currency, payment_date, *, amount))]
pub(crate) fn redemption(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: Date,
    amount: f64,
) -> PyResult<PyAnyCoupon> {
    Ok(PyAnyCoupon {
        inner: AnyCoupon::Redemption(Redemption {
            payment_date,
            payment_ordinal: helixrs::dates::ordinal(payment_date),
            amount,
            currency: crate::currency(currency)?,
        }),
    })
}

// --- the leg ------------------------------------------------------------------

/// A compiled leg: coupons in payment order, the side they are on, and the
/// discount key they are valued under.
///
/// The discount key is the one thing a leg does not carry in the core, because
/// an instrument's collateral belongs to the instrument. Naming it here is what
/// lets a bare leg declare what it needs and resolve a market for itself.
#[pyclass(name = "Leg", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub(crate) struct PyLeg {
    inner: Leg,
    discount: CollateralSpec,
    /// The indices the leg's floating coupons name, in first-seen order: the
    /// first two declared as the projection and second projection, any
    /// further in the projection basket.
    projections: Vec<String>,
    /// Why this leg cannot be valued alone, for one whose value lives outside
    /// its coupons: a cross-currency leg whose notional resets on forward FX.
    unvalued: Option<&'static str>,
}

/// The distinct indices a leg's floating coupons name, in first-seen order:
/// the core's reading.
fn projections_of(coupons: &[AnyCoupon]) -> Vec<String> {
    Leg::projections_of(coupons)
}

/// One of an instrument's own legs, discounted on the key the instrument
/// declares.
///
/// This is how a caller gets hold of a leg the engine built, rather than one
/// they composed — and it is what makes the reproduction gate possible: the
/// coupons a composed leg is built from can be the instrument's own, so nothing
/// about the leg surface has to restate a convention to be checked.
impl PyLeg {
    fn valued(&self) -> PyResult<()> {
        self.unvalued.map_or(Ok(()), |reason| {
            Err(pyo3::exceptions::PyValueError::new_err(reason))
        })
    }

    /// The core leg and the discount key it is valued under — what an
    /// instrument assembled from this leg takes as its collateral.
    pub(crate) fn parts(&self) -> (&Leg, &CollateralSpec) {
        (&self.inner, &self.discount)
    }
}

pub(crate) fn wrap(leg: &Leg, discount: CollateralSpec) -> PyLeg {
    PyLeg {
        inner: leg.clone(),
        discount,
        projections: projections_of(leg.coupons()),
        unvalued: None,
    }
}

/// [`wrap`] for a leg handed out for its schedule alone, refusing to be
/// valued for `reason`.
pub(crate) fn wrap_unvalued(leg: &Leg, discount: CollateralSpec, reason: &'static str) -> PyLeg {
    PyLeg {
        unvalued: Some(reason),
        ..wrap(leg, discount)
    }
}

#[pymethods]
impl PyLeg {
    /// Structural equality: the same coupons on the same side, accumulating
    /// alike, discounted on the same key.
    fn __eq__(&self, other: &Self) -> bool {
        self.inner == other.inner && self.discount == other.discount
    }

    /// A leg from already-built coupons.
    ///
    /// `direction` is the core's own vocabulary — `"receive"` or `"pay"`, with
    /// the aliases it accepts — and `discount` is the discount key the leg is
    /// valued under: a currency code for cash collateral in that currency, or a
    /// named curve for anything else.
    #[new]
    #[pyo3(signature = (coupons, direction=Named::parsed("receive"), discount="USD"))]
    fn new(
        coupons: Vec<PyAnyCoupon>,
        direction: Named<helixrs::Direction>,
        discount: &str,
    ) -> PyResult<Self> {
        let direction = direction.value();
        let discount: CollateralSpec = discount.parse().map_err(value_err)?;
        let coupons: Vec<AnyCoupon> = coupons.into_iter().map(|c| c.inner).collect();
        let projections = projections_of(&coupons);
        Ok(Self {
            inner: Leg::new(coupons, direction),
            discount,
            projections,
            unvalued: None,
        })
    }

    /// The coupons, in payment order.
    fn coupons(&self) -> Vec<PyAnyCoupon> {
        self.inner
            .coupons()
            .iter()
            .map(|c| PyAnyCoupon { inner: c.clone() })
            .collect()
    }

    /// This leg with every IBOR, overnight, CMS and year-on-year inflation
    /// coupon's rate capped at `cap` and floored at `floor` (either may be
    /// `None`), and every CPI notional's growth
    /// held within `(1+floor)^τ` and `(1+cap)^τ`, annualised from its
    /// `base_date` and valued off the index's CPI vol surface. Other coupons
    /// are unchanged.
    /// A collared coupon still to fix is valued with its options off the
    /// currency's cap vol surface — a YoY coupon's off its price index's YoY
    /// vol surface — which the leg then declares.
    #[pyo3(signature = (cap = None, floor = None))]
    fn with_collar(&self, cap: Option<f64>, floor: Option<f64>) -> PyResult<Self> {
        let collar = helixrs::Collar::new(cap, floor).map_err(value_err)?;
        Ok(Self {
            inner: self.inner.clone().with_collar(collar),
            discount: self.discount.clone(),
            projections: self.projections.clone(),
            unvalued: self.unvalued,
        })
    }
    /// Limit a single floating reset relative to the previous paid rate.
    fn with_ratchet(&self, previous: f64, max_up: f64, max_down: f64) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_ratchet(previous, max_up, max_down)
                .map_err(value_err)?,
            discount: self.discount.clone(),
            projections: self.projections.clone(),
            unvalued: self.unvalued,
        })
    }

    /// This leg with digital options on every IBOR, overnight, CMS and
    /// year-on-year inflation coupon's rate. Other coupons are
    /// unchanged. `call` and `put` are each `(strike, payoff, long)`:
    /// the strike on the rate, a cash-or-nothing rate or `None` for
    /// asset-or-nothing, and whether the option is bought. The coupon pays
    /// its own rate as well unless `naked`. Still to fix, each digital is a
    /// call spread `gap` wide, centred on its strike, off the currency's cap
    /// vol surface, which the leg then declares.
    #[pyo3(signature = (call = None, put = None, naked = false, gap = helixrs::Digital::DEFAULT_GAP))]
    fn with_digital(
        &self,
        call: Option<(f64, Option<f64>, bool)>,
        put: Option<(f64, Option<f64>, bool)>,
        naked: bool,
        gap: f64,
    ) -> PyResult<Self> {
        let side = |(strike, payoff, long): (f64, Option<f64>, bool)| helixrs::DigitalStrike {
            strike,
            payoff,
            long,
        };
        let digital =
            helixrs::Digital::new(call.map(side), put.map(side), naked, gap).map_err(value_err)?;
        Ok(Self {
            inner: self.inner.clone().with_digital(digital),
            discount: self.discount.clone(),
            projections: self.projections.clone(),
            unvalued: self.unvalued,
        })
    }

    /// The side this leg is on.
    fn direction(&self) -> PyDirection {
        self.inner.direction().into()
    }

    /// How this leg's coupons combine into what it is worth: `"per_coupon"`
    /// for a leg whose coupons each pay on their own date, or the zero-coupon
    /// rule the leg accumulates under.
    fn accumulation(&self) -> &'static str {
        self.inner.accumulation().code()
    }

    /// The single date a zero-coupon leg pays on, or `None` where each coupon
    /// pays on its own.
    fn pays(&self) -> Option<Date> {
        self.inner.accumulation().pays()
    }

    /// The currency the leg pays in, or `None` for an empty leg.
    fn currency(&self) -> Option<String> {
        self.inner.currency().map(|c| c.to_string())
    }

    /// The market data this leg needs, as identifiers only — the same
    /// declaration, in the same shape, an instrument makes.
    fn market_data_needs(&self) -> Vec<(String, String)> {
        self.factors().needs()
    }

    /// Observe CMS at period start or end, less a business-day fixing lag.
    #[pyo3(signature=(*,in_arrears=false,fixing_days=None))]
    fn with_cms_fixing(&self, in_arrears: bool, fixing_days: Option<u16>) -> PyResult<Self> {
        self.valued()?;
        let leg = self
            .inner
            .with_cms_fixing(in_arrears, fixing_days)
            .map_err(value_err)?;
        Ok(wrap(&leg, self.discount.clone()))
    }

    /// Group IBOR reset dates into payments, keeping each final reset's payment date.
    #[pyo3(signature=(resets_per_coupon,*,compounding=Named::parsed("spread_exclusive")))]
    fn group_resets(
        &self,
        resets_per_coupon: usize,
        compounding: Named<helixrs::ResetCompounding>,
    ) -> PyResult<Self> {
        self.valued()?;
        let grouped = self
            .inner
            .group_resets(resets_per_coupon, compounding.value())
            .map_err(value_err)?;
        Ok(wrap(&grouped, self.discount.clone()))
    }

    /// Unpaid overnight rates, effective spreads and settlement rates in decimals.
    fn overnight_rates(
        &self,
        py: Python<'_>,
        market: &PyMarket,
    ) -> PyResult<crate::records::PyRecords> {
        self.valued()?;
        let core = &market.inner;
        let records = py
            .detach(|| self.inner.overnight_rates(core, &self.discount))
            .map_err(err)?;
        Ok(crate::records::PyRecords::new(records))
    }

    /// The leg's present value against `market`.
    ///
    /// The same lift-view-resolve seam an instrument's `npv` walks, resolving
    /// the declaration this leg makes rather than one an instrument makes for
    /// it, with the interpreter lock released for the duration.
    fn npv(&self, py: Python<'_>, market: &PyMarket) -> PyResult<f64> {
        self.valued()?;
        let core = &market.inner;
        py.detach(|| self.inner.npv_on(core, &self.discount))
            .map_err(err)
    }

    /// This leg's cashflow schedule against `market`, as named parallel
    /// columns — the same table, with the same columns in the same order, that
    /// `Instrument.cashflow_records` produces for the instrument holding it.
    fn cashflow_records(
        &self,
        py: Python<'_>,
        market: &PyMarket,
    ) -> PyResult<crate::records::PyRecords> {
        self.valued()?;
        let core = &market.inner;
        let records = py
            .detach(|| self.inner.cashflow_records(core, &self.discount))
            .map_err(err)?;
        Ok(crate::records::PyRecords::new(records))
    }

    /// This leg's basis-point sensitivity against `market`: one basis point of
    /// every accruing coupon's rate, discounted.
    /// A redemption adds nothing; a paid leg's BPS is negative.
    fn bps(&self, py: Python<'_>, market: &PyMarket) -> PyResult<f64> {
        self.valued()?;
        let core = &market.inner;
        py.detach(|| self.inner.bps(core, &self.discount))
            .map_err(err)
    }

    /// `bps` flow by flow: one figure per `cashflow_records` row, in its
    /// order, each flow's one basis point on its own. A redemption
    /// gives zero.
    fn bps_by_flow(&self, py: Python<'_>, market: &PyMarket) -> PyResult<Vec<f64>> {
        self.valued()?;
        let core = &market.inner;
        py.detach(|| self.inner.bps_by_flow(core, &self.discount))
            .map_err(err)
    }

    fn __len__(&self) -> usize {
        self.inner.coupons().len()
    }

    fn __repr__(&self) -> String {
        format!(
            "Leg({} coupons, {}, discounted on {})",
            self.inner.coupons().len(),
            self.direction(),
            self.discount
        )
    }
}

impl PyLeg {
    /// What this leg declares it is priced against: the core's reading.
    fn factors(&self) -> RiskFactors<'_> {
        self.inner.risk_factors(&self.discount, &self.projections)
    }
}

/// The **fixed side of a zero-coupon swap**: one coupon carrying `fixed_rate`
/// over `[effective, maturity]`, accruing under `accrual_compounding` into a single
/// payment at maturity.
///
/// It is a leg of one coupon because what makes it zero-coupon is how the leg
/// accumulates, not what the coupon is. `accrual_compounding` is the core's own
/// vocabulary: `"Compounded"` gives `(1 + K)^τ`, `"Simple"` gives `1 + K·τ`,
/// and the two are different money. With `frequency`, `τ` is measured period
/// by period on that frequency and summed, so `"1/1"` counts one per
/// sub-period (FpML's `1/1` per calculation period).
#[pyfunction]
#[pyo3(signature = (currency, effective, maturity, *, notional, fixed_rate, day_count, accrual_compounding=Named::parsed("Compounded"), direction=Named::parsed("receive"), discount="USD", frequency=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn accumulated_fixed_leg(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] effective: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    notional: f64,
    fixed_rate: f64,
    day_count: crate::calendars::DayCount,
    accrual_compounding: Named<helixrs::AccrualCompounding>,
    direction: Named<helixrs::Direction>,
    discount: &str,
    frequency: Option<Named<helixrs::Period>>,
) -> PyResult<PyLeg> {
    let leg = match frequency {
        // The accrual measured period by period on `frequency`, so `1/1`
        // counts one per sub-period, as FpML's `1/1` does.
        Some(frequency) => helixrs::cashflows::legs::accumulated_fixed_leg_by_period(
            crate::currency(currency)?,
            effective,
            maturity,
            frequency.value(),
            notional,
            fixed_rate,
            day_count.convention(),
            accrual_compounding.value(),
            direction.value(),
        )
        .map_err(value_err)?,
        None => core_accumulated_fixed_leg(
            crate::currency(currency)?,
            effective,
            maturity,
            notional,
            fixed_rate,
            day_count.convention(),
            accrual_compounding.value(),
            direction.value(),
        ),
    };
    Ok(wrap(&leg, discount.parse().map_err(value_err)?))
}

/// The **floating side of a zero-coupon swap**: `coupons`' rates compounding
/// period by period into a single payment at `pays`.
///
/// The coupons are ordinary ones — the same an IBOR leg carries. What makes the
/// side zero-coupon is that they accumulate rather than each paying on its own
/// date, which is why the same strip can be built either way and is worth
/// different money.
#[pyfunction]
#[pyo3(signature = (coupons, pays, direction=Named::parsed("receive"), discount="USD"))]
pub(crate) fn accumulated_float_leg(
    coupons: Vec<PyAnyCoupon>,
    #[pyo3(from_py_with = crate::dates_arg::date)] pays: Date,
    direction: Named<helixrs::Direction>,
    discount: &str,
) -> PyResult<PyLeg> {
    let leg = core_accumulated_float_leg(
        coupons.into_iter().map(|c| c.inner).collect(),
        direction.value(),
        pays,
    );
    Ok(wrap(&leg, discount.parse().map_err(value_err)?))
}

crate::vocab::simple_vocabulary! {
    /// How an overnight leg accumulates its prints over a period: `Simple`
    /// (averaged), `Compounded`, or `Continuous`.
    PyAccrualCompounding, helixrs::AccrualCompounding, "AccrualCompounding", "helixio.legs",
    "an accrual compounding";
    Simple,
    Compounded,
    Continuous,
}

crate::vocab::simple_vocabulary! {
    /// Apply a spread once per overnight coupon or inside each daily factor.
    PyOvernightSpreadCompounding, helixrs::OvernightSpreadCompounding, "OvernightSpreadCompounding", "helixio.legs",
    "an overnight spread compounding";
    Simple,
    Daily,
}

crate::vocab::simple_vocabulary! {
    /// How a multi-reset coupon combines its resets into one payment: the ISDA
    /// 2006 methods `Straight`, `Flat` and `SpreadExclusive`, or `Averaged`.
    PyResetCompounding, helixrs::ResetCompounding, "ResetCompounding", "helixio.legs",
    "a reset compounding";
    Straight,
    Flat,
    SpreadExclusive,
    Averaged,
}

crate::vocab::simple_vocabulary! {
    /// Which side of a leg the holder is on: `Receive` or `Pay`.
    PyDirection, helixrs::Direction, "Direction", "helixio.legs", "a direction";
    Receive,
    Pay,
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyAccrualCompounding>()?;
    m.add_class::<PyOvernightSpreadCompounding>()?;
    m.add_class::<PyResetCompounding>()?;
    m.add_class::<PyDirection>()?;
    m.add_class::<PyAnyCoupon>()?;
    m.add_class::<PyLeg>()?;
    m.add_function(wrap_pyfunction!(fixed_rate_coupon, m)?)?;
    m.add_function(wrap_pyfunction!(ibor_coupon, m)?)?;
    m.add_function(wrap_pyfunction!(overnight_coupon, m)?)?;
    m.add_function(wrap_pyfunction!(redemption, m)?)?;
    m.add_function(wrap_pyfunction!(fixed_rate_leg, m)?)?;
    m.add_function(wrap_pyfunction!(fixed_rate_coupons, m)?)?;
    m.add_function(wrap_pyfunction!(cpi_coupon, m)?)?;
    m.add_function(wrap_pyfunction!(yoy_inflation_coupon, m)?)?;
    m.add_function(wrap_pyfunction!(yoy_inflation_leg, m)?)?;
    m.add_function(wrap_pyfunction!(yoy_inflation_coupons, m)?)?;
    m.add_function(wrap_pyfunction!(cpi_leg, m)?)?;
    m.add_function(wrap_pyfunction!(cpi_coupons, m)?)?;
    m.add_function(wrap_pyfunction!(cpi_redemption, m)?)?;
    m.add_function(wrap_pyfunction!(range_accrual_coupon, m)?)?;
    m.add_function(wrap_pyfunction!(range_accrual_leg, m)?)?;
    m.add_function(wrap_pyfunction!(range_accrual_coupons, m)?)?;
    m.add_function(wrap_pyfunction!(cms_coupon, m)?)?;
    m.add_function(wrap_pyfunction!(cms_leg, m)?)?;
    m.add_function(wrap_pyfunction!(cms_coupons, m)?)?;
    m.add_function(wrap_pyfunction!(cms_spread_coupon, m)?)?;
    m.add_function(wrap_pyfunction!(cms_spread_leg, m)?)?;
    m.add_function(wrap_pyfunction!(cms_spread_coupons, m)?)?;
    m.add_function(wrap_pyfunction!(ibor_leg, m)?)?;
    m.add_function(wrap_pyfunction!(ibor_coupons, m)?)?;
    m.add_function(wrap_pyfunction!(overnight_leg, m)?)?;
    m.add_function(wrap_pyfunction!(overnight_coupons, m)?)?;
    m.add_function(wrap_pyfunction!(multi_reset_coupon, m)?)?;
    m.add_function(wrap_pyfunction!(multi_reset_leg, m)?)?;
    m.add_function(wrap_pyfunction!(multi_reset_coupons, m)?)?;
    m.add_function(wrap_pyfunction!(accumulated_fixed_leg, m)?)?;
    m.add_function(wrap_pyfunction!(accumulated_float_leg, m)?)?;
    Ok(())
}

pub(crate) fn precision(value: Option<i32>) -> PyResult<Option<u8>> {
    value
        .map(|n| {
            u8::try_from(n)
                .ok()
                .filter(|p| *p <= 16)
                .ok_or_else(|| value_err("rounding_precision must be between 0 and 16"))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::{PyAnyCoupon, kind_of, projections_of};
    use helixrs::statics::daycounts::DayCountFraction;
    use helixrs::{AnyCoupon, FixedRateCoupon, IborCoupon, Redemption};
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        helixrs::dates::from_ymd(y, m, day).expect("a valid date")
    }

    fn usd() -> helixrs::Currency {
        "USD".parse().expect("a currency")
    }

    fn fixed() -> AnyCoupon {
        AnyCoupon::Fixed(FixedRateCoupon {
            accrual_start: d(2026, 1, 1),
            accrual_end: d(2026, 7, 1),
            payment_date: d(2026, 7, 1),
            notional: 1.0,
            fixed_rate: 0.03,
            day_count: DayCountFraction::Act360,
            accrual: 0.5,
            payment_ordinal: helixrs::dates::ordinal(d(2026, 7, 1)),
            currency: usd(),
        })
    }

    fn ibor(index: &str) -> AnyCoupon {
        AnyCoupon::Ibor(IborCoupon {
            accrual_start: d(2026, 1, 1),
            accrual_end: d(2026, 7, 1),
            payment_date: d(2026, 7, 1),
            notional: 1.0,
            gearing: 1.0,
            spread: 0.0,
            index: index.to_owned(),
            fixing_date: None,
            day_count: DayCountFraction::Act360,
            accrual: 0.5,
            accrual_start_ordinal: helixrs::dates::ordinal(d(2026, 1, 1)),
            accrual_end_ordinal: helixrs::dates::ordinal(d(2026, 7, 1)),
            payment_ordinal: helixrs::dates::ordinal(d(2026, 7, 1)),
            currency: usd(),
            fixing_window: None,
            interpolation: None,
            payoff: None,
        })
    }

    /// **The census.** Every variant of the core's closed coupon set has a
    /// constructor registered on the module.
    ///
    /// The match is exhaustive over [`AnyCoupon`], so a fifth variant added to
    /// the core does not compile here — which is what makes this a census
    /// rather than a list that quietly falls behind. The constructor is then
    /// checked against this module's own registration, so a variant whose
    /// constructor was written and never registered fails too.
    #[test]
    fn every_variant_of_the_closed_set_reaches_python() {
        let source = include_str!("legs.rs");
        let redemption = AnyCoupon::Redemption(Redemption {
            payment_date: d(2026, 7, 1),
            payment_ordinal: helixrs::dates::ordinal(d(2026, 7, 1)),
            amount: 1.0,
            currency: usd(),
        });
        // Every variant, one of each. A fifth fails the arm below — which is
        // this test's job, because `AnyCoupon` is an open set and the compiler
        // does not make the match cover it.
        let Some(helixrs::statics::indices::AnyIndex::Ibor(term)) =
            helixrs::statics::indices::registry::lookup("EUR-EURIBOR-3M")
        else {
            panic!("a registered term index")
        };
        let multi = AnyCoupon::MultiReset(
            helixrs::MultiResetCoupon::on_index(
                &term,
                d(2026, 1, 15),
                d(2026, 7, 15),
                d(2026, 7, 15),
                1.0,
                DayCountFraction::Act360,
                usd(),
                "3M".parse().expect("a tenor"),
                1.0,
                0.0,
                helixrs::ResetCompounding::Straight,
                &helixrs::StubRule::IndexTenor,
            )
            .expect("no stub to refuse"),
        );
        for coupon in [fixed(), ibor("USD-SOFR"), redemption, multi] {
            let constructor = match coupon {
                AnyCoupon::Fixed(_) => "fixed_rate_coupon",
                AnyCoupon::Ibor(_) => "ibor_coupon",
                AnyCoupon::Overnight(_) => "overnight_coupon",
                AnyCoupon::Redemption(_) => "redemption",
                AnyCoupon::MultiReset(_) => "multi_reset_coupon",
                other => panic!(
                    "{} has no constructor named here, so nothing checks that \
                     Python can build it",
                    other.kind()
                ),
            };
            assert!(
                source.contains(&format!("wrap_pyfunction!({constructor},")),
                "`{constructor}` is not registered on the module, so the kind it \
                 builds cannot be composed from Python"
            );
        }
        // The overnight arm is unreachable through the loop above without a
        // calendar, so its registration is asserted directly rather than left
        // to a variant the fixture cannot cheaply build.
        assert!(source.contains("wrap_pyfunction!(overnight_coupon,"));
        assert!(source.contains("wrap_pyfunction!(multi_reset_coupon,"));
    }

    #[test]
    fn the_kind_is_the_cashflow_tables_own_spelling() {
        // The strings this reports are the `kind` column's, which the core's
        // record writer produces from the same closed set.
        assert_eq!(kind_of(&fixed()), "Fixed");
        assert_eq!(kind_of(&ibor("USD-SOFR")), "Ibor");
    }

    #[test]
    fn a_leg_naming_two_indices_declares_both_in_order() {
        let both = projections_of(&[ibor("USD-SOFR"), ibor("EUR-ESTR"), ibor("USD-SOFR")]);
        assert_eq!(both, vec!["USD-SOFR".to_owned(), "EUR-ESTR".to_owned()]);
    }

    #[test]
    fn a_leg_naming_three_indices_declares_all_three_in_order() {
        let three = projections_of(&[ibor("USD-SOFR"), ibor("EUR-ESTR"), ibor("GBP-SONIA")]);
        assert_eq!(three, ["USD-SOFR", "EUR-ESTR", "GBP-SONIA"]);
    }

    #[test]
    fn a_fixed_only_leg_declares_no_projection() {
        assert!(projections_of(&[fixed(), fixed()]).is_empty());
        assert_eq!(
            projections_of(&[fixed(), ibor("USD-SOFR")]),
            vec!["USD-SOFR".to_owned()]
        );
    }

    #[test]
    fn a_coupon_reports_the_dates_it_was_built_with() {
        let coupon = PyAnyCoupon { inner: fixed() };
        assert_eq!(coupon.accrual_start(), Some(d(2026, 1, 1)));
        assert_eq!(coupon.payment_date(), d(2026, 7, 1));
        assert_eq!(coupon.contract_rate(), Some(0.03));
        assert_eq!(coupon.currency(), "USD");
    }

    /// `stub_rate=` builds exactly the coupon the core builds under the matching
    /// `StubRule`: by name, and as a pair of tenors.
    #[test]
    fn a_multi_reset_stub_is_the_cores_rule() {
        use super::{StubArg, multi_reset_coupon, registered_ibor};
        use crate::vocab::Named;
        let eur: helixrs::Currency = "EUR".parse().expect("a currency");
        let (start, end) = (d(2026, 1, 6), d(2026, 6, 8));
        let cases = [
            (StubArg::index_tenor(), helixrs::StubRule::IndexTenor),
            (StubArg::own_accrual(), helixrs::StubRule::OwnAccrual),
            (
                StubArg(helixrs::StubRule::Interpolated {
                    shorter: registered_ibor("EUR-EURIBOR-1M").expect("registered"),
                    longer: registered_ibor("EUR-EURIBOR-3M").expect("registered"),
                }),
                helixrs::StubRule::Interpolated {
                    shorter: registered_ibor("EUR-EURIBOR-1M").expect("registered"),
                    longer: registered_ibor("EUR-EURIBOR-3M").expect("registered"),
                },
            ),
        ];
        for (arg, rule) in cases {
            let py = multi_reset_coupon(
                "EUR",
                start,
                end,
                end,
                1e6,
                "EUR-EURIBOR-3M",
                Named::parsed("ACT/360"),
                crate::Tenor::parsed("3M"),
                Named::parsed("straight"),
                1.0,
                0.0025,
                arg,
            )
            .expect("builds");
            let core = helixrs::MultiResetCoupon::on_index(
                &registered_ibor("EUR-EURIBOR-3M").expect("registered"),
                start,
                end,
                end,
                1e6,
                DayCountFraction::Act360,
                eur,
                "3M".parse().expect("a tenor"),
                1.0,
                0.0025,
                helixrs::ResetCompounding::Straight,
                &rule,
            )
            .expect("bracketed");
            assert_eq!(py.inner, AnyCoupon::MultiReset(core), "{rule}");
        }
    }
}
