//! Bond futures, conversion factors, delivery baskets and options.

use super::wrap;
use crate::stores::PyFixedRateBond;
use crate::vocab::Named;
use crate::{PyInstrument, PyMarket, err, value_err};
use helixrs::instruments::AnyInstrument;
use helixrs::{
    BondFuture, BondFutureAnalysis, BondFuturePosition, Deliverable, DeliverableAnalysis,
};
use jiff::civil::Date;
use pyo3::prelude::*;

/// The CME Treasury futures conversion factor of a bond with `coupon` (a
/// decimal) maturing on `maturity`, for the delivery month starting on
/// `delivery`: `"month"` rounding for the 2-, 3- and 5-year
/// contracts, `"quarter"` for the 10-year and bond contracts.
#[pyfunction]
#[pyo3(signature = (coupon, maturity, delivery, *, rounding))]
pub(crate) fn cme_conversion_factor(
    coupon: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] delivery: Date,
    rounding: Named<helixrs::CmeMaturityRounding>,
) -> f64 {
    let rounding = rounding.value();
    helixrs::cme_conversion_factor(coupon, maturity, delivery, rounding)
}

/// Eurex's conversion factor for an annual-coupon EUR bond with `coupon` (a
/// decimal), accruing from `interest_start`, first paying on `first_coupon`
/// and maturing on `maturity`, delivered on `delivery` into a contract with
/// `notional_coupon` (0.06 for the Schatz, Bobl, Bund and Buxl).
#[pyfunction]
#[pyo3(signature = (coupon, maturity, delivery, *, interest_start, first_coupon, notional_coupon = 0.06))]
pub(crate) fn eurex_conversion_factor(
    coupon: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] delivery: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] interest_start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] first_coupon: Date,
    notional_coupon: f64,
) -> f64 {
    helixrs::eurex_conversion_factor(
        coupon,
        maturity,
        delivery,
        interest_start,
        first_coupon,
        notional_coupon,
    )
}

/// Eurex's conversion factor for a semi-annual BTP delivered into the
/// Euro-BTP future, to seven decimals: the EUR formula on half-year periods,
/// each payment that rolls off a weekend or TARGET holiday discounted the
/// further fraction of a period it rolls. Arguments as
/// `eurex_conversion_factor`'s.
#[pyfunction]
#[pyo3(signature = (coupon, maturity, delivery, *, interest_start, first_coupon, notional_coupon = 0.06))]
pub(crate) fn eurex_btp_conversion_factor(
    coupon: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] delivery: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] interest_start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] first_coupon: Date,
    notional_coupon: f64,
) -> f64 {
    helixrs::eurex_btp_conversion_factor(
        coupon,
        maturity,
        delivery,
        interest_start,
        first_coupon,
        notional_coupon,
    )
}

/// Eurex's conversion factor for a CHF Swiss Confederation bond with `coupon`
/// (a decimal) maturing on `maturity`, delivered on `delivery` into the CONF
/// future at `notional_coupon`: whole years to maturity and full months to the
/// next coupon, as Eurex's CHF document states it, unrounded.
#[pyfunction]
#[pyo3(signature = (coupon, maturity, delivery, *, notional_coupon))]
pub(crate) fn eurex_chf_conversion_factor(
    coupon: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] delivery: Date,
    notional_coupon: f64,
) -> f64 {
    helixrs::eurex_chf_conversion_factor(coupon, maturity, delivery, notional_coupon)
}

/// The ICE Long Gilt conversion factor of `bond` for the delivery month
/// starting on `delivery`: its clean price per unit nominal at
/// `notional_coupon` (a decimal) under gilt conventions, to seven decimals.
#[pyfunction]
#[pyo3(signature = (bond, delivery, *, notional_coupon = 0.04))]
pub(crate) fn ice_gilt_conversion_factor(
    bond: &crate::stores::PyFixedRateBond,
    #[pyo3(from_py_with = crate::dates_arg::date)] delivery: Date,
    notional_coupon: f64,
) -> f64 {
    helixrs::ice_gilt_conversion_factor(&bond.inner, delivery, notional_coupon)
}

