//! Portfolio margin under a caller's rules, and the stresses beside it.

use jiff::Timestamp;
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::intraday::PyLinearPerpetual;
use crate::records;
use crate::vocab::Named;

crate::vocab::simple_vocabulary! {
    /// Which way a `MarginScenario` moves volatility: `Up`, `Static` or `Down`.
    PyMarginVolShock, helixrs::MarginVolShock, "MarginVolShock", "helixio.risk",
    "a margin volatility shock";
    Up,
    Static,
    Down,
}

/// A rate or factor that differs between initial and maintenance margin.
#[pyclass(name = "MarginRate", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyMarginRate(pub(crate) helixrs::MarginRate);

#[pymethods]
impl PyMarginRate {
    #[new]
    #[pyo3(signature = (*, initial, maintenance))]
    fn new(initial: f64, maintenance: f64) -> Self {
        Self(helixrs::MarginRate {
            initial,
            maintenance,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "MarginRate(initial={}, maintenance={})",
            self.0.initial, self.0.maintenance
        )
    }
}

/// One joint shock. `spot_shock` is the relative move of spot and every
/// forward, `vol_shock` is a `MarginVolShock`, and the P&L is multiplied by
/// `dampening`.
#[pyclass(
    name = "MarginScenario",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyMarginScenario(helixrs::MarginScenario);

#[pymethods]
impl PyMarginScenario {
    #[new]
    #[pyo3(signature = (spot_shock, vol_shock, *, dampening = 1.0))]
    fn new(spot_shock: f64, vol_shock: Named<helixrs::MarginVolShock>, dampening: f64) -> Self {
        Self(helixrs::MarginScenario {
            spot_shock,
            vol_shock: vol_shock.0,
            dampening,
        })
    }

    fn __repr__(&self) -> String {
        let s = &self.0;
        format!(
            "MarginScenario({}, {}, dampening={})",
            s.spot_shock, s.vol_shock, s.dampening
        )
    }

    /// A grid of `steps` spot moves of `spot_step` each way, from the highest
    /// down, undampened. Volatility goes up, stays and goes down at every spot
    /// but the two outermost, where it only goes up.
    #[staticmethod]
    fn grid(spot_step: f64, steps: u32) -> Vec<Self> {
        helixrs::MarginScenario::grid(spot_step, steps)
            .into_iter()
            .map(Self)
            .collect()
    }

    /// The relative move of spot and every forward.
    #[getter]
    fn spot_shock(&self) -> f64 {
        self.0.spot_shock
    }

    /// The move of volatility.
    #[getter]
    fn vol_shock(&self) -> PyMarginVolShock {
        self.0.vol_shock.into()
    }

    /// What the P&L is multiplied by.
    #[getter]
    fn dampening(&self) -> f64 {
        self.0.dampening
    }
}

/// How far volatility moves in an up or down scenario, by expiry.
///
/// Volatility is multiplied by `1 + up * m` or `1 - down * m`, with `m` the
/// ratio of 30 days to the days left, no fewer than `min_days`, raised to
/// `short_term_power` at 30 days or less and `long_term_power` beyond. The
/// result is held at or above `min_vol_up` or `min_vol_down`, and a floor of
/// zero is none. With a floor on down shocks, one of a volatility already below
/// it raises the volatility, which can hide the loss on a long option.
#[pyclass(
    name = "VolShockRules",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyVolShockRules(helixrs::VolShockRules);

#[pymethods]
impl PyVolShockRules {
    #[new]
    #[pyo3(signature = (*, up, down, short_term_power, long_term_power, min_days,
        min_vol_up, min_vol_down))]
    fn new(
        up: f64,
        down: f64,
        short_term_power: f64,
        long_term_power: f64,
        min_days: f64,
        min_vol_up: f64,
        min_vol_down: f64,
    ) -> Self {
        Self(helixrs::VolShockRules {
            up,
            down,
            short_term_power,
            long_term_power,
            min_days,
            min_vol_up,
            min_vol_down,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "VolShockRules(up={}, down={}, min_vol_up={}, min_vol_down={})",
            self.0.up, self.0.down, self.0.min_vol_up, self.0.min_vol_down
        )
    }
}

