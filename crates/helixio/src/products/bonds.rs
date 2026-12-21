//! Bond constructors, options, yield analytics and curve fits.

use super::{arm, call_entries, on_view, ordered, wrap};
use crate::stores::{PyFixedRateBond, parse_yield_basis};
use crate::vocab::Named;
use crate::{PyDiscountCurve, PyInstrument, PyMarket, err, value_err};
use helixrs::instruments::AnyInstrument;
use helixrs::instruments::bond_derivatives::BondStrikeKind;
use helixrs::statics::indices::{AnyIndex, registry as indices};
use helixrs::{
    AssetSwap, AssetSwapKind, BondOption, BondOptionDiagnostics, BondOptionEngine, CallKind,
    Callability, CallableBond, FloatingRateNote, PaymentInKindBond, ZeroCouponBond,
};
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// A bond-linked product's bond: the `FixedRateBond` itself, or an
/// instrument already wrapping one.
#[derive(FromPyObject)]
pub(crate) enum BondArg<'py> {
    Bond(PyRef<'py, crate::stores::PyFixedRateBond>),
    Instrument(PyRef<'py, PyInstrument>),
}

/// An option on a fixed-rate bond, struck on its `"clean"` or `"dirty"` price or
/// its `"yield"`, priced under the `"yield_vol"` or `"hull_white"` engine. A
/// price strike is per 100 of the face alive at exercise settlement, so an
/// amortising bond is struck on its outstanding face. `yield_vol` names the
/// bond yield vol surface the option reads; omitted, the bond's currency's.
#[pyfunction]
#[pyo3(signature = (bond, expiry, *, strike, strike_kind=Named::parsed("clean"), kind=Named::parsed("call"), settlement=None, engine=Named::parsed("yield_vol"), repo_key=None, yield_vol=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn bond_option(
    bond: BondArg<'_>,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    strike: f64,
    strike_kind: Named<BondStrikeKind>,
    kind: Named<helixrs::models::analytic::OptionKind>,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] settlement: Option<Date>,
    engine: Named<helixrs::BondOptionEngine>,
    repo_key: Option<&str>,
    yield_vol: Option<&str>,
) -> PyResult<PyInstrument> {
    let held;
    let bond = match &bond {
        BondArg::Bond(b) => {
            held = b.instrument();
            &held
        }
        BondArg::Instrument(i) => &**i,
    };
    bond_option_on(
        bond,
        expiry,
        strike,
        strike_kind,
        kind,
        settlement,
        engine,
        repo_key,
        yield_vol,
    )
}

/// [`bond_option`] on a bond already held as an instrument.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bond_option_on(
    bond: &PyInstrument,
    expiry: Date,
    strike: f64,
    strike_kind: Named<BondStrikeKind>,
    kind: Named<helixrs::models::analytic::OptionKind>,
    settlement: Option<Date>,
    engine: Named<helixrs::BondOptionEngine>,
    repo_key: Option<&str>,
    yield_vol: Option<&str>,
) -> PyResult<PyInstrument> {
    let underlying = arm(bond, "bond_option", "CallableBond", |i| match i {
        AnyInstrument::Callable(b) => Some(b.as_ref()),
        _ => None,
    })?;
    let strike = strike_kind.value().at(strike);
    let mut option =
        BondOption::new(underlying.clone(), expiry, strike, kind.value()).map_err(value_err)?;
    if let Some(date) = settlement {
        option = option.settling_on(date).map_err(value_err)?;
    }
    option = match engine.value() {
        BondOptionEngine::YieldVol => option,
        BondOptionEngine::HullWhite => option.with_engine(BondOptionEngine::HullWhite),
    };
    if let Some(key) = repo_key {
        option = option.financed_on(key);
    }
    if let Some(key) = yield_vol {
        option = option.with_yield_vol_key(key);
    }
    Ok(wrap(AnyInstrument::BondOption(Box::new(option))))
}

/// A bond that pays its coupon in more of itself: the face accretes at `rate`
/// instead of paying cash.
///
/// `accrual_calendar` rolls every capitalisation boundary under
/// `business_day_convention`, as `FixedRateBond.with_accrual_adjustment`
/// does; the default accrues unadjusted. `settlement_days` business days on
/// `settlement_calendar`, given together, are the lag `bonds.settlement_date`
/// walks.
#[pyfunction]
#[pyo3(signature = (currency, issue, maturity, *, rate, frequency, day_count, face, security_spread=None, accrual_calendar=None, business_day_convention=Named::parsed("following"), settlement_days=None, settlement_calendar=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn payment_in_kind_bond(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] issue: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    rate: f64,
    frequency: Named<helixrs::Frequency>,
    day_count: crate::calendars::DayCount,
    face: f64,
    security_spread: Option<&str>,
    accrual_calendar: Option<&crate::calendars::PyCalendar>,
    business_day_convention: Named<helixrs::BusinessDayConvention>,
    settlement_days: Option<i32>,
    settlement_calendar: Option<&crate::calendars::PyCalendar>,
) -> PyResult<PyInstrument> {
    let mut bond = PaymentInKindBond::new(
        crate::currency(currency)?,
        issue,
        maturity,
        rate,
        frequency.value(),
        day_count.convention(),
        face,
    )
    .map_err(value_err)?;
    if let Some(key) = security_spread {
        bond = bond.spread_by(key);
    }
    if let Some(calendar) = accrual_calendar {
        bond = bond.with_accrual_adjustment(
            std::sync::Arc::clone(calendar.handle()),
            business_day_convention.value(),
        );
    }
    match (settlement_days, settlement_calendar) {
        (Some(days), Some(calendar)) => {
            bond = bond.with_settlement_lag(days, std::sync::Arc::clone(calendar.handle()));
        }
        (None, None) => {}
        _ => {
            return Err(PyValueError::new_err(
                "a payment-in-kind bond's settlement lag takes settlement_days and \
                 settlement_calendar together",
            ));
        }
    }
    Ok(wrap(AnyInstrument::PaymentInKindBond(Box::new(bond))))
}

