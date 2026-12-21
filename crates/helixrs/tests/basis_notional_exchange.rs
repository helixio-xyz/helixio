//! The EUR/USD ESTR–SOFR basis comes in a
//! non-resetting form beside the MTM one. The `-NR` swap exchanges principal
//! at start and end at the struck FX and nothing between; the MTM swap still
//! resets its USD notional.

use crate::common::d;
use helixrs::statics::templates::xccy::{eur_usd_estr_sofr_basis_nr, eur_usd_estr_sofr_basis_q};
use helixrs::{AnyCoupon, CrossCurrencySwap, Direction};
use jiff::civil::Date;

const EUR_NOTIONAL: f64 = 10_000_000.0;
const FX_RATE: f64 = 1.10; // USD per EUR

fn redemptions(swap: &CrossCurrencySwap) -> Vec<(Date, f64)> {
    swap.pay
        .coupons
        .coupons()
        .iter()
        .filter_map(|c| match c {
            AnyCoupon::Redemption(r) => Some((r.payment_date, r.amount)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_non_resetting_basis_exchanges_principal_at_start_and_end_only() {
    let (start, end) = (d(2026, 10, 21), d(2031, 10, 21));
    let swap = CrossCurrencySwap::from_template(
        &eur_usd_estr_sofr_basis_nr(),
        start,
        end,
        EUR_NOTIONAL,
        FX_RATE,
        -0.0020,
    )
    .expect("a floating-floating template");
    assert_eq!(swap.resetting_leg, None);
    assert_eq!(swap.pay.currency.to_string(), "USD");
    let flows = redemptions(&swap);
    assert_eq!(flows.len(), 2, "{flows:?}");
    let usd = EUR_NOTIONAL * FX_RATE;
    assert_eq!(flows[0].0, start);
    assert_eq!(flows[1].0, end);
    assert!((flows[0].1.abs() - usd).abs() < 1e-6, "{flows:?}");
    assert!((flows[1].1.abs() - usd).abs() < 1e-6, "{flows:?}");
    assert!(
        flows[0].1 * flows[1].1 < 0.0,
        "start and end flows go opposite ways"
    );
}

#[test]
fn the_mtm_basis_still_resets_its_usd_notional() {
    let swap = CrossCurrencySwap::from_template(
        &eur_usd_estr_sofr_basis_q(),
        d(2026, 10, 21),
        d(2031, 10, 21),
        EUR_NOTIONAL,
        FX_RATE,
        -0.0020,
    )
    .expect("a floating-floating template");
    assert_eq!(swap.resetting_leg, Some(Direction::Pay));
}

/// Dates that admit no schedule are refused to the caller.
#[test]
fn inverted_dates_are_refused() {
    let (start, end) = (d(2031, 10, 21), d(2026, 10, 21));
    let refused = CrossCurrencySwap::from_template(
        &eur_usd_estr_sofr_basis_nr(),
        start,
        end,
        EUR_NOTIONAL,
        FX_RATE,
        -0.0020,
    )
    .expect_err("the termination precedes the effective date");
    assert!(matches!(
        refused,
        helixrs::instruments::rates::CrossCurrencyError::Dates { .. }
    ));
    assert!(
        refused
            .to_string()
            .ends_with("the termination 2026-10-21 must fall after the effective date 2031-10-21"),
        "{refused}"
    );
}
