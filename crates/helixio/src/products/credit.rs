//! Credit derivatives, index events and diagnostics.

use super::{arm, constituent_template, constituents_on, credit_on, ordered, reference_on, wrap};
use crate::vocab::Named;
use crate::{PyInstrument, PyMarket, err, value_err};
use helixrs::instruments::AnyInstrument;
use helixrs::statics::templates::credit::cds_standard;
use helixrs::{
    CdoTranche, CdsDiagnostics, CreditDefaultSwap, CreditLinkedNote, IndexCreditDefaultSwap,
    NthToDefaultSwap,
};
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// How long a credit product runs: the whole years its standard maturity is
/// rolled from, or the maturity a confirm states.
enum CreditTerm {
    Years(u32),
    Maturity(Date),
}

/// A credit constructor's `tenor` or `maturity`, exactly one. A tenor is a
/// whole number of years from `1Y` to `200Y`, which is what the standard roll
/// is defined on; any other contract states its maturity.
fn credit_term(
    function: &str,
    trade_date: Date,
    tenor: Option<crate::calendars::Tenor>,
    maturity: Option<Date>,
) -> PyResult<CreditTerm> {
    match (tenor, maturity) {
        (Some(_), Some(_)) => Err(value_err(format!(
            "{function} takes tenor or the stated maturity, not both"
        ))),
        (None, None) => Err(value_err(format!(
            "{function} takes tenor or the stated maturity"
        ))),
        (Some(tenor), None) => tenor
            .0
            .in_months()
            .filter(|months| months % 12 == 0 && (12..=2400).contains(months))
            .map(|months| CreditTerm::Years(months.unsigned_abs() / 12))
            .ok_or_else(|| {
                value_err(format!(
                    "a credit tenor is a whole number of years from 1Y to 200Y, not {}; \
                     state maturity= for any other contract (cds_standard_maturity rolls \
                     a tenor in months)",
                    tenor.0
                ))
            }),
        (None, Some(maturity)) => {
            ordered("trade date", trade_date, "maturity", maturity)?;
            Ok(CreditTerm::Maturity(maturity))
        }
    }
}

/// A single-name CDS on the standard (CDS2015) template: its maturity rolled
/// off the trade date and a whole-year `tenor` (`"5Y"`), or the **stated**
/// `maturity` a confirm carries, which is how an 18-month or an off-cycle
/// contract is expressed at all.
///
/// There is no `Template` twin: a CDS template carries a
/// schedule convention and **no currency**, so a method on it would have to
/// take one, which is the argument a template method exists to avoid.
#[pyfunction]
#[pyo3(signature = (trade_date, reference, currency, tenor=None, *, maturity=None, notional, coupon, side=Named::parsed("buyer"), upfront=None, fixed_recovery=None, accrual_on_default=Named::parsed("proportional"), protection_start=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn credit_default_swap(
    #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
    reference: &str,
    currency: &str,
    tenor: Option<crate::calendars::Tenor>,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] maturity: Option<Date>,
    notional: f64,
    coupon: f64,
    side: Named<helixrs::ProtectionSide>,
    upfront: Option<f64>,
    fixed_recovery: Option<f64>,
    accrual_on_default: Named<helixrs::AccrualOnDefault>,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] protection_start: Option<Date>,
) -> PyResult<PyInstrument> {
    let template = cds_standard();
    let ccy = crate::currency(currency)?;
    let term = match credit_term("credit_default_swap", trade_date, tenor, maturity)? {
        CreditTerm::Years(years) => helixrs::CdsTerm::Years(years),
        CreditTerm::Maturity(maturity) => helixrs::CdsTerm::Maturity(maturity),
    };
    let reference = reference_on(&template, reference, Some(ccy))?;
    let mut cds = CreditDefaultSwap::standard(
        &template,
        trade_date,
        reference.in_currency(ccy),
        ccy,
        term,
        notional,
    )
    .with_coupon(coupon)
    .with_side(side.value())
    .with_accrual_on_default(accrual_on_default.value())
    .build()
    .map_err(value_err)?;
    if let Some(start) = protection_start {
        cds = cds.with_protection_start(start).map_err(value_err)?;
    }
    if let Some(upfront) = upfront {
        cds = cds.with_upfront(upfront);
    }
    if let Some(recovery) = fixed_recovery {
        cds = cds.with_fixed_recovery(recovery);
    }
    Ok(wrap(AnyInstrument::Cds(cds)))
}

