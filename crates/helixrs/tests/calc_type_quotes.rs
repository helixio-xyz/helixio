//! A bond's calculation type reaching its numbers: the yield it quotes when no
//! convention is named, the day count its accrued interest is counted on, and
//! the final-period rule of the Turkish and South African conventions.
//!
//! All securities are synthetic. Expected prices use explicit cash flows and
//! independently specified accrual fractions, with par equal to 100.

use crate::common::d;

use helixrs::statics::securities::CouponType;
use helixrs::statics::securities::PriceBasis;
use helixrs::{
    BondStatic, DayCountFraction, FixedRateBond, Frequency, YieldQuoteConvention,
    yield_from_dirty_price,
};

fn fixed(id: &str, coupon: f64, frequency: Frequency, calc_method: Option<u16>) -> BondStatic {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: id.into(),
        currency: helixrs::Currency::USD,
        coupon_rate: coupon,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: frequency,
        face_amount: 100.0,
        issue: d(2023, 11, 15),
        maturity: d(2033, 11, 15),
    });
    stat.calc_method = calc_method;
    stat
}

// --- A bond with no convention named reads on its own basis -------------------

/// For the street codes (US street, gilts, Bunds, OATs), with no convention
/// named, the yield is the compound yield on the static's own quoted basis.
#[test]
fn a_compounding_calc_type_quotes_on_the_statics_own_basis() {
    let settlement = d(2026, 10, 5);
    for code in [1, 26, 60, 89] {
        for frequency in [Frequency::SemiAnnual, Frequency::Annual] {
            let stat = fixed("XS0000000001", 0.045, frequency, Some(code));
            let bond = FixedRateBond::from_static(&stat).expect("a registered calc type");
            let dirty = 98.5 + bond.accrued(settlement);
            let ours = bond
                .yield_(
                    98.5,
                    settlement,
                    PriceBasis::Clean,
                    YieldQuoteConvention::Default,
                    None,
                )
                .expect("a yield");
            let on_basis =
                yield_from_dirty_price(&bond, dirty, settlement, stat.quoted_yield_basis())
                    .expect("a yield");
            assert!(
                (ours - on_basis).abs() < 1e-12,
                "calc type {code} at {frequency:?}: {ours} against {on_basis}"
            );
        }
    }
}

// --- A calculation type's quote method -----------------------------------------

fn egytb(calc_method: Option<u16>) -> BondStatic {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "TEST-EGP".into(),
        currency: helixrs::Currency::EGP,
        coupon_rate: 0.0,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::Act365Fixed,
        payment_frequency: Frequency::Annual,
        face_amount: 100.0,
        issue: d(2026, 1, 1),
        maturity: d(2027, 1, 1),
    });
    stat.calc_method = calc_method;
    stat
}

fn default_yield(bond: &FixedRateBond, clean: f64, settlement: jiff::civil::Date) -> f64 {
    bond.yield_(
        clean,
        settlement,
        PriceBasis::Clean,
        YieldQuoteConvention::Default,
        None,
    )
    .expect("a yield")
}

#[test]
fn an_interest_at_maturity_bill_quotes_simple_interest() {
    let bond = FixedRateBond::from_static(&egytb(Some(990))).expect("990 is registered");
    let settlement = d(2026, 7, 1);
    let days = f64::from((d(2027, 1, 1) - settlement).get_days());
    let simple = (100.0 / 96.0 - 1.0) * 365.0 / days;
    let ours = default_yield(&bond, 96.0, settlement);
    assert!((ours - simple).abs() < 1e-10, "{ours} against {simple}");
    let back = bond.price(
        ours,
        settlement,
        PriceBasis::Clean,
        YieldQuoteConvention::Default,
        None,
    );
    assert!((back - 96.0).abs() < 1e-9, "{back}");
}

