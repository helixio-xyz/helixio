//! Exchange conversion factors: the formulas' own properties.
//!
//! CME's Treasury formula (*Calculating U.S.
//! Treasury Futures Conversion Factors*) and Eurex's EUR-denominated bond
//! formula, and its Euro-BTP and CHF-denominated bond formulas, each price a
//! bond at the contract's notional coupon, so a bond paying that coupon is
//! worth about par.

use crate::common::d;
use helixrs::{
    CmeMaturityRounding, cme_conversion_factor, eurex_btp_conversion_factor,
    eurex_chf_conversion_factor, eurex_conversion_factor,
};

#[test]
fn a_coupon_at_the_notional_is_about_par() {
    // A 6% bond delivered into a 6% contract is worth about par; the CME
    // factor rounds the coupon to an eighth, so 5.99% counts as 6%.
    let cme = cme_conversion_factor(
        0.0599,
        d(2036, 5, 15),
        d(2026, 3, 1),
        CmeMaturityRounding::Quarter,
    );
    assert!((cme - 1.0).abs() < 2e-3, "{cme}");
    // Near par between coupon dates, where the stub is simple interest…
    let between = eurex_conversion_factor(
        0.06,
        d(2035, 1, 4),
        d(2026, 3, 10),
        d(2020, 1, 4),
        d(2021, 1, 4),
        0.06,
    );
    assert!((between - 1.0).abs() < 1e-3, "{between}");
    // …and par exactly on one.
    let on_date = eurex_conversion_factor(
        0.06,
        d(2035, 1, 4),
        d(2026, 1, 4),
        d(2020, 1, 4),
        d(2021, 1, 4),
        0.06,
    );
    assert!((on_date - 1.0).abs() < 1e-6, "{on_date}");
}

#[test]
fn a_btp_at_the_notional_coupon_is_about_par() {
    // 1 March and 1 September coupons: those on a weekend pay the Monday, a
    // few days' discount each, 2e-5 below par in all (unrolled, it is par to
    // the last bit: the unit test beside the formula).
    let btp = |delivery| {
        eurex_btp_conversion_factor(
            0.06,
            d(2035, 3, 1),
            delivery,
            d(2020, 3, 1),
            d(2020, 9, 1),
            0.06,
        )
    };
    assert!(
        (btp(d(2026, 9, 1)) - 1.0).abs() < 1e-4,
        "{}",
        btp(d(2026, 9, 1))
    );
    assert!(
        (btp(d(2026, 12, 10)) - 1.0).abs() < 1e-3,
        "{}",
        btp(d(2026, 12, 10))
    );
    // Seven decimals.
    let low = eurex_btp_conversion_factor(
        0.03,
        d(2035, 3, 1),
        d(2026, 12, 10),
        d(2020, 3, 1),
        d(2020, 9, 1),
        0.06,
    );
    assert!(
        low < 0.85 && ((low * 1e7).round() - low * 1e7).abs() < 1e-6,
        "{low}"
    );
}

#[test]
fn a_chf_factor_follows_the_documents_whole_months_and_years() {
    // Nine whole years to a 20 June 2035 maturity from 10 March 2026, three
    // full months to the June coupon: f = 0.25, n = 9.
    let cf = eurex_chf_conversion_factor(0.015, d(2035, 6, 20), d(2026, 3, 10), 0.06);
    assert!((cf - 0.687_421_647_371_584_3).abs() < 1e-14, "{cf}");
    // On a coupon date there is no full month: f = 1, n − 1, and a bond at
    // the notional coupon is par.
    let par = eurex_chf_conversion_factor(0.06, d(2035, 6, 20), d(2026, 6, 20), 0.06);
    assert!((par - 1.0).abs() < 1e-14, "{par}");
}
