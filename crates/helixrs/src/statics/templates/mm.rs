//! Money-market templates for single-currency curve calibration and pricing.
//!
//! Each template supplies the conventions for a tagged pillar and builds a
//! product that the market context can price.
//!
//! - `MoneyMarket` deposits accrue simple interest to the adjusted maturity.
//! - `RateFuture` contracts cover a forward accrual of fixed length.
//! - `FRA` templates build a `ForwardRateAgreement` on a projection curve.
//!
//! An overnight deposit uses its contract rate independently of published
//! fixings. This lets the deposit determine the first discount factor even
//! when the overnight fixing for the valuation date is available. See
//! `tests/money_market_deposit.rs` for the `USD-SOFR-DEPO` calibration case.

use super::irs::ibor_index;
use super::{DepositTemplate, FraTemplate, FutureReference, FutureTemplate, LastTrading, TickRule};
use crate::statics::calendars::center;
use crate::statics::conventions::AccrualCompounding;
use crate::statics::conventions::BusinessDayConvention;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::indices::{AnyIndex, registry as index_registry};
use crate::statics::time::period::{Period, PeriodUnit};

/// Builder for a forward-rate-agreement template. `name` doubles as the registry
/// code; the index conventions (forward-curve name, accrual period, day-count) are
/// resolved from the index registry by `index_code`, so the FRA pins the same
/// forward curve as the index's vanilla swap.
fn fra(
    name: &str,
    index_code: &str,
    calendar_center: &str,
    business_day_convention: BusinessDayConvention,
) -> FraTemplate {
    FraTemplate {
        name: name.to_string(),
        index: ibor_index(index_code),
        calendar: center(calendar_center),
        business_day_convention,
    }
}

/// Builder for a money-market deposit template. `name` doubles as the registry code.
fn deposit(
    name: &str,
    currency: &str,
    calendar_center: &str,
    day_count: DayCountFraction,
    business_day_convention: BusinessDayConvention,
) -> DepositTemplate {
    DepositTemplate {
        name: name.to_string(),
        currency: currency.to_string(),
        day_count,
        calendar: center(calendar_center),
        business_day_convention,
    }
}

/// The projection-curve key (`"SOFR"`, `"EURIBOR"`) **and** ISO currency of any rate
/// index (overnight or term), resolved by code. The currency is not recoverable from
/// the name — `"SOFR"` does not say USD — so a template that needs both takes both
/// from one lookup.
///
/// # Panics
/// On a code the index registry does not hold: a wiring error in a template row.
fn rate_index_name_and_currency(code: &str) -> (String, String) {
    match index_registry::lookup(code) {
        Some(AnyIndex::Ibor(i)) => (i.name, i.currency),
        Some(AnyIndex::Overnight(i)) => (i.name, i.currency),
        _ => panic!("template references unknown rate index code: {code}"),
    }
}

/// Builder for a rate-future template. `name` doubles as the registry code; the
/// underlying index is resolved from the index registry by `index_code`, so
/// `index_name` carries the projection-curve key the contract's forwards belong to
/// (the join key projection-side futures pillars validate against); the contract
/// accrual length is `period_months` months.
/// `contract_notional` and `contract_accrual` are the published contract
/// specification, and `contract_accrual` is the exchange's fixed period fraction —
/// not the accrual of `day_count` over the real contract dates. See
/// [`FutureTemplate::contract_accrual`] for why conflating the two misprices the
/// contract's bp value by 1.1%–2.2%. `accumulation` says how the contract's
/// daily overnight rates combine into its settlement rate (`None` for a
/// term-rate contract); see [`FutureTemplate::accumulation`].
#[allow(clippy::too_many_arguments)]
fn rate_future(
    name: &str,
    index_code: &str,
    calendar_center: &str,
    period_months: i32,
    day_count: DayCountFraction,
    business_day_convention: BusinessDayConvention,
    contract_notional: f64,
    contract_accrual: f64,
    reference: FutureReference,
    accumulation: Option<AccrualCompounding>,
    last_trading: LastTrading,
    tick: TickRule,
) -> FutureTemplate {
    let (index_name, currency) = rate_index_name_and_currency(index_code);
    FutureTemplate {
        name: name.to_string(),
        index_name,
        index_code: index_code.to_string(),
        currency,
        period: Period::new(period_months, PeriodUnit::Month),
        day_count,
        contract_notional,
        contract_accrual,
        calendar: center(calendar_center),
        exchange_calendar: None,
        business_day_convention,
        reference,
        accumulation,
        last_trading,
        tick,
    }
}

templates! {
    group = "mm",
    variant = Deposit,
    ty = DepositTemplate,
    builder = deposit,
    table = MM_DEPOSIT,
    {
        usd_sofr_depo = "USD-SOFR-DEPO"
            => ("USD", "USNY.SOFR", DayCountFraction::Act360, BusinessDayConvention::ModifiedFollowing),
        eur_estr_depo = "EUR-ESTR-DEPO"
            => ("EUR", "EUTA", DayCountFraction::Act360, BusinessDayConvention::ModifiedFollowing),
        gbp_sonia_depo = "GBP-SONIA-DEPO"
            => ("GBP", "GBLO", DayCountFraction::Act365Fixed, BusinessDayConvention::ModifiedFollowing),
    }
}