#[test]
fn a_named_convention_still_wins() {
    let bond = FixedRateBond::from_static(&egytb(Some(990))).expect("990 is registered");
    let plain = FixedRateBond::from_static(&egytb(None)).expect("a bill");
    let settlement = d(2026, 7, 1);
    for named in [
        YieldQuoteConvention::Annual,
        YieldQuoteConvention::SemiAnnual,
    ] {
        let ours = bond
            .yield_(96.0, settlement, PriceBasis::Clean, named, None)
            .expect("a yield");
        let theirs = plain
            .yield_(96.0, settlement, PriceBasis::Clean, named, None)
            .expect("a yield");
        assert!((ours - theirs).abs() < 1e-14, "{named:?}");
    }
}

#[test]
fn a_static_without_a_calc_type_quotes_as_before() {
    let bond = FixedRateBond::from_static(&egytb(None)).expect("a bill");
    assert_eq!(bond.quote_method, None);
    assert_eq!(bond.accrued_day_count, None);
    let settlement = d(2026, 7, 1);
    // The compound yield at the bond's own frequency.
    let ours = default_yield(&bond, 96.0, settlement);
    let compound = yield_from_dirty_price(
        &bond,
        96.0,
        settlement,
        helixrs::YieldBasis::compounded(Frequency::Annual),
    )
    .expect("a yield");
    assert!((ours - compound).abs() < 1e-14);
}

// --- A calculation type's accrued basis ----------------------------------------

fn south_african() -> BondStatic {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "TEST-ZAR".into(),
        currency: helixrs::Currency::ZAR,
        coupon_rate: 0.06,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2025, 7, 31),
        maturity: d(2029, 1, 31),
    });
    stat.calc_method = Some(368);
    stat
}

#[test]
fn a_south_african_bond_accrues_on_act_365_and_pays_half_its_coupon() {
    let bond = FixedRateBond::from_static(&south_african()).expect("368 is registered");
    assert_eq!(bond.accrued_day_count, Some(DayCountFraction::Act365Fixed));
    // Settlement halfway through the 184-day July to January period.
    let settlement = d(2026, 10, 31);
    assert!((bond.accrued(settlement) - 6.0 * 92.0 / 365.0).abs() < 1e-12);
    // The coupon stays fixed even when the period length changes.
    let flows = bond.dated_flows_per_100(settlement);
    let (last, coupons) = flows.split_last().expect("flows");
    assert!(coupons.len() > 3);
    for (date, amount) in coupons {
        assert!((amount - 3.0).abs() < 1e-12, "{date}: {amount}");
    }
    assert!((last.1 - 103.0).abs() < 1e-12);
}

#[test]
fn a_south_african_bond_ex_dividend_owes_the_days_still_to_run() {
    let bond = FixedRateBond::from_static(&south_african()).expect("368 is registered");
    // Ten calendar days ex before the 31 January 2027 coupon: six days to run.
    let accrued = bond.accrued(d(2027, 1, 25));
    assert!((accrued + 6.0 * 6.0 / 365.0).abs() < 1e-12, "{accrued}");
}

// --- The final-period rule ----------------------------------------------------

/// Discount level coupons and principal directly. Time is measured in
/// coupon periods, including the fraction left until the first payment.
fn dirty(coupon: f64, count: i32, first: f64, periodic_rate: f64) -> f64 {
    let factor = 1.0 + periodic_rate;
    let coupons: f64 = (0..count)
        .map(|i| coupon / factor.powf(first + f64::from(i)))
        .sum();
    coupons + 100.0 / factor.powf(first + f64::from(count - 1))
}

fn check_quote(
    bond: &FixedRateBond,
    settlement: jiff::civil::Date,
    accrued: f64,
    dirty_price: f64,
    expected: f64,
) {
    assert!(
        (bond.accrued(settlement) - accrued).abs() < 1e-10,
        "accrued {} vs {accrued}",
        bond.accrued(settlement)
    );
    let actual = default_yield(bond, dirty_price - accrued, settlement);
    assert!(
        (actual - expected).abs() < 1e-9,
        "yield {actual} vs {expected}"
    );
}

#[test]
fn a_south_african_bond_with_one_coupon_left_quotes_simple_interest() {
    let bond = FixedRateBond::from_static(&south_african()).expect("368 is registered");
    // 92 days elapsed, 92 still to run. Only redemption and one coupon remain.
    check_quote(
        &bond,
        d(2028, 10, 31),
        6.0 * 92.0 / 365.0,
        103.0 / (1.0 + 0.07 * 92.0 / 365.0),
        0.07,
    );
}

