//! Instrument handles and the vanilla swap constructor.

use crate::products::PyIsdaCdsConfig;
use helixrs::PricingRiskFactors;
use helixrs::products::ProductFamily;
use helixrs::products::swap_builder_on_index;
use helixrs::statics::conventions::AccrualCompounding;
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::{PyMarket, currency, err, legs, pickling, records};

/// A tradable instrument.
#[pyclass(name = "Instrument", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub struct PyInstrument {
    // A shared handle: booking an instrument, and reading it back off a
    // book, pass the handle rather than a copy of the instrument.
    pub(crate) inner: std::sync::Arc<helixrs::instruments::AnyInstrument>,
}

impl PyInstrument {
    fn map_fx(
        &self,
        apply: impl FnOnce(helixrs::FxOption) -> Result<helixrs::FxOption, helixrs::FxOptionError>,
    ) -> PyResult<Self> {
        let helixrs::AnyInstrument::FxOption(o) = &*self.inner else {
            return Err(PyValueError::new_err(format!(
                "this takes an FxOption, as products.fx_option builds one, not a {}",
                self.inner.product_name()
            )));
        };
        let option = apply(o.clone()).map_err(crate::value_err)?;
        Ok(crate::products::wrap(helixrs::AnyInstrument::FxOption(
            option,
        )))
    }

    pub(crate) fn configured(
        &self,
        config: Option<PyIsdaCdsConfig>,
    ) -> PyResult<std::borrow::Cow<'_, Self>> {
        let Some(cfg) = config else {
            return Ok(std::borrow::Cow::Borrowed(self));
        };
        let trade = match &*self.inner {
            helixrs::AnyInstrument::Cds(c) => c,
            helixrs::AnyInstrument::ConfiguredCds(c) => &c.trade,
            _ => {
                return Err(PyValueError::new_err(format!(
                    "cds_config takes a CreditDefaultSwap, as products.credit_default_swap builds one, not a {}",
                    self.inner.product_name()
                )));
            }
        };
        Ok(std::borrow::Cow::Owned(crate::products::wrap(
            trade.clone().with_cds_config(cfg.0),
        )))
    }
}
#[pymethods]
impl PyInstrument {
    /// Record a physical FX exercise or lapse on or after expiry.
    fn with_exercise_decision(&self, exercised: bool) -> PyResult<Self> {
        self.map_fx(|o| o.with_exercise_decision(exercised))
    }

    /// Continuous zero-rebate barrier. Supply one boundary or both, in quote
    /// per base. `action` is a `BarrierAction` or its spelling (`"knock_in"`,
    /// `"knock_out"`); `already_touched` records a touch observed before
    /// valuation.
    #[pyo3(signature=(*,action,lower=None,upper=None,already_touched=false))]
    fn with_fx_barrier(
        &self,
        action: crate::vocab::Named<helixrs::BarrierAction>,
        lower: Option<f64>,
        upper: Option<f64>,
        already_touched: bool,
    ) -> PyResult<Self> {
        let action = action.value();
        self.map_fx(|o| {
            o.with_fx_barrier(helixrs::FxBarrier {
                lower,
                upper,
                action,
                already_touched,
            })
        })
    }

    /// Use the 25-delta put, ATM and 25-delta call for vanna-volga pricing.
    fn with_vanna_volga(&self) -> PyResult<Self> {
        self.map_fx(helixrs::FxOption::with_vanna_volga)
    }

    /// `copy.copy`: An instrument never changes, so the copy is the same value under a second handle.
    fn __copy__(&self) -> Self {
        self.clone()
    }

    /// `copy.deepcopy`, as `copy.copy`: what this holds is shared immutable
    /// data, so there is nothing further down to copy.
    fn __deepcopy__(&self, _memo: &Bound<'_, PyAny>) -> Self {
        self.clone()
    }