/// An asset swap: a bond bought at `dirty_price`, settling on `start`, against
/// a floating leg on `index` every `float_frequency`, under the `"par_par"` or
/// `"proceeds"` convention. With `fx_rate`, a bond in another currency than
/// the index's: the cross-currency package at that rate, index units per bond
/// unit, under either convention.
#[pyfunction]
#[pyo3(signature = (bond, start, index, float_frequency, *, notional, dirty_price, spread, kind=Named::parsed("par_par"), position=Named::parsed("long"), fx_rate=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn asset_swap(
    bond: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
    index: &str,
    float_frequency: Named<helixrs::Period>,
    notional: f64,
    dirty_price: f64,
    spread: f64,
    kind: Named<AssetSwapKind>,
    position: Named<helixrs::Position>,
    fx_rate: Option<f64>,
) -> PyResult<PyInstrument> {
    let sold = position.value() == helixrs::Position::Short;
    let underlying = arm(bond, "asset_swap", "CallableBond", |i| match i {
        AnyInstrument::Callable(b) => Some(b.as_ref()),
        _ => None,
    })?;
    let mut swap = AssetSwap::new(
        underlying.clone(),
        start,
        index,
        float_frequency.value(),
        notional,
        dirty_price,
        spread,
    )
    .map_err(value_err)?;
    swap = match kind.value() {
        AssetSwapKind::ParPar => swap,
        AssetSwapKind::Proceeds => swap.with_kind(AssetSwapKind::Proceeds),
    };
    if sold {
        swap = swap.with_position(helixrs::Position::Short);
    }
    if let Some(rate) = fx_rate {
        use helixrs::statics::indices::{AnyIndex, registry};
        let float_currency = match registry::lookup(index) {
            Some(AnyIndex::Ibor(i)) => i.currency.clone(),
            Some(AnyIndex::Overnight(o)) => o.currency.clone(),
            _ => {
                return Err(PyValueError::new_err(format!(
                    "{index} is not a rate index"
                )));
            }
        };
        let cross =
            helixrs::CrossCurrencyAssetSwap::new(swap, crate::currency(&float_currency)?, rate)
                .map_err(value_err)?;
        return Ok(wrap(AnyInstrument::CrossCurrencyAssetSwap(Box::new(cross))));
    }
    Ok(wrap(AnyInstrument::AssetSwap(Box::new(swap))))
}

/// One call schedule row: `{"date", "price", "kind"}`, the price clean, with
/// an optional `"basis"` naming the price basis.
pub(crate) enum PyCallEntry {
    Based(Date, f64, Named<CallKind>, Named<helixrs::PriceBasis>),
    Clean(Date, f64, Named<CallKind>),
}

/// Field by field, so a misspelt kind or basis raises its own `ValueError`.
impl<'py> FromPyObject<'_, 'py> for PyCallEntry {
    type Error = PyErr;

    fn extract(entry: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        let row = crate::named_records::Record::of(
            &entry,
            "a call schedule row",
            &["date", "price", "kind"],
            &["basis"],
        )?;
        let date = row.field("date", crate::dates_arg::date)?;
        let price = row.field("price", |v| v.extract())?;
        let kind = row.field("kind", |v| v.extract())?;
        Ok(match row.optional("basis", |v| v.extract())? {
            Some(basis) => Self::Based(date, price, kind, basis),
            None => Self::Clean(date, price, kind),
        })
    }
}