/// An index CDS on `family` (`"CDX.NA.IG"`, `"CDX.NA.HY"`, `"ITRAXX.EUROPE"`
/// or `"ITRAXX.XOVER"`), `series`,
/// at the family's standard coupon, maturing where the series does at a
/// whole-year `tenor` or on the stated `maturity`.
#[pyfunction]
#[pyo3(signature = (family, trade_date, series, tenor=None, *, maturity=None, notional, side=Named::parsed("buyer"), version=1, index_factor=None, upfront=None, fixed_recovery=None, protection_start=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn index_credit_default_swap(
    family: Named<helixrs::statics::templates::credit::CreditIndexFamily>,
    #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
    series: u32,
    tenor: Option<crate::calendars::Tenor>,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] maturity: Option<Date>,
    notional: f64,
    side: Named<helixrs::ProtectionSide>,
    version: u32,
    index_factor: Option<f64>,
    upfront: Option<f64>,
    fixed_recovery: Option<f64>,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] protection_start: Option<Date>,
) -> PyResult<PyInstrument> {
    let buys_protection = side.value() == helixrs::ProtectionSide::Buyer;
    let template = family.value().template();
    let maturity = match credit_term("index_credit_default_swap", trade_date, tenor, maturity)? {
        CreditTerm::Years(tenor_years) => template.series_maturity(series, tenor_years),
        CreditTerm::Maturity(maturity) => maturity,
    };
    let mut index = IndexCreditDefaultSwap::standard_maturing(
        &template,
        trade_date,
        series,
        maturity,
        notional,
        buys_protection,
    )
    .with_version(version);
    if let Some(start) = protection_start {
        index = index.with_protection_start(start).map_err(value_err)?;
    }
    if let Some(factor) = index_factor {
        index = index.with_index_factor(factor).map_err(value_err)?;
    }
    if let Some(upfront) = upfront {
        index = index.with_upfront(upfront);
    }
    if let Some(recovery) = fixed_recovery {
        index = index.with_fixed_recovery(recovery);
    }
    Ok(wrap(AnyInstrument::IndexCds(Box::new(index))))
}

/// A funded credit-linked note on `reference`, held by the investor unless
/// `position` is `"short"` (the issuer), maturing on the standard roll of a whole-year `tenor` or on the
/// stated `maturity`.
#[pyfunction]
#[pyo3(signature = (trade_date, reference, currency, tenor=None, *, maturity=None, notional, coupon, position=Named::parsed("long"), fixed_recovery=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn credit_linked_note(
    #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
    reference: &str,
    currency: &str,
    tenor: Option<crate::calendars::Tenor>,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] maturity: Option<Date>,
    notional: f64,
    coupon: f64,
    position: Named<helixrs::Position>,
    fixed_recovery: Option<f64>,
) -> PyResult<PyInstrument> {
    let issued = position.value() == helixrs::Position::Short;
    let template = cds_standard();
    let ccy = crate::currency(currency)?;
    let reference = reference_on(&template, reference, Some(ccy))?;
    let entity = reference.entity.clone();
    let credit = reference.in_currency(ccy);
    let mut note = match credit_term("credit_linked_note", trade_date, tenor, maturity)? {
        CreditTerm::Years(tenor_years) => CreditLinkedNote::standard(
            &template,
            trade_date,
            entity,
            ccy,
            tenor_years,
            notional,
            coupon,
        ),
        CreditTerm::Maturity(maturity) => CreditLinkedNote::standard_on(
            &template,
            trade_date,
            credit.clone(),
            ccy,
            maturity,
            notional,
            coupon,
        ),
    };
    note.cds.credit = credit;
    if issued {
        note = note.with_position(helixrs::Position::Short);
    }
    if let Some(recovery) = fixed_recovery {
        note = note.with_fixed_recovery(recovery);
    }
    Ok(wrap(AnyInstrument::CreditLinkedNote(Box::new(note))))
}

/// A credit-linked swap on `reference` — a bare entity on the standard
/// template's tier and clause, or a full `ENTITY/SENIORITY/DOCCLAUSE`
/// spelling — in `currency`, paying `legs`, each a `(leg, role)` pair: the
/// leg as built (its own currency and discount key), the role one of
/// `independent`, `contingent`, `default` or `recovery`. A leg in another
/// currency prices on the entity's curve in that currency and converts at
/// spot. `accrual_on_default` names how a contingent coupon's accrual to
/// the default settles — `halfway` (the default), `none` or `proportional`.
/// `fixed_recovery` fixes
/// the contract's recovery; otherwise the trade currency's curve supplies
/// the market's. `default_payment_time` is `at_default`, `at_period_end` or
/// `at_maturity`.
#[pyfunction]
#[pyo3(signature = (reference, currency, legs, *, accrual_on_default=None, fixed_recovery=None, default_payment_time=Named::parsed("at_default")))]
pub(crate) fn credit_linked_swap(
    reference: &str,
    currency: &str,
    legs: Vec<(crate::legs::PyLeg, Named<helixrs::LegRole>)>,
    accrual_on_default: Option<Named<helixrs::AccrualOnDefault>>,
    fixed_recovery: Option<f64>,
    default_payment_time: Named<helixrs::DefaultPaymentTime>,
) -> PyResult<PyInstrument> {
    use helixrs::{AccrualOnDefault, CreditLinkedSwap, RoleLeg};
    let ccy = crate::currency(currency)?;
    let credit = reference_on(&cds_standard(), reference, Some(ccy))?.in_currency(ccy);
    let accrual = accrual_on_default.map_or(AccrualOnDefault::Halfway, Named::value);
    let legs = legs
        .into_iter()
        .map(|(leg, role)| {
            let (inner, key) = leg.parts();
            RoleLeg::new(inner.clone(), role.value(), key.clone())
        })
        .collect();
    let swap = CreditLinkedSwap::new(
        credit,
        ccy,
        helixrs::CollateralSpec::Currency(ccy),
        legs,
        accrual,
        fixed_recovery,
        default_payment_time.value(),
    )
    .map_err(value_err)?;
    Ok(wrap(AnyInstrument::CreditLinkedSwap(Box::new(swap))))
}