templates! {
    group = "mm",
    variant = Future,
    ty = FutureTemplate,
    builder = rate_future,
    table = MM_FUTURE,
    {
        // CME 3M SOFR (SR3): SOFR compounded over the IMM quarter, 1,000,000
        // USD notional on a fixed quarter, so 2,500 USD per price point and
        // 25 USD per basis point.
        usd_sofr_3m_fut = "USD-SOFR-3M-FUT"
            => ("USD-SOFR", "USNY.SOFR", 3, DayCountFraction::Act360, BusinessDayConvention::ModifiedFollowing, 1_000_000.0, 0.25, FutureReference::ImmQuarter, Some(AccrualCompounding::Compounded), LastTrading::BusinessDayBeforeEnd, TickRule::CmeFourMonthWindow { near: 0.0025, far: 0.005 }),
        // CME 1M SOFR (SR1, rulebook ch. 461): the arithmetic average of daily
        // SOFR over the contract month, 4,167 USD per IMM index point — a
        // 5,000,000 USD month of 1/12 — so 41.67 USD per basis point.
        usd_sofr_1m_fut = "USD-SOFR-1M-FUT"
            => ("USD-SOFR", "USNY.SOFR", 1, DayCountFraction::Act360, BusinessDayConvention::ModifiedFollowing, 5_000_000.0, 1.0 / 12.0, FutureReference::CalendarMonth, Some(AccrualCompounding::Simple), LastTrading::LastBusinessDayOfMonth, TickRule::Unstated),
        // CBOT 30-day Fed Funds (ZQ, rulebook ch. 22): the average daily
        // effective Fed Funds rate over the delivery month on 5,000,000 USD
        // for a 30/360 month, so 41.67 USD per basis point.
        usd_effr_1m_fut = "USD-EFFR-1M-FUT"
            => ("USD-EFFR", "USNY", 1, DayCountFraction::Act360, BusinessDayConvention::ModifiedFollowing, 5_000_000.0, 1.0 / 12.0, FutureReference::CalendarMonth, Some(AccrualCompounding::Simple), LastTrading::LastBusinessDayOfMonth, TickRule::Unstated),
        // ICE 3M SONIA: SONIA compounded over the IMM quarter, 1,000,000 GBP
        // on a fixed quarter, so 25 GBP per basis point.
        gbp_sonia_3m_fut = "GBP-SONIA-3M-FUT"
            => ("GBP-SONIA", "GBLO", 3, DayCountFraction::Act365Fixed, BusinessDayConvention::ModifiedFollowing, 1_000_000.0, 0.25, FutureReference::ImmQuarter, Some(AccrualCompounding::Compounded), LastTrading::BusinessDayBeforeEnd, TickRule::FrontFromMonthBefore { near: 0.0025, far: 0.005 }),
        // 3M €STR: €STR compounded over the IMM quarter, 1,000,000 EUR on a
        // fixed quarter, so 25 EUR per basis point.
        eur_estr_3m_fut = "EUR-ESTR-3M-FUT"
            => ("EUR-ESTR", "EUTA", 3, DayCountFraction::Act360, BusinessDayConvention::ModifiedFollowing, 1_000_000.0, 0.25, FutureReference::ImmQuarter, Some(AccrualCompounding::Compounded), LastTrading::Unstated, TickRule::Unstated),
        // 3M SARON: SARON compounded over the IMM quarter, 1,000,000 CHF on a
        // fixed quarter, so 25 CHF per basis point.
        chf_saron_3m_fut = "CHF-SARON-3M-FUT"
            => ("CHF-SARON", "CHZU", 3, DayCountFraction::Act360, BusinessDayConvention::ModifiedFollowing, 1_000_000.0, 0.25, FutureReference::ImmQuarter, Some(AccrualCompounding::Compounded), LastTrading::BusinessDayBeforeEnd, TickRule::Unstated),
        // Montréal Exchange 3M CORRA (CRA): CORRA compounded over the IMM
        // quarter, 1,000,000 CAD on a fixed quarter, so 25 CAD per basis point.
        cad_corra_3m_fut = "CAD-CORRA-3M-FUT"
            => ("CAD-CORRA", "CATO", 3, DayCountFraction::Act365Fixed, BusinessDayConvention::ModifiedFollowing, 1_000_000.0, 0.25, FutureReference::ImmQuarter, Some(AccrualCompounding::Compounded), LastTrading::BusinessDayBeforeEnd, TickRule::Unstated),
        // ICE 3M EURIBOR (I): 1,000,000 EUR notional on a fixed quarter, so
        // 2,500 EUR per price point and 25 EUR per basis point. A term rate:
        // it settles on one fixing, so nothing accumulates.
        eur_euribor_3m_fut = "EUR-EURIBOR-3M-FUT"
            => ("EUR-EURIBOR-3M", "EUTA", 3, DayCountFraction::Act360, BusinessDayConvention::ModifiedFollowing, 1_000_000.0, 0.25, FutureReference::ImmQuarter, None, LastTrading::TwoBusinessDaysBeforeStart, TickRule::Unstated),
    }
}

templates! {
    group = "mm",
    variant = Fra,
    ty = FraTemplate,
    builder = fra,
    table = MM_FRA,
    {
        eur_euribor_3m_fra = "EUR-EURIBOR-3M-FRA"
            => ("EUR-EURIBOR-3M", "EUTA", BusinessDayConvention::ModifiedFollowing),
        eur_euribor_6m_fra = "EUR-EURIBOR-6M-FRA"
            => ("EUR-EURIBOR-6M", "EUTA", BusinessDayConvention::ModifiedFollowing),
    }
}