/// A bond with a call/put `schedule` of rows `{"date", "price", "kind"}`,
/// `kind` a `"call"` or a `"put"` and the price clean, each with an optional
/// `"basis"` of `"clean"` or `"dirty"`; an empty schedule
/// is the bullet under the same lattice. `make_whole` books issuer make-whole
/// calls as `(date, spread_bp)` — data only, never exercised on the lattice.
/// `issuer` tags the bond's credit; `security_spread` its own spread key. A
/// price is per 100 of the face alive on its date, so an amortising
/// (sinking-fund) bond is called on its outstanding face. `exercise` is
/// `"bermudan"` (on the dates alone) or `"american"` (each right runs from
/// its date to the next entry's, the last on its date).
#[pyfunction]
#[pyo3(signature = (bond, schedule, issuer = None, security_spread = None, *, make_whole = Vec::new(), exercise = Named::parsed("bermudan")))]
pub(crate) fn callable_bond(
    bond: &PyFixedRateBond,
    schedule: Vec<PyCallEntry>,
    issuer: Option<&str>,
    security_spread: Option<&str>,
    #[pyo3(from_py_with = crate::dates_arg::dated_values)] make_whole: Vec<(Date, f64)>,
    exercise: Named<helixrs::ExerciseStyle>,
) -> PyResult<PyInstrument> {
    use helixrs::CallPrice;
    let american = exercise
        .value()
        .supported_by(
            "a callable bond",
            &[
                helixrs::ExerciseStyle::Bermudan,
                helixrs::ExerciseStyle::American,
            ],
        )
        .map_err(crate::value_err)?
        == helixrs::ExerciseStyle::American;
    let mut schedule = call_entries(schedule);
    if !make_whole.is_empty() {
        // The make-whole dates interleave with the stated ones by date.
        schedule.extend(make_whole.into_iter().map(|(date, spread_bp)| Callability {
            date,
            price: CallPrice::MakeWhole { spread_bp },
            kind: CallKind::Call,
        }));
        schedule.sort_by_key(|c| c.date);
    }
    let mut callable = CallableBond::new(bond.inner.clone(), schedule);
    if american {
        callable = callable.with_american_exercise();
    }
    if let Some(issuer) = issuer {
        callable = callable.issued_by(crate::credit_id(issuer)?);
    }
    if let Some(key) = security_spread {
        callable = callable.spread_by(key);
    }
    Ok(wrap(AnyInstrument::Callable(Box::new(callable))))
}

/// A floating-rate note on a registered term `index` at `quoted_margin` over it.
/// `outstanding` is a notional profile, one fraction of the face per coupon
/// period starting at 1 and never rising; omitted, the note is a bullet.
#[pyfunction]
///
/// `day_count`, `accrual_calendar` and `business_day_convention` state the
/// note's own accrual terms where they differ from the index's: the coupon
/// grid is generated on `accrual_calendar` under `business_day_convention`
/// and each coupon counted under `day_count`. Fixing dates stay the index's.
/// `projection` is the window each coupon forwards over, `"index_tenor"` or
/// `"accrual_period"`, as a template's float leg elects it.
#[pyo3(signature = (index, issue, maturity, *, quoted_margin, face, gearing=None, issuer=None, security_spread=None, outstanding=None, cap=None, floor=None, day_count=None, accrual_calendar=None, business_day_convention=None, projection=Named::parsed("index_tenor")))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn floating_rate_note(
    index: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] issue: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    quoted_margin: f64,
    face: f64,
    gearing: Option<f64>,
    issuer: Option<&str>,
    security_spread: Option<&str>,
    outstanding: Option<Vec<f64>>,
    cap: Option<f64>,
    floor: Option<f64>,
    day_count: Option<crate::calendars::DayCount>,
    accrual_calendar: Option<&crate::calendars::PyCalendar>,
    business_day_convention: Option<Named<helixrs::BusinessDayConvention>>,
    projection: Named<helixrs::statics::templates::xccy::IborProjection>,
) -> PyResult<PyInstrument> {
    let projection = projection.value();
    let ibor = match indices::lookup(index) {
        Some(AnyIndex::Ibor(ibor)) => ibor,
        Some(_) => {
            return Err(PyValueError::new_err(format!(
                "{index} is not a term index; a floating-rate note resets on one"
            )));
        }
        None => {
            let known: Vec<&str> = indices::index_codes()
                .into_iter()
                .map(|(_, _, code)| code)
                .collect();
            return Err(PyValueError::new_err(format!(
                "{index} is not a registered index; known: {}",
                known.join(", ")
            )));
        }
    };
    ordered("issue", issue, "maturity", maturity)?;
    let mut note = FloatingRateNote::on_terms(
        &ibor,
        issue,
        maturity,
        quoted_margin,
        face,
        day_count.map_or(ibor.day_count, crate::calendars::DayCount::convention),
        accrual_calendar.map_or(ibor.fixing_calendar.as_ref(), |c| c.handle().as_ref()),
        business_day_convention.map_or(ibor.business_day_convention, Named::value),
    )
    .map_err(crate::value_err)?
    .with_projection(projection);
    if let Some(gearing) = gearing {
        note = note.with_gearing(gearing);
    }
    if let Some(issuer) = issuer {
        note = note.issued_by(crate::credit_id(issuer)?);
    }
    if let Some(key) = security_spread {
        note = note.spread_by(key);
    }
    if let Some(outstanding) = outstanding {
        note = note.with_amortisation(outstanding).map_err(err)?;
    }
    if let Some(cap) = cap {
        note = note.with_cap(cap);
    }
    if let Some(floor) = floor {
        note = note.with_floor(floor);
    }
    Ok(wrap(AnyInstrument::FloatingRateNote(Box::new(note))))
}