#[test]
fn a_south_african_bond_with_several_coupons_left_compounds() {
    let bond = FixedRateBond::from_static(&south_african()).expect("368 is registered");
    check_quote(
        &bond,
        d(2026, 10, 31),
        6.0 * 92.0 / 365.0,
        dirty(3.0, 5, 0.5, 0.035),
        0.07,
    );
}

#[test]
fn a_discount_bill_quotes_simple_interest() {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "TEST-NGN".into(),
        currency: helixrs::Currency::NGN,
        coupon_rate: 0.0,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::Act365Fixed,
        payment_frequency: Frequency::Annual,
        face_amount: 100.0,
        issue: d(2026, 10, 1),
        maturity: d(2027, 4, 1),
    });
    stat.calc_method = Some(1280);
    let bond = FixedRateBond::from_static(&stat).expect("1280 is registered");
    let price = 100.0 * (1.0 - 0.12 * 90.0 / 365.0);
    let expected = (100.0 / price - 1.0) * 365.0 / 90.0;
    check_quote(&bond, d(2027, 1, 1), 0.0, price, expected);
}

#[test]
fn the_discount_bill_convention_is_registered_and_pinned() {
    let method = helixrs::statics::calc_methods::VendorCalcMethod::from_code(1280)
        .expect("1280 is registered");
    assert!(method.status.is_pinned());
}

// --- A day-stepped coupon chain -----------------------------------------------

fn turkgb(
    id: &str,
    coupon: f64,
    issue: jiff::civil::Date,
    maturity: jiff::civil::Date,
) -> BondStatic {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: id.into(),
        currency: helixrs::Currency::TRY,
        coupon_rate: coupon,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue,
        maturity,
    });
    stat.calc_method = Some(1014);
    stat.coupon_step_days = Some(182);
    stat
}

fn stepped() -> BondStatic {
    let issue = d(2026, 1, 1);
    turkgb(
        "TEST-TRY",
        0.20,
        issue,
        issue + jiff::Span::new().days(4 * 182),
    )
}

#[test]
fn a_turkish_bond_pays_every_182_days_back_from_maturity() {
    let issue = d(2026, 1, 1);
    let step = jiff::Span::new().days(182);
    let stat = stepped();
    let bond = FixedRateBond::from_static(&stat).expect("a stepped bond");
    assert_eq!(
        bond.schedule,
        (0..=4).map(|n| issue + step * n).collect::<Vec<_>>()
    );
    let mut stat = turkgb("TEST-LONG", 0.12, issue, issue + step * 20);
    stat.first_coupon = Some(issue + step);
    let bond = FixedRateBond::from_static(&stat).expect("first coupon on the chain");
    assert_eq!(bond.schedule[1], issue + step);
    assert_eq!(bond.schedule.len(), 21);
}

#[test]
fn a_turkish_bond_uses_the_182_day_period_for_accrued_and_yield() {
    let bond = FixedRateBond::from_static(&stepped()).expect("a stepped bond");
    let settlement = d(2026, 1, 1) + jiff::Span::new().days(182 + 91);
    check_quote(&bond, settlement, 5.0, dirty(10.0, 3, 0.5, 0.11), 0.22);
}

#[test]
fn a_first_coupon_off_the_chain_is_refused() {
    let mut stat = stepped();
    stat.first_coupon = Some(d(2026, 7, 1));
    assert!(FixedRateBond::from_static(&stat).is_err());
}

#[test]
fn an_explicit_schedule_supersedes_the_chain() {
    let mut stat = stepped();
    let stated = vec![stat.issue, d(2027, 1, 1), stat.maturity];
    stat.schedule_override = Some(stated.clone());
    let bond = FixedRateBond::from_static(&stat).expect("an explicit schedule");
    assert_eq!(bond.schedule, stated);
}

// --- A static's settlement lag ------------------------------------------------