/// A European option on the CDS `underlying`, booked like any product and
/// priced off the market's credit vol surface for the underlying's name.
///
/// `side` is a `Side`: a payer holds the right to buy protection at
/// the `strike` spread, a receiver the right to sell it; `position="short"` is the
/// seller. A single-name option knocks out on a default before `expiry`;
/// `style` is a `CdsOptionStyle`: `SingleName` knocks out on a default
/// before `expiry`, `FrontEndProtection` adds a payer's front-end protection
/// instead, and `Index` prices an index option with its exercise price. An
/// index CDS underlying is taken at its index factor. `strike_type` is a
/// `CdsStrikeType`: `Spread`, or `Price` per unit notional under the index
/// style, the exercise upfront then `1 − price`.
#[pyfunction]
#[pyo3(signature = (underlying, expiry, *, strike, side, position=Named::parsed("long"), style = Named::parsed("single_name"), strike_type = Named::parsed("spread")))]
pub(crate) fn credit_default_swap_option(
    underlying: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    strike: f64,
    side: Named<helixrs::Side>,
    position: Named<helixrs::Position>,
    style: Named<helixrs::CdsOptionStyle>,
    strike_type: Named<helixrs::CdsStrikeType>,
) -> PyResult<PyInstrument> {
    let short = position.value() == helixrs::Position::Short;
    let cds = match &*underlying.inner {
        AnyInstrument::Cds(c) => c.clone(),
        AnyInstrument::IndexCds(i) => {
            let mut c = i.cds.clone();
            c.notional *= i.index_factor;
            c
        }
        _ => {
            return Err(PyValueError::new_err(
                "credit_default_swap_option takes a CreditDefaultSwap or an \
                 IndexCreditDefaultSwap as its underlying",
            ));
        }
    };
    let option = helixrs::CreditDefaultSwapOption::new(
        cds,
        expiry,
        strike,
        side.value(),
        short,
        style.value(),
    )
    .map_err(value_err)?;
    let option = match strike_type.value() {
        helixrs::CdsStrikeType::Spread => option,
        helixrs::CdsStrikeType::Price => option.with_price_strike().map_err(value_err)?,
    };
    Ok(wrap(AnyInstrument::CdsOption(Box::new(option))))
}

/// A tranche model input as a Python caller names it: a number, the
/// contract's, or `"Market"`, the market's mark for the tranche's index —
/// Rust's `TrancheMark`, the spelling parsed in the core.
#[derive(Clone, Copy)]
pub(crate) struct TrancheMarkArg(pub(crate) helixrs::TrancheMark);

impl<'py> FromPyObject<'_, 'py> for TrancheMarkArg {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(spelling) = ob.extract::<String>() {
            return spelling
                .parse::<helixrs::TrancheMark>()
                .map(Self)
                .map_err(value_err);
        }
        Ok(Self(helixrs::TrancheMark::Contract(ob.extract::<f64>()?)))
    }
}

/// A synthetic CDO tranche `[attach, detach)` of an index pool, paying
/// `coupon` (a decimal) and maturing where the series does at a whole-year
/// `tenor` or on the stated `maturity`. With
/// `index_factor`, the tranche on a pool that has lost names: the points are
/// on the surviving pool, the legs on `pool_notional · index_factor`. With
/// `recovery_floor`, Amraoui–Hitier stochastic recovery on that floor — a
/// number (Rust `with_recovery_floor`) or `"Market"`, the market's floor for
/// the index (`on_market_recovery_floor`), with a risk row. With
/// `factor_dof` and `idiosyncratic_dof`, both or neither, the double-t
/// copula in place of the Gaussian — two numbers (Rust `with_student_t`) or
/// two `"Market"`, the market's for the index (`on_market_copula_dof`), with
/// risk rows.
#[pyfunction]
#[pyo3(signature = (family, trade_date, series, tenor=None, *, maturity=None, pool_notional, attach, detach, coupon, side=Named::parsed("buyer"), version=1, index_factor=None, upfront=None, fixed_recovery=None, recovery_floor=None, factor_dof=None, idiosyncratic_dof=None, names=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cdo_tranche(
    family: Named<helixrs::statics::templates::credit::CreditIndexFamily>,
    #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
    series: u32,
    tenor: Option<crate::calendars::Tenor>,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] maturity: Option<Date>,
    pool_notional: f64,
    attach: f64,
    detach: f64,
    coupon: f64,
    side: Named<helixrs::ProtectionSide>,
    version: u32,
    index_factor: Option<f64>,
    upfront: Option<f64>,
    fixed_recovery: Option<f64>,
    recovery_floor: Option<TrancheMarkArg>,
    factor_dof: Option<TrancheMarkArg>,
    idiosyncratic_dof: Option<TrancheMarkArg>,
    names: Option<u32>,
) -> PyResult<PyInstrument> {
    let buys_protection = side.value() == helixrs::ProtectionSide::Buyer;
    let template = family.value().template();
    let maturity = match credit_term("cdo_tranche", trade_date, tenor, maturity)? {
        CreditTerm::Years(tenor_years) => template.series_maturity(series, tenor_years),
        CreditTerm::Maturity(maturity) => maturity,
    };
    let mut tranche = CdoTranche::standard_maturing(
        &template,
        trade_date,
        series,
        maturity,
        pool_notional,
        attach,
        detach,
        coupon,
        buys_protection,
    )
    .map_err(value_err)?;
    if let Some(index) = tranche.index().cloned() {
        tranche.cds.credit = helixrs::CreditCurveId::Index(helixrs::CreditIndexId::new(
            index.family,
            index.series,
            version,
        ));
    }
    if let Some(factor) = index_factor {
        tranche = tranche.with_index_factor(factor).map_err(value_err)?;
    }
    if let Some(upfront) = upfront {
        tranche = tranche.with_upfront(upfront);
    }
    if let Some(names) = names {
        tranche = tranche.with_names(names).map_err(value_err)?;
    }
    if let Some(recovery) = fixed_recovery {
        tranche = tranche.with_fixed_recovery(recovery);
    }
    tranche = tranche.with_recovery_model(
        helixrs::TrancheRecovery::from_floor(recovery_floor.map(|a| a.0)).map_err(value_err)?,
    );
    tranche.copula = helixrs::TrancheCopula::from_degrees_of_freedom(
        factor_dof.map(|a| a.0),
        idiosyncratic_dof.map(|a| a.0),
    )
    .map_err(value_err)?;
    Ok(wrap(AnyInstrument::CdoTranche(Box::new(tranche))))
}

