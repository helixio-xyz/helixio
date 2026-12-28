//! Equity options, baskets and total return swaps.

use super::wrap;
use crate::stores::PyFixedRateBond;
use crate::vocab::Named;
use crate::{PyInstrument, value_err};
use helixrs::BondTotalReturnSwap;
use helixrs::instruments::AnyInstrument;
use helixrs::statics::indices::{AnyIndex, registry as indices};
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// One constituent of a bond basket: `{"bond", "weight", "initial_price"}`
/// with an optional `"repo_key"` and `"issuer"`.
pub(crate) struct PyConstituentInput {
    pub bond: PyFixedRateBond,
    pub weight: f64,
    pub initial_price: f64,
    pub repo_key: Option<String>,
    pub issuer: Option<String>,
}

impl<'py> FromPyObject<'_, 'py> for PyConstituentInput {
    type Error = PyErr;

    fn extract(row: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        let row = crate::named_records::Record::of(
            &row,
            "a basket constituent",
            &["bond", "weight", "initial_price"],
            &["repo_key", "issuer"],
        )?;
        Ok(Self {
            bond: row.field("bond", |v| v.extract().map_err(PyErr::from))?,
            weight: row.field("weight", |v| v.extract())?,
            initial_price: row.field("initial_price", |v| v.extract())?,
            repo_key: row.optional("repo_key", |v| v.extract())?,
            issuer: row.optional("issuer", |v| v.extract())?,
        })
    }
}

/// One constituent of an equity basket: `{"equity", "quantity",
/// "initial_price"}`.
pub(crate) struct PyEquityRow(pub String, pub f64, pub f64);

impl<'py> FromPyObject<'_, 'py> for PyEquityRow {
    type Error = PyErr;

    fn extract(row: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        let row = crate::named_records::Record::of(
            &row,
            "an equity basket constituent",
            &["equity", "quantity", "initial_price"],
            &[],
        )?;
        Ok(Self(
            row.field("equity", |v| v.extract())?,
            row.field("quantity", |v| v.extract())?,
            row.field("initial_price", |v| v.extract())?,
        ))
    }
}

/// A total return swap on `quantity` shares of the equity `equity` from
/// `initial_price` per share, resetting on `reset_schedule`. It is valued on
/// the period under way, return and funding accrued from its start to the
/// valuation date, off the market's quoted spot
/// (`MarketContext.with_equity_spot`), with dividends from the `DIV-<name>`
/// fixings, of which the return pays `dividend_payout_ratio`. The funding
/// terms are `bond_total_return_swap`'s; `accrual_compounding`
/// (`"Compounded"` or `"Simple"`) instead accumulates an overnight
/// `funding_index`'s daily prints over the period, `funding_lookback`
/// business days back.
#[pyfunction]
#[pyo3(signature = (equity, currency, *, quantity, initial_price, reset_schedule, side=Named::parsed("receiver"), funding_margin=None, funding_index=None, funding_gearing=None, funding_notional=None, funding_rate=None, dividend_payout_ratio=1.0, accrual_compounding=None, funding_lookback=0))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn equity_total_return_swap(
    equity: &str,
    currency: &str,
    quantity: f64,
    initial_price: f64,
    #[pyo3(from_py_with = crate::dates_arg::dates)] reset_schedule: Vec<Date>,
    side: Named<helixrs::TotalReturnSide>,
    funding_margin: Option<f64>,
    funding_index: Option<String>,
    funding_gearing: Option<f64>,
    funding_notional: Option<f64>,
    funding_rate: Option<f64>,
    dividend_payout_ratio: f64,
    accrual_compounding: Option<Named<helixrs::AccrualCompounding>>,
    funding_lookback: u32,
) -> PyResult<PyInstrument> {
    let swap = helixrs::EquityTotalReturnSwap::new(
        equity,
        crate::currency(currency)?,
        quantity,
        initial_price,
        reset_schedule,
    )
    .and_then(|s| s.with_dividend_payout(dividend_payout_ratio))
    .map_err(value_err)?;
    with_equity_funding(
        swap,
        side.value(),
        funding_margin,
        funding_index,
        funding_gearing,
        funding_notional,
        funding_rate,
        accrual_compounding,
        funding_lookback,
    )
}