/// A bond future: the delivery date and the basket it forwards to, each
/// entry already resolved to the bond it delivers.
///
/// Not an `Instrument` — a future has no value and joins no book. It is
/// analysed, by `bond_future_analysis`.
#[pyclass(
    name = "BondFuture",
    frozen,
    module = "helixio.products",
    from_py_object
)]
#[derive(Clone)]
pub struct PyBondFuture {
    inner: BondFuture,
    deliverables: Vec<Deliverable>,
}

#[pymethods]
impl PyBondFuture {
    fn __repr__(&self) -> String {
        format!(
            "BondFuture(delivery {}, {} deliverables)",
            self.delivery(),
            self.deliverables.len()
        )
    }

    /// The delivery date the basket forwards to.
    pub(crate) fn delivery(&self) -> Date {
        self.inner.delivery
    }

    /// The rows' keys, in basket order.
    pub(crate) fn keys(&self) -> Vec<String> {
        self.inner.keys().map(str::to_owned).collect()
    }
}

/// One deliverable of a bond future's basket: `{"bond", "conversion_factor"}`
/// with an optional `"key"`.
pub(crate) struct PyBasketRow(pub PyFixedRateBond, pub f64, pub Option<String>);

impl<'py> FromPyObject<'_, 'py> for PyBasketRow {
    type Error = PyErr;

    fn extract(row: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        let row = crate::named_records::Record::of(
            &row,
            "a basket row",
            &["bond", "conversion_factor"],
            &["key"],
        )?;
        Ok(Self(
            row.field("bond", |v| v.extract().map_err(PyErr::from))?,
            row.field("conversion_factor", |v| v.extract())?,
            row.optional("key", |v| v.extract())?,
        ))
    }
}

/// A bond future delivering `basket` on `delivery`, each row
/// `{"bond", "conversion_factor"}` with an optional `"key"`.
///
/// A row's `key` names its row and is the security-tier key of the carry
/// cascade — a repo curve stored under it carries that deliverable's forward.
/// An entry with no key names itself by its position and starts its cascade
/// at the currency tier. The group tier is not nameable here: pass the
/// group's key as `key` to carry on a group curve.
///
/// `repo_day_count` is the basis every row's implied repo is quoted on; by
/// default each deliverable currency's money-market basis — ACT/360 for USD,
/// EUR, CHF, SEK, NOK and DKK, ACT/365F otherwise.
#[pyfunction]
#[pyo3(signature = (delivery, basket, *, repo_day_count = None))]
pub(crate) fn bond_future(
    #[pyo3(from_py_with = crate::dates_arg::date)] delivery: Date,
    basket: Vec<PyBasketRow>,
    repo_day_count: Option<crate::calendars::DayCount>,
) -> PyResult<PyBondFuture> {
    let deliverables: Vec<Deliverable> = basket
        .into_iter()
        .enumerate()
        .map(
            |(i, PyBasketRow(bond, conversion_factor, key))| Deliverable {
                key: key.unwrap_or_else(|| i.to_string()),
                bond: bond.inner.clone(),
                conversion_factor,
                repo_group: None,
            },
        )
        .collect();
    // The core's own validation, at the point the mistake was made.
    let inner = BondFuture::new(
        delivery,
        deliverables
            .iter()
            .map(|d| (d.key.clone(), d.conversion_factor))
            .collect(),
    )
    .map_err(value_err)?;
    let inner = match repo_day_count {
        Some(day_count) => inner.with_repo_day_count(day_count.value()),
        None => inner,
    };
    Ok(PyBondFuture {
        inner,
        deliverables,
    })
}