#[test]
fn a_statics_settlement_days_settle_on_its_currencys_calendar() {
    // T+1 from a Friday settles the Monday.
    let ust = fixed("TEST-US", 0.045, Frequency::SemiAnnual, None).with_settlement_days(1);
    let bond = FixedRateBond::from_static(&ust).expect("a bond");
    assert_eq!(bond.settlement_date(d(2026, 11, 20)), d(2026, 11, 23));
    // T+1 across Turkey's Republic Day, Thursday 29 October 2026.
    let turkgb = stepped().with_settlement_days(1);
    let bond = FixedRateBond::from_static(&turkgb).expect("a bond");
    assert_eq!(bond.settlement_date(d(2026, 10, 28)), d(2026, 10, 30));
    // T+2 skips the weekend.
    let mut ngomob = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "TEST-NGN".into(),
        currency: helixrs::Currency::NGN,
        coupon_rate: 0.0,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::Act365Fixed,
        payment_frequency: Frequency::Annual,
        face_amount: 100.0,
        issue: d(2026, 10, 1),
        maturity: d(2027, 4, 1),
    })
    .with_settlement_days(2);
    ngomob.calc_method = Some(1280);
    let bond = FixedRateBond::from_static(&ngomob).expect("a bill");
    assert_eq!(bond.settlement_date(d(2026, 11, 20)), d(2026, 11, 24));
}

#[test]
fn a_static_with_no_settlement_days_settles_on_the_trade_date() {
    let bond = FixedRateBond::from_static(&fixed("TEST-US", 0.045, Frequency::SemiAnnual, None))
        .expect("a bond");
    assert_eq!(bond.settlement_date(d(2026, 11, 20)), d(2026, 11, 20));
}

#[test]
fn a_bond_with_a_calc_type_and_settlement_days_round_trips_through_its_static() {
    let mut stat = stepped().with_settlement_days(1);
    stat.first_coupon = Some(stat.issue + jiff::Span::new().days(182));
    let bond = FixedRateBond::from_static(&stat).expect("a bond");
    let back = BondStatic::of("TEST-TRY", &bond).expect("statable");
    assert_eq!(back.calc_method, Some(1014));
    assert_eq!(back.settlement_days, 1);
    assert_eq!(FixedRateBond::from_static(&back).expect("a bond"), bond);
    // A bill's simple yield survives the trip too.
    let bill =
        FixedRateBond::from_static(&egytb(Some(990)).with_settlement_days(1)).expect("a bill");
    let again = FixedRateBond::from_static(&BondStatic::of("TEST-EGP", &bill).expect("statable"))
        .expect("a bill");
    assert_eq!(again, bill);
}

#[test]
fn a_jgb_accrues_on_nl_365_and_quotes_its_simple_yield() {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "TEST-JPY".into(),
        currency: helixrs::Currency::JPY,
        coupon_rate: 0.02,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2025, 1, 1),
        maturity: d(2031, 1, 1),
    })
    .with_settlement_days(1);
    stat.calc_method = Some(51);
    let bond = FixedRateBond::from_static(&stat).expect("51 is registered");
    // 59 non-leap days to March 1 even in a leap year.
    let settlement = d(2028, 3, 1);
    let years = 3.0 - 59.0 / 365.0;
    let expected = (2.0 + (100.0 - 103.0) / years) / 103.0;
    assert!((bond.accrued(settlement) - 2.0 * 59.0 / 365.0).abs() < 1e-12);
    assert!((default_yield(&bond, 103.0, settlement) - expected).abs() < 1e-12);
    // T+1 from Friday 2026-11-20 skips Labor Thanksgiving Day, Monday 23rd.
    assert_eq!(bond.settlement_date(d(2026, 11, 20)), d(2026, 11, 24));
}

// --- US Treasury bills ----------------------------------------------------------

/// A bill booked under calc type 5, issued `issue`, maturing `maturity`.
fn tbill(issue: jiff::civil::Date, maturity: jiff::civil::Date) -> FixedRateBond {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "TEST-BILL".into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.0,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::Act360,
        payment_frequency: Frequency::Annual,
        face_amount: 100.0,
        issue,
        maturity,
    })
    .with_settlement_days(1);
    stat.calc_method = Some(5);
    FixedRateBond::from_static(&stat).expect("5 is registered")
}

