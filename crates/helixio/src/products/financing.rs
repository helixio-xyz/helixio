//! Financing trades, repo conventions and money markets.

use super::{PyCallEntry, wrap};
use crate::stores::PyFixedRateBond;
use crate::vocab::Named;
use crate::{PyInstrument, PyMarket, err, parse_period, value_err};
use helixrs::instruments::AnyInstrument;
use helixrs::{BondForward, BondTotalReturnSwap, Callability, CouponDiscounting};
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// A forward on `notional` of `bond` at a `strike` quoted clean or dirty as
/// `strike_basis` says (a `PriceBasis` or its spelling; clean by default), financed on the repo curve under `repo_key`.
/// `coupon_discounting` is a `CouponDiscounting`: `Repo` (default) or `Csa`.
#[pyfunction]
#[pyo3(signature = (bond, *, notional, strike, forward_date, settlement_date, repo_key, position=Named::parsed("long"), strike_basis=Named::parsed("clean"), coupon_discounting=Named::parsed("repo")))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn bond_forward(
    bond: &PyFixedRateBond,
    notional: f64,
    strike: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] forward_date: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement_date: Date,
    repo_key: &str,
    position: Named<helixrs::Position>,
    strike_basis: Named<helixrs::PriceBasis>,
    coupon_discounting: Named<CouponDiscounting>,
) -> PyResult<PyInstrument> {
    let short = position.value() == helixrs::Position::Short;
    let mut forward = BondForward::new(
        bond.inner.clone(),
        notional,
        strike,
        forward_date,
        settlement_date,
        repo_key,
    )
    .map_err(value_err)?
    .with_coupon_discounting(coupon_discounting.value());
    if short {
        forward = forward.with_position(helixrs::Position::Short);
    }
    forward = forward.with_strike_basis(strike_basis.value());
    Ok(wrap(AnyInstrument::BondForward(Box::new(forward))))
}

/// What a repo draft states beyond its template and far date.
pub(crate) struct RepoDraft<'a> {
    pub(crate) start: Date,
    pub(crate) side: helixrs::RepoSide,
    pub(crate) valuation: Option<helixrs::RepoValuation>,
    pub(crate) include_security_leg: bool,
    pub(crate) collateral: &'a PyFixedRateBond,
    pub(crate) price: f64,
    pub(crate) rate: Option<f64>,
    pub(crate) spread: Option<f64>,
    pub(crate) face: Option<f64>,
    pub(crate) cash: Option<f64>,
    pub(crate) margin_ratio: f64,
    pub(crate) coupons: helixrs::CouponTreatment,
    pub(crate) repo_key: Option<&'a str>,
    pub(crate) isin: Option<&'a str>,
    pub(crate) repo_group: Option<&'a str>,
    pub(crate) margin_basis: Option<Named<helixrs::PriceBasis>>,
    pub(crate) interest_dates: Option<Vec<Date>>,
    pub(crate) fx_rate: Option<f64>,
}

/// The far date a draft's `end` states on `t`: a date, a tenor from `start` on
/// the template's calendar, or `None` for `"open"`.
pub(crate) fn far_date(
    t: &helixrs::statics::templates::repo::RepoTemplate,
    start: Date,
    end: &Bound<'_, PyAny>,
) -> PyResult<Option<Date>> {
    if let Ok(date) = end.extract::<Date>() {
        return Ok(Some(date));
    }
    if end.extract::<String>().is_ok_and(|e| e == "open") {
        return Ok(None);
    }
    Ok(Some(t.end_after(start, end.extract::<crate::Tenor>()?.0)))
}