/// An nth-to-default basket on `references`, paying `coupon` (a decimal) to
/// the standard roll of a whole-year `tenor` or the stated `maturity`, under
/// one pairwise correlation:
/// `correlation`, a contract term with no risk row, or `correlation_key`, the
/// market's basket correlation under that key — exactly one. With
/// `factor_dof` and `idiosyncratic_dof`, both or neither, the double-t
/// copula (Rust `with_student_t`) in place of the Gaussian; or with
/// `copula_dof_key`, a credit index id, the double-t on the degrees of
/// freedom the market marks for it (Rust `on_market_copula_dof`), with risk
/// rows.
#[pyfunction]
#[pyo3(signature = (trade_date, references, n, currency, tenor=None, *, maturity=None, notional, coupon, correlation=None, correlation_key=None, side=Named::parsed("buyer"), fixed_recovery=None, factor_dof=None, idiosyncratic_dof=None, copula_dof_key=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn nth_to_default_swap(
    #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
    references: Vec<String>,
    n: usize,
    currency: &str,
    tenor: Option<crate::calendars::Tenor>,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] maturity: Option<Date>,
    notional: f64,
    coupon: f64,
    correlation: Option<f64>,
    correlation_key: Option<&str>,
    side: Named<helixrs::ProtectionSide>,
    fixed_recovery: Option<f64>,
    factor_dof: Option<f64>,
    idiosyncratic_dof: Option<f64>,
    copula_dof_key: Option<&str>,
) -> PyResult<PyInstrument> {
    let buys_protection = side.value() == helixrs::ProtectionSide::Buyer;
    let maturity = match credit_term("nth_to_default_swap", trade_date, tenor, maturity)? {
        CreditTerm::Years(tenor_years) => {
            helixrs::statics::imm::checked_cds_standard_maturity_months(
                trade_date,
                tenor_years * 12,
            )
            .ok_or_else(|| value_err("date outside the calendar"))?
        }
        CreditTerm::Maturity(maturity) => maturity,
    };
    if copula_dof_key.is_some() && (factor_dof.is_some() || idiosyncratic_dof.is_some()) {
        return Err(PyValueError::new_err(
            "a basket takes its degrees of freedom from the contract (factor_dof and \
             idiosyncratic_dof) or from the market (copula_dof_key), not both",
        ));
    }
    let contract = match (correlation, correlation_key) {
        (Some(rho), None) => rho,
        (None, Some(_)) => 0.0,
        _ => {
            return Err(PyValueError::new_err(
                "a basket takes exactly one of correlation (a contract term) and \
                 correlation_key (the market's basket correlation)",
            ));
        }
    };
    let template = cds_standard();
    let ccy = crate::currency(currency)?;
    let references = references
        .iter()
        .map(|e| credit_on(&template, e, ccy))
        .collect::<PyResult<Vec<_>>>()?;
    let mut basket = NthToDefaultSwap::standard_maturing(
        &template,
        trade_date,
        references,
        n,
        ccy,
        maturity,
        notional,
        coupon,
        contract,
        buys_protection,
    )
    .map_err(value_err)?;
    if let Some(key) = correlation_key {
        basket = basket.on_market_correlation(key);
    }
    if let Some(recovery) = fixed_recovery {
        basket = basket.with_fixed_recovery(recovery);
    }
    basket.copula = helixrs::Copula::from_degrees_of_freedom(factor_dof, idiosyncratic_dof)
        .map_err(value_err)?;
    if let Some(key) = copula_dof_key {
        basket = basket.on_market_copula_dof(crate::credit_index_id(key)?);
    }
    Ok(wrap(AnyInstrument::NthToDefault(Box::new(basket))))
}

/// The series of `family` on the run on `date`: the latest to have rolled on
/// or before it.
#[pyfunction]
pub(crate) fn on_the_run(
    family: Named<helixrs::statics::templates::credit::CreditIndexFamily>,
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
) -> u32 {
    family.value().template().on_the_run(date)
}

/// The nominal date `series` of `family` rolls on: the family's roll day of
/// March or September (the 20th; the 27th for `"CDX.NA.HY"`), six months a
/// series from the family's anchor.
#[pyfunction]
pub(crate) fn series_roll(
    family: Named<helixrs::statics::templates::credit::CreditIndexFamily>,
    series: u32,
) -> Date {
    family.value().template().series_roll(series)
}