/// How far a smile tilts, widens or narrows.
///
/// A strike's volatility is multiplied by one plus or minus a move that is
/// linear in `ln(strike / forward)` up to a cap, or in its size when the smile
/// widens or narrows. With `t` the years left, a cap is `cap + slope * sqrt(t)`,
/// reached at `max(min_width, width_scale * sqrt(t) * (width_vol +
/// width_vol_slope * sqrt(t)))`. The loss is multiplied by `dampening`, and zero
/// switches it off.
#[pyclass(name = "SkewRules", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PySkewRules(helixrs::SkewRules);

#[pymethods]
impl PySkewRules {
    #[new]
    #[pyo3(signature = (*, linear_cap, linear_cap_slope, abs_cap, abs_cap_slope, min_width,
        width_scale, width_vol, width_vol_slope = 0.0, dampening = 1.0))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        linear_cap: f64,
        linear_cap_slope: f64,
        abs_cap: f64,
        abs_cap_slope: f64,
        min_width: f64,
        width_scale: f64,
        width_vol: f64,
        width_vol_slope: f64,
        dampening: f64,
    ) -> Self {
        Self(helixrs::SkewRules {
            linear_cap,
            linear_cap_slope,
            abs_cap,
            abs_cap_slope,
            min_width,
            width_scale,
            width_vol,
            width_vol_slope,
            dampening,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "SkewRules(linear_cap={}, abs_cap={}, dampening={})",
            self.0.linear_cap, self.0.abs_cap, self.0.dampening
        )
    }
}

/// How far each expiry's forward moves against the account: `up`, and `down` as
/// a negative number, both relative. The loss is weighted by `add_factor` plus
/// `mult_factor` per year left.
#[pyclass(name = "ForwardRules", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyForwardRules(helixrs::ForwardRules);

#[pymethods]
impl PyForwardRules {
    #[new]
    #[pyo3(signature = (*, up, down, add_factor, mult_factor))]
    fn new(up: f64, down: f64, add_factor: f64, mult_factor: f64) -> Self {
        Self(helixrs::ForwardRules {
            up,
            down,
            add_factor,
            mult_factor,
        })
    }

    fn __repr__(&self) -> String {
        let w = &self.0;
        format!(
            "ForwardRules(up={}, down={}, add_factor={}, mult_factor={})",
            w.up, w.down, w.add_factor, w.mult_factor
        )
    }
}

/// How a shocked expiry's net value is marked down when positive and up when
/// negative.
///
/// With `r` the rate in the option's discount factor, no lower than zero, and
/// `t` the years left, a positive value is multiplied by
/// `long_factor * exp(-(r * long_rate_factor + long_rate) * t)`. A negative one
/// is multiplied by `short_factor * exp((r * short_rate_factor + short_rate) * t)`,
/// or by `exp(r * t)` where that is lower.
#[pyclass(
    name = "OptionDiscountRules",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyOptionDiscountRules(helixrs::OptionDiscountRules);

#[pymethods]
impl PyOptionDiscountRules {
    #[new]
    #[pyo3(signature = (*, long_factor, long_rate, short_factor, short_rate,
        long_rate_factor = 0.0, short_rate_factor = 0.0))]
    fn new(
        long_factor: f64,
        long_rate: f64,
        short_factor: f64,
        short_rate: f64,
        long_rate_factor: f64,
        short_rate_factor: f64,
    ) -> Self {
        Self(helixrs::OptionDiscountRules {
            long_factor,
            long_rate_factor,
            long_rate,
            short_factor,
            short_rate_factor,
            short_rate,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "OptionDiscountRules(long_factor={}, short_factor={})",
            self.0.long_factor, self.0.short_factor
        )
    }
}

/// The margin rules of one underlying.
///
/// `scenarios` holds the regular and tail shocks alike. `loss_factor` multiplies
/// the worst loss. `perpetual_rate` is charged on a perpetual's size and
/// `short_option_rate` on each strike's net short size, both as decimals of
/// spot. Calls and puts at one strike and expiry net. Each perpetual line is
/// charged on its own, so give one line per contract to net a long and a short.
#[pyclass(
    name = "UnderlyingMarginRules",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyUnderlyingMarginRules(pub(crate) helixrs::UnderlyingMarginRules);