#[test]
fn a_treasury_bill_switches_to_compound_growth_after_half_a_year() {
    let settlement = d(2026, 1, 1);
    for days in [30, 182, 183, 330] {
        let maturity = settlement + jiff::Span::new().days(i64::from(days));
        let bill = tbill(d(2025, 12, 1), maturity);
        let years = f64::from(days) / 365.0;
        let rate = 0.05;
        let price = if days <= 182 {
            100.0 / (1.0 + rate * years)
        } else {
            100.0 / (1.0 + rate / 2.0) / (1.0 + rate * (years - 0.5))
        };
        let ours = default_yield(&bill, price, settlement);
        assert!((ours - rate).abs() < 1e-10, "{days} days yielded {ours}");
        let back = bill.price(
            ours,
            settlement,
            PriceBasis::Clean,
            YieldQuoteConvention::Default,
            None,
        );
        assert!(
            (back - price).abs() < 1e-9,
            "{maturity}: {back} against {price}"
        );
    }
}

#[test]
fn a_treasury_bill_settles_t_plus_one_on_the_us_calendar() {
    // T+1 from Wednesday 2026-11-25 skips Thanksgiving, Thursday 26th.
    let bill = tbill(d(2026, 10, 29), d(2027, 1, 5));
    assert_eq!(bill.settlement_date(d(2026, 11, 25)), d(2026, 11, 27));
}

// --- US Treasuries under post-auction street convention -------------------------

#[test]
fn a_post_auction_treasury_in_its_final_period_quotes_simple_interest() {
    let stat = fixed("TEST-UST", 0.06, Frequency::SemiAnnual, Some(102));
    let bond = FixedRateBond::from_static(&stat).expect("102 is registered");
    // Halfway through May 15 to November 15, one quarter of a year remains.
    check_quote(
        &bond,
        d(2033, 8, 15),
        1.5,
        103.0 / (1.0 + 0.05 * 0.25),
        0.05,
    );
    // Before its final period the note compounds as calc type 1 does.
    let one = FixedRateBond::from_static(&fixed("X", 0.04, Frequency::SemiAnnual, Some(1)))
        .expect("1 is registered");
    let two = FixedRateBond::from_static(&fixed("X", 0.04, Frequency::SemiAnnual, Some(102)))
        .expect("102 is registered");
    let early = d(2026, 10, 5);
    assert!((default_yield(&one, 98.5, early) - default_yield(&two, 98.5, early)).abs() < 1e-12);
}

// --- Italian Treasury bonds -------------------------------------------------------

#[test]
fn a_btp_quotes_its_yield_compounded_annually() {
    let settlement = d(2026, 10, 1);
    // A full July-January coupon spans 184 days. An August issue loses 31.
    for (years, short) in [(2, false), (6, true), (10, false), (30, false)] {
        let issue = if short { d(2026, 8, 1) } else { d(2026, 7, 1) };
        let mut stat = BondStatic::new(helixrs::BondStaticTerms {
            instrument_id: "TEST-BTP".into(),
            currency: helixrs::Currency::EUR,
            coupon_rate: 0.06,
            coupon_type: CouponType::Fixed,
            day_count: DayCountFraction::ActActIcma,
            payment_frequency: Frequency::SemiAnnual,
            face_amount: 100.0,
            issue,
            maturity: d(2026 + years, 7, 1),
        });
        stat.calc_method = Some(523);
        let bond = FixedRateBond::from_static(&stat).expect("523 is registered");
        let missing = if short { 3.0 * 31.0 / 184.0 } else { 0.0 };
        let half_rate = 0.02_f64;
        let price = dirty(3.0, 2 * years, 0.5, half_rate) - missing / (1.0 + half_rate).sqrt();
        check_quote(
            &bond,
            settlement,
            1.5 - missing,
            price,
            (1.0 + half_rate).powi(2) - 1.0,
        );
    }
}

// --- Accrued published rounded -----------------------------------------------------