/// A position in `future`: `contracts` contracts, each delivering
/// `contract_size` of face, struck at `traded_price` per 100.
///
/// Unlike `bond_future`, this **is** an `Instrument` and joins a book. Its
/// value is `side · contracts · (contract_size / 100) · (model − traded)`,
/// undiscounted — a daily-margined future settles variation margin — where
/// the model price comes off the cheapest-to-deliver's forward.
///
/// The basket is the future's, already resolved: no security master is
/// consulted at pricing time, and each row carries on its own repo cascade —
/// its key, its repo group, its currency, then the discount curve.
#[pyfunction]
#[pyo3(signature = (future, *, contracts, contract_size, traded_price, position=Named::parsed("long")))]
pub(crate) fn bond_future_position(
    future: &PyBondFuture,
    contracts: f64,
    contract_size: f64,
    traded_price: f64,
    position: Named<helixrs::Position>,
) -> PyInstrument {
    let short = position.value() == helixrs::Position::Short;
    let mut position = BondFuturePosition::from_deliverables(
        future.inner.delivery,
        future.deliverables.clone(),
        contracts,
        contract_size,
        traded_price,
    );
    if short {
        position = position.with_position(helixrs::Position::Short);
    }
    wrap(AnyInstrument::BondFuturePosition(Box::new(position)))
}

/// An option on the listed bond future `contract` (`"CBOT-ZN-2027-03"`),
/// expiring on `expiry`, struck at `strike` per 100, priced off the market's
/// quoted price for the contract (`MarketContext.with_future_price`) and its
/// option vol surface (`MarketContext.with_future_option_vols`).
///
/// A `"futures_style"` premium (Eurex, ICE) is margined: Black-76 or Bachelier
/// undiscounted, American exercise adding nothing, and the value
/// `side · contracts · (contract_size / 100) · (model − traded_premium)`. A `"paid"`
/// premium (CBOT) is discounted to expiry on the currency's curve, an American
/// one priced by Barone-Adesi–Whaley, and the value
/// `side · contracts · (contract_size / 100) · model`.
#[pyfunction]
#[pyo3(signature = (contract, expiry, *, strike, currency, premium_style, kind=Named::parsed("call"), exercise=Named::parsed("american"), contracts=1.0, contract_size=100_000.0, traded_premium=0.0, position=Named::parsed("long")))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn bond_future_option(
    contract: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    strike: f64,
    currency: &str,
    premium_style: Named<helixrs::PremiumStyle>,
    kind: Named<helixrs::models::analytic::OptionKind>,
    exercise: Named<helixrs::ExerciseStyle>,
    contracts: f64,
    contract_size: f64,
    traded_premium: f64,
    position: Named<helixrs::Position>,
) -> PyResult<PyInstrument> {
    let short = position.value() == helixrs::Position::Short;
    let contract = contract
        .parse::<helixrs::ListedFutureId>()
        .map_err(value_err)?;
    let option = helixrs::BondFutureOption::new(
        contract,
        expiry,
        strike,
        kind.value(),
        premium_style.value(),
        exercise.value(),
        crate::currency(currency)?,
    )
    .map_err(value_err)?;
    finish_future_option(option, contracts, contract_size, traded_premium, short)
}

/// The option of `year`-`month` under the futures option template `code`
/// (`"CBOT-OZN"`, `"EUREX-OGBL"`, `"ICE-R-OPT"`): its expiry by the exchange's
/// rule on the template's calendar, its underlying the quarterly future the
/// month exercises into, and the venue's premium style, exercise style,
/// currency and point value. An expiry the rule lands on a holiday for is
/// refused — build it with `bond_future_option` and state the expiry.
#[pyfunction]
#[pyo3(signature = (code, year, month, *, strike, kind=Named::parsed("call"), contracts=1.0, traded_premium=0.0, position=Named::parsed("long")))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn bond_future_option_from_template(
    code: &str,
    year: i32,
    month: u32,
    strike: f64,
    kind: Named<helixrs::models::analytic::OptionKind>,
    contracts: f64,
    traded_premium: f64,
    position: Named<helixrs::Position>,
) -> PyResult<PyInstrument> {
    let short = position.value() == helixrs::Position::Short;
    let option = helixrs::bond_future_option_from_template(code, year, month, strike, kind.value())
        .map_err(value_err)?;
    let contract_size = option.contract_size;
    finish_future_option(option, contracts, contract_size, traded_premium, short)
}