/// The repo body both paths forward to.
pub(crate) fn repo_on(
    t: &helixrs::statics::templates::repo::RepoTemplate,
    d: RepoDraft<'_>,
    end: &Bound<'_, PyAny>,
) -> PyResult<PyInstrument> {
    use helixrs::{Repo, RepoRate, RepoTerms};
    let side = d.side;
    let treatment = d.coupons;
    let rate = match (d.rate, d.spread) {
        (Some(r), None) => RepoRate::Fixed(r),
        (None, Some(s)) => t.floating(s),
        _ => {
            return Err(PyValueError::new_err(
                "a repo takes exactly one of rate= (fixed) and spread= (floating)",
            ));
        }
    };
    let far = far_date(t, d.start, end)?;
    let open = far.is_none();
    if open && d.interest_dates.is_some() {
        return Err(PyValueError::new_err(
            "an open repo pays its interest when it ends, with no interim dates",
        ));
    }
    let end = match far {
        Some(date) => date,
        // A placeholder the open repo replaces with the next business day.
        None => t.end_after(d.start, parse_period("1D")?),
    };
    let mut terms =
        RepoTerms::from_template(t, side, d.start, end, rate, d.margin_ratio).map_err(value_err)?;
    if let Some(basis) = d.margin_basis {
        terms.margin_basis = basis.value();
    }
    let bond = d.collateral.inner.clone();
    let built = match (d.face, d.cash, d.fx_rate) {
        (Some(n), None, None) => Repo::new(terms, bond, helixrs::RepoAmount::Nominal(n), d.price),
        (None, Some(c), None) => Repo::new(terms, bond, helixrs::RepoAmount::Cash(c), d.price),
        (Some(n), None, Some(fx)) => {
            Repo::cross_currency(terms, bond, helixrs::RepoAmount::Nominal(n), d.price, fx)
        }
        (None, Some(c), Some(fx)) => {
            Repo::cross_currency(terms, bond, helixrs::RepoAmount::Cash(c), d.price, fx)
        }
        _ => {
            return Err(PyValueError::new_err(
                "a repo takes exactly one of face= and cash=",
            ));
        }
    }
    .map_err(value_err)?;
    let mut built = built.with_coupons(treatment);
    if d.valuation.is_some() || d.include_security_leg {
        built = built
            .with_valuation(d.valuation.unwrap_or_default(), d.include_security_leg)
            .map_err(value_err)?;
    }
    if let Some(dates) = d.interest_dates {
        built = built.with_interest_dates(dates).map_err(value_err)?;
    }
    built = match (d.repo_key, d.isin) {
        (Some(key), _) => built.financed_on(key),
        (None, Some(isin)) => built.financed_on_security(isin, d.repo_group),
        (None, None) => built,
    };
    if open {
        let held = helixrs::OpenRepo::new(built, t.calendar.name()).map_err(value_err)?;
        return Ok(wrap(AnyInstrument::OpenRepo(Box::new(held))));
    }
    Ok(wrap(AnyInstrument::Repo(Box::new(built))))
}

/// Replace the collateral of a classic repo without resizing the cash leg.
#[pyfunction]
#[pyo3(signature = (instrument, *, collateral, face, repo_key=None))]
pub(crate) fn substitute_repo_collateral(
    instrument: &PyInstrument,
    collateral: &PyFixedRateBond,
    face: f64,
    repo_key: Option<&str>,
) -> PyResult<PyInstrument> {
    helixrs::substitute_repo_collateral(&instrument.inner, collateral.inner.clone(), face, repo_key)
        .map(wrap)
        .map_err(value_err)
}

/// Mark each tri-party holding at its dirty price, before and after haircut.
#[pyfunction]
pub(crate) fn tri_party_allocation(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<crate::records::PyRecords> {
    py.detach(|| helixrs::tri_party_allocation(&instrument.inner, &market.inner))
        .map(crate::records::PyRecords::new)
        .map_err(err)
}

/// Replace the full tri-party basket while preserving the cash leg.
#[pyfunction]
pub(crate) fn reallocate_repo(
    instrument: &PyInstrument,
    allocation: Vec<(PyRef<'_, PyFixedRateBond>, f64, f64)>,
) -> PyResult<PyInstrument> {
    let held = allocation
        .into_iter()
        .map(|(bond, nominal, haircut)| helixrs::TriPartyAllocation {
            bond: bond.inner.clone(),
            face: nominal,
            haircut,
        })
        .collect();
    helixrs::reallocate_repo(&instrument.inner, held)
        .map(wrap)
        .map_err(value_err)
}

/// Compute a two-way cash call in funding currency. Positive transfers are receipts.
#[pyfunction]
#[pyo3(signature = (instrument, market, *, price=None, balance=0.0, pending=0.0, threshold=0.0, minimum_transfer=0.0))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn repo_margin_call(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    price: Option<f64>,
    balance: f64,
    pending: f64,
    threshold: f64,
    minimum_transfer: f64,
) -> PyResult<std::collections::BTreeMap<&'static str, f64>> {
    let vm = helixrs::RepoVariationMargin {
        balance,
        pending,
        threshold,
        minimum_transfer,
    };
    let call = py
        .detach(|| helixrs::repo_margin_call(&instrument.inner, &market.inner, price, vm))
        .map_err(err)?;
    Ok(std::collections::BTreeMap::from([
        ("target", call.target),
        ("transfer", call.transfer),
        ("projected_balance", call.projected_balance),
        ("residual", call.residual),
    ]))
}

