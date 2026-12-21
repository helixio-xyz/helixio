//! A constructor's refusal is a typed cause with its own message, carried by
//! the crate's error: no public function returns a bare string.

use crate::common::d;
use helixrs::instruments::mortgage::{MortgageError, MortgagePool, MortgageTerms, Prepayment};
use helixrs::{
    Error, IndexRegistryError, MoneyMarketError, OvernightSettingsError, RatchetError,
    ScheduledProductError,
};
use std::collections::BTreeSet;

fn distinct(messages: &[&str]) {
    let unique: BTreeSet<&str> = messages.iter().copied().collect();
    assert_eq!(unique.len(), messages.len(), "one message per cause");
    assert!(messages.iter().all(|m| !m.is_empty()));
}

#[test]
fn every_fixed_cause_has_its_own_message() {
    let scheduled: Vec<&str> = ScheduledProductError::ALL
        .iter()
        .map(|c| c.message())
        .collect();
    assert!(scheduled.len() > 40);
    distinct(&scheduled);
    distinct(
        &OvernightSettingsError::ALL
            .iter()
            .map(|c| c.message())
            .collect::<Vec<_>>(),
    );
    distinct(
        &RatchetError::ALL
            .iter()
            .map(|c| c.message())
            .collect::<Vec<_>>(),
    );
    distinct(
        &helixrs::MortgageModelError::ALL
            .iter()
            .map(|c| c.message())
            .collect::<Vec<_>>(),
    );
    distinct(
        &helixrs::FxPathError::ALL
            .iter()
            .map(|c| c.message())
            .collect::<Vec<_>>(),
    );
    assert_eq!(
        ScheduledProductError::EmptyBond.to_string(),
        ScheduledProductError::EmptyBond.message()
    );
}

#[test]
fn a_ratchet_names_what_it_refused() {
    assert_eq!(
        helixrs::ratchet_rates(0.03, -0.005, 0.003, &[0.04]),
        Err(RatchetError::NegativeLimits)
    );
    assert_eq!(
        helixrs::ratchet_rates(0.03, 0.005, 0.003, &[f64::NAN]),
        Err(RatchetError::NonFiniteReset)
    );
}

#[test]
fn a_mortgage_reading_names_what_it_refused() {
    let pool = MortgagePool::new(
        MortgageTerms {
            currency: helixrs::Currency::USD,
            start: d(2026, 1, 31),
            original_months: 180,
            remaining_months: 162,
            original_balance: 800_000.0,
            factor: 0.875,
            wac: 0.058,
            pass_through: 0.052,
            delay_days: 12,
        },
        Prepayment::Psa(125.0),
    )
    .expect("a pool");
    let settlement = d(2026, 2, 2);
    assert_eq!(
        pool.mortgage_price(settlement, f64::NAN),
        Err(MortgageError::Yield)
    );
    assert_eq!(
        pool.mortgage_yield(settlement, -1.0),
        Err(MortgageError::Price)
    );
    let late = d(2090, 1, 1);
    assert_eq!(pool.mortgage_wal(late), Err(MortgageError::NoPrincipalLeft));
}

#[test]
fn an_index_registration_names_the_clash() {
    let sofr = helixrs::index("USD-SOFR").expect("a built-in index");
    let refused = helixrs::register_index("USD-SOFR", sofr, false).expect_err("a built-in code");
    assert_eq!(refused, IndexRegistryError::BuiltIn("USD-SOFR".to_owned()));
    assert!(refused.to_string().contains("replace=true"));
}

#[test]
fn a_horizon_names_the_spelling_it_refused() {
    let refused = "soon".parse::<helixrs::Horizon>().expect_err("no horizon");
    assert_eq!(refused, helixrs::HorizonParseError("soon".to_owned()));
    assert!(refused.to_string().contains("\"soon\""));
}

#[test]
fn the_crate_error_carries_each() {
    fn carried(error: impl Into<Error>) -> String {
        error.into().to_string()
    }
    assert!(carried(ScheduledProductError::EmptyBond).contains("empty bond"));
    assert!(carried(OvernightSettingsError::SpreadNotFinite).contains("finite"));
    assert!(carried(RatchetError::NegativeLimits).contains("nonnegative"));
    assert!(carried(MoneyMarketError::MakeWhole).contains("make-whole"));
    assert!(carried(MortgageError::Price).contains("positive"));
    assert!(carried(IndexRegistryError::Poisoned).contains("poisoned"));
    assert!(carried(helixrs::HorizonParseError("x".to_owned())).contains("horizon"));
}