/// The weekly option designated to expire on `expires_on` under the futures
/// option template `code`: its last trading day and the quarterly future it
/// exercises into by the exchange's weekly rule, the rest as
/// `bond_future_option_from_template`. CBOT's and Eurex's weeklies are
/// drafted; a day the exchange lists no weekly for is refused.
#[pyfunction]
#[pyo3(signature = (code, expires_on, *, strike, kind=Named::parsed("call"), contracts=1.0, traded_premium=0.0, position=Named::parsed("long")))]
pub(crate) fn weekly_bond_future_option_from_template(
    code: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] expires_on: jiff::civil::Date,
    strike: f64,
    kind: Named<helixrs::models::analytic::OptionKind>,
    contracts: f64,
    traded_premium: f64,
    position: Named<helixrs::Position>,
) -> PyResult<PyInstrument> {
    let short = position.value() == helixrs::Position::Short;
    let option =
        helixrs::weekly_bond_future_option_from_template(code, expires_on, strike, kind.value())
            .map_err(value_err)?;
    let contract_size = option.contract_size;
    finish_future_option(option, contracts, contract_size, traded_premium, short)
}

fn finish_future_option(
    option: helixrs::BondFutureOption,
    contracts: f64,
    contract_size: f64,
    traded_premium: f64,
    short: bool,
) -> PyResult<PyInstrument> {
    let mut option = option
        .with_contracts(contracts)
        .and_then(|o| o.with_contract_size(contract_size))
        .and_then(|o| o.with_traded_premium(traded_premium))
        .map_err(value_err)?;
    if short {
        option = option.with_position(helixrs::Position::Short);
    }
    Ok(wrap(AnyInstrument::BondFutureOption(Box::new(option))))
}

/// What a bond future option is priced from, per 100 — what a trader
/// reconciles against an exchange quote.
#[pyclass(
    name = "BondFutureOptionDiagnostics",
    frozen,
    module = "helixio.bonds",
    from_py_object
)]
#[derive(Clone)]
pub struct PyBondFutureOptionDiagnostics {
    pub(super) inner: helixrs::BondFutureOptionDiagnostics,
}

#[pymethods]
impl PyBondFutureOptionDiagnostics {
    fn __repr__(&self) -> String {
        format!(
            "BondFutureOptionDiagnostics(futures_price={:.6}, vol={:.6} {}, time={:.6}, \
             european={:.6}, early_exercise={:.6})",
            self.inner.futures_price,
            self.inner.vol,
            self.inner.convention.code(),
            self.inner.time,
            self.inner.european,
            self.inner.early_exercise
        )
    }

    /// The quoted futures price.
    #[getter]
    pub(crate) fn futures_price(&self) -> f64 {
        self.inner.futures_price
    }

    /// The vol read at the option's expiry and strike.
    #[getter]
    pub(crate) fn vol(&self) -> f64 {
        self.inner.vol
    }

    /// `"lognormal"` (a Black-76 price vol) or `"normal"` (a Bachelier one).
    #[getter]
    pub(crate) fn vol_convention(&self) -> crate::stores::PyVolConvention {
        self.inner.convention.into()
    }

    /// The option's life in the surface's time measure, in years.
    #[getter]
    pub(crate) fn time(&self) -> f64 {
        self.inner.time
    }

    /// The discount factor to expiry — 1 for a futures-style option.
    #[getter]
    pub(crate) fn discount(&self) -> f64 {
        self.inner.discount
    }

    /// The European value, per 100.
    #[getter]
    pub(crate) fn european(&self) -> f64 {
        self.inner.european
    }

    /// What early exercise adds, per 100.
    #[getter]
    pub(crate) fn early_exercise(&self) -> f64 {
        self.inner.early_exercise
    }

    /// The Barone-Adesi–Whaley critical futures price, where it applies.
    #[getter]
    pub(crate) fn critical_price(&self) -> Option<f64> {
        self.inner.critical_price
    }
}

/// One deliverable's analytics at a quoted futures price.
#[pyclass(
    name = "DeliverableAnalysis",
    frozen,
    module = "helixio.bonds",
    from_py_object
)]
#[derive(Clone)]
pub struct PyDeliverableAnalysis {
    inner: DeliverableAnalysis,
}

#[pymethods]
impl PyDeliverableAnalysis {
    fn __repr__(&self) -> String {
        format!(
            "DeliverableAnalysis({:?}, conversion_factor={:.6}, net_basis={:.6}, implied_repo={:.6} {})",
            self.key(),
            self.conversion_factor(),
            self.net_basis(),
            self.implied_repo(),
            self.inner.repo_day_count.code()
        )
    }