#[pymethods]
impl PyUnderlyingMarginRules {
    #[new]
    #[pyo3(signature = (*, scenarios, vol_shock, skew, forward, discount, loss_factor,
        perpetual_rate, short_option_rate))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        scenarios: Vec<PyMarginScenario>,
        vol_shock: PyVolShockRules,
        skew: PySkewRules,
        forward: PyForwardRules,
        discount: PyOptionDiscountRules,
        loss_factor: PyMarginRate,
        perpetual_rate: PyMarginRate,
        short_option_rate: PyMarginRate,
    ) -> Self {
        Self(helixrs::UnderlyingMarginRules {
            scenarios: scenarios.into_iter().map(|s| s.0).collect(),
            vol_shock: vol_shock.0,
            skew: skew.0,
            forward: forward.0,
            discount: discount.0,
            loss_factor: loss_factor.0,
            perpetual_rate: perpetual_rate.0,
            short_option_rate: short_option_rate.0,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "UnderlyingMarginRules(scenarios={})",
            self.0.scenarios.len()
        )
    }
}

/// The rules on feeds and the cash asset. They add to initial margin only.
///
/// A size read from a feed with a confidence below `confidence_threshold` is
/// charged `confidence_scale` of its value at spot, times one less the
/// confidence. The loss factor rises by `peg_factor` per unit the cash price is
/// below `peg_threshold`.
#[pyclass(
    name = "AccountMarginRules",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyAccountMarginRules(pub(crate) helixrs::AccountMarginRules);

#[pymethods]
impl PyAccountMarginRules {
    #[new]
    #[pyo3(signature = (*, confidence_threshold, confidence_scale, peg_threshold, peg_factor))]
    fn new(
        confidence_threshold: f64,
        confidence_scale: f64,
        peg_threshold: f64,
        peg_factor: f64,
    ) -> Self {
        Self(helixrs::AccountMarginRules {
            confidence_threshold,
            confidence_scale,
            peg_threshold,
            peg_factor,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "AccountMarginRules(confidence_threshold={}, confidence_scale={})",
            self.0.confidence_threshold, self.0.confidence_scale
        )
    }
}

/// A `ListedOption` held in a `MarginBucket`, and its market.
///
/// `quantity` is signed contracts, positive for long. `forward` and `discount`
/// are for its expiry, and options of one expiry share them. `vol` is the
/// lognormal volatility at its strike. `confidence` is the lower, zero to one,
/// of its forward and volatility feeds.
#[pyclass(name = "MarginOption", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyMarginOption(pub(crate) helixrs::MarginOption);

#[pymethods]
impl PyMarginOption {
    #[new]
    #[pyo3(signature = (label, contract, quantity, *, forward, vol, discount, confidence = 1.0))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        label: String,
        contract: &Bound<'_, crate::intraday::PyListedOption>,
        quantity: f64,
        forward: f64,
        vol: f64,
        discount: f64,
        confidence: f64,
    ) -> PyResult<Self> {
        let kind: Named<helixrs::OptionKind> = contract.getattr("kind")?.extract()?;
        let contract = helixrs::ListedOption::new(helixrs::ListedOptionTerms {
            underlying: contract.getattr("underlying")?.extract()?,
            quote: contract.getattr("quote")?.extract()?,
            strike: contract.getattr("strike")?.extract()?,
            expiry: contract.getattr("expiry")?.extract()?,
            kind: kind.0,
            multiplier: contract.getattr("multiplier")?.extract()?,
        })
        .map_err(value_err)?;
        Ok(Self(helixrs::MarginOption {
            label,
            contract,
            quantity,
            forward,
            vol,
            discount,
            confidence,
        }))
    }

    fn __repr__(&self) -> String {
        format!("MarginOption({}, {})", self.0.label, self.0.quantity)
    }
}

/// A `LinearPerpetual` held in a `MarginBucket`.
///
/// `quantity` is signed contracts, positive for long, and `price` is the mark.
/// `unsettled` is P&L and funding not yet paid into cash, positive when owed to
/// the account.
#[pyclass(
    name = "MarginPerpetual",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyMarginPerpetual(pub(crate) helixrs::MarginPerpetual);