/// `equity_total_return_swap` on a basket of `{"equity", "quantity",
/// "initial_price"}` constituents, each read off its own quoted spot, `EQ-`
/// fixings and `DIV-` dividends; the funding notional defaults to
/// `Σ quantity · initial_price`.
/// Set require_settlement_fixings to require published prints in realized P&L.
/// Optional reset_price_indices name BOND-<name> clean prices in basket order.
/// Set require_settlement_fixings to require published observations for cash paid between closes.
#[pyfunction]
#[pyo3(signature = (constituents, currency, *, reset_schedule, side=Named::parsed("receiver"), funding_margin=None, funding_index=None, funding_gearing=None, funding_notional=None, funding_rate=None, dividend_payout_ratio=1.0, accrual_compounding=None, funding_lookback=0))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn equity_basket_total_return_swap(
    constituents: Vec<PyEquityRow>,
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::dates)] reset_schedule: Vec<Date>,
    side: Named<helixrs::TotalReturnSide>,
    funding_margin: Option<f64>,
    funding_index: Option<String>,
    funding_gearing: Option<f64>,
    funding_notional: Option<f64>,
    funding_rate: Option<f64>,
    dividend_payout_ratio: f64,
    accrual_compounding: Option<Named<helixrs::AccrualCompounding>>,
    funding_lookback: u32,
) -> PyResult<PyInstrument> {
    let swap = helixrs::EquityTotalReturnSwap::basket(
        constituents
            .into_iter()
            .map(|PyEquityRow(equity, quantity, initial_price)| (equity, quantity, initial_price))
            .collect(),
        crate::currency(currency)?,
        reset_schedule,
    )
    .and_then(|s| s.with_dividend_payout(dividend_payout_ratio))
    .map_err(value_err)?;
    with_equity_funding(
        swap,
        side.value(),
        funding_margin,
        funding_index,
        funding_gearing,
        funding_notional,
        funding_rate,
        accrual_compounding,
        funding_lookback,
    )
}

/// A European `kind` (`call` or `put`) on `quantity` shares of the equity
/// `equity`, struck at `strike` and expiring and paying on `expiry`: Black-Scholes
/// on the dividend-free forward, off the market's quoted spot
/// (`MarketContext.with_equity_spot`) and vol surface
/// (`MarketContext.with_equity_vols`). A negative quantity is short.
/// `barrier` and `barrier_kind` together add a single continuously monitored
/// barrier. A continuous dividend yield uses the analytic formula and dated
/// cash dividends use finite differences. The `rebate` is paid
/// per share by a knock-in that never knocks in (at expiry) or a knock-out on
/// the hit. `exercise="american"` values it exercisable on any day to expiry,
/// by Barone-Adesi–Whaley; a barrier option is European.
#[pyfunction]
#[pyo3(signature = (equity, currency, *, strike, expiry, kind, quantity=1.0, barrier=None, barrier_kind=None, rebate=0.0, exercise=Named::parsed("european"), dividend_yield=0.0, dividends=Vec::new(), grid=200))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn equity_option(
    equity: &str,
    currency: &str,
    strike: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    kind: Named<helixrs::models::analytic::OptionKind>,
    quantity: f64,
    barrier: Option<f64>,
    barrier_kind: Option<Named<helixrs::BarrierKind>>,
    rebate: f64,
    exercise: Named<helixrs::ExerciseStyle>,
    dividend_yield: f64,
    #[pyo3(from_py_with=crate::dates_arg::dated_values)] dividends: Vec<(Date, f64)>,
    grid: usize,
) -> PyResult<PyInstrument> {
    let mut option = helixrs::EquityOption::new(
        equity,
        crate::currency(currency)?,
        kind.value(),
        strike,
        expiry,
        quantity,
    )
    .map_err(value_err)?;
    match (barrier, barrier_kind) {
        (Some(level), Some(barrier_kind)) => {
            option = option
                .with_barrier(barrier_kind.value(), level, rebate)
                .map_err(value_err)?;
        }
        (None, None) if rebate == 0.0 => {}
        _ => {
            return Err(PyValueError::new_err(
                "equity_option takes barrier and barrier_kind together, and a rebate only with \
                 them",
            ));
        }
    }
    let exercise = exercise
        .value()
        .supported_by(
            "an equity option",
            &[
                helixrs::ExerciseStyle::European,
                helixrs::ExerciseStyle::American,
            ],
        )
        .map_err(value_err)?;
    if exercise == helixrs::ExerciseStyle::American {
        option = option.american().map_err(value_err)?;
    }
    if dividend_yield != 0. || !dividends.is_empty() || grid != 200 {
        option = option
            .with_barrier_carry(dividend_yield, dividends, grid)
            .map_err(value_err)?;
    }
    Ok(wrap(AnyInstrument::EquityOption(Box::new(option))))
}