fn annual(
    id: &str,
    currency: &str,
    coupon: f64,
    issue: jiff::civil::Date,
    maturity: jiff::civil::Date,
    calc_method: u16,
) -> FixedRateBond {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: id.into(),
        currency: currency.parse().expect("a currency code"),
        coupon_rate: coupon,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::Annual,
        face_amount: 100.0,
        issue,
        maturity,
    });
    stat.calc_method = Some(calc_method);
    FixedRateBond::from_static(&stat).expect("a registered calc type")
}

#[test]
fn a_polish_bonds_accrued_is_rounded_to_three_places() {
    let bond = annual("TEST-PLN", "PLN", 0.06, d(2025, 1, 1), d(2030, 1, 1), 760);
    // 6/365 rounds down, 12/365 rounds up.
    for (day, expected) in [(2, 0.016), (3, 0.033)] {
        assert!((bond.accrued(d(2026, 1, day)) - expected).abs() < 1e-12);
    }
}

#[test]
fn a_hungarian_bonds_accrued_is_rounded_to_four_places() {
    let bond = annual("TEST-HUF", "HUF", 0.06, d(2025, 1, 1), d(2030, 1, 1), 662);
    // One day earns 6/365 per 100.
    assert!((bond.accrued(d(2026, 1, 2)) - 0.0164).abs() < 1e-12);
}

#[test]
fn a_norwegian_bond_pays_a_fixed_coupon_and_accrues_on_act_365() {
    // 92 days elapsed in a leap year. Interest accrues over 365 days
    // while discounting uses the fraction left in the 366-day period.
    for years in [1, 4, 9] {
        let bond = annual(
            "TEST-NOK",
            "NOK",
            0.03,
            d(2025, 1, 1),
            d(2028 + years, 1, 1),
            183,
        );
        let settlement = d(2028, 4, 2);
        let price = dirty(3.0, years, 274.0 / 366.0, 0.04);
        check_quote(&bond, settlement, 3.0 * 92.0 / 365.0, price, 0.04);
    }
}

// --- Coupon dates rolled off non-business days ---------------------------------------

fn offshore_cgb(roll: Option<helixrs::AccrualRoll>, calc_method: Option<u16>) -> BondStatic {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "TEST-CNY".into(),
        currency: helixrs::Currency::CNY,
        coupon_rate: 0.05,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::Act365Fixed,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2025, 5, 22),
        maturity: d(2027, 11, 22),
    });
    stat.calc_method = calc_method;
    stat.accrual_roll = roll;
    stat
}

#[test]
fn an_offshore_cgb_accrues_from_its_rolled_coupon_date() {
    // Sunday November 22 rolls to Monday on the Hong Kong calendar.
    let bond =
        FixedRateBond::from_static(&offshore_cgb(None, Some(1385))).expect("1385 is registered");
    let settlement = d(2026, 11, 25);
    assert!(bond.schedule.contains(&d(2026, 11, 23)));
    // The May coupon rolls to May 24. Both accrual periods span 182 days.
    let coupon = 5.0 * 182.0 / 365.0;
    let price = coupon / 1.02_f64.powf(2.0 * 180.0 / 365.0)
        + (100.0 + coupon) / 1.02_f64.powf(2.0 * 362.0 / 365.0);
    check_quote(&bond, settlement, 5.0 * 2.0 / 365.0, price, 0.04);
    // Unrolled, the same bond accrues three days.
    let plain = FixedRateBond::from_static(&offshore_cgb(None, None)).expect("a bond");
    assert!((plain.accrued(settlement) - 5.0 * 3.0 / 365.0).abs() < 1e-12);
}

#[test]
fn a_stated_accrual_roll_round_trips() {
    let roll = helixrs::AccrualRoll::new(helixrs::BusinessDayConvention::ModifiedFollowing, "HKHK");
    let bond = FixedRateBond::from_static(&offshore_cgb(Some(roll.clone()), None)).expect("a bond");
    let back = BondStatic::of("TEST-CNY", &bond).expect("statable");
    assert_eq!(back.accrual_roll, Some(roll));
    assert_eq!(FixedRateBond::from_static(&back).expect("a bond"), bond);
}

#[test]
fn an_accrual_roll_on_an_unknown_calendar_is_refused() {
    let roll = helixrs::AccrualRoll::new(helixrs::BusinessDayConvention::ModifiedFollowing, "XXXX");
    assert!(FixedRateBond::from_static(&offshore_cgb(Some(roll), None)).is_err());
}