/// The maturity of `series` of `family` at `tenor`, a whole number of years
/// (`"5Y"`): the 20th of the month three months after its roll month, the
/// tenor on. An off-the-run series keeps it.
#[pyfunction]
pub(crate) fn series_maturity(
    family: Named<helixrs::statics::templates::credit::CreditIndexFamily>,
    series: u32,
    tenor: crate::calendars::Tenor,
) -> PyResult<Date> {
    let family = family.value().template();
    let roll = family.series_roll(series);
    match credit_term("series_maturity", roll, Some(tenor), None)? {
        CreditTerm::Years(tenor_years) => Ok(family.series_maturity(series, tenor_years)),
        CreditTerm::Maturity(maturity) => Ok(maturity),
    }
}

/// What a credit event settles on an index position, each amount signed to
/// the holder: the protection on the defaulted weight, and the premium
/// accrued on it over the running period.
#[pyclass(name = "IndexSettlement", frozen, module = "helixio.credit")]
pub struct PyIndexSettlement {
    inner: helixrs::IndexSettlement,
}

#[pymethods]
impl PyIndexSettlement {
    fn __repr__(&self) -> String {
        format!(
            "IndexSettlement({} on {}: protection {:.2}, accrued {:.2})",
            self.inner.entity, self.inner.event_date, self.inner.protection, self.inner.accrued
        )
    }

    /// The defaulted entity.
    fn entity(&self) -> String {
        self.inner.entity.clone()
    }

    /// The event date.
    fn event_date(&self) -> Date {
        self.inner.event_date
    }

    /// The protection `notional·w·(1 − R)`, signed to the holder.
    fn protection(&self) -> f64 {
        self.inner.protection
    }

    /// The premium accrued on the defaulted weight, signed to the holder.
    fn accrued(&self) -> f64 {
        self.inner.accrued
    }
}

/// What a credit event settles on a tranche position, and where it leaves
/// the tranche: the loss it absorbs and the premium accrued on the notional
/// removed, signed to the holder; the recovered amount written off its top;
/// its attachment and detachment on the surviving pool.
#[pyclass(name = "TrancheSettlement", frozen, module = "helixio.credit")]
pub struct PyTrancheSettlement {
    inner: helixrs::TrancheSettlement,
}

#[pymethods]
impl PyTrancheSettlement {
    fn __repr__(&self) -> String {
        format!(
            "TrancheSettlement({} on {}: protection {:.2}, write-down {:.2}, accrued {:.2}, \
             now [{}, {}])",
            self.inner.entity,
            self.inner.event_date,
            self.inner.protection,
            self.inner.write_down,
            self.inner.accrued,
            self.inner.attach,
            self.inner.detach
        )
    }

    /// The defaulted entity.
    fn entity(&self) -> String {
        self.inner.entity.clone()
    }

    /// The event date.
    fn event_date(&self) -> Date {
        self.inner.event_date
    }

    /// The loss the tranche absorbs, signed to the holder.
    fn protection(&self) -> f64 {
        self.inner.protection
    }

    /// The recovered amount written off the tranche's notional from the top.
    fn write_down(&self) -> f64 {
        self.inner.write_down
    }

    /// The premium accrued on the notional removed, signed to the holder.
    fn accrued(&self) -> f64 {
        self.inner.accrued
    }

    /// The attachment after the event, on the surviving pool.
    fn attach(&self) -> f64 {
        self.inner.attach
    }

    /// The detachment after the event, on the surviving pool.
    fn detach(&self) -> f64 {
        self.inner.detach
    }
}

/// An index CDS or a CDO tranche after a credit event on one of its names,
/// and what the event settles: the index re-versioned — the factor reduced
/// by `weight`, the version incremented — with an `IndexSettlement`; the
/// tranche eroded from the bottom by the loss and written down from the top
/// by the recovery, on the surviving pool, with a `TrancheSettlement`.
#[pyfunction]
pub(crate) fn after_credit_event(
    py: Python<'_>,
    instrument: &PyInstrument,
    reference: &str,
    weight: f64,
    auction_recovery: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] event_date: Date,
) -> PyResult<(PyInstrument, Py<PyAny>)> {
    let event = helixrs::CreditEvent {
        entity: reference.to_owned(),
        weight,
        auction_recovery,
        event_date,
    };
    match &*instrument.inner {
        AnyInstrument::IndexCds(index) => {
            let (after, settled) = index.after_credit_event(&event).map_err(value_err)?;
            Ok((
                wrap(AnyInstrument::IndexCds(Box::new(after))),
                Py::new(py, PyIndexSettlement { inner: settled })?.into_any(),
            ))
        }
        AnyInstrument::CdoTranche(tranche) => {
            let (after, settled) = tranche.after_credit_event(&event).map_err(value_err)?;
            Ok((
                wrap(AnyInstrument::CdoTranche(Box::new(after))),
                Py::new(py, PyTrancheSettlement { inner: settled })?.into_any(),
            ))
        }
        other => Err(PyValueError::new_err(format!(
            "after_credit_event takes an IndexCreditDefaultSwap or a CdoTranche, not a {}",
            other.product_name()
        ))),
    }
}