/// Two options of one strategy booked as one product — a straddle, or a
/// strangle when the strikes differ: FX options on one pair or European
/// swaptions in one currency. Worth the options' sum; `Instrument.implied_vol`
/// quotes it on one flat vol, the way a straddle is quoted.
#[pyfunction]
pub(crate) fn straddle(first: &PyInstrument, second: &PyInstrument) -> PyResult<PyInstrument> {
    helixrs::Straddle::new((*first.inner).clone(), (*second.inner).clone())
        .map(|s| wrap(AnyInstrument::Straddle(Box::new(s))))
        .map_err(value_err)
}

/// The equity swaps' shared funding terms.
#[allow(clippy::too_many_arguments)]
fn with_equity_funding(
    swap: helixrs::EquityTotalReturnSwap,
    side: helixrs::TotalReturnSide,
    funding_margin: Option<f64>,
    funding_index: Option<String>,
    funding_gearing: Option<f64>,
    funding_notional: Option<f64>,
    funding_rate: Option<f64>,
    accrual_compounding: Option<Named<helixrs::AccrualCompounding>>,
    funding_lookback: u32,
) -> PyResult<PyInstrument> {
    let mut swap = swap.with_side(side);
    if let Some(accumulation) = accrual_compounding {
        // The overnight index's daily prints accumulated over the period, on
        // its own fixing calendar and day count.
        let code = funding_index.as_deref().unwrap_or_default();
        let (Some(AnyIndex::Overnight(index)), None) = (indices::lookup(code), funding_rate) else {
            return Err(PyValueError::new_err(
                "accrual_compounding accumulates an overnight funding_index's prints, \
                 so it takes one and no funding_rate",
            ));
        };
        swap = swap
            .with_overnight_funding(
                index.code(),
                funding_margin.unwrap_or(0.0),
                helixrs::instruments::financing::OvernightFunding {
                    accumulation: accumulation.value(),
                    conventions: helixrs::ObservationConventions {
                        lookback: funding_lookback,
                        ..helixrs::ObservationConventions::default()
                    },
                    calendar: index.fixing_calendar.name().to_string(),
                    index_day_count: index.day_count,
                },
            )
            .map_err(value_err)?;
        if let Some(gearing) = funding_gearing {
            swap.funding_gearing = gearing;
        }
        swap.funding_notional = funding_notional;
        return Ok(wrap(AnyInstrument::EquityTotalReturnSwap(Box::new(swap))));
    }
    if funding_lookback != 0 {
        return Err(PyValueError::new_err(
            "funding_lookback belongs to overnight funding: state accrual_compounding",
        ));
    }
    match funding_rate {
        Some(_)
            if funding_margin.is_some() || funding_gearing.is_some() || funding_index.is_some() =>
        {
            return Err(PyValueError::new_err(
                "equity_total_return_swap takes funding_rate or funding_margin/funding_gearing/\
                 funding_index, not both: a fixed rate is the zero-gearing leg at that rate",
            ));
        }
        Some(rate) => {
            swap.funding_margin = rate;
            swap.funding_gearing = 0.0;
        }
        None => {
            swap.funding_margin = funding_margin.unwrap_or(0.0);
            swap.funding_gearing = funding_gearing.unwrap_or(1.0);
            swap.funding_index = funding_index;
        }
    }
    swap.funding_notional = funding_notional;
    Ok(wrap(AnyInstrument::EquityTotalReturnSwap(Box::new(swap))))
}