/// Return a dated repo with the agreed business-day end. The original stays open.
#[pyfunction]
pub(crate) fn terminate_repo(
    instrument: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
) -> PyResult<PyInstrument> {
    helixrs::terminate_repo(&instrument.inner, end)
        .map(wrap)
        .map_err(value_err)
}

/// A repo's margin position against `market`: `exposure`, `collateral_value`
/// on the margin basis, `required`, `excess` (negative is a call) and
/// `haircut`. The collateral is priced off its curves, or at `price` per 100.
#[pyfunction]
#[pyo3(signature = (instrument, market, *, price=None))]
pub(crate) fn repo_margin(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    price: Option<f64>,
) -> PyResult<crate::named_results::PyRepoMargin> {
    py.detach(|| helixrs::repo_margin(&instrument.inner, &market.inner, price))
        .map(Into::into)
        .map_err(err)
}

/// The fixed decimal rate that zeros the repo's full package, including
/// retained coupons. Available on or before opening. The instrument's
/// `par_rate` quotes the cash leg alone.
#[pyfunction]
pub(crate) fn package_par_rate(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<f64> {
    py.detach(|| helixrs::package_par_rate(&instrument.inner, &market.inner))
        .map_err(err)
}

/// A repo's value with its collateral: the cash leg plus the bond received,
/// less the bond returned at its repo forward, less — classic — the coupons
/// manufactured back. A cross-currency repo's foreign bond is valued on its
/// own currency's curve and converted at spot.
#[pyfunction]
pub(crate) fn package_value(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<f64> {
    py.detach(|| helixrs::package_value(&instrument.inner, &market.inner))
        .map_err(err)
}

/// Each call schedule row as its callability, clean by
/// default.
pub(super) fn call_entries(schedule: Vec<PyCallEntry>) -> Vec<Callability> {
    use helixrs::{CallPrice, PriceBasis};
    schedule
        .into_iter()
        .map(|entry| {
            let (date, price, kind, basis) = match entry {
                PyCallEntry::Based(date, price, kind, basis) => (date, price, kind, basis.value()),
                PyCallEntry::Clean(date, price, kind) => (date, price, kind, PriceBasis::Clean),
            };
            let price = match basis {
                PriceBasis::Clean => CallPrice::Clean(price),
                PriceBasis::Dirty => CallPrice::Dirty(price),
            };
            Callability {
                date,
                price,
                kind: kind.value(),
            }
        })
        .collect()
}

/// The money-market trade inside `instrument`, and its credit where it is
/// credit-linked; any other product is refused, naming `entry_point`.
fn money_market_of(
    instrument: &PyInstrument,
    entry_point: &str,
) -> PyResult<(helixrs::MoneyMarket, Option<helixrs::CreditCurveId>)> {
    match &*instrument.inner {
        AnyInstrument::MoneyMarket(m) => Ok(((**m).clone(), None)),
        AnyInstrument::CreditLinkedMoneyMarket(c) => {
            Ok((c.money_market.clone(), Some(c.credit.clone())))
        }
        _ => Err(PyValueError::new_err(format!(
            "{entry_point} takes a money-market trade"
        ))),
    }
}

/// A `money_market` trade with a `schedule` of rows `{"date", "price",
/// "kind"}`, `kind` a `"call"` or a `"put"`, each with an optional `"basis"`
/// of `"clean"` or `"dirty"`: the borrower may
/// prepay on a call, the lender demand repayment on a put, at `price` per 100
/// of the principal then outstanding, plus the interest accrued for a clean
/// price — valued on the currency's Hull-White lattice, exercised as
/// `callable_bond` reads `exercise`. `reference` values it on that credit, as a
/// credit-linked trade passed in already is. A floating trade exercises on
/// its interest dates alone, Bermudan.
#[pyfunction]
#[pyo3(signature = (money_market, schedule, reference=None, *, exercise=Named::parsed("bermudan")))]
pub(crate) fn callable_money_market(
    money_market: &PyInstrument,
    schedule: Vec<PyCallEntry>,
    reference: Option<&str>,
    exercise: Named<helixrs::ExerciseStyle>,
) -> PyResult<PyInstrument> {
    let (trade, linked) = money_market_of(money_market, "callable_money_market")?;
    let reference = match reference {
        Some(reference) => Some(crate::credit_id(reference)?),
        None => linked,
    };
    let mut callable = helixrs::CallableMoneyMarket::new(trade, call_entries(schedule))
        .map_err(crate::value_err)?;
    if let Some(reference) = reference {
        callable = callable.credit_linked(reference);
    }
    let callable = callable
        .with_exercise(exercise.value())
        .map_err(crate::value_err)?;
    Ok(wrap(AnyInstrument::CallableMoneyMarket(Box::new(callable))))
}

/// A `money_market` trade valued on `reference` — the borrower's, or the
/// deposit taker's: the servicing survival-weighted with recovery on the
/// principal outstanding, the drawdown risk-free. A trade valued on a term
/// index is a curve calibration instrument and is refused.
#[pyfunction]
pub(crate) fn credit_linked_money_market(
    money_market: &PyInstrument,
    reference: &str,
) -> PyResult<PyInstrument> {
    let AnyInstrument::MoneyMarket(trade) = &*money_market.inner else {
        return Err(PyValueError::new_err(
            "credit_linked_money_market takes a money-market trade",
        ));
    };
    let linked = (**trade)
        .clone()
        .credit_linked(crate::credit_id(reference)?)
        .map_err(crate::value_err)?;
    Ok(wrap(AnyInstrument::CreditLinkedMoneyMarket(Box::new(
        linked,
    ))))
}

/// A money-market trade over `schedule`: a `kind` of `"deposit"` or `"loan"`,
/// the desk `direction="lend"`ing the cash or `"borrow"`ing it. `notional` is
/// placed on the schedule's first date, interest at `rate` on `day_count` is
/// paid at each period's end, and the principal is repaid on its last date.
/// The schedule is the caller's, generated or written out date by date, so
/// one coupon or many are the same call for either kind.
/// `amortisation="Straight-Line"` repays `notional / n` at each of the `n`
/// period ends instead, each period's interest on what is still outstanding;
/// `"Annuity"` pays one level amount of interest and repayment each period,
/// struck at `rate`. `outstanding` states the profile instead: the fraction
/// of the first principal owed in each period, from `1.0`. A fall is repaid
/// at the period's end and a rise is drawn then, so `[1.0, 0.75, 0.5]`
/// amortises and `[1.0, 1.5, 2.0]` accretes.
///
/// `index` (a registry code, term or overnight) with `spread` floats the
/// interest instead: give exactly one of `rate` and `index`.
#[pyfunction]
#[pyo3(signature = (schedule, currency, *, kind, direction, notional, rate=None, day_count, amortisation=None, outstanding=None, index=None, spread=0.0))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn money_market(
    schedule: &crate::calendars::PySchedule,
    currency: &str,
    kind: Named<helixrs::MoneyMarketKind>,
    direction: Named<helixrs::MoneyMarketDirection>,
    notional: f64,
    rate: Option<f64>,
    day_count: crate::calendars::DayCount,
    amortisation: Option<Named<helixrs::Amortisation>>,
    outstanding: Option<Vec<f64>>,
    index: Option<&str>,
    spread: f64,
) -> PyResult<PyInstrument> {
    let amortisation = amortisation.map(Named::value);
    let (kind, direction) = (kind.value(), direction.value());
    if schedule.core().dates.len() < 2 {
        return Err(PyValueError::new_err(
            "a money-market trade needs at least one period",
        ));
    }
    if !(notional.is_finite() && notional > 0.0 && rate.unwrap_or(spread).is_finite()) {
        return Err(PyValueError::new_err(
            "a money-market trade's notional must be finite and positive, and its rate finite",
        ));
    }
    let trade = match (rate, index) {
        (Some(rate), None) => helixrs::MoneyMarket::fixed(
            kind,
            direction,
            crate::currency(currency)?,
            schedule.core(),
            day_count.convention(),
            notional,
            rate,
        ),
        (None, Some(index)) => helixrs::MoneyMarket::floating(
            kind,
            direction,
            crate::currency(currency)?,
            schedule.core(),
            day_count.convention(),
            notional,
            index,
            spread,
        )
        .map_err(crate::value_err)?,
        _ => {
            return Err(PyValueError::new_err(
                "a money-market trade takes exactly one of rate and index",
            ));
        }
    };
    let trade = match (amortisation, outstanding) {
        (Some(_), Some(_)) => {
            return Err(PyValueError::new_err(
                "a money-market trade takes one of amortisation and outstanding",
            ));
        }
        (Some(profile), None) => trade.amortising(profile).map_err(crate::value_err)?,
        (None, Some(outstanding)) => trade
            .with_outstanding(&outstanding)
            .map_err(crate::value_err)?,
        (None, None) => trade,
    };
    Ok(wrap(AnyInstrument::MoneyMarket(Box::new(trade))))
}

/// A standalone fee: `amount` in `currency` on `payment_date`, positive
/// received and negative paid — the way an upfront is attached to a
/// structure. Discounted on the currency's cash collateral unless a CSA is
/// stated: `csa`, a collateral currency (`"EUR"`) or the CSA's overnight
/// index (`"EUR-ESTR"`), or `counterparty`, whose CSA it is — a USD fee under
/// a EUR CSA discounts on `USD-CSA-EUR`, as a draft under the same CSA does.
/// Stating both raises `ValueError`.
#[pyfunction]
#[pyo3(signature = (currency, payment_date, *, amount, csa=None, counterparty=None))]
pub(crate) fn fee(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: Date,
    amount: f64,
    csa: Option<&str>,
    counterparty: Option<PyRef<'_, crate::PyCounterparty>>,
) -> PyResult<PyInstrument> {
    if !amount.is_finite() {
        return Err(PyValueError::new_err("a fee's amount must be finite"));
    }
    let fee = helixrs::Fee::new(crate::currency(currency)?, payment_date, amount);
    let fee = match (csa, counterparty) {
        (Some(_), Some(_)) => {
            return Err(PyValueError::new_err(
                "a fee states its CSA once: csa or counterparty, not both",
            ));
        }
        (Some(csa), None) => fee.with_csa(
            helixrs::statics::templates::xccy::CsaSpec::currency_of(csa)
                .map_err(crate::value_err)?,
        ),
        (None, Some(counterparty)) => fee.with_counterparty(counterparty.core()),
        (None, None) => fee,
    };
    Ok(wrap(AnyInstrument::Fee(Box::new(fee))))
}

/// A total return swap on `notional` of `bond` from `initial_price` — a
/// **clean** price per 100 — resetting on `reset_schedule`. The repo curve
/// carries the bond. The funding leg accrues on `funding_notional`, or
/// dirty value times (1 - haircut) without one. `funding_rate` fixes it at a
/// rate, in place of a margin, a gearing and an index.
/// Unnamed floating funding projects on the collateral curve.
/// The partially_funded default posts the haircut up front and returns it
/// at termination. The fully_funded receiver pays dirty value up front and
/// receives the bond cash flows and remaining dirty value, with no financing
/// leg. Coupons default to paid for fully funded trades, deferred otherwise.
/// Paid coupons use a zero gap
/// or a business-day gap on the supplied calendar (default WEEKDAYS).
/// Reinvested coupons accrue to next_reset or maturity on repo, or at
/// a fixed simple ACT/360 reinvestment_rate. Funding accrual affects only
/// the funding leg. Fair margin always uses discounted cash flows.
/// `independent_amount` is cash collateral as a fraction of funding (0 to 1).
/// It affects only reported initial cash out and exposure.
/// For foreign funding set `funding_currency` and `fx_rate` (funding units per
/// bond currency unit). Reset and coupon FX use forwards or `fx_index` fixings.
/// Set require_settlement_fixings to require published prints in realized P&L.
/// Optional reset_price_index names a BOND-<name> clean price per 100.
/// Set require_settlement_fixings to require published observations for cash paid between closes.
#[pyfunction]
#[pyo3(signature = (bond, *, notional, initial_price, reset_schedule, repo_key=None, side=Named::parsed("receiver"), funding_margin=None, funding_index=None, funding_gearing=None, funding_notional=None, funding_rate=None, coupon_treatment=None, coupon_payment_gap=0, coupon_payment_calendar=None, reinvestment_horizon=None, reinvestment_rate=None, coupon_discounting=Named::parsed("repo"), funding_valuation=None, funding_discounting=Named::parsed("csa"), subproduct=Named::parsed("partially_funded"), haircut=None, independent_amount=0.0, funding_currency=None, fx_rate=None, fx_index=None, fx_settlement_days=0, fx_calendar=None, reset_price_index=None, require_settlement_fixings=false))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn bond_total_return_swap(
    bond: &PyFixedRateBond,
    notional: f64,
    initial_price: f64,
    #[pyo3(from_py_with = crate::dates_arg::dates)] reset_schedule: Vec<Date>,
    repo_key: Option<&str>,
    side: Named<helixrs::TotalReturnSide>,
    funding_margin: Option<f64>,
    funding_index: Option<&str>,
    funding_gearing: Option<f64>,
    funding_notional: Option<f64>,
    funding_rate: Option<f64>,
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
    reset_price_index: Option<String>,
    require_settlement_fixings: bool,
) -> PyResult<PyInstrument> {
    let paying_total_return = side.value() == helixrs::TotalReturnSide::Payer;
    let full = subproduct.value() == helixrs::TrsFunding::FullyFunded;
    if full
        && (funding_index.is_some()
            || funding_margin.is_some()
            || funding_gearing.is_some()
            || funding_valuation.is_some()
            || funding_rate.is_some()
            || funding_notional.is_some())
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
    // A fixed rate is the zero-gearing leg with the rate as its margin, so
    // naming it beside either of those, or an index, states two contracts.
    let (funding_margin, funding_gearing) = match funding_rate {
        Some(_)
            if funding_margin.is_some() || funding_gearing.is_some() || funding_index.is_some() =>
        {
            return Err(PyValueError::new_err(
                "bond_total_return_swap takes funding_rate or funding_margin/funding_gearing/\
                 funding_index, not both: a fixed rate is the zero-gearing leg at that rate",
            ));
        }
        Some(rate) => (Some(rate), Some(0.0)),
        None => (funding_margin, funding_gearing),
    };
    let mut swap = BondTotalReturnSwap::new(
        bond.inner.clone(),
        notional,
        initial_price,
        reset_schedule,
        repo_key,
    )
    .map_err(value_err)?;
    if paying_total_return {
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
    if let Some(cash) = funding_notional {
        swap = swap.with_funding_notional(cash);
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
    if let Some(indices) = reset_price_index {
        swap = swap
            .with_reset_price_indices(vec![indices])
            .map_err(value_err)?;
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

/// The bond's forward price per 100 at `forward_date`, on a named price basis,
/// carried on the repo curve under `repo_key` or on the discount curve itself.
///
/// `basis` is `"clean"` or `"dirty"` and defaults to clean; the two differ by
/// the accrued interest at the forward date, which is deterministic and carries
/// no curve risk. For interim coupons, pass `CouponDiscounting.Repo` (default),
/// `CouponDiscounting.Csa`, or the strings `"repo"` and `"csa"`.
#[pyfunction]
#[pyo3(signature = (bond, market, forward_date, price_basis = Named::parsed("clean"), repo_key = None, *, coupon_discounting=Named::parsed("repo")))]
pub(crate) fn forward_price(
    py: Python<'_>,
    bond: &PyFixedRateBond,
    market: &PyMarket,
    #[pyo3(from_py_with = crate::dates_arg::date)] forward_date: Date,
    price_basis: Named<helixrs::statics::securities::PriceBasis>,
    repo_key: Option<&str>,
    coupon_discounting: Named<CouponDiscounting>,
) -> PyResult<f64> {
    let mode = coupon_discounting.value();
    let b = price_basis.value();
    let (bond, core) = (&bond.inner, &market.inner);
    py.detach(|| {
        helixrs::forward_price_with_coupon_discounting(bond, core, forward_date, b, repo_key, mode)
    })
    .map_err(err)
}

pub(super) fn trs_currency(
    swap: BondTotalReturnSwap,
    funding: Option<&str>,
    rate: Option<f64>,
    index: Option<&str>,
    days: u16,
    calendar: Option<&str>,
) -> PyResult<BondTotalReturnSwap> {
    let settlement = if days > 0 {
        if rate.is_none() {
            return Err(PyValueError::new_err(
                "fx_settlement_days requires foreign funding",
            ));
        }
        Some(helixrs::LagAdjustment::business_days(
            i32::from(days),
            helixrs::BusinessDayConvention::Unadjusted,
            helixrs::calendar(calendar.unwrap_or("WEEKDAYS")).map_err(value_err)?,
        ))
    } else if calendar.is_some() {
        return Err(PyValueError::new_err(
            "fx_calendar requires fx_settlement_days",
        ));
    } else {
        None
    };
    match (funding.map(crate::currency).transpose()?, rate, index) {
        (None, None, None) => Ok(swap),
        (Some(ccy), None, None) if ccy == swap.basket.currency() => Ok(swap),
        (Some(ccy), Some(rate), index) => swap
            .with_cross_currency(ccy, rate, index, settlement)
            .map_err(value_err),
        _ => Err(PyValueError::new_err(
            "set funding_currency and fx_rate together for foreign funding",
        )),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn configure_trs(
    swap: &mut BondTotalReturnSwap,
    coupon_treatment: Named<helixrs::TrsCouponTreatment>,
    coupon_payment_gap: u16,
    coupon_payment_calendar: Option<&str>,
    reinvestment_horizon: Option<Named<helixrs::ReinvestmentHorizon>>,
    reinvestment_rate: Option<f64>,
    coupon_discounting: Named<helixrs::CouponDiscounting>,
    funding_valuation: Option<Named<helixrs::FundingValuation>>,
    funding_discounting: Named<helixrs::FundingDiscounting>,
) -> PyResult<()> {
    use helixrs::TrsCouponTreatment;
    let treatment = coupon_treatment.value();
    if treatment != TrsCouponTreatment::Paid
        && (coupon_payment_gap != 0 || coupon_payment_calendar.is_some())
    {
        return Err(PyValueError::new_err(
            "coupon_payment_gap and coupon_payment_calendar require paid coupons",
        ));
    }
    if treatment != TrsCouponTreatment::Reinvested
        && (reinvestment_horizon.is_some() || reinvestment_rate.is_some())
    {
        return Err(PyValueError::new_err(
            "reinvestment_horizon and reinvestment_rate require reinvested coupons",
        ));
    }
    if reinvestment_rate.is_some_and(|r| !r.is_finite()) {
        return Err(PyValueError::new_err("reinvestment_rate must be finite"));
    }
    swap.coupon_treatment = treatment;
    if treatment == TrsCouponTreatment::Paid {
        let cal =
            helixrs::calendar(coupon_payment_calendar.unwrap_or("WEEKDAYS")).map_err(value_err)?;
        if coupon_payment_gap > 0 {
            swap.coupon_payment_lag = Some(helixrs::LagAdjustment::business_days(
                i32::from(coupon_payment_gap),
                helixrs::BusinessDayConvention::Unadjusted,
                cal,
            ));
        }
    }
    if let Some(horizon) = reinvestment_horizon {
        swap.reinvestment_horizon = horizon.value();
    }
    swap.reinvestment_rate = reinvestment_rate;
    swap.coupon_discounting = coupon_discounting.value();
    if let Some(mode) = funding_valuation {
        swap.funding_valuation = mode.value();
        swap.funding_valuation_explicit = true;
    }
    swap.funding_discounting = funding_discounting.value();
    Ok(())
}

/// Named price, FX and funding observations for TRS cash paid in (start, end].
#[pyfunction]
pub(crate) fn trs_settlement_fixings(
    instrument: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
) -> PyResult<Vec<(String, Date)>> {
    helixrs::trs_settlement_fixings(&instrument.inner, start, end).map_err(value_err)
}

/// Report TRS funding and exposure in funding currency. Cash out stays fixed
/// at inception. Supply the signed cumulative MTM change since inception as
/// `mtm_move` to add it to initial cash out. Zero gives opening exposure.
#[pyfunction(signature = (instrument, *, mtm_move=0.0))]
pub(crate) fn trs_funding(
    instrument: &PyInstrument,
    mtm_move: f64,
) -> PyResult<std::collections::BTreeMap<&'static str, f64>> {
    let swap = helixrs::trs_funding(&instrument.inner).map_err(err)?;
    Ok(std::collections::BTreeMap::from([
        ("dirty_value", swap.initial_dirty_value()),
        ("funding_amount", swap.funding_amount()),
        ("independent_amount", swap.independent_amount),
        ("collateral_received", swap.collateral_received()),
        ("cash_out", swap.cash_out()),
        ("exposure", swap.exposure(mtm_move).map_err(value_err)?),
        ("upfront_amount", swap.upfront_amount()),
        ("financed_amount", swap.funded_notional()),
    ]))
}