// --- Distressed prices ---------------------------------------------------------------

#[test]
fn a_bond_priced_at_a_few_percent_of_par_reads_its_yield() {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "TEST-DISTRESSED".into(),
        currency: helixrs::Currency::EUR,
        coupon_rate: 0.04,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ThirtyE360,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2025, 6, 30),
        maturity: d(2029, 6, 30),
    });
    stat.calc_method = Some(1);
    stat.end_of_month = true;
    let bond = FixedRateBond::from_static(&stat).expect("a bond");
    // 300% annual yield, six payments left and half a coupon accrued.
    let price = dirty(2.0, 6, 0.5, 1.5);
    assert!(price - 1.0 < 5.0);
    check_quote(&bond, d(2026, 9, 30), 1.0, price, 3.0);
}

// --- Long odd last periods -------------------------------------------------------

#[test]
fn a_long_last_period_is_timed_in_notional_periods() {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "TEST-STUB".into(),
        currency: helixrs::Currency::EUR,
        coupon_rate: 0.06,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2025, 7, 1),
        maturity: d(2028, 4, 1),
    });
    stat.calc_method = Some(373);
    stat.penultimate_coupon = Some(d(2027, 7, 1));
    let bond = FixedRateBond::from_static(&stat).expect("373 is registered");
    // Oct 1 is halfway through July–January. The last coupon spans
    // July–January plus 91 of the 182 days to July 2028.
    let factor = 1.02_f64;
    let price = 3.0 / factor.sqrt() + 3.0 / factor.powf(1.5) + 104.5 / factor.powi(3);
    check_quote(&bond, d(2026, 10, 1), 1.5, price, 0.04);
}

// --- Inflation-linked bonds --------------------------------------------------------

fn tips_static(base_index: f64) -> BondStatic {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "TEST-TIPS".into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.02,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2024, 1, 1),
        maturity: d(2040, 1, 1),
    })
    .with_settlement_days(1)
    .with_linker(helixrs::LinkerTerms::new(
        "US-CPI-U",
        base_index,
        3,
        helixrs::statics::indices::price::IndexInterpolation::Interpolated,
        true,
    ));
    stat.calc_method = Some(621);
    stat
}

#[test]
fn a_tips_static_becomes_its_linker_and_quotes_a_real_yield() {
    let stat = tips_static(200.0);
    let linker = helixrs::InflationLinkedBond::from_static(&stat).expect("a linker");
    assert_eq!(linker.index, "US-CPI-U");
    assert!(linker.redemption_floor && linker.lag_months == 3);
    assert_eq!(
        linker.real,
        FixedRateBond::from_static(&stat).expect("the real twin")
    );
    check_quote(
        &linker.real,
        d(2026, 10, 1),
        0.5,
        dirty(1.0, 27, 0.5, 0.015),
        0.03,
    );
}

#[test]
fn a_linker_without_a_base_index_is_refused() {
    assert!(helixrs::InflationLinkedBond::from_static(&tips_static(0.0)).is_err());
    let unindexed = tips_static(200.0);
    let mut stat = unindexed.clone();
    stat.linker = None;
    assert!(helixrs::InflationLinkedBond::from_static(&stat).is_err());
}

#[test]
fn a_turkish_cpi_linker_counts_its_periods_in_182_day_steps() {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "TEST-CPI".into(),
        currency: helixrs::Currency::TRY,
        coupon_rate: 0.0,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2024, 1, 1),
        maturity: d(2030, 1, 1),
    });
    stat.coupon_step_days = Some(182);
    stat.calc_method = Some(1350);
    let bond = FixedRateBond::from_static(&stat).expect("a bond");
    let settlement = stat.maturity - jiff::Span::new().days(6 * 182 + 91);
    check_quote(&bond, settlement, 0.0, 100.0 / 1.03_f64.powf(6.5), 0.06);
    let restated = bond.to_static("TEST-CPI").expect("a static");
    assert_eq!(FixedRateBond::from_static(&restated).expect("a bond"), bond);
}