/// A total return swap on a **basket** of bonds, replicated from its
/// constituents: `{"bond", "weight", "initial_price"}` rows, the weight a
/// face multiplier on `notional` and the price the contractual start per 100
/// face. A row's optional `"repo_key"` carries that bond on its own repo
/// curve (the market not holding that curve carries it on the package's),
/// and its optional `"issuer"` makes its return contingent on that issuer's
/// credit.
/// Otherwise as `bond_total_return_swap`.
/// `independent_amount` is cash collateral as a fraction of funding (0 to 1).
/// It affects only reported initial cash out and exposure.
/// For foreign funding set `funding_currency` and `fx_rate` (funding units per
/// bond currency unit). Reset and coupon FX use forwards or `fx_index` fixings.
#[pyfunction]
#[pyo3(signature = (constituents, *, notional, reset_schedule, repo_key=None, side=Named::parsed("receiver"), funding_margin=None, funding_index=None, funding_gearing=None, coupon_treatment=None, coupon_payment_gap=0, coupon_payment_calendar=None, reinvestment_horizon=None, reinvestment_rate=None, coupon_discounting=Named::parsed("repo"), funding_valuation=None, funding_discounting=Named::parsed("csa"), subproduct=Named::parsed("partially_funded"), haircut=None, independent_amount=0.0, funding_currency=None, fx_rate=None, fx_index=None, fx_settlement_days=0, fx_calendar=None, reset_price_indices=None, require_settlement_fixings=false))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn bond_basket_total_return_swap(
    constituents: Vec<PyConstituentInput>,
    notional: f64,
    #[pyo3(from_py_with = crate::dates_arg::dates)] reset_schedule: Vec<Date>,
    repo_key: Option<&str>,
    side: Named<helixrs::TotalReturnSide>,
    funding_margin: Option<f64>,
    funding_index: Option<&str>,
    funding_gearing: Option<f64>,
    coupon_treatment: Option<Named<helixrs::TrsCouponTreatment>>,
    coupon_payment_gap: u16,
    coupon_payment_calendar: Option<&str>,
    reinvestment_horizon: Option<Named<helixrs::ReinvestmentHorizon>>,
    reinvestment_rate: Option<f64>,
    coupon_discounting: Named<helixrs::CouponDiscounting>,
    funding_valuation: Option<Named<helixrs::FundingValuation>>,
    funding_discounting: Named<helixrs::FundingDiscounting>,
    subproduct: Named<helixrs::TrsFunding>,
    haircut: Option<f64>,
    independent_amount: f64,
    funding_currency: Option<&str>,
    fx_rate: Option<f64>,
    fx_index: Option<&str>,
    fx_settlement_days: u16,
    fx_calendar: Option<&str>,
    reset_price_indices: Option<Vec<String>>,
    require_settlement_fixings: bool,
) -> PyResult<PyInstrument> {
    let full = subproduct.value() == helixrs::TrsFunding::FullyFunded;
    if full
        && (funding_index.is_some()
            || funding_margin.is_some()
            || funding_gearing.is_some()
            || funding_valuation.is_some())
    {
        return Err(PyValueError::new_err("fully_funded has no financing leg"));
    }
    let coupon_treatment = coupon_treatment.unwrap_or_else(|| {
        if full {
            Named::parsed("paid")
        } else {
            Named::parsed("deferred")
        }
    });
    let repo_key = match repo_key {
        Some(key) => key,
        None if full
            && (coupon_treatment.value() != helixrs::TrsCouponTreatment::Reinvested
                || reinvestment_rate.is_some()) =>
        {
            ""
        }
        None => {
            return Err(PyValueError::new_err(
                "repo_key required for financing or repo reinvestment",
            ));
        }
    };
    let basket = bond_basket(constituents)?;
    let mut swap = BondTotalReturnSwap::on_basket(basket, notional, reset_schedule, repo_key)
        .map_err(value_err)?;
    if side.value() == helixrs::TotalReturnSide::Payer {
        swap = swap.paying_total_return();
    }
    if let Some(margin) = funding_margin {
        swap = swap.with_funding_margin(margin);
    }
    if let Some(index) = funding_index {
        swap = swap.with_funding_index(index);
    }
    if let Some(gearing) = funding_gearing {
        swap = swap.with_funding_gearing(gearing);
    }
    swap = super::financing::trs_currency(
        swap,
        funding_currency,
        fx_rate,
        fx_index,
        fx_settlement_days,
        fx_calendar,
    )?;
    swap = swap
        .with_trs_funding(subproduct.value(), haircut)
        .and_then(|swap| swap.with_independent_amount(independent_amount))
        .map_err(value_err)?;
    if let Some(indices) = reset_price_indices {
        swap = swap.with_reset_price_indices(indices).map_err(value_err)?;
    }
    if require_settlement_fixings {
        swap = swap.with_required_settlement_fixings().map_err(value_err)?;
    }
    super::financing::configure_trs(
        &mut swap,
        coupon_treatment,
        coupon_payment_gap,
        coupon_payment_calendar,
        reinvestment_horizon,
        reinvestment_rate,
        coupon_discounting,
        funding_valuation,
        funding_discounting,
    )?;
    Ok(wrap(AnyInstrument::BondTotalReturnSwap(Box::new(swap))))
}

