//! A credit index rolls a new series every six months.
//!
//! Series roll on the 20th of March and September, six months a series from
//! each family's anchor: CDX.NA.IG Series 45 and iTraxx Europe Series 44, both
//! taken here as the September 2025 roll. A series matures three months after
//! its roll and its tenor on; an off-the-run series keeps the maturity it was
//! launched with.
//!
//! CDX North America High Yield rolls a week later, on the 27th (the S&P CDX
//! rules; series 46 and 47 first traded on 27 March and 28 September 2026),
//! and still matures on the 20th. iTraxx Crossover rolls with iTraxx Europe.

use crate::common::d;
use helixrs::IndexCreditDefaultSwap;
use helixrs::statics::templates::credit::{
    CreditIndexFamily, cdx_na_hy, cdx_na_ig, itraxx_europe, itraxx_xover,
};

#[test]
fn a_series_rolls_every_six_months_from_its_anchor() {
    let cdx = cdx_na_ig();
    assert_eq!(cdx.series_roll(45), d(2025, 9, 20));
    assert_eq!(cdx.series_roll(46), d(2026, 3, 20));
    assert_eq!(cdx.series_roll(44), d(2025, 3, 20));
    assert_eq!(cdx.series_roll(1), d(2003, 9, 20));
    assert_eq!(cdx.on_the_run(d(2025, 9, 19)), 44);
    assert_eq!(cdx.on_the_run(d(2025, 9, 20)), 45);
    assert_eq!(cdx.on_the_run(d(2026, 3, 19)), 45);
    assert_eq!(cdx.on_the_run(d(2026, 5, 21)), 46);
    assert_eq!(itraxx_europe().on_the_run(d(2026, 5, 21)), 45);
}

#[test]
fn a_series_matures_three_months_after_its_roll_and_its_tenor_on() {
    let cdx = cdx_na_ig();
    assert_eq!(cdx.series_maturity(45, 5), d(2030, 12, 20));
    assert_eq!(cdx.series_maturity(46, 5), d(2031, 6, 20));
    assert_eq!(cdx.series_maturity(46, 10), d(2036, 6, 20));
    assert_eq!(cdx.series_maturity(44, 3), d(2028, 6, 20));
}

#[test]
fn an_off_the_run_series_keeps_its_launch_maturity() {
    let trade = d(2026, 5, 21);
    let on = IndexCreditDefaultSwap::standard(&cdx_na_ig(), trade, 46, 5, 1e7, true);
    let off = IndexCreditDefaultSwap::standard(&cdx_na_ig(), trade, 44, 5, 1e7, true);
    let last = |i: &IndexCreditDefaultSwap| *i.cds.protection_grid.last().expect("a grid");
    assert_eq!(last(&on), d(2031, 6, 20));
    assert_eq!(last(&off), d(2030, 6, 20));
    assert_eq!(off.index().expect("an index").to_string(), "CDX.NA.IG.44v1");
}

#[test]
fn the_four_families_state_their_currency_coupon_and_recovery() {
    let rows = [
        ("CDX.NA.IG", "USD", 0.01, 0.40),
        ("CDX.NA.HY", "USD", 0.05, 0.30),
        ("ITRAXX.EUROPE", "EUR", 0.01, 0.40),
        ("ITRAXX.XOVER", "EUR", 0.05, 0.40),
    ];
    for (family, currency, coupon, recovery) in rows {
        let template = family
            .parse::<CreditIndexFamily>()
            .expect("a registered family")
            .template();
        assert_eq!(template.family, family);
        assert_eq!(template.currency, currency, "{family}");
        assert_eq!(template.standard_coupon, coupon, "{family}");
        assert_eq!(template.standard_recovery, recovery, "{family}");
    }
}

#[test]
fn a_new_family_books_at_its_own_coupon() {
    let trade = d(2026, 11, 18);
    let hy = IndexCreditDefaultSwap::standard(&cdx_na_hy(), trade, 47, 5, 1e7, true);
    let xover = IndexCreditDefaultSwap::standard(&itraxx_xover(), trade, 46, 5, 1e7, true);
    let coupon = |i: &IndexCreditDefaultSwap| {
        i.cds
            .premium
            .coupons()
            .first()
            .and_then(helixrs::AnyCoupon::contract_rate)
    };
    assert_eq!(coupon(&hy), Some(0.05));
    assert_eq!(coupon(&xover), Some(0.05));
    assert_eq!(hy.index().expect("an index").to_string(), "CDX.NA.HY.47v1");
    assert_eq!(
        xover.index().expect("an index").to_string(),
        "ITRAXX.XOVER.46v1"
    );
}

#[test]
fn an_unregistered_family_is_refused_naming_the_four() {
    let message = "CDX.NA.XO"
        .parse::<CreditIndexFamily>()
        .expect_err("not a family")
        .to_string();
    for family in [
        "CDX.NA.XO",
        "CDX.NA.IG",
        "CDX.NA.HY",
        "ITRAXX.EUROPE",
        "ITRAXX.XOVER",
    ] {
        assert!(message.contains(family), "{message}");
    }
}

#[test]
fn high_yield_rolls_a_week_after_investment_grade() {
    let (ig, hy) = (cdx_na_ig(), cdx_na_hy());
    assert_eq!(hy.series_roll(45), d(2025, 9, 27));
    assert_eq!(hy.series_roll(46), d(2026, 3, 27));
    assert_eq!(hy.series_roll(47), d(2026, 9, 27));
    // Between the two rolls the investment-grade index is a series ahead.
    assert_eq!(ig.on_the_run(d(2026, 9, 22)), 47);
    assert_eq!(hy.on_the_run(d(2026, 9, 22)), 46);
    assert_eq!(hy.on_the_run(d(2026, 9, 26)), 46);
    assert_eq!(hy.on_the_run(d(2026, 9, 27)), 47);
    assert_eq!(hy.on_the_run(d(2026, 3, 26)), 45);
    assert_eq!(hy.on_the_run(d(2026, 3, 27)), 46);
    assert_eq!(hy.on_the_run(d(2026, 11, 18)), 47);
}

#[test]
fn crossover_rolls_with_itraxx_europe() {
    let (main, xover) = (itraxx_europe(), itraxx_xover());
    for date in [
        d(2026, 3, 19),
        d(2026, 3, 20),
        d(2026, 9, 19),
        d(2026, 9, 20),
        d(2026, 11, 18),
    ] {
        assert_eq!(xover.on_the_run(date), main.on_the_run(date), "{date}");
    }
    assert_eq!(xover.on_the_run(d(2026, 11, 18)), 46);
    assert_eq!(xover.series_roll(46), d(2026, 9, 20));
}

#[test]
fn a_series_matures_on_the_twentieth_whatever_day_it_rolled() {
    let hy = cdx_na_hy();
    assert_eq!(hy.series_maturity(47, 5), d(2031, 12, 20));
    assert_eq!(hy.series_maturity(47, 3), d(2029, 12, 20));
    assert_eq!(hy.series_maturity(46, 5), d(2031, 6, 20));
    assert_eq!(hy.series_maturity(46, 10), d(2036, 6, 20));
    assert_eq!(itraxx_xover().series_maturity(46, 5), d(2031, 12, 20));
    // The families that roll on the 20th are where they were.
    assert_eq!(cdx_na_ig().series_maturity(46, 5), d(2031, 6, 20));
    assert_eq!(itraxx_europe().series_maturity(45, 5), d(2031, 6, 20));
}