#[pymethods]
impl PyMarginPerpetual {
    #[new]
    #[pyo3(signature = (label, contract, quantity, *, price, unsettled = 0.0))]
    fn new(
        label: String,
        contract: PyLinearPerpetual,
        quantity: f64,
        price: f64,
        unsettled: f64,
    ) -> Self {
        Self(helixrs::MarginPerpetual {
            label,
            contract: contract.0,
            quantity,
            price,
            unsettled,
        })
    }

    fn __repr__(&self) -> String {
        format!("MarginPerpetual({}, {})", self.0.label, self.0.quantity)
    }
}

/// An asset held as collateral, or borrowed where `quantity` is negative, other
/// than the cash asset.
///
/// `haircut` is the part of the value not credited when held, or added to the
/// requirement when borrowed. `confidence`, zero to one, is of its price feed.
#[pyclass(
    name = "MarginCollateral",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyMarginCollateral(helixrs::MarginCollateral);

#[pymethods]
impl PyMarginCollateral {
    #[new]
    #[pyo3(signature = (asset, quantity, *, price, haircut, confidence = 1.0))]
    fn new(
        asset: String,
        quantity: f64,
        price: f64,
        haircut: PyMarginRate,
        confidence: f64,
    ) -> Self {
        Self(helixrs::MarginCollateral {
            asset,
            quantity,
            price,
            confidence,
            haircut: haircut.0,
        })
    }

    fn __repr__(&self) -> String {
        format!("MarginCollateral({}, {})", self.0.asset, self.0.quantity)
    }
}

/// The positions on one underlying, which offset one another.
///
/// `collateral` here tracks the underlying and is shocked with it. The
/// confidences, zero to one, are of the spot and perpetual feeds, and the
/// perpetual's is read for options too.
#[pyclass(name = "MarginBucket", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyMarginBucket(helixrs::MarginBucket);

#[pymethods]
impl PyMarginBucket {
    #[new]
    #[pyo3(signature = (underlying, *, spot, rules, options = None, perpetuals = None,
        collateral = None, spot_confidence = 1.0, perpetual_confidence = 1.0))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        underlying: String,
        spot: f64,
        rules: PyUnderlyingMarginRules,
        options: Option<Vec<PyMarginOption>>,
        perpetuals: Option<Vec<PyMarginPerpetual>>,
        collateral: Option<Vec<PyMarginCollateral>>,
        spot_confidence: f64,
        perpetual_confidence: f64,
    ) -> Self {
        Self(helixrs::MarginBucket {
            underlying,
            spot,
            spot_confidence,
            perpetual_confidence,
            options: options
                .unwrap_or_default()
                .into_iter()
                .map(|o| o.0)
                .collect(),
            perpetuals: perpetuals
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.0)
                .collect(),
            collateral: held(collateral),
            rules: rules.0,
        })
    }

    fn __repr__(&self) -> String {
        let b = &self.0;
        format!(
            "MarginBucket({}, options={}, perpetuals={}, collateral={})",
            b.underlying,
            b.options.len(),
            b.perpetuals.len(),
            b.collateral.len()
        )
    }
}

fn held(collateral: Option<Vec<PyMarginCollateral>>) -> Vec<helixrs::MarginCollateral> {
    collateral
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.0)
        .collect()
}

/// Everything margined together.
///
/// `settlement` is the cash asset, which every contract is quoted in, `cash` its
/// balance and `cash_price` its price, one at its peg. `collateral` here offsets
/// no position: it takes its haircut and no shock.
#[pyclass(
    name = "MarginAccount",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyMarginAccount(pub(crate) helixrs::MarginAccount);

#[pymethods]
impl PyMarginAccount {
    #[new]
    #[pyo3(signature = (settlement, *, rules, buckets, cash = 0.0, cash_price = 1.0,
        collateral = None))]
    fn new(
        settlement: String,
        rules: PyAccountMarginRules,
        buckets: Vec<PyMarginBucket>,
        cash: f64,
        cash_price: f64,
        collateral: Option<Vec<PyMarginCollateral>>,
    ) -> Self {
        Self(helixrs::MarginAccount {
            settlement,
            cash,
            cash_price,
            buckets: buckets.into_iter().map(|b| b.0).collect(),
            collateral: held(collateral),
            rules: rules.0,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "MarginAccount({}, cash={}, buckets={})",
            self.0.settlement,
            self.0.cash,
            self.0.buckets.len()
        )
    }
}