/// A zero-coupon bond: a short-dated zero-coupon government security quoted on a
/// discount yield taken on the **face**.
///
/// `calc_method` is the vendor calculation-type code the security books under —
/// 108 for French BTFs, 127 for Japanese JTDBs, 273 for Norwegian government zeros — and
/// the quote convention is resolved from it. There is deliberately no argument
/// for that convention: the security master owns it, and a caller who could
/// supply one could contradict the master and still price.
///
/// `day_count` *is* an argument, because every registered discount row declines to
/// impose a coupon basis: the registry's own note says the basis is
/// bond-specific for the zero-coupon families.
#[pyfunction]
#[pyo3(signature = (currency, calc_method, settlement, maturity, *, face, discount_yield, day_count = crate::calendars::DayCount::parsed("ACT/360"), position=Named::parsed("long")))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn zero_coupon_bond(
    currency: &str,
    calc_method: u16,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    face: f64,
    discount_yield: f64,
    day_count: crate::calendars::DayCount,
    position: Named<helixrs::Position>,
) -> PyResult<PyInstrument> {
    let short = position.value() == helixrs::Position::Short;
    let mut instrument = ZeroCouponBond::new(
        crate::currency(currency)?,
        calc_method,
        settlement,
        maturity,
        face,
        discount_yield,
        day_count.convention(),
    )
    .map_err(value_err)?;
    if short {
        instrument = instrument.with_position(helixrs::Position::Short);
    }
    Ok(wrap(AnyInstrument::ZeroCouponBond(Box::new(instrument))))
}

/// The quotes a zero is traded on, and the price behind them, each read
/// by its name.
///
/// The price is per unit of face. `quoted_yield` is the number the zero's own
/// market prints, under the convention its registered calculation method
/// carries; `bond_equivalent_yield` is the semi-annually compounded ACT/365F
/// yield that puts it beside a coupon note.
#[pyfunction]
pub(crate) fn zero_coupon_quotes(
    instrument: &PyInstrument,
) -> PyResult<crate::named_results::PyZeroCouponQuotes> {
    helixrs::zero_coupon_quotes(&instrument.inner)
        .map(Into::into)
        .map_err(err)
}

/// A fixed-rate bullet bond: `coupon` paid at `frequency` on `day_count`,
/// redeeming `face` at maturity. Its readings — price, yield, durations,
/// accrued, amortisation — are methods of the bond it returns.
///
/// A function, as every other product is built; `FixedRateBond` is the type
/// it returns.
#[pyfunction]
#[pyo3(signature = (currency, issue, maturity, *, coupon, frequency, day_count, face = 100.0))]
pub(crate) fn fixed_rate_bond(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] issue: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    coupon: f64,
    frequency: Named<helixrs::Frequency>,
    day_count: crate::calendars::DayCount,
    face: f64,
) -> PyResult<crate::stores::PyFixedRateBond> {
    crate::stores::PyFixedRateBond::new(
        currency, issue, maturity, coupon, frequency, day_count, face,
    )
}