/// An index CDS measured against its constituents: an `IndexIntrinsic`
/// holding the replicating single-name portfolio's value and its
/// duration-weighted spread.
/// `constituents` are `(entity, weight)` pairs, the weight each name's share of
/// the original index notional.
#[pyfunction]
pub(crate) fn index_intrinsic(
    py: Python<'_>,
    instrument: &PyInstrument,
    constituents: Vec<(String, f64)>,
    market: &PyMarket,
) -> PyResult<crate::named_results::PyIndexIntrinsic> {
    let index = arm(
        instrument,
        "index_intrinsic",
        "IndexCreditDefaultSwap",
        |i| match i {
            AnyInstrument::IndexCds(c) => Some(c.as_ref()),
            _ => None,
        },
    )?;
    let constituents = constituents_on(&constituent_template(index), constituents)?;
    let core = &market.inner;
    py.detach(|| helixrs::index_intrinsic(index, &constituents, core))
        .map(Into::into)
        .map_err(err)
}

/// The skew adjustment of an index's constituents: one term structure of
/// hazard multipliers every constituent's curve is scaled by.
#[pyclass(name = "IndexSkew", frozen, module = "helixio.credit")]
pub struct PyIndexSkew {
    inner: helixrs::IndexSkew,
}

#[pymethods]
impl PyIndexSkew {
    fn __repr__(&self) -> String {
        let parts: Vec<String> = self
            .inner
            .segments
            .iter()
            .map(|(d, f)| format!("{d}: {f:.6}"))
            .collect();
        format!("IndexSkew([{}])", parts.join(", "))
    }

    /// `(pillar, factor)` pairs in pillar order: each factor applies from the
    /// previous pillar to its own, the last one past it.
    fn segments(&self) -> Vec<(Date, f64)> {
        self.inner.segments.clone()
    }

    /// `curve` scaled by this skew.
    fn adjust(
        &self,
        curve: &crate::stores::PySurvivalCurve,
    ) -> PyResult<crate::stores::PySurvivalCurve> {
        let adjusted = self.inner.adjust(&curve.inner).map_err(value_err)?;
        Ok(crate::stores::PySurvivalCurve {
            inner: std::sync::Arc::new(adjusted),
            provenance: None,
            refit: None,
        })
    }

    /// `market` with every constituent re-pinned under its adjusted curve,
    /// its recovery kept.
    fn adjusted_market(
        &self,
        market: &PyMarket,
        constituents: Vec<(String, f64)>,
    ) -> PyResult<PyMarket> {
        let constituents = constituents_on(&cds_standard(), constituents)?;
        let inner = self
            .inner
            .adjusted_market(&market.inner, &constituents)
            .map_err(err)?;
        Ok(PyMarket { inner })
    }
}

/// The skew that makes an index's constituents reprice it: `instruments` are
/// index CDS at strictly ascending maturities, each valued on the index's own
/// curve in `market`; `constituents` are `(entity, weight)` pairs as
/// `index_intrinsic` takes them. Solved tenor by tenor.
#[pyfunction]
pub(crate) fn index_skew(
    py: Python<'_>,
    instruments: Vec<PyRef<'_, PyInstrument>>,
    constituents: Vec<(String, f64)>,
    market: &PyMarket,
) -> PyResult<PyIndexSkew> {
    let indices = instruments
        .iter()
        .map(|i| {
            arm(i, "index_skew", "IndexCreditDefaultSwap", |i| match i {
                AnyInstrument::IndexCds(c) => Some(c.as_ref()),
                _ => None,
            })
            .cloned()
        })
        .collect::<PyResult<Vec<_>>>()?;
    let template = indices
        .first()
        .map_or_else(cds_standard, constituent_template);
    let constituents = constituents_on(&template, constituents)?;
    let core = &market.inner;
    py.detach(|| helixrs::index_skew(&indices, &constituents, core))
        .map(|inner| PyIndexSkew { inner })
        .map_err(err)
}

/// A single-name knockout CDS option on `instrument` — the CDS it exercises
/// into — under Black's model on the forward spread: a `CdsOptionValue`
/// holding the value, the forward spread and the annuity. `side` is a `Side`: a payer holds the right to pay the
/// strike spread (buy protection), a receiver the right to receive it.
/// `position="short"` is the option's seller, its value negated.
#[pyfunction]
#[pyo3(signature = (instrument, expiry, *, strike, vol, side, market, position=Named::parsed("long")))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cds_option_value(
    py: Python<'_>,
    instrument: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    strike: f64,
    vol: f64,
    side: Named<helixrs::Side>,
    market: &PyMarket,
    position: Named<helixrs::Position>,
) -> PyResult<crate::named_results::PyCdsOptionValue> {
    let short = position.value() == helixrs::Position::Short;
    let underlying = arm(
        instrument,
        "cds_option_value",
        "CreditDefaultSwap",
        |i| match i {
            AnyInstrument::Cds(c) => Some(c),
            _ => None,
        },
    )?;
    let side = side.value();
    let core = &market.inner;
    py.detach(|| helixrs::cds_option_value(underlying, expiry, strike, vol, side, short, core))
        .map(Into::into)
        .map_err(err)
}

