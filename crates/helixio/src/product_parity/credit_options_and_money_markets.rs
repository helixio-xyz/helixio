use super::*;

use helixrs::Side;
use helixrs::{
    Amortisation, CallableMoneyMarket, CdsOptionStyle, CreditDefaultSwapOption, CreditVolSurface,
    Schedule,
};
use pyo3::types::PyAnyMethods;

use crate::calendars::PySchedule;
use crate::products::{
    PyCallEntry, callable_money_market, credit_default_swap_option, credit_linked_money_market,
    money_market,
};
use crate::stores::PyCreditVolSurface;

/// The credit vol surface both markets carry: `(expiry_years, vol)`.
const CREDIT_VOLS: [(f64, f64); 3] = [(0.25, 0.42), (1.0, 0.48), (2.0, 0.51)];

/// The money-market trades' boundaries, stated verbatim on both surfaces.
fn money_market_dates() -> Vec<Date> {
    vec![
        trade(),
        d(2026, 11, 23),
        d(2027, 5, 21),
        d(2027, 11, 22),
        d(2028, 5, 22),
    ]
}

/// `money_market` through the binding, its schedule built by
/// `Schedule.from_dates` as a Python caller builds it.
fn py_money_market(
    kind: &str,
    direction: &str,
    rate: f64,
    amortisation: Option<&str>,
) -> PyInstrument {
    py_on(|py| {
        let schedule = py
            .get_type::<PySchedule>()
            .call_method1("from_dates", (money_market_dates(),))?;
        let schedule = schedule.cast::<PySchedule>()?.get();
        money_market(
            schedule,
            "USD",
            crate::vocab::Named::parsed(kind),
            crate::vocab::Named::parsed(direction),
            NOTIONAL,
            Some(rate),
            dc("ACT/360"),
            amortisation.map(crate::vocab::Named::parsed),
            None,
            None,
            0.0,
        )
    })
}

fn core_money_market(
    kind: MoneyMarketKind,
    direction: MoneyMarketDirection,
    rate: f64,
) -> MoneyMarket {
    MoneyMarket::fixed(
        kind,
        direction,
        usd(),
        &Schedule::from_dates(money_market_dates()).expect("a schedule"),
        DayCountFraction::Act360,
        NOTIONAL,
        rate,
    )
}