    /// `pickle` support: the instrument as the core's saved state — its
    /// every term, its calendars by code — read back the same instrument.
    fn __reduce__<'py>(
        &self,
        py: Python<'py>,
    ) -> PyResult<(Py<PyAny>, (Bound<'py, pyo3::types::PyBytes>,))> {
        let rebuild = py.get_type::<Self>().getattr("_from_state")?.unbind();
        Ok((rebuild, (pickling::saved(py, &*self.inner)?,)))
    }

    /// The instrument `__reduce__` saved. Not a constructor a caller writes.
    #[staticmethod]
    fn _from_state(py: Python<'_>, state: &[u8]) -> PyResult<Self> {
        Ok(PyInstrument {
            inner: std::sync::Arc::new(pickling::read(py, state)?),
        })
    }

    /// Which product this is, as a `ProductKind`.
    fn product(&self) -> crate::products::PyProductKind {
        self.inner.product_kind().into()
    }

    pub(crate) fn __repr__(&self) -> String {
        use std::fmt::Write;
        let mut out = format!("Instrument({}", self.inner.product_name());
        if let Ok(needs) = helixrs::products::market_data_needs(&self.inner) {
            let _ = write!(out, ", discount({})", needs.discount);
        }
        // The span: the contract's own dates where it names them, else the
        // first accrual its legs carry, to the final payment.
        let dates = self.contract_dates();
        let first = dates.iter().map(|(_, d)| *d).min().or_else(|| {
            self.inner.legs().and_then(|legs| {
                legs.iter()
                    .flat_map(|leg| leg.coupons().iter())
                    .filter_map(helixrs::AnyCoupon::accrual_start)
                    .min()
            })
        });
        let last = dates
            .iter()
            .map(|(_, d)| *d)
            .max()
            .max(self.inner.final_payment_date());
        match (first, last) {
            (Some(a), Some(b)) if a != b => {
                let _ = write!(out, ", {a} → {b}");
            }
            (Some(a), _) => {
                let _ = write!(out, ", {a}");
            }
            (None, Some(b)) => {
                let _ = write!(out, ", → {b}");
            }
            (None, None) => {}
        }
        out.push(')');
        out
    }

    /// Which model prices this instrument, for the products that choose
    /// one: a European swaption's `SwaptionEngine` or a bond option's
    /// `BondOptionEngine`. `None` for every other
    /// product, which prices one way.
    fn engine(&self, py: Python<'_>) -> PyResult<Option<Py<PyAny>>> {
        use helixrs::instruments::AnyInstrument;
        Ok(match &*self.inner {
            AnyInstrument::EuropeanSwaption(s) => Some(
                crate::products::PySwaptionEngine::from(s.engine)
                    .into_pyobject(py)?
                    .into_any()
                    .unbind(),
            ),
            AnyInstrument::BondOption(o) => Some(
                crate::products::PyBondOptionEngine::from(o.engine)
                    .into_pyobject(py)?
                    .into_any()
                    .unbind(),
            ),
            _ => None,
        })
    }

    /// The instrument an option is written on, as an instrument of its own:
    /// a European swaption's swap, a bond option's bond. `None` for a product
    /// with no underlying.
    fn underlying(&self) -> Option<PyInstrument> {
        use helixrs::instruments::AnyInstrument;
        let inner = match &*self.inner {
            // The widening lives on `SwaptionUnderlying`, which is where the
            // compiler still makes a new arm compulsory.
            AnyInstrument::EuropeanSwaption(s) => s.underlying.as_instrument(),
            AnyInstrument::BondOption(o) => AnyInstrument::Callable(Box::new(o.bond.clone())),
            _ => return None,
        };
        Some(PyInstrument {
            inner: std::sync::Arc::new(inner),
        })
    }

    /// The market data this instrument needs, as identifiers only.
    ///
    /// A list of `(kind, key)` pairs of strings, the rows `MarketContext.contents()`
    /// lists once the market holds them — no numbers, because a declaration
    /// carries none. Pairs and not a mapping, because a kind can repeat: a
    /// product projecting off a basket of indices declares one
    /// `projection_basket` row per index, and a mapping would keep the last.
    /// `dict(needs)` is the reading for a product whose kinds are each
    /// declared once. Every value is the identifier's **canonical** spelling, the one
    /// the vocabulary parses back to the same identifier — never debug
    /// formatting, which nothing round-trips.
    pub(crate) fn market_data_needs(&self) -> PyResult<Vec<(String, String)>> {
        Ok(helixrs::products::market_data_needs(&self.inner)
            .map_err(err)?
            .needs())
    }

    /// The published fixings a valuation on `valuation` will read, as
    /// `(index, date)` pairs.
    ///
    /// A query over the instrument's own resets, not a valuation: it takes no
    /// market, and the date decides only which resets are already past —
    /// those are the ones a fixings store must hold, and the only ones
    /// reported, because a reset still to come is projected off a curve.
    /// Every index spelling is the canonical store key, so a reported pair
    /// goes straight into `MarketContext.with_fixings` unretyped. An instrument with
    /// no floating reset reports an empty list.
    fn fixings_needed(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] valuation: Date,
    ) -> Vec<(String, Date)> {
        self.inner.fixings_needed(valuation)
    }

    /// The contract dates this instrument resolved to, as `(name, date)` pairs.
    ///
    /// These are exactly the dates a **stated** constructor takes, so a product
    /// built through the derived form can be read back and rebuilt through the
    /// stated one — which is what makes the two forms checkable against each
    /// other rather than merely both present.
    ///
    /// Empty for a product with no stated form: the listing names what a caller
    /// could state, not every date a product holds. `final_payment_date` remains
    /// the accessor for a calibration pillar.
    fn contract_dates(&self) -> Vec<(String, Date)> {
        self.inner
            .contract_dates()
            .into_iter()
            .map(|(name, date)| (name.to_owned(), date))
            .collect()
    }

    /// What this product's valuation resolved to on `market`: a bond option
    /// (yield-vol engine), a bond future option, an FX option, a CDS or a
    /// credit-linked swap, each as its own diagnostics class. Any other
    /// product raises `ValueError` naming `diagnostics`.
    #[pyo3(signature=(market,*,cds_config=None))]
    fn diagnostics(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        cds_config: Option<PyIsdaCdsConfig>,
    ) -> PyResult<Py<PyAny>> {
        crate::products::diagnostics(py, &*self.configured(cds_config)?, market)
    }

    /// This rate future with its convexity modelled under Hull-White on the
    /// market's parameters for its currency, rather than stated — a term
    /// contract by the Hull-White convexity bias, a compounded overnight one in
    /// arrears from its first unprinted day, an averaged one print by print.
    /// Any other product raises `ValueError` naming it.
    fn with_hull_white_convexity(&self) -> PyResult<Self> {
        let inner = (*self.inner).clone().with_hull_white_convexity();
        inner
            .map(|inner| Self {
                inner: std::sync::Arc::new(inner),
            })
            .map_err(|e| PyValueError::new_err(e.to_string()))
    }

    /// The date of the instrument's final payment — the pillar a calibration
    /// calibration instrument on it belongs to — or `None` for a product no ladder is built
    /// from.
    pub(crate) fn final_payment_date(&self) -> Option<Date> {
        self.inner.final_payment_date()
    }

    /// The latest date the instrument reads: the latest of its payment dates
    /// and of its IBOR coupons' fixing-window ends. `None` for a
    /// product with no legs.
    fn latest_relevant_date(&self) -> Option<Date> {
        self.inner.latest_relevant_date()
    }

    /// The instrument's legs, in the order it declares them, or `None` for a
    /// product that carries no coupon schedule.
    ///
    /// Each carries the discount key this instrument declares, so a leg taken
    /// out of an instrument values on the same curve it valued on inside it.
    /// Two legs the instrument declares that a caller sums therefore come to
    /// the instrument's own present value.
    ///
    /// A cross-currency swap's legs are on the sides the trade has them, each
    /// discounted on its own currency's collateral, so each values to its
    /// `leg_npvs` row in its own currency. A resetting leg comes back for its
    /// schedule and refuses to be valued: its notionals are forward FX.
    fn legs(&self) -> PyResult<Option<Vec<legs::PyLeg>>> {
        // A cross-currency swap's legs are held receive-oriented, each on its
        // own currency's collateral; hand them out as the trade has them. A
        // resetting leg's notionals are forward FX, which no coupon carries,
        // so it comes back for its schedule and refuses to be valued.
        if let helixrs::AnyInstrument::CrossCurrency(swap) = &*self.inner {
            let side = |leg: &helixrs::CrossCurrencyLeg, direction| {
                let coupons = if direction == helixrs::Direction::Pay {
                    leg.coupons.clone().flipped()
                } else {
                    leg.coupons.clone()
                };
                if swap.resetting_leg == Some(direction) {
                    legs::wrap_unvalued(&coupons, leg.collateral.clone(), RESETTING_LEG)
                } else {
                    legs::wrap(&coupons, leg.collateral.clone())
                }
            };
            return Ok(Some(vec![
                side(&swap.pay, helixrs::Direction::Pay),
                side(&swap.recv, helixrs::Direction::Receive),
            ]));
        }
        let Some(legs) = self.inner.legs() else {
            return Ok(None);
        };
        let discount = self.inner.risk_factors().map_err(err)?.discount.clone();
        Ok(Some(
            legs.into_iter()
                .map(|leg| legs::wrap(leg, discount.clone()))
                .collect(),
        ))
    }

    /// Co-terminal ATM or delta-gamma matched calibration swaptions.
    #[pyo3(signature=(market,*,method=crate::vocab::Named::parsed("naive")))]
    fn swaption_basket(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        method: crate::vocab::Named<helixrs::BasketMethod>,
    ) -> PyResult<records::PyRecords> {
        let core = &market.inner;
        let method = method.value();
        let rows = py
            .detach(|| self.inner.swaption_basket(core, method))
            .map_err(err)?;
        Ok(records::PyRecords::new(rows))
    }

    /// Signed leg PV, BPS and BPS-based fair spreads in input order.
    #[pyo3(signature=(market,*,reprice=false))]
    fn float_float_report(&self, market: &PyMarket, reprice: bool) -> PyResult<records::PyRecords> {
        self.inner
            .float_float_report(&market.inner, reprice)
            .map(records::PyRecords::new)
            .map_err(err)
    }

    /// Settlement, outstanding principal and adjacent payments on a trade date.
    fn bond_status(
        &self,
        #[pyo3(from_py_with=crate::dates_arg::date)] trade_date: jiff::civil::Date,
    ) -> PyResult<records::PyRecords> {
        self.inner
            .bond_status(trade_date)
            .map(records::PyRecords::new)
            .map_err(crate::value_err)
    }

    /// Bond clean price, dirty price and accrued per 100 outstanding.
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature=(market,settlement,*,clean_price=None,yield_=None,yield_convention=crate::vocab::Named::parsed("default"),day_count=None))]
    fn bond_settlement(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
        clean_price: Option<f64>,
        yield_: Option<f64>,
        yield_convention: crate::vocab::Named<helixrs::YieldQuoteConvention>,
        day_count: Option<crate::calendars::DayCount>,
    ) -> PyResult<records::PyRecords> {
        let basis = crate::stores::parse_yield_basis(
            yield_convention,
            helixrs::Frequency::Annual,
            day_count,
        )?;
        let core = &market.inner;
        let readings = py
            .detach(|| {
                self.inner
                    .bond_settlement(core, settlement, basis, clean_price, yield_)
            })
            .map_err(err)?;
        Ok(records::PyRecords::new(readings))
    }

    /// CMS bond clean price, dirty price and accrued per 100 outstanding.
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature=(market,settlement,*,clean_price=None,yield_=None,yield_convention=crate::vocab::Named::parsed("default"),day_count=None))]
    fn cms_bond_settlement(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
        clean_price: Option<f64>,
        yield_: Option<f64>,
        yield_convention: crate::vocab::Named<helixrs::YieldQuoteConvention>,
        day_count: Option<crate::calendars::DayCount>,
    ) -> PyResult<records::PyRecords> {
        let basis = crate::stores::parse_yield_basis(
            yield_convention,
            helixrs::Frequency::Annual,
            day_count,
        )?;
        let core = &market.inner;
        let readings = py
            .detach(|| {
                self.inner
                    .cms_bond_settlement(core, settlement, basis, clean_price, yield_)
            })
            .map_err(err)?;
        Ok(records::PyRecords::new(readings))
    }

    /// Central difference of settled PV per unit of a symmetric market shock.
    /// Pass the two shocked markets and the positive half-width.
    fn settlement_delta(
        &self,
        py: Python<'_>,
        down: &PyMarket,
        up: &PyMarket,
        step: f64,
    ) -> PyResult<f64> {
        let (d, u) = (&down.inner, &up.inner);
        py.detach(|| self.inner.settlement_delta(d, u, step))
            .map_err(err)
    }

    /// The instrument's present value against `market`.
    ///
    /// The core's `AnyInstrument::npv` — the passive instantiation of the same
    /// seam a book values through — with the interpreter lock released for the
    /// duration, as `Book.npv` releases it.
    #[pyo3(name="npv",signature=(market,currency=None,*,cds_config=None))]
    fn py_npv(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        currency: Option<&str>,
        cds_config: Option<PyIsdaCdsConfig>,
    ) -> PyResult<f64> {
        self.configured(cds_config)?.npv(py, market, currency)
    }

    /// The par rate — the fixed rate, coupon or forward that values the
    /// instrument at zero.
    #[pyo3(name="par_rate",signature=(market,*,cds_config=None))]
    fn py_par_rate(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        cds_config: Option<PyIsdaCdsConfig>,
    ) -> PyResult<f64> {
        self.configured(cds_config)?.par_rate(py, market)
    }

    /// Solve the callable swap's fixed coupon and cancellation strike together.
    /// Return one row with decimal rate, currency residual, slope per unit
    /// rate, lower and upper bracket endpoints and iteration count. Repricing
    /// must be within 1e-10 times notional. Regular roots support first-order
    /// implicit risk. Flat roots and inconsistent one-sided slopes at exercise
    /// switches raise SolveError. Use par_rate for just the rate. par_spread
    /// is unsupported because the cancellation spread rule is unspecified.
    pub(crate) fn callable_fair_rate(
        &self,
        py: Python<'_>,
        market: &PyMarket,
    ) -> PyResult<records::PyRecords> {
        let (product, core) = (&self.inner, &market.inner);
        let records = py
            .detach(|| product.callable_fair_rate(core))
            .map_err(err)?;
        Ok(records::PyRecords::new(records))
    }

    /// When a Bermudan swaption, or a callable swap's cancellation right, is
    /// first exercised, one row per exercise date. Probabilities are
    /// undiscounted, under the model's risk-neutral measure, and
    /// first_exercise_probability sums with never_exercised_probability to one.
    /// conditional_probability is nan where nothing survives or no decision is
    /// open. digital_value is the present value of one unit paid on first
    /// exercise. exercised_by is the deciding side. steps is the total number
    /// of lattice steps, by default the grid the price uses.
    #[pyo3(signature=(market,*,steps=None))]
    fn exercise_probabilities(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        steps: Option<u32>,
    ) -> PyResult<records::PyRecords> {
        let (product, core) = (&self.inner, &market.inner);
        let records = py
            .detach(|| product.exercise_probabilities(core, steps))
            .map_err(err)?;
        Ok(records::PyRecords::new(records))
    }

    /// The decimal short rates at which a Bermudan swaption, or a callable
    /// swap's cancellation right, is exercised, one row per date and interval.
    /// region is none, all, above, below, between or disconnected. A bound is
    /// nan where the interval runs off the lattice. Bounds are exercising
    /// nodes, within one rate_step of the critical rate.
    #[pyo3(signature=(market,*,steps=None))]
    fn exercise_boundaries(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        steps: Option<u32>,
    ) -> PyResult<records::PyRecords> {
        let (product, core) = (&self.inner, &market.inner);
        let records = py
            .detach(|| product.exercise_boundaries(core, steps))
            .map_err(err)?;
        Ok(records::PyRecords::new(records))
    }

    /// The par spread — the margin over the floating side that values the
    /// instrument at zero, where the product defines one.
    #[pyo3(name="par_spread",signature=(market,*,cds_config=None))]
    fn py_par_spread(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        cds_config: Option<PyIsdaCdsConfig>,
    ) -> PyResult<f64> {
        self.configured(cds_config)?.par_spread(py, market)
    }

    /// The instrument's cashflow schedule against `market`, as named parallel
    /// columns.
    ///
    /// One row per coupon, over the instrument's legs in the order it declares
    /// them. It takes a **market**, not a curve: the projected rate, the
    /// pay-date discount factor and the present value are priced quantities,
    /// and which curve fills which role is the market's to resolve. The same
    /// lift-view-resolve seam `npv` walks, with the interpreter lock released
    /// for the duration.
    ///
    /// A product carrying no leg raises rather than returning an empty table,
    /// which would be indistinguishable from a schedule whose coupons have all
    /// paid.
    pub(crate) fn cashflow_records(
        &self,
        py: Python<'_>,
        market: &PyMarket,
    ) -> PyResult<records::PyRecords> {
        let (product, core) = (&self.inner, &market.inner);
        let records = py.detach(|| product.cashflow_records(core)).map_err(err)?;
        Ok(records::PyRecords::new(records))
    }

    /// Unpaid caplets or floorlets in payment order, with ISO fixing dates.
    /// Delta and gamma hold volatility fixed. All sensitivities include
    /// discounted accrual and notional and use unit moves in decimal inputs.
    pub(crate) fn optionlet_greeks(
        &self,
        py: Python<'_>,
        market: &PyMarket,
    ) -> PyResult<Vec<Py<pyo3::types::PyDict>>> {
        let helixrs::AnyInstrument::InterestRateCapFloor(cap) = self.inner.as_ref() else {
            return Err(PyValueError::new_err(format!(
                "optionlet_greeks takes an InterestRateCapFloor, as products.interest_rate_cap_floor builds one, not a {}",
                self.inner.product_name()
            )));
        };
        let core = &market.inner;
        let rows = py
            .detach(|| {
                let inputs = core.lift::<f64>();
                let view = core.view(&inputs)?;
                let factors = cap.risk_factors()?;
                cap.optionlet_greeks(&view.resolve(&factors)?)
            })
            .map_err(err)?;
        rows.into_iter()
            .map(|r| {
                let row = pyo3::types::PyDict::new(py);
                row.set_item("fixing", r.fixing.to_string())?;
                for (key, x) in [
                    ("forward", r.forward),
                    ("weight", r.weight),
                    ("vol", r.vol),
                    ("price", r.price),
                    ("delta", r.delta),
                    ("gamma", r.gamma),
                    ("vega", r.vega),
                ] {
                    row.set_item(key, x)?;
                }
                Ok(row.unbind())
            })
            .collect()
    }

    /// Grid prices for equity and exchange options. Exercise and monitoring
    /// dates are optional. Reference is a signed premium in the same currency.
    #[pyo3(signature=(market, intervals, *, exercise=None, monitor=None, reference=None))]
    pub(crate) fn grid_prices(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        intervals: Vec<u32>,
        exercise: Option<Vec<Date>>,
        monitor: Option<Vec<Date>>,
        reference: Option<f64>,
    ) -> PyResult<Vec<Py<pyo3::types::PyDict>>> {
        let (instrument, core) = (&self.inner, &market.inner);
        let rows = py
            .detach(|| {
                instrument.grid_prices(
                    core,
                    &intervals,
                    exercise.as_deref().unwrap_or_default(),
                    monitor.as_deref().unwrap_or_default(),
                    reference,
                )
            })
            .map_err(err)?;
        rows.into_iter()
            .map(|r| {
                let row = pyo3::types::PyDict::new(py);
                row.set_item("intervals", r.intervals)?;
                row.set_item("price", r.price)?;
                row.set_item("warning", r.warning)?;
                row.set_item("error", r.error)?;
                row.set_item("order", r.order)?;
                Ok(row.unbind())
            })
            .collect()
    }

    /// The one flat volatility under which this option or straddle, priced at
    /// it, is worth `premium` — or, with none given, its own value against
    /// `market`. A European barrier with selectable solver bounds, an FX option,
    /// a cap or floor, a surface-engine European swaption, or an FX or swaption straddle.
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature = (market, premium = None, *, min_vol=1e-7,max_vol=4.0,accuracy=1e-8,max_evaluations=100))]
    pub(crate) fn implied_vol(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        premium: Option<f64>,
        min_vol: f64,
        max_vol: f64,
        accuracy: f64,
        max_evaluations: usize,
    ) -> PyResult<f64> {
        if matches!(self.inner.as_ref(),helixrs::AnyInstrument::EquityOption(o) if o.barrier.is_some())
            || (min_vol, max_vol, accuracy, max_evaluations) != (1e-7, 4., 1e-8, 100)
        {
            let (option, m) = (&self.inner, &market.inner);
            return py
                .detach(|| {
                    option.barrier_implied_vol(
                        m,
                        premium,
                        min_vol,
                        max_vol,
                        accuracy,
                        max_evaluations,
                    )
                })
                .map_err(err);
        }
        let (instrument, core) = (&self.inner, &market.inner);
        py.detach(|| instrument.implied_vol(core, premium))
            .map_err(err)
    }

    /// The currency `npv` is in: a cash-settled forward's settlement
    /// currency, a cross-currency swap's quoted leg's whichever side is paid.
    fn npv_currency(&self) -> String {
        self.inner.currency().code().to_owned()
    }

    /// A cross-currency swap's value by leg against `market`, pay leg first:
    /// `side, ccy, npv_local, npv_ccy, npv, pnl_ccy, npv_pnl` — each leg in its
    /// own currency, in `npv_ccy` and in `reporting_currency` (default `npv_ccy`), each
    /// value column summing to the swap's value in that currency.
    #[pyo3(signature = (market, reporting_currency = None))]
    fn leg_npvs(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        reporting_currency: Option<&str>,
    ) -> PyResult<records::PyRecords> {
        let pnl = reporting_currency.map(currency).transpose()?;
        let (product, core) = (&self.inner, &market.inner);
        let records = py.detach(|| product.leg_npvs(core, pnl)).map_err(err)?;
        Ok(records::PyRecords::new(records))
    }
}