/// The funding margin that values a bond total return swap at zero.
#[pyfunction]
pub(crate) fn trs_fair_margin(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<f64> {
    py.detach(|| helixrs::trs_fair_margin(&instrument.inner, &market.inner))
        .map_err(err)
}

/// The z-spread at which the bond's dirty price is `dirty_price`.
///
/// The flat continuous spread over the market's discounting that reprices the
/// quote.
///
/// `security_spread` names a spread key already pinned on the market, composed
/// onto the discounting before the solve. Solving without one and then pinning
/// the result under a key reproduces the quote exactly — read back through the
/// same key, the residual spread is zero. The two are inverses, and that is
/// what gives the measure a referent.
#[pyfunction]
#[pyo3(name = "z_spread")]
#[pyo3(signature = (bond, market, price, price_basis = Named::parsed("clean"), security_spread = None))]
pub(crate) fn bond_z_spread(
    py: Python<'_>,
    bond: &PyFixedRateBond,
    market: &PyMarket,
    price: f64,
    price_basis: Named<helixrs::statics::securities::PriceBasis>,
    security_spread: Option<&str>,
) -> PyResult<f64> {
    let b = price_basis.value();
    let (bond, core) = (&bond.inner, &market.inner);
    py.detach(|| helixrs::z_spread(bond, core, price, b, security_spread))
        .map_err(err)
}

/// The PV-weighted mean time of `flows`, given as `(time_in_years, amount)`
/// pairs, at `yield_` under `yield_convention`: Macaulay duration in yield
/// space, spread duration in curve space — one mechanism, two names. Bare
/// flows carry no coupon frequency, so the convention names the compounding
/// outright and `"default"` reads as annual.
#[pyfunction]
#[pyo3(signature = (flows, yield_, yield_convention = Named::parsed("default"), day_count = None))]
pub(crate) fn pv_weighted_time(
    flows: Vec<(f64, f64)>,
    yield_: f64,
    yield_convention: Named<helixrs::YieldQuoteConvention>,
    day_count: Option<crate::calendars::DayCount>,
) -> PyResult<f64> {
    let b = parse_yield_basis(yield_convention, helixrs::Frequency::Annual, day_count)?;
    Ok(helixrs::pv_weighted_time(&flows, yield_, b))
}

/// The zero rate `curve` implies to `date`, expressed on `basis` — the
/// reference yield an I-spread or G-spread reads. Zero at or before the
/// curve's reference date. `"default"` reads as annual, as for
/// `pv_weighted_time`.
#[pyfunction]
#[pyo3(name = "yield_at")]
#[pyo3(signature = (curve, date, yield_convention = Named::parsed("default"), day_count = None))]
pub(crate) fn curve_yield_at(
    curve: &crate::PyDiscountCurve,
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    yield_convention: Named<helixrs::YieldQuoteConvention>,
    day_count: Option<crate::calendars::DayCount>,
) -> PyResult<f64> {
    let b = parse_yield_basis(yield_convention, helixrs::Frequency::Annual, day_count)?;
    let view = curve.inner.view::<f64>();
    helixrs::curve_yield_at(&view, date, b).map_err(crate::err)
}

/// The survival-weighted value of `flows` — `(date, amount)` pairs — plus a
/// recovery-of-face leg: each flow pays only if the issuer survives to its
/// date, and default pays `recovery × face` on the face at the midpoint of
/// each quarter-long interval from `default_from` to `maturity`.
#[pyfunction]
pub(crate) fn risky_value(
    #[pyo3(from_py_with = crate::dates_arg::dated_values)] flows: Vec<(Date, f64)>,
    face: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    discount: &crate::PyDiscountCurve,
    survival: &crate::stores::PySurvivalCurve,
    recovery: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] default_from: Date,
) -> PyResult<f64> {
    let disc = discount.inner.view::<f64>();
    let surv = survival.inner.view::<f64>();
    helixrs::risky_value(
        &flows,
        |_| face,
        maturity,
        &disc,
        &surv,
        recovery,
        default_from,
    )
    .map_err(crate::err)
}

/// The bond's yield over a reference curve's zero rate at its maturity, both
/// on the named basis.
///
/// `reference` is the curve the spread is measured against: a government curve
/// gives the G-spread, a swap curve the I-spread. The two measures are this
/// one kernel with different references, which is why one function serves both
/// and the caller names which market it means.
#[pyfunction]
#[pyo3(name = "spread_over_curve")]
#[pyo3(signature = (bond, reference, dirty_price, settlement, yield_convention = Named::parsed("default"), day_count = None))]
pub(crate) fn bond_spread_over_curve(
    bond: &PyFixedRateBond,
    reference: &PyDiscountCurve,
    dirty_price: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    yield_convention: Named<helixrs::YieldQuoteConvention>,
    day_count: Option<crate::calendars::DayCount>,
) -> PyResult<f64> {
    let b = parse_yield_basis(yield_convention, bond.inner.frequency, day_count)?;
    let curve = reference.inner.view::<f64>();
    helixrs::spread_over_curve(&bond.inner, &curve, dirty_price, settlement, b).map_err(err)
}

/// The Hull-White convexity bias: the futures rate less the forward
/// under Hull-White for a contract whose term rate fixes at `t` and runs to
/// `maturity` (years), at `futures_price`.
#[pyfunction]
pub(crate) fn hull_white_convexity_bias(
    futures_price: f64,
    t: f64,
    maturity: f64,
    sigma: f64,
    mean_reversion: f64,
) -> f64 {
    helixrs::hull_white_convexity_bias(futures_price, t, maturity, sigma, mean_reversion)
}

/// A structured note: `leg`, received, and `face` redeemed at its last
/// payment date, discounted on the leg's key — any composed coupons (IBOR,
/// overnight, CMS or CMS spread, with collars or digitals, or range
/// accruals), built from whatever cashflows the legs hold.
/// `issuer` tags it to that name's credit (survival-weighted, recovery of
/// face per coupon period); `security_spread` composes the spread pinned under
/// that key onto its discounting, the coupons still projecting spread-free.
#[pyfunction]
#[pyo3(signature = (leg, *, face, issuer = None, security_spread = None))]
pub(crate) fn structured_note(
    leg: &crate::legs::PyLeg,
    face: f64,
    issuer: Option<&str>,
    security_spread: Option<&str>,
) -> PyResult<PyInstrument> {
    let (coupons, key) = leg.parts();
    let mut note = helixrs::StructuredNote::new(coupons, face, key.clone()).map_err(value_err)?;
    if let Some(issuer) = issuer {
        note = note.issued_by(crate::credit_id(issuer)?);
    }
    if let Some(key) = security_spread {
        note = note.spread_by(key);
    }
    Ok(wrap(AnyInstrument::StructuredNote(Box::new(note))))
}