/// Options on credit default swaps — single name, with and without its
/// front-end protection, and on an index at its factor, struck on spread and
/// on price — and the money-market trades priced on a credit or on the
/// currency's Hull–White lattice: credit-linked, callable and puttable,
/// Bermudan and American.
#[test]
pub(super) fn credit_options_and_money_markets_match_the_core() {
    // --- CDS options: a forward-starting contract, struck before it starts ---------
    let expiry = d(2026, 11, 20);
    let start = d(2026, 12, 21);
    let surface = || CreditVolSurface::new(&CREDIT_VOLS).expect("well formed");
    let py_surface = PyCreditVolSurface::new(CREDIT_VOLS.to_vec()).expect("well formed");
    let m = py_credit_market("ACME", 0.012)
        .with_credit_vols(&cid("ACME").to_string(), &py_surface)
        .expect("a credit identity");
    let c = core_credit_market("ACME", 0.012).with_credit_vols(cid("ACME"), surface());
    let cds = credit_default_swap(
        trade(),
        "ACME",
        "USD",
        five_years(),
        None,
        NOTIONAL,
        0.01,
        crate::vocab::Named::parsed("buyer"),
        None,
        None,
        crate::vocab::Named::parsed("proportional"),
        Some(start),
    )
    .expect("well specified");
    let core_cds =
        CreditDefaultSwap::standard(&cds_standard(), trade(), "ACME", usd(), 5, NOTIONAL)
            .with_coupon(0.01)
            .build()
            .expect("a standard contract")
            .with_protection_start(start)
            .expect("inside the term");
    for (kind, short, style) in [
        ("payer", false, "single_name"),
        ("receiver", true, "single_name"),
        ("payer", false, "front_end_protection"),
        ("receiver", false, "front_end_protection"),
    ] {
        let option = credit_default_swap_option(
            &cds,
            expiry,
            0.0125,
            skd(kind),
            crate::vocab::Named::parsed(if short { "short" } else { "long" }),
            crate::vocab::Named::parsed(style),
            crate::vocab::Named::parsed("spread"),
        )
        .expect("well specified");
        let core_option = CreditDefaultSwapOption::new(
            core_cds.clone(),
            expiry,
            0.0125,
            skd(kind).value(),
            short,
            crate::vocab::Named::<CdsOptionStyle>::parsed(style).value(),
        )
        .expect("well formed");
        assert_eq!(py_npv(&option, &m), core_npv(&core_option, &c));
    }

    // The index style, on an index CDS taken at its factor.
    let m = py_credit_market("CDX.NA.IG.46", 0.012)
        .with_credit_vols(&cid("CDX.NA.IG.46").to_string(), &py_surface)
        .expect("a credit identity");
    let c =
        core_credit_market("CDX.NA.IG.46", 0.012).with_credit_vols(cid("CDX.NA.IG.46"), surface());
    let index = index_credit_default_swap(
        crate::vocab::Named::parsed("CDX.NA.IG"),
        trade(),
        46,
        five_years(),
        None,
        NOTIONAL,
        crate::vocab::Named::parsed("buyer"),
        1,
        Some(0.95),
        None,
        None,
        Some(start),
    )
    .expect("well specified");
    let core_index = IndexCreditDefaultSwap::standard(&cdx_na_ig(), trade(), 46, 5, NOTIONAL, true)
        .with_protection_start(start)
        .expect("inside the term")
        .with_index_factor(0.95)
        .expect("in range");
    let mut core_underlying = core_index.cds.clone();
    core_underlying.notional *= core_index.index_factor;
    for (kind, strike, strike_type) in [
        (Side::Payer, 0.0060, "spread"),
        (Side::Receiver, 0.0045, "spread"),
        (Side::Payer, 0.998, "price"),
    ] {
        let spelled = match kind {
            Side::Payer => "payer",
            Side::Receiver => "receiver",
        };
        let option = credit_default_swap_option(
            &index,
            expiry,
            strike,
            skd(spelled),
            crate::vocab::Named::parsed("long"),
            crate::vocab::Named::parsed("index"),
            crate::vocab::Named::parsed(strike_type),
        )
        .expect("well specified");
        let core_option = CreditDefaultSwapOption::new(
            core_underlying.clone(),
            expiry,
            strike,
            kind,
            false,
            CdsOptionStyle::Index,
        )
        .expect("well formed");
        let core_option = if strike_type == "price" {
            core_option.with_price_strike().expect("the index style")
        } else {
            core_option
        };
        assert_eq!(py_npv(&option, &m), core_npv(&core_option, &c));
    }

    // --- money markets on a credit, and on the Hull–White lattice ---------------------
    let m = py_credit_market("ACME", 0.02)
        .with_hull_white("USD", 0.03, crate::PyHullWhitePin::Flat(0.012))
        .expect("a currency");
    let c = core_credit_market("ACME", 0.02)
        .with_pinned_input(hull_white_mean_reversion_label(usd()), 0.03)
        .with_pinned_input(hull_white_sigma_label(usd()), 0.012);
    let acme = cid("ACME").to_string();

    let loan = py_money_market("loan", "lend", 0.05, None);
    let core_loan = core_money_market(MoneyMarketKind::Loan, MoneyMarketDirection::Lend, 0.05);
    let deposit = py_money_market("deposit", "borrow", 0.045, Some("Straight-Line"));
    let core_deposit = core_money_market(
        MoneyMarketKind::Deposit,
        MoneyMarketDirection::Borrow,
        0.045,
    )
    .amortising(Amortisation::StraightLine)
    .expect("a fixed trade");

    // Credit-linked: the servicing survival-weighted, recovery on the outstanding.
    let linked_loan = credit_linked_money_market(&loan, &acme).expect("well specified");
    let core_linked_loan = core_loan
        .clone()
        .credit_linked(cid("ACME"))
        .expect("a fixed trade");
    let linked_deposit = credit_linked_money_market(&deposit, &acme).expect("well specified");
    let core_linked_deposit = core_deposit
        .clone()
        .credit_linked(cid("ACME"))
        .expect("a fixed trade");
    for (py, core) in [
        (&linked_loan, &core_linked_loan),
        (&linked_deposit, &core_linked_deposit),
    ] {
        assert_eq!(py_npv(py, &m), core_npv(core, &c));
        assert_eq!(py_par(py, &m), core_par(core, &c));
        assert_eq!(py_par_spread(py, &m), core_par_spread(core, &c));
    }

    // Callable: risk-free Bermudan calls, a credit stated with American
    // exercise, and a credit-linked trade passed in carrying its credit.
    let calls = || {
        vec![
            PyCallEntry::Clean(d(2026, 11, 23), 100.0, ck("call")),
            PyCallEntry::Clean(d(2027, 11, 22), 100.0, ck("call")),
        ]
    };
    let core_calls = || {
        vec![
            Callability::call(d(2026, 11, 23), 100.0),
            Callability::call(d(2027, 11, 22), 100.0),
        ]
    };
    let callable = callable_money_market(
        &loan,
        calls(),
        None,
        crate::vocab::Named::parsed("bermudan"),
    )
    .expect("well specified");
    let core_callable =
        CallableMoneyMarket::new(core_loan.clone(), core_calls()).expect("well formed");
    assert_eq!(py_npv(&callable, &m), core_npv(&core_callable, &c));

    let american = callable_money_market(
        &loan,
        calls(),
        Some(&acme),
        crate::vocab::Named::parsed("american"),
    )
    .expect("well specified");
    let core_american = CallableMoneyMarket::new(core_loan, core_calls())
        .expect("well formed")
        .credit_linked(cid("ACME"))
        .with_american_exercise();
    assert_eq!(py_npv(&american, &m), core_npv(&core_american, &c));

    let puttable = callable_money_market(
        &linked_deposit,
        vec![PyCallEntry::Clean(d(2027, 5, 21), 100.0, ck("put"))],
        None,
        crate::vocab::Named::parsed("bermudan"),
    )
    .expect("well specified");
    let core_puttable = CallableMoneyMarket::new(
        core_linked_deposit.money_market.clone(),
        vec![Callability::put(d(2027, 5, 21), 100.0)],
    )
    .expect("well formed")
    .credit_linked(cid("ACME"));
    assert_eq!(py_npv(&puttable, &m), core_npv(&core_puttable, &c));
}