/// Builds a fixed-versus-floating interest-rate swap on `index`'s registered
/// conventions.
///
/// Calendar, frequency, roll, business-day convention, day counts, and payment
/// lag are resolved from the template registry for the index — the same source
/// the Rust surface uses, restated nowhere — so the nominally identical trade
/// books identical cashflows from either surface. An overnight index builds an
/// overnight swap; a term index a vanilla IBOR swap. An index the registry does
/// not know raises, naming the registered indices.
///
/// `accrual_compounding` says how an overnight leg turns its daily prints into a
/// coupon rate: `"compounded"` for `(Π(1 + rᵢ·τᵢ) − 1)/Στ`, the SOFR and ESTR
/// convention, or `"averaged"` for `Σ(rᵢ·τᵢ)/Στ`, the Fed Funds one. `None`
/// takes the index's registered template at its word, which is what a caller
/// booking a standard trade wants. Continuous accrual is refused: no market
/// quotes an overnight leg that way. A term index has no strip to accumulate,
/// so naming one here is refused rather than ignored.
///
/// `side` is `"payer"`, which pays fixed, or `"receiver"`, which receives it
/// — a `Side` or its spelling, the vocabulary `ProductBuilder.with_side`
/// takes — and must be stated: there is no default. The `notional` is taken as signed, so
/// a negative notional flips every flow — the other side of the same trade —
/// rather than being refused.
#[pyfunction]
#[pyo3(signature = (currency, effective, termination, *, fixed_rate, index, notional, side=None, accrual_compounding=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn vanilla_swap(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] effective: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] termination: Date,
    fixed_rate: f64,
    index: &str,
    notional: f64,
    side: Option<crate::vocab::Named<helixrs::Side>>,
    accrual_compounding: Option<crate::vocab::Named<AccrualCompounding>>,
) -> PyResult<PyInstrument> {
    let pays_fixed = crate::vocab::stated_side(side, "vanilla_swap")? == helixrs::Side::Payer;
    let ccy = crate::currency(currency)?;
    let builder = swap_builder_on_index(effective, termination, index).map_err(err)?;
    // The registry owns the trade's currency. A caller naming a different one
    // has the wrong index, and booking it silently would hide the mismatch.
    if builder.currency() != ccy {
        return Err(PyValueError::new_err(format!(
            "{index} is a {} index, not {currency}",
            builder.currency().code()
        )));
    }
    swap_from_builder(
        builder,
        index,
        notional,
        fixed_rate,
        pays_fixed,
        accrual_compounding,
    )
}