    /// The row's name — the key its basket entry carried.
    pub(crate) fn key(&self) -> &str {
        &self.inner.key
    }

    /// Its exchange-published conversion factor.
    pub(crate) fn conversion_factor(&self) -> f64 {
        self.inner.conversion_factor
    }

    /// Spot clean price per 100, settling on the valuation date.
    pub(crate) fn spot_clean(&self) -> f64 {
        self.inner.spot_clean
    }

    /// Forward clean price per 100 at delivery, on the carry curve.
    pub(crate) fn forward_clean(&self) -> f64 {
        self.inner.forward_clean
    }

    /// Which cascade calibration instrument supplied the carry curve — `"security"`,
    /// `"group"`, `"currency"` — or `None` for the discount-curve fallback.
    pub(crate) fn carry_tier(&self) -> Option<super::PyRepoTier> {
        self.inner.carry_tier.map(Into::into)
    }

    /// The gross basis: `spot_clean − F·CF`.
    pub(crate) fn basis(&self) -> f64 {
        self.inner.basis
    }

    /// `forward_clean − F·CF`.
    pub(crate) fn net_basis(&self) -> f64 {
        self.inner.net_basis
    }

    /// Coupons per 100 the deliverable pays after the valuation date and on
    /// or before delivery.
    pub(crate) fn interim_coupons(&self) -> f64 {
        self.inner.interim_coupons
    }

    /// The day count `implied_repo` is quoted on.
    pub(crate) fn repo_day_count(&self) -> crate::calendars::PyDayCountFraction {
        self.inner.repo_day_count.into()
    }

    /// The simple financing rate the invoice implies, each interim coupon
    /// reinvested to delivery at the same rate:
    /// `(I + Σcᵢ − P) / (P·τ − Σcᵢ·τᵢ)`, on `repo_day_count`.
    pub(crate) fn implied_repo(&self) -> f64 {
        self.inner.implied_repo
    }
}

/// The basket analysis: one row per deliverable, the cheapest to deliver, and
/// the theoretical futures price off its forward.
#[pyclass(
    name = "BondFutureAnalysis",
    frozen,
    module = "helixio.bonds",
    from_py_object
)]
#[derive(Clone)]
pub struct PyBondFutureAnalysis {
    inner: BondFutureAnalysis,
}

#[pymethods]
impl PyBondFutureAnalysis {
    fn __repr__(&self) -> String {
        format!(
            "BondFutureAnalysis(ctd={:?}, theoretical_price={:.6})",
            self.ctd(),
            self.theoretical_price()
        )
    }

    /// One row per deliverable, in basket order.
    pub(crate) fn rows(&self) -> Vec<PyDeliverableAnalysis> {
        self.inner
            .rows
            .iter()
            .map(|r| PyDeliverableAnalysis { inner: r.clone() })
            .collect()
    }

    /// The cheapest-to-deliver row's key: the minimum net basis.
    pub(crate) fn ctd(&self) -> &str {
        &self.inner.ctd
    }

    /// The cheapest-to-deliver row's position in `rows()` — the same row
    /// `ctd` names, typed, so a cross-language check compares an index
    /// rather than a label.
    pub(crate) fn ctd_index(&self) -> usize {
        self.inner.ctd_index
    }

    /// `forward_clean(CTD) / CF(CTD)`.
    pub(crate) fn theoretical_price(&self) -> f64 {
        self.inner.theoretical_price
    }
}

/// The basket of `future` on `market`, at a quoted `futures_price` per 100.
#[pyfunction]
#[pyo3(name = "future_analysis")]
pub(crate) fn bond_future_analysis(
    py: Python<'_>,
    future: &PyBondFuture,
    market: &PyMarket,
    futures_price: f64,
) -> PyResult<PyBondFutureAnalysis> {
    let inner = py
        .detach(|| {
            future
                .inner
                .analyze_resolved(&market.inner, &future.deliverables, futures_price)
        })
        .map_err(err)?;
    Ok(PyBondFutureAnalysis { inner })
}