/// The z-spread implied by a structured note's dirty price per 100: the flat
/// continuous spread over its discounting that reprices it, the coupons
/// projected spread-free — Rust's `note_z_spread`.
#[pyfunction]
pub(crate) fn note_z_spread(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    dirty_price: f64,
) -> PyResult<f64> {
    py.detach(|| helixrs::note_z_spread(&instrument.inner, &market.inner, dirty_price))
        .map_err(err)
}

/// A structured note's value per 100 of face — its dirty price.
#[pyfunction]
pub(crate) fn note_dirty_price(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<f64> {
    py.detach(|| helixrs::note_dirty_price(&instrument.inner, &market.inner))
        .map_err(err)
}

/// The vendor calc methods' convention status, one row per registered code:
/// `code`, `name`, `status` (`"pinned"` or `"pending"`) and `outstanding`
/// (what a pending code awaits, empty when pinned) — Rust's
/// `VendorCalcMethod::registry()` as a table.
#[pyfunction]
pub(crate) fn yield_convention_status() -> crate::records::PyRecords {
    use helixrs::market::frame::Column;
    use helixrs::statics::calc_methods::{ConventionStatus, VendorCalcMethod};
    let registry = VendorCalcMethod::registry();
    let outstanding = |m: &VendorCalcMethod| match m.status {
        ConventionStatus::Pinned => String::new(),
        ConventionStatus::Pending(what) => what.to_owned(),
    };
    crate::records::PyRecords::new(vec![
        (
            "code",
            Column::Number(registry.iter().map(|m| f64::from(m.code)).collect()),
        ),
        (
            "name",
            Column::Text(registry.iter().map(|m| m.name.to_owned()).collect()),
        ),
        (
            "status",
            Column::Text(
                registry
                    .iter()
                    .map(|m| {
                        if m.status.is_pinned() {
                            "pinned"
                        } else {
                            "pending"
                        }
                        .to_owned()
                    })
                    .collect(),
            ),
        ),
        (
            "outstanding",
            Column::Text(registry.iter().map(outstanding).collect()),
        ),
    ])
}

/// The note's **discount margin** at a quoted clean price: the flat continuous
/// spread on the discounting that reprices the quote.
#[pyfunction]
pub(crate) fn frn_discount_margin(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    quoted_clean: f64,
) -> PyResult<f64> {
    py.detach(|| helixrs::frn_discount_margin(&instrument.inner, &market.inner, quoted_clean))
        .map_err(err)
}

/// The note's **simple margin** at a quoted clean price — the closed-form
/// shortcut to the discount margin. No curve, no projection, no solve.
#[pyfunction]
pub(crate) fn frn_simple_margin(
    instrument: &PyInstrument,
    quoted_clean: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
) -> PyResult<f64> {
    helixrs::frn_simple_margin(&instrument.inner, quoted_clean, settlement).map_err(err)
}

/// The note's **spread duration**: its sensitivity to a flat continuous
/// overlay on the discounting, and its dominant risk.
#[pyfunction]
pub(crate) fn frn_spread_duration(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<f64> {
    py.detach(|| helixrs::frn_spread_duration(&instrument.inner, &market.inner))
        .map_err(err)
}

/// The yield to the callable's exercise on `date`, at a dirty price.
///
/// A make-whole redemption depends on a curve, so it has no curve-free yield:
/// that raises rather than returning a non-finite number.
#[pyfunction]
#[pyo3(signature = (instrument, dirty_price, date, settlement, yield_convention = Named::parsed("default"), day_count = None))]
pub(crate) fn yield_to_call(
    instrument: &PyInstrument,
    dirty_price: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    yield_convention: Named<helixrs::YieldQuoteConvention>,
    day_count: Option<crate::calendars::DayCount>,
) -> PyResult<f64> {
    helixrs::yield_to_call(
        &instrument.inner,
        dirty_price,
        date,
        settlement,
        yield_convention.value(),
        day_count.map(crate::calendars::DayCount::convention),
    )
    .map_err(err)
}

/// Every capitalisation on a payment-in-kind bond's life, in order: the date
/// the coupon would have paid, the rate and year fraction it accrued at, the
/// face entering and leaving the period, and the amount rolled into principal.
///
/// A capitalisation is not a cash flow, which is why a PIK bond's
/// `cashflow_records` refuses: it pays once, at maturity. This is the table
/// the accretion is reconstructable from.
#[pyfunction]
pub(crate) fn pik_capitalisations(
    instrument: &PyInstrument,
) -> PyResult<crate::records::PyRecords> {
    Ok(crate::records::PyRecords::new(
        helixrs::pik_capitalisations(&instrument.inner).map_err(err)?,
    ))
}

/// A payment-in-kind bond's accreted face on `date`: its par face grown by
/// every capitalisation on or before it.
#[pyfunction]
pub(crate) fn pik_accreted_face(
    instrument: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
) -> PyResult<f64> {
    helixrs::pik_accreted_face(&instrument.inner, date).map_err(err)
}

/// The date a payment-in-kind bond traded on `trade_date` settles on: its
/// settlement lag walked from it, never before issue.
#[pyfunction]
pub(crate) fn settlement_date(
    instrument: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
) -> PyResult<Date> {
    helixrs::settlement_date(&instrument.inner, trade_date).map_err(err)
}

/// A payment-in-kind bond's one cash flow per 100 of par face: its redemption,
/// accreted to maturity.
#[pyfunction]
pub(crate) fn pik_accreted_redemption(instrument: &PyInstrument) -> PyResult<f64> {
    helixrs::pik_accreted_redemption(&instrument.inner).map_err(err)
}

/// The callable's **yield to maturity scenario** at a dirty price: the yield
/// of the redemption at par on the maturity date — the scenario
/// `yield_to_worst` ranks the exercise dates against.
#[pyfunction]
#[pyo3(signature = (instrument, dirty_price, settlement, yield_convention = Named::parsed("default"), day_count = None))]
pub(crate) fn yield_to_maturity_scenario(
    instrument: &PyInstrument,
    dirty_price: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    yield_convention: Named<helixrs::YieldQuoteConvention>,
    day_count: Option<crate::calendars::DayCount>,
) -> PyResult<f64> {
    helixrs::yield_to_maturity_scenario(
        &instrument.inner,
        dirty_price,
        settlement,
        yield_convention.value(),
        day_count.map(crate::calendars::DayCount::convention),
    )
    .map_err(err)
}

/// The callable's **yield to worst** at a dirty price: the lowest yield over
/// maturity and every remaining exercise date, with the date attaining it.
///
/// Make-whole entries are skipped — their redemption is curve-dependent, so
/// they are not scenarios this can rank.
#[pyfunction]
#[pyo3(signature = (instrument, dirty_price, settlement, yield_convention = Named::parsed("default"), day_count = None))]
pub(crate) fn yield_to_worst(
    instrument: &PyInstrument,
    dirty_price: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    yield_convention: Named<helixrs::YieldQuoteConvention>,
    day_count: Option<crate::calendars::DayCount>,
) -> PyResult<(Date, f64)> {
    helixrs::yield_to_worst(
        &instrument.inner,
        dirty_price,
        settlement,
        yield_convention.value(),
        day_count.map(crate::calendars::DayCount::convention),
    )
    .map_err(err)
}

/// The callable's **effective risk** at a given OAS: duration, convexity and
/// DV01 against a parallel move in the curve, all from one lattice pass.
///
/// "Effective" because the exercise decision moves with the shift — a
/// callable's cashflows depend on rates, so this is not its yield duration.
///
/// Returns a `LatticeMoments`, which reads `effective_duration()`,
/// `effective_convexity()` and `effective_dv01()`, rather than three calls:
/// the core needs one lattice pass for all three and a three-call surface
/// would invite three.
///
/// This is **not** the sum of the bond's risk ladder: that sum weights each
/// pillar by what the curve family stores, while this shifts the discounting
/// itself.
#[pyfunction]
#[pyo3(signature = (instrument, market, oas = 0.0))]
pub(crate) fn effective_risk(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    oas: f64,
) -> PyResult<crate::named_results::PyLatticeMoments> {
    py.detach(|| helixrs::effective_risk(&instrument.inner, &market.inner, oas))
        .map(|inner| crate::named_results::PyLatticeMoments { inner })
        .map_err(err)
}

/// The option-adjusted spread at which the callable's clean price is
/// `clean_price`.
#[pyfunction]
pub(crate) fn callable_oas(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    clean_price: f64,
) -> PyResult<f64> {
    py.detach(|| helixrs::callable_oas(&instrument.inner, &market.inner, clean_price))
        .map_err(err)
}

/// The callable's clean price at an option-adjusted spread.
#[pyfunction]
pub(crate) fn clean_price_at_oas(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    oas: f64,
) -> PyResult<f64> {
    py.detach(|| helixrs::clean_price_at_oas(&instrument.inner, &market.inner, oas))
        .map_err(err)
}

/// A credit-linked note's coupons, redemption and recovery, each read by
/// its name.
#[pyfunction]
pub(crate) fn note_components(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<crate::named_results::PyNoteComponents> {
    let note = arm(
        instrument,
        "note_components",
        "CreditLinkedNote",
        |i| match i {
            AnyInstrument::CreditLinkedNote(n) => Some(n.as_ref()),
            _ => None,
        },
    )?;
    on_view(py, instrument, market, |v| note.components(v)).map(Into::into)
}

/// One bond's place in a fit: its maturity, market and model clean prices, and
/// the misfit as a street yield.
#[pyclass(name = "BondFitRow", frozen, module = "helixio.curves", from_py_object)]
#[derive(Clone)]
pub(crate) struct PyBondFitRow {
    inner: helixrs::curves::fit::BondFitRow,
}

#[pymethods]
impl PyBondFitRow {
    /// The bond's maturity, its identity in the report.
    #[getter]
    fn maturity(&self) -> Date {
        self.inner.maturity
    }
    /// The clean price the bond was quoted at.
    #[getter]
    fn market_clean(&self) -> f64 {
        self.inner.market_clean
    }
    /// The clean price the fitted curve gives it.
    #[getter]
    fn model_clean(&self) -> f64 {
        self.inner.model_clean
    }
    /// Model yield less market yield — a price miss with the bond's own
    /// duration already divided out.
    #[getter]
    fn yield_misfit(&self) -> f64 {
        self.inner.yield_misfit
    }
    fn __repr__(&self) -> String {
        format!(
            "BondFitRow({}, market {:.6}, model {:.6}, misfit {:.6e})",
            self.inner.maturity,
            self.inner.market_clean,
            self.inner.model_clean,
            self.inner.yield_misfit
        )
    }
}

/// Fit a parametric discount curve to a bond universe.
///
/// A **smoother**, not a repricer: four to six parameters over many bonds
/// cannot reproduce every price and is not meant to. The rows returned beside
/// the curve are what say how far it misses — use `calibrate` when exactness
/// matters.
///
/// Returns `(curve, rows)`.
#[pyfunction]
#[pyo3(signature = (
    reference, quotes, form = Named::parsed("nelson_siegel"), weights = Named::parsed("inverse_duration"), basis = 3, knots = None
))]
pub(crate) fn fit_bond_curve(
    py: Python<'_>,
    #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
    quotes: Vec<(PyFixedRateBond, f64)>,
    form: Named<helixrs::curves::fit::FittedFormKind>,
    weights: Named<helixrs::curves::fit::FitWeights>,
    basis: usize,
    knots: Option<Vec<f64>>,
) -> PyResult<(PyDiscountCurve, Vec<PyBondFitRow>)> {
    let kind = form.value();
    let knots = match (kind, knots) {
        (helixrs::curves::fit::FittedFormKind::CubicBSplines, Some(k)) => k,
        (helixrs::curves::fit::FittedFormKind::CubicBSplines, None) => {
            return Err(PyValueError::new_err(
                "a cubic B-spline fit takes its knots, in years: knots=[...]",
            ));
        }
        (_, None) => Vec::new(),
        (_, Some(_)) => {
            return Err(PyValueError::new_err(
                "knots= belongs to the cubic_b_splines form alone",
            ));
        }
    };
    let f = kind.with_terms(basis, &knots);
    let w = weights.value();
    let universe: Vec<(helixrs::FixedRateBond, f64)> = quotes
        .into_iter()
        .map(|(bond, clean)| (bond.inner.clone(), clean))
        .collect();
    let fitted = py
        .detach(|| helixrs::curves::fit::fit_bond_curve(reference, &universe, f, w))
        .map_err(err)?;
    let rows = fitted
        .rows
        .into_iter()
        .map(|inner| PyBondFitRow { inner })
        .collect();
    Ok((PyDiscountCurve::from_curve(fitted.curve), rows))
}