/// The margin of an account at one time. Both margin figures are the account's
/// value less a requirement, so they are positive while it is covered.
#[pyclass(name = "PortfolioMargin", module = "helixio.risk", frozen)]
pub struct PyPortfolioMargin(pub(crate) helixrs::PortfolioMargin);

#[pymethods]
impl PyPortfolioMargin {
    fn __repr__(&self) -> String {
        format!(
            "PortfolioMargin(mark_to_market={:.2}, initial_margin={:.2}, maintenance_margin={:.2})",
            self.0.mark_to_market, self.0.initial_margin, self.0.maintenance_margin
        )
    }

    /// The asset every amount is in.
    #[getter]
    fn settlement(&self) -> &str {
        &self.0.settlement
    }

    /// The value of the account before any requirement.
    #[getter]
    fn mark_to_market(&self) -> f64 {
        self.0.mark_to_market
    }

    /// Mark-to-market value less the initial requirement.
    #[getter]
    fn initial_margin(&self) -> f64 {
        self.0.initial_margin
    }

    /// Mark-to-market value less the maintenance requirement.
    #[getter]
    fn maintenance_margin(&self) -> f64 {
        self.0.maintenance_margin
    }

    /// The addends, one row each, with `underlying` blank for the whole
    /// account. `initial` and `maintenance` sum to the two margin figures.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }

    /// Every shock and its P&L, before the loss factor. `shock` is the
    /// scenario's number from one, `skew` or `forward`, and the last two move
    /// each expiry its own way, so their other columns are `nan` or blank.
    fn scenario_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.scenario_records())
    }

    /// Each position in a bucket: its value, its P&L in the bucket's worst
    /// shock, its worst loss held alone, and its share of those losses.
    fn position_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.position_records())
    }

    /// Each bucket's worst loss, the shock that gave it, what netting removed
    /// and how concentrated its standalone losses are: the sum of their squared
    /// shares, which is one for a single position.
    fn bucket_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.bucket_records())
    }
}

/// A joint move of one underlying, for `stress_margin_account`.
///
/// `spot_shock` moves spot, forwards, perpetuals and collateral, and
/// `vol_shock` every volatility. `perpetual_basis` and `collateral_basis` are
/// further moves of those prices, which break their hedge. All are relative.
#[pyclass(
    name = "UnderlyingStress",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyUnderlyingStress(helixrs::UnderlyingStress);

#[pymethods]
impl PyUnderlyingStress {
    #[new]
    #[pyo3(signature = (underlying, *, spot_shock = 0.0, vol_shock = 0.0, perpetual_basis = 0.0,
        collateral_basis = 0.0))]
    fn new(
        underlying: String,
        spot_shock: f64,
        vol_shock: f64,
        perpetual_basis: f64,
        collateral_basis: f64,
    ) -> Self {
        Self(helixrs::UnderlyingStress {
            underlying,
            spot_shock,
            vol_shock,
            perpetual_basis,
            collateral_basis,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "UnderlyingStress({}, spot_shock={}, vol_shock={})",
            self.0.underlying, self.0.spot_shock, self.0.vol_shock
        )
    }
}

/// What it is assumed to cost to trade out of one underlying, for
/// `closeout_cost`.
///
/// `price_spread` is the cost of trading a perpetual or collateral, as a
/// decimal of price, and `vol_spread` of an option, in volatility. The depths
/// are the units of the underlying one position trades at that cost. A larger
/// one costs in proportion to its size over the depth.
#[pyclass(
    name = "CloseoutAssumption",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyCloseoutAssumption(pub(crate) helixrs::CloseoutAssumption);