/// The swap tail both the code-keyed `vanilla_swap` and `Template.vanilla_swap`
/// forward to: the terms, the accrual-compounding override and its two refusals, the
/// side, and the build.
///
/// Extracted rather than duplicated so the two constructor paths cannot compute
/// different products, as a family reachable two ways must not.
pub(crate) fn swap_from_builder(
    builder: helixrs::ProductBuilder,
    index: &str,
    notional: f64,
    fixed_rate: f64,
    pays_fixed: bool,
    accrual_compounding: Option<crate::vocab::Named<AccrualCompounding>>,
) -> PyResult<PyInstrument> {
    let mut builder = builder.with_notional(notional).with_fixed_rate(fixed_rate);
    if let Some(spelling) = accrual_compounding {
        if builder.family() != ProductFamily::OvernightIndexedSwap {
            return Err(PyValueError::new_err(format!(
                "{index} is a term index: its coupon fixes once, so there is no \
                 daily strip to accumulate. Drop `accrual_compounding`."
            )));
        }
        // The error type lives in a crate-private module, so it is never
        // named here — only rendered. Its message already lists every accepted
        // spelling, which is the half a caller needs.
        let parsed = spelling.value();
        if parsed == AccrualCompounding::Continuous {
            return Err(PyValueError::new_err(
                "an overnight leg cannot accrue continuously: no market quotes \
                 that accumulation. Use \"compounded\" or \"averaged\".",
            ));
        }
        builder = builder.with_accumulation(parsed);
    }
    if pays_fixed {
        builder = builder.with_side(helixrs::Side::Payer);
    }
    Ok(crate::products::wrap(builder.build().map_err(err)?))
}

/// Why a cross-currency swap's resetting leg refuses to be valued alone.
const RESETTING_LEG: &str = "this cross-currency leg's notional resets on forward FX, which its \
coupons do not carry, so it cannot be valued alone; read its value from Instrument.leg_npvs";

impl PyInstrument {
    pub(crate) fn npv(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        currency: Option<&str>,
    ) -> PyResult<f64> {
        let (product, core) = (&self.inner, &market.inner);
        match currency.map(crate::currency).transpose()? {
            None => py.detach(|| product.npv(core)).map_err(err),
            Some(ccy) => py.detach(|| product.npv_in(core, ccy)).map_err(err),
        }
    }
    pub(crate) fn par_rate(&self, py: Python<'_>, market: &PyMarket) -> PyResult<f64> {
        let (product, core) = (&self.inner, &market.inner);
        py.detach(|| product.par_rate(core)).map_err(err)
    }
    pub(crate) fn par_spread(&self, py: Python<'_>, market: &PyMarket) -> PyResult<f64> {
        let (product, core) = (&self.inner, &market.inner);
        py.detach(|| product.par_spread(core)).map_err(err)
    }
}