/// Implied annual Black volatility for a long knockout CDS option.
/// Premium is in currency, strike is a decimal spread and intrinsic returns zero.
#[pyfunction]
#[pyo3(signature = (instrument, expiry, *, strike, premium, side, market))]
pub(crate) fn cds_option_implied_vol(
    py: Python<'_>,
    instrument: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    strike: f64,
    premium: f64,
    side: Named<helixrs::Side>,
    market: &PyMarket,
) -> PyResult<f64> {
    let cds = arm(
        instrument,
        "cds_option_implied_vol",
        "CreditDefaultSwap",
        |i| match i {
            AnyInstrument::Cds(c) => Some(c),
            _ => None,
        },
    )?;
    let core = &market.inner;
    let side = side.value();
    py.detach(|| helixrs::cds_option_implied_vol(cds, expiry, strike, premium, side, core))
        .map_err(err)
}

/// Signed NPV delta and gamma per unit parallel shift of the base correlations.
/// Multiply by 0.01 and 0.0001 respectively for one correlation point.
#[pyfunction]
pub(crate) fn tranche_correlation_risk(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<(f64, f64)> {
    let tranche = arm(
        instrument,
        "tranche_correlation_risk",
        "CdoTranche",
        |i| match i {
            AnyInstrument::CdoTranche(t) => Some(t.as_ref()),
            _ => None,
        },
    )?;
    let core = &market.inner;
    py.detach(|| tranche.parallel_correlation_risk(core))
        .map_err(err)
}

/// Signed currency change on default at step-in for an active single-name CDS.
/// Settle protection immediately, cancel remaining flows and charge no additional accrual.
#[pyfunction]
pub(crate) fn cds_jump_to_default(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<f64> {
    let cds = arm(
        instrument,
        "cds_jump_to_default",
        "CreditDefaultSwap",
        |i| match i {
            AnyInstrument::Cds(c) => Some(c),
            _ => None,
        },
    )?;
    let core = &market.inner;
    py.detach(|| helixrs::cds_jump_to_default(cds, core))
        .map_err(err)
}

/// What a credit default swap resolved to when it was priced: each part of its
/// value, signed as it enters that value, and the risky annuity behind its
/// quote.
///
/// The parts sum to `npv()`. The premium leg here is the survival-weighted
/// one: reading `legs()[0]` off the instrument and valuing it gives the
/// contract's coupon schedule discounted without weighting each coupon by the
/// probability of surviving to collect it, which values a bond and not a swap.
/// Each part of a credit-linked swap's value, in the trade currency, signed
/// as it enters that value, in five parts. The parts sum to
/// `npv()`.
#[pyclass(
    from_py_object,
    name = "CreditLinkedSwapDiagnostics",
    frozen,
    module = "helixio.credit"
)]
#[derive(Clone)]
pub struct PyCreditLinkedSwapDiagnostics {
    pub(super) inner: helixrs::instruments::credit_linked::CreditLinkedSwapDiagnostics,
}

#[pymethods]
impl PyCreditLinkedSwapDiagnostics {
    fn __repr__(&self) -> String {
        format!(
            "CreditLinkedSwapDiagnostics(independent={:.2}, contingent={:.2}, contingent_accrual={:.2}, \
             default_payments={:.2}, recovery_payments={:.2}, npv={:.2})",
            self.independent(),
            self.contingent(),
            self.contingent_accrual(),
            self.default_payments(),
            self.recovery_payments(),
            self.npv()
        )
    }

    /// The independent legs: discounted, whatever happens.
    #[getter]
    pub(crate) fn independent(&self) -> f64 {
        self.inner.independent
    }

    /// The contingent legs' scheduled payments, survival-weighted.
    #[getter]
    pub(crate) fn contingent(&self) -> f64 {
        self.inner.contingent
    }

    /// The contingent legs' accrual settled on default.
    #[getter]
    pub(crate) fn contingent_accrual(&self) -> f64 {
        self.inner.contingent_accrual
    }

    /// The default legs: paid on default, scaled by the loss.
    #[getter]
    pub(crate) fn default_payments(&self) -> f64 {
        self.inner.default_payments
    }

    /// The recovery legs: paid on default, scaled by the recovery.
    #[getter]
    pub(crate) fn recovery_payments(&self) -> f64 {
        self.inner.recovery_payments
    }

    /// The swap's value: the parts added up.
    pub(crate) fn npv(&self) -> f64 {
        self.inner.npv
    }
}

/// Each part of a credit default swap's value, signed as it enters that
/// value, and the risky annuity behind its quote.
#[pyclass(
    name = "CdsDiagnostics",
    frozen,
    module = "helixio.credit",
    from_py_object
)]
#[derive(Clone)]
pub struct PyCdsDiagnostics {
    pub(super) inner: CdsDiagnostics,
}

#[pymethods]
impl PyCdsDiagnostics {
    /// Resolved single-name CDS valuation settings.
    #[getter]
    fn cds_config(&self) -> PyIsdaCdsConfig {
        PyIsdaCdsConfig(self.inner.cds_config)
    }
    fn __repr__(&self) -> String {
        format!(
            "CdsDiagnostics(protection={:.2}, premium={:.2}, accrual={:.2}, upfront={:.2}, npv={:.2}, annuity={:.6})",
            self.protection(),
            self.premium(),
            self.accrual(),
            self.upfront(),
            self.npv(),
            self.annuity()
        )
    }

    /// The survival-weighted premium leg.
    #[getter]
    pub(crate) fn premium(&self) -> f64 {
        self.inner.premium
    }

    /// The premium accrued to the default date.
    #[getter]
    pub(crate) fn accrual(&self) -> f64 {
        self.inner.accrual
    }