#[pymethods]
impl PyCloseoutAssumption {
    #[new]
    #[pyo3(signature = (underlying, *, price_spread, vol_spread, linear_depth, option_depth))]
    fn new(
        underlying: String,
        price_spread: f64,
        vol_spread: f64,
        linear_depth: f64,
        option_depth: f64,
    ) -> Self {
        Self(helixrs::CloseoutAssumption {
            underlying,
            price_spread,
            vol_spread,
            linear_depth,
            option_depth,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "CloseoutAssumption({}, price_spread={}, vol_spread={})",
            self.0.underlying, self.0.price_spread, self.0.vol_spread
        )
    }
}

/// The outcome of a supplementary stress. It is not margin.
#[pyclass(name = "MarginStress", module = "helixio.risk", frozen)]
pub struct PyMarginStress(helixrs::MarginStress);

#[pymethods]
impl PyMarginStress {
    fn __repr__(&self) -> String {
        format!(
            "MarginStress(positions={}, total={:.2})",
            self.0.positions.len(),
            self.0.total()
        )
    }

    /// The asset every amount is in.
    #[getter]
    fn settlement(&self) -> &str {
        &self.0.settlement
    }

    /// The value of the account before the stress.
    #[getter]
    fn mark_to_market(&self) -> f64 {
        self.0.mark_to_market
    }

    /// The P&L summed.
    fn total(&self) -> f64 {
        self.0.total()
    }

    /// The value of the account after the stress.
    fn stressed_value(&self) -> f64 {
        self.0.stressed_value()
    }

    /// One row per position, with `underlying` blank outside a bucket.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }
}

/// The margin of `account` at `as_of`, a time with a time zone, from which
/// every option's time left runs.
///
/// Each underlying's positions net within its own bucket. Its worst loss is the
/// lowest of the scenario grid, the skew loss and the forward loss. Losses are
/// summed over buckets, so a gain in one never offsets another. Low confidence
/// and a cash asset below its peg add to initial margin only.
///
/// Raises `ValueError` for a number outside its range, a contract in the wrong
/// bucket or cash asset, options of one expiry that disagree on its forward or
/// discount, or an option that has expired.
#[pyfunction]
#[pyo3(signature = (account, *, as_of))]
pub(crate) fn portfolio_margin(
    account: PyMarginAccount,
    as_of: Timestamp,
) -> PyResult<PyPortfolioMargin> {
    helixrs::portfolio_margin(&account.0, as_of)
        .map(PyPortfolioMargin)
        .map_err(value_err)
}

/// Every position's P&L under the caller's own joint moves, in full, with no
/// dampening or venue factor. It is not part of the margin.
///
/// Use it for moves the margin does not hold: underlyings falling together by
/// different amounts, or a perpetual or collateral token parting from the
/// underlying it hedges. A name moves its bucket and any other collateral of the
/// same name; what is not named stays. Raises `ValueError` as `portfolio_margin`
/// does, and for a move given twice or on something the account does not hold.
#[pyfunction]
#[pyo3(signature = (account, moves, *, as_of))]
pub(crate) fn stress_margin_account(
    account: PyMarginAccount,
    moves: Vec<PyUnderlyingStress>,
    as_of: Timestamp,
) -> PyResult<PyMarginStress> {
    let moves: Vec<_> = moves.into_iter().map(|m| m.0).collect();
    helixrs::stress_margin_account(&account.0, &moves, as_of)
        .map(PyMarginStress)
        .map_err(value_err)
}

/// The cost of trading out of every position in the buckets named, at today's
/// prices, as a negative P&L. It is not part of the margin.
///
/// An option is sold at a volatility `vol_spread` lower, or bought back at one
/// that much higher. Raises `ValueError` as `portfolio_margin` does, and for an
/// assumption given twice, negative, with no depth, or on an underlying with no
/// bucket.
#[pyfunction]
#[pyo3(signature = (account, assumptions, *, as_of))]
pub(crate) fn closeout_cost(
    account: PyMarginAccount,
    assumptions: Vec<PyCloseoutAssumption>,
    as_of: Timestamp,
) -> PyResult<PyMarginStress> {
    let assumptions: Vec<_> = assumptions.into_iter().map(|a| a.0).collect();
    helixrs::closeout_cost(&account.0, &assumptions, as_of)
        .map(PyMarginStress)
        .map_err(value_err)
}