fn bond_basket(constituents: Vec<PyConstituentInput>) -> PyResult<helixrs::BondBasket> {
    helixrs::BondBasket::new(
        constituents
            .into_iter()
            .map(|c| {
                Ok(helixrs::BasketConstituent {
                    bond: c.bond.inner,
                    weight: c.weight,
                    initial_price: c.initial_price,
                    repo_key: c.repo_key,
                    issuer: c.issuer.as_deref().map(crate::credit_id).transpose()?,
                })
            })
            .collect::<PyResult<Vec<_>>>()?,
    )
    .map_err(value_err)
}

pub(crate) struct PyBasketAsset(pub helixrs::BasketAsset);

impl<'py> FromPyObject<'_, 'py> for PyBasketAsset {
    type Error = PyErr;
    fn extract(row: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        let row = crate::named_records::Record::of(
            &row,
            "a basket asset",
            &["name", "currency", "weight", "volatility", "yield_rate"],
            &[],
        )?;
        Ok(Self(helixrs::BasketAsset {
            name: row.field("name", |v| v.extract())?,
            currency: row.field("currency", |v| crate::currency(&v.extract::<String>()?))?,
            weight: row.field("weight", |v| v.extract())?,
            volatility: row.field("volatility", |v| v.extract())?,
            yield_rate: row.field("yield_rate", |v| v.extract())?,
        }))
    }
}

/// One European option. All assets fix and cash settle at expiry (Act/365F).
/// Supply each name via with_equity_spot in payout currency per share or
/// foreign unit. Each asset row has name, currency, weight (units), volatility
/// (annual decimal) and yield_rate (continuous dividend or foreign rate).
/// No conversion. Correlations are a symmetric positive semidefinite matrix
/// of log-return correlations in row order, unit diagonal, entries in [-1,1].
/// Flat vols, yields and correlations are fixed at construction.
///
/// basket sums signed units without normalization and drops zero weights.
/// best_of and worst_of take extrema of weighted prices. spread subtracts
/// second from first. exchange is a zero-strike spread. correlation pays
/// the option on the second only if the weighted first exceeds trigger
/// (call) or falls below it (put). All except basket require positive units.
/// General sums, extrema and spreads use 16,384 fixed antithetic pairs.
/// Against quadrature, the two-asset regression tests allow 1.2% relative
/// error for calls and 3.5% for a spread put at correlation 0.999.
/// Sampling error can be larger for other inputs.
/// The exchange and correlation prices use joint lognormal formulas.
#[pyfunction]
#[pyo3(signature=(assets,currency,*,expiry,kind,strike,payoff,correlations,trigger=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn basket_option(
    assets: Vec<PyBasketAsset>,
    currency: &str,
    #[pyo3(from_py_with=crate::dates_arg::date)] expiry: Date,
    kind: Named<helixrs::OptionKind>,
    strike: f64,
    payoff: &str,
    correlations: Vec<Vec<f64>>,
    trigger: Option<f64>,
) -> PyResult<PyInstrument> {
    use helixrs::BasketPayoff;
    let payoff = match (payoff, trigger) {
        ("basket", None) => BasketPayoff::Basket,
        ("best_of", None) => BasketPayoff::BestOf,
        ("worst_of", None) => BasketPayoff::WorstOf,
        ("spread", None) => BasketPayoff::Spread,
        ("exchange", None) => BasketPayoff::Exchange,
        ("correlation", Some(t)) => BasketPayoff::Correlation(t),
        _ => {
            return Err(PyValueError::new_err(
                "expected basket, best_of, worst_of, spread, exchange or correlation (trigger required for correlation only)",
            ));
        }
    };
    let option = helixrs::BasketOption::new(
        helixrs::BasketTerms {
            currency: crate::currency(currency)?,
            expiry,
            kind: kind.value(),
            strike,
            payoff,
        },
        assets.into_iter().map(|a| a.0).collect(),
        &correlations,
    )
    .map_err(value_err)?;
    Ok(wrap(AnyInstrument::from(option)))
}