/// What a bond option resolved to when it was priced: the forward dirty
/// price, its yield and duration, the yield vol and the price vol it became,
/// the accrued and the dirty strike, the expiry.
#[pyclass(
    name = "BondOptionDiagnostics",
    frozen,
    module = "helixio.bonds",
    from_py_object
)]
#[derive(Clone)]
pub struct PyBondOptionDiagnostics {
    pub(super) inner: BondOptionDiagnostics,
}

#[pymethods]
impl PyBondOptionDiagnostics {
    fn __repr__(&self) -> String {
        format!(
            "BondOptionDiagnostics(forward_dirty={:.6}, forward_yield={:.6}, yield_vol={:.6}, price_vol={:.6}, expiry_years={:.6})",
            self.forward_dirty(),
            self.forward_yield(),
            self.yield_vol(),
            self.price_vol(),
            self.expiry_years()
        )
    }

    /// Forward dirty price per 100 at exercise settlement.
    #[getter]
    pub(crate) fn forward_dirty(&self) -> f64 {
        self.inner.forward_dirty
    }

    /// Forward yield on the dirty forward, compounded at the coupon
    /// frequency.
    #[getter]
    pub(crate) fn forward_yield(&self) -> f64 {
        self.inner.forward_yield
    }

    /// Forward modified duration at the forward yield, in years.
    #[getter]
    pub(crate) fn forward_duration(&self) -> f64 {
        self.inner.forward_duration
    }

    /// The yield vol read at `(expiry, forward_duration)`.
    #[getter]
    pub(crate) fn yield_vol(&self) -> f64 {
        self.inner.yield_vol
    }

    /// The price vol after the duration conversion: absolute per 100 under
    /// Normal, relative under Lognormal.
    #[getter]
    pub(crate) fn price_vol(&self) -> f64 {
        self.inner.price_vol
    }

    /// Accrued per 100 at exercise settlement.
    #[getter]
    pub(crate) fn accrued_at_exercise(&self) -> f64 {
        self.inner.accrued_at_exercise
    }

    /// The dirty cash strike per 100.
    #[getter]
    pub(crate) fn dirty_strike(&self) -> f64 {
        self.inner.dirty_strike
    }

    /// Expiry in years, Act/365F from valuation.
    #[getter]
    pub(crate) fn expiry_years(&self) -> f64 {
        self.inner.expiry_years
    }
}