    /// The accrual the first coupon charges for but protection did not cover,
    /// returned at settlement.
    #[getter]
    pub(crate) fn rebate(&self) -> f64 {
        self.inner.rebate
    }

    /// The upfront, as money rather than a decimal of the notional.
    #[getter]
    pub(crate) fn upfront(&self) -> f64 {
        self.inner.upfront
    }

    /// The protection leg: the default-time integral over the contract's grid.
    #[getter]
    pub(crate) fn protection(&self) -> f64 {
        self.inner.protection
    }

    /// The risky annuity at unit coupon, which the quote divides by. Unsigned:
    /// a per-unit-coupon cost rather than a value.
    #[getter]
    pub(crate) fn annuity(&self) -> f64 {
        self.inner.annuity
    }

    /// The contract's value: the parts, already signed, added up.
    pub(crate) fn npv(&self) -> f64 {
        self.inner.npv()
    }
}

/// The credit default swap a tranche, an nth-to-default basket, an index CDS
/// or a credit-linked note pays its premium on, as an instrument of its own:
/// its premium leg is the product's premium schedule, its entity the curve
/// the product references, and it books and prices like any CDS.
#[pyfunction]
pub(crate) fn premium_contract(instrument: &PyInstrument) -> PyResult<PyInstrument> {
    let cds = match &*instrument.inner {
        AnyInstrument::CdoTranche(t) => t.cds.clone(),
        AnyInstrument::NthToDefault(b) => b.cds.clone(),
        AnyInstrument::IndexCds(i) => i.cds.clone(),
        AnyInstrument::CreditLinkedNote(n) => n.cds.clone(),
        _ => {
            return Err(PyValueError::new_err(
                "premium_contract reads a CdoTranche, an NthToDefaultSwap, an \
                 IndexCreditDefaultSwap or a CreditLinkedNote",
            ));
        }
    };
    Ok(wrap(AnyInstrument::Cds(cds)))
}

/// Immutable single-name CDS settings. Direct ("none") numerics can lose
/// precision near zero. Automatic reproduces the original native calculation.
#[pyclass(
    name = "IsdaCdsConfig",
    module = "helixio.credit",
    frozen,
    eq,
    from_py_object
)]
#[derive(Clone, Copy, PartialEq)]
pub struct PyIsdaCdsConfig(pub(crate) helixrs::IsdaCdsConfig);
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "PyO3 borrows the frozen Python receiver"
)]
#[pymethods]
impl PyIsdaCdsConfig {
    #[new]
    #[pyo3(signature=(*,accrual_bias=Named::parsed("half_day"),forwards_in_coupon_period=Named::parsed("piecewise"),numerical_fix=Named::parsed("automatic"),settlement_date_flows=Named::parsed("exclude")))]
    fn new(
        accrual_bias: Named<helixrs::AccrualBias>,
        forwards_in_coupon_period: Named<helixrs::ForwardsInCouponPeriod>,
        numerical_fix: Named<helixrs::NumericalFix>,
        settlement_date_flows: Named<helixrs::SettlementDateFlows>,
    ) -> Self {
        Self(helixrs::IsdaCdsConfig {
            accrual_bias: accrual_bias.value(),
            forwards_in_coupon_period: forwards_in_coupon_period.value(),
            numerical_fix: numerical_fix.value(),
            settlement_date_flows: settlement_date_flows.value(),
        })
    }
    /// Proportional accrual offset, half_day or none.
    #[getter]
    fn accrual_bias(&self) -> super::PyAccrualBias {
        self.0.accrual_bias.into()
    }
    /// Integrate over piecewise forwards or flat coupon intervals.
    #[getter]
    fn forwards_in_coupon_period(&self) -> super::PyForwardsInCouponPeriod {
        self.0.forwards_in_coupon_period.into()
    }
    /// Numerical treatment, automatic, taylor or none.
    #[getter]
    fn numerical_fix(&self) -> super::PyNumericalFix {
        self.0.numerical_fix.into()
    }
    /// Include or exclude equal-date premium and settlement flows.
    #[getter]
    fn settlement_date_flows(&self) -> super::PySettlementDateFlows {
        self.0.settlement_date_flows.into()
    }
    /// The default pricing conventions.
    #[staticmethod]
    fn helixio_default() -> Self {
        Self(helixrs::IsdaCdsConfig::helixio_default())
    }
    /// Taylor integration with half-day bias and flat forwards.
    #[staticmethod]
    fn half_day_flat() -> Self {
        Self(helixrs::IsdaCdsConfig::half_day_flat())
    }
    /// Taylor integration with zero bias and flat forwards.
    #[staticmethod]
    fn no_bias_flat() -> Self {
        Self(helixrs::IsdaCdsConfig::no_bias_flat())
    }
    /// Taylor integration with zero bias and internal curve pillars.
    #[staticmethod]
    fn no_bias_piecewise() -> Self {
        Self(helixrs::IsdaCdsConfig::no_bias_piecewise())
    }
    fn __repr__(&self) -> String {
        format!(
            "IsdaCdsConfig(accrual_bias='{}', forwards_in_coupon_period='{}', numerical_fix='{}', settlement_date_flows='{}')",
            self.accrual_bias(),
            self.forwards_in_coupon_period(),
            self.numerical_fix(),
            self.settlement_date_flows()
        )
    }
}
