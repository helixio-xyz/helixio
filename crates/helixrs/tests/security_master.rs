//! Bond reference data as data: a static that converts to a bond and back by
//! identifier, and a market that holds statics by identifier and alias at
//! every date.

use jiff::civil::Date;

#[cfg(feature = "serde")]
use helixrs::Seniority;
use helixrs::statics::securities::CouponType;
#[cfg(feature = "serde")]
use helixrs::statics::securities::StreetYieldConvention;
use helixrs::statics::securities::{CallKind, CallPrice, Callability};
use helixrs::{
    BondStatic, CouponStep, DayCountFraction, DayType, ExDivRule, FixedRateBond, FloatSwitch,
    Frequency, MarketContext, PricingError, SinkingPayment, StaticRefusal,
};

fn d(y: i32, m: u32, day: u32) -> Date {
    helixrs::dates::from_ymd(y, m, day).expect("a date")
}

const UST: &str = "US0000000004";
const BUND: &str = "DE0000000003";

fn ust() -> BondStatic {
    BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: UST.into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.045,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2023, 11, 15),
        maturity: d(2033, 11, 15),
    })
}

fn bund() -> BondStatic {
    BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: BUND.into(),
        currency: helixrs::Currency::EUR,
        coupon_rate: 0.026,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::Annual,
        face_amount: 100.0,
        issue: d(2023, 8, 15),
        maturity: d(2033, 8, 15),
    })
}

// --- The static and the bond -----------------------------------------------------

#[test]
fn a_static_becomes_the_bond_built_field_by_field() {
    let from_static = FixedRateBond::from_security(&ust()).expect("a valid static");
    let by_hand = FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        d(2023, 11, 15),
        d(2033, 11, 15),
        0.045,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed");
    assert_eq!(from_static, by_hand);
    let settles = d(2026, 9, 25);
    assert_eq!(from_static.accrued(settles), by_hand.accrued(settles));
}

#[test]
fn aliases_do_not_change_the_bond() {
    let plain = FixedRateBond::from_security(&ust()).expect("valid");
    let aliased = FixedRateBond::from_security(&ust().with_aliases(["TEST-ALIAS", "UST 4.5"]))
        .expect("valid");
    assert_eq!(plain, aliased);
}

#[test]
fn a_bond_round_trips_through_its_static() {
    let plain = FixedRateBond::from_security(&ust()).expect("valid");
    let month_end = FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        d(2024, 11, 30),
        d(2029, 11, 30),
        0.04,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        1_000.0,
    )
    .expect("well formed")
    .with_end_of_month(true);
    let ex_div = plain.clone().with_ex_div(ExDivRule {
        days: 7,
        day_type: DayType::Business,
    });
    // A schedule no rule regenerates is stated whole.
    let stated = FixedRateBond::from_security(&ust().with_schedule(vec![
        d(2023, 11, 15),
        d(2024, 6, 1),
        d(2033, 11, 15),
    ]))
    .expect("valid");

    for bond in [plain, month_end, ex_div, stated] {
        let stat = bond.to_static("X").expect("statable");
        assert_eq!(stat.instrument_id, "X");
        assert_eq!(
            FixedRateBond::from_security(&stat).expect("valid"),
            bond,
            "{stat:?}"
        );
    }
}

#[test]
fn a_bond_a_static_cannot_state_is_refused_by_identifier() {
    let amortising = FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        d(2024, 1, 15),
        d(2026, 1, 15),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
    .with_payment_calendar(
        helixrs::statics::calendars::lookup("USNY").expect("a calendar"),
        helixrs::statics::conventions::BusinessDayConvention::Following,
    );
    let refused = amortising
        .to_static("AMORT-1")
        .expect_err("no payment calendar field");
    assert_eq!(refused.instrument_id, "AMORT-1");
    assert_eq!(refused.reason, StaticRefusal::NotStatable);
    assert!(refused.to_string().starts_with("security AMORT-1: "));
}

#[test]
fn a_maturity_before_issue_is_refused_by_identifier() {
    let mut inverted = ust();
    inverted.maturity = d(2020, 1, 1);
    let refused = FixedRateBond::from_security(&inverted).expect_err("inverted dates");
    assert_eq!(refused.instrument_id, UST);
    assert!(matches!(refused.reason, StaticRefusal::Bond(_)));
    let text = refused.to_string();
    assert!(text.contains(UST) && text.contains("maturity"), "{text}");
}

fn par_call(date: Date) -> Callability {
    Callability {
        kind: CallKind::Call,
        date,
        price: CallPrice::Clean(100.0),
    }
}

#[test]
fn a_static_with_a_par_call_converts_to_its_bullet() {
    let mut called = ust();
    called.call_put_schedule = vec![par_call(d(2033, 8, 15))];
    assert_eq!(
        FixedRateBond::from_security(&called).expect("a valid call"),
        FixedRateBond::from_security(&ust()).expect("a valid static"),
    );
}

#[test]
fn a_call_outside_the_bond_life_is_refused_by_identifier() {
    for date in [
        d(2033, 11, 15),
        d(2034, 1, 1),
        d(2023, 11, 15),
        d(2020, 1, 1),
    ] {
        let mut called = ust();
        called.call_put_schedule = vec![par_call(date)];
        let refused = FixedRateBond::from_security(&called).expect_err("outside the life");
        assert_eq!(refused.instrument_id, UST);
        assert!(matches!(refused.reason, StaticRefusal::Bond(_)));
        assert!(refused.to_string().contains(UST), "{refused}");
    }
}

#[test]
fn calls_out_of_order_are_refused_by_identifier() {
    let mut called = ust();
    called.call_put_schedule = vec![par_call(d(2032, 1, 1)), par_call(d(2031, 1, 1))];
    let refused = FixedRateBond::from_security(&called).expect_err("out of order");
    assert_eq!(refused.instrument_id, UST);
    assert!(refused.to_string().contains("ascending"), "{refused}");
    called.call_put_schedule = vec![par_call(d(2031, 1, 1)), par_call(d(2031, 1, 1))];
    assert!(
        FixedRateBond::from_security(&called).is_err(),
        "a repeated date"
    );
}

#[test]
fn an_unregistered_calc_type_is_refused_by_identifier() {
    // `from_static` passes over a code the registry does not hold; the named
    // path refuses it.
    let unregistered = ust().with_calc_method(9_999);
    assert!(FixedRateBond::from_static(&unregistered).is_ok());
    let refused = FixedRateBond::from_security(&unregistered).expect_err("no such calc type");
    assert_eq!(refused.instrument_id, UST);
    assert!(matches!(refused.reason, StaticRefusal::CalcMethod(_)));
    assert!(refused.to_string().contains(UST));

    // A registered one materialises with the convention it names.
    let gilt = FixedRateBond::from_security(&ust().with_calc_method(26)).expect("registered");
    assert!(gilt.ex_div.is_some());
}

// --- The master on the market ----------------------------------------------------

#[test]
fn a_bound_security_is_read_back() {
    let market = MarketContext::undated()
        .with_securities([ust(), bund()])
        .expect("no conflict");
    assert_eq!(market.security(UST).expect("held"), ust());
    assert_eq!(market.try_security(BUND), Some(bund()));
}

#[test]
fn securities_are_listed_and_answer_has() {
    let market = MarketContext::new(d(2026, 9, 25))
        .with_securities([ust(), bund()])
        .expect("no conflict");
    assert_eq!(
        market.contents(),
        [("security", BUND.to_owned()), ("security", UST.to_owned())]
    );
    assert!(market.has(helixrs::MarketKind::Security, UST));
    assert!(market.has(helixrs::MarketKind::Security, BUND));
    assert!(!market.has(helixrs::MarketKind::Security, "XS0000000000"));
}

#[test]
fn an_unknown_identifier_is_a_missing_market_input() {
    let market = MarketContext::undated();
    let refused = market.security(UST).expect_err("nothing held");
    assert!(matches!(&refused, PricingError::MissingSecurity { id } if id == UST));
    assert_eq!(refused.missing_input(), Some(("security", UST.to_owned())));
    assert!(refused.to_string().contains(UST));
    assert_eq!(market.try_security(UST), None);
}

#[test]
fn a_security_survives_a_change_of_date() {
    let market = MarketContext::new(d(2026, 9, 25))
        .with_securities([ust()])
        .expect("no conflict");
    let moved = market.clone().on(d(2026, 9, 28));
    assert_eq!(moved.security(UST).expect("still held"), ust());
    let emptied = moved.without(d(2026, 9, 28));
    assert!(emptied.has(helixrs::MarketKind::Security, UST));
    // An undated market takes it, and a date it later moves to sees it.
    let undated = MarketContext::undated()
        .with_securities([ust()])
        .expect("no conflict");
    assert!(
        undated
            .on(d(2026, 9, 25))
            .has(helixrs::MarketKind::Security, UST)
    );
}

#[test]
fn a_later_bind_replaces_the_earlier() {
    let mut reissued = ust();
    reissued.coupon_rate = 0.05;
    let market = MarketContext::undated()
        .with_securities([ust().with_aliases(["OLD"])])
        .expect("no conflict")
        .with_securities([reissued.clone().with_aliases(["NEW"])])
        .expect("the same security");
    assert_eq!(market.security(UST).expect("held").coupon_rate, 0.05);
    assert!(market.try_security("OLD").is_none());
    assert!(market.has(helixrs::MarketKind::Security, "NEW"));
    assert_eq!(market.contents().len(), 1);
}

#[test]
fn a_security_is_found_by_any_of_its_identifiers() {
    let spec = ust().with_aliases(["TEST-ALIAS", "UST 4.5 2033"]);
    let market = MarketContext::undated()
        .with_securities([spec.clone()])
        .expect("no conflict");
    for id in [UST, "TEST-ALIAS", "UST 4.5 2033"] {
        assert_eq!(market.security(id).expect("held"), spec, "{id}");
        assert!(market.has(helixrs::MarketKind::Security, id), "{id}");
    }
    // Listed once, under the canonical identifier.
    assert_eq!(market.contents(), [("security", UST.to_owned())]);
}

#[test]
fn an_identifier_owned_by_another_security_is_refused() {
    let market = MarketContext::undated()
        .with_securities([ust().with_aliases(["SHARED"])])
        .expect("no conflict");
    let refused = market
        .clone()
        .with_securities([bund().with_aliases(["SHARED"])])
        .expect_err("SHARED is the Treasury's");
    assert_eq!(refused.identifier, "SHARED");
    assert_eq!(refused.held, UST);
    assert_eq!(refused.bound, BUND);
    let text = refused.to_string();
    assert!(text.contains(UST) && text.contains(BUND), "{text}");
    // The receiver is a value: it still holds exactly what it held.
    assert_eq!(market.contents(), [("security", UST.to_owned())]);
}

#[test]
fn securities_are_not_compared_and_lift_nothing() {
    let bare = MarketContext::new(d(2026, 9, 25));
    let holding = bare.clone().with_securities([ust()]).expect("no conflict");
    assert_eq!(bare, holding);
    assert_eq!(bare.parameter_count(), holding.parameter_count());
}

#[test]
fn a_pricer_taking_a_master_reads_the_markets_own() {
    // `resolve_basket` takes a separate master; the market hands out its own,
    // so a future's basket resolves by alias through it.
    let market = MarketContext::undated()
        .with_securities([ust().with_aliases(["UST 4.5 2033"])])
        .expect("no conflict");
    let future = helixrs::BondFuture::new(d(2026, 12, 21), vec![("UST 4.5 2033".into(), 0.9)])
        .expect("a basket");
    let basket = future
        .resolve_basket(market.securities())
        .expect("the basket resolves");
    assert_eq!(basket.len(), 1);
    assert_eq!(
        basket[0].bond,
        FixedRateBond::from_security(&ust()).expect("valid")
    );
}

// --- Irregular first and final periods -------------------------------------------

/// A gilt-like bond issued 15 January 2026 on a 15 May / 15 November grid.
fn off_cycle() -> BondStatic {
    BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "GB00LONGFRST".into(),
        currency: helixrs::Currency::GBP,
        coupon_rate: 0.04,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2026, 1, 15),
        maturity: d(2031, 5, 15),
    })
}

fn by_hand() -> FixedRateBond {
    FixedRateBond::bullet(
        "GBP".parse().expect("a currency"),
        d(2026, 1, 15),
        d(2031, 5, 15),
        0.04,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed")
}

#[test]
fn a_static_states_a_long_first_coupon() {
    let stat = off_cycle().with_first_coupon(d(2026, 11, 15));
    let bond = FixedRateBond::from_security(&stat).expect("a valid static");
    let built = by_hand()
        .with_first_coupon(d(2026, 11, 15))
        .expect("on the grid");
    assert_eq!(bond, built);
    let (date, amount) = bond.dated_flows_per_100(d(2026, 1, 15))[0];
    assert_eq!(date, d(2026, 11, 15));
    // A full period and the 120 of 181 days before it, not one period's 2.0.
    assert!(
        (amount - 2.0 * (1.0 + 120.0 / 181.0)).abs() < 1e-12,
        "{amount}"
    );
}

#[test]
fn a_bond_with_a_long_first_coupon_round_trips() {
    let bond = by_hand()
        .with_first_coupon(d(2026, 11, 15))
        .expect("on the grid");
    let stat = BondStatic::of("GB00LONGFRST", &bond).expect("statable");
    assert_eq!(stat.first_coupon, Some(d(2026, 11, 15)));
    assert_eq!(stat.penultimate_coupon, None);
    assert_eq!(stat.schedule_override, None);
    assert_eq!(stat.to_bond().expect("valid"), bond);
}

#[test]
fn an_irregular_final_period_round_trips() {
    // Coupons on 15 March and 15 September, a short final period to 15 May.
    let bond = by_hand()
        .with_penultimate_coupon(d(2031, 3, 15))
        .expect("inside the bond's life");
    let stat = BondStatic::of("GB00LONGFRST", &bond).expect("statable");
    assert_eq!(stat.penultimate_coupon, Some(d(2031, 3, 15)));
    assert_eq!(stat.to_bond().expect("valid"), bond);
}

#[test]
fn irregular_first_and_final_periods_round_trip_together() {
    let bond = by_hand()
        .with_first_coupon(d(2026, 11, 15))
        .expect("on the grid")
        // A year from the last regular coupon to maturity: a long final period.
        .with_penultimate_coupon(d(2030, 5, 15))
        .expect("inside the bond's life");
    let stat = BondStatic::of("GB00LONGFRST", &bond).expect("statable");
    assert_eq!(stat.first_coupon, Some(d(2026, 11, 15)));
    assert_eq!(stat.penultimate_coupon, Some(d(2030, 5, 15)));
    assert_eq!(stat.to_bond().expect("valid"), bond);
}

#[test]
fn a_regular_bond_states_no_coupon_date() {
    for stat in [ust(), bund(), off_cycle()] {
        let bond = FixedRateBond::from_security(&stat).expect("valid");
        let back = BondStatic::of(stat.instrument_id.clone(), &bond).expect("statable");
        assert_eq!(back, stat);
    }
}

#[test]
fn a_first_coupon_outside_the_bonds_life_is_refused_by_identifier() {
    for date in [d(2026, 1, 15), d(2025, 11, 15), d(2031, 5, 15)] {
        let refused = FixedRateBond::from_security(&off_cycle().with_first_coupon(date))
            .expect_err("outside issue and maturity");
        assert_eq!(refused.instrument_id, "GB00LONGFRST");
        assert!(matches!(refused.reason, StaticRefusal::Bond(_)), "{date}");
    }
}

#[test]
fn a_coupon_date_beside_an_explicit_schedule_is_refused() {
    let schedule = vec![d(2026, 1, 15), d(2026, 11, 15), d(2031, 5, 15)];
    for stat in [
        off_cycle()
            .with_schedule(schedule.clone())
            .with_first_coupon(d(2026, 11, 15)),
        off_cycle()
            .with_schedule(schedule)
            .with_penultimate_coupon(d(2030, 11, 15)),
    ] {
        let refused = FixedRateBond::from_security(&stat).expect_err("the two contradict");
        assert_eq!(refused.instrument_id, "GB00LONGFRST");
        assert!(refused.to_string().contains("not both"), "{refused}");
    }
}

#[cfg(feature = "serde")]
#[test]
fn a_static_stating_coupon_dates_round_trips_through_saved_state() {
    let stat = off_cycle()
        .with_first_coupon(d(2026, 11, 15))
        .with_penultimate_coupon(d(2030, 5, 15));
    let bytes = helixrs::persist::to_bytes(&stat).expect("a static saves");
    let back: BondStatic = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back, stat);
}

// --- Saved state -----------------------------------------------------------------

/// A static with every optional field set.
#[cfg(feature = "serde")]
fn every_field() -> BondStatic {
    let mut stat = ust()
        .with_aliases(["TEST-ALIAS", "UST 4.5 2033"])
        .with_settlement_days(1)
        .with_schedule(vec![d(2023, 11, 15), d(2024, 5, 15), d(2033, 11, 15)])
        .with_end_of_month(true)
        .with_ex_div(ExDivRule {
            days: 10,
            day_type: DayType::Calendar,
        })
        .with_calc_method(26)
        .with_repo_group("GC:USD");
    stat.seniority = Some(Seniority::SeniorUnSec);
    stat.call_put_schedule = vec![
        Callability {
            kind: CallKind::Call,
            date: d(2028, 11, 15),
            price: CallPrice::Clean(101.0),
        },
        Callability {
            kind: CallKind::Put,
            date: d(2029, 11, 15),
            price: CallPrice::Dirty(100.0),
        },
        Callability {
            kind: CallKind::Call,
            date: d(2030, 11, 15),
            price: CallPrice::MakeWhole {
                benchmark: "UST".to_owned(),
                spread_bp: 25.0,
            },
        },
    ];
    stat.credit_entity = Some("ACME/SeniorUnSec/XR14/USD".parse().expect("a credit key"));
    stat.yield_convention = StreetYieldConvention::UsStreet;
    stat.coupon_step_days = Some(182);
    stat.ex_div_dates = Some(vec![(d(2024, 5, 15), d(2024, 5, 3))]);
    stat.pays_in_kind = true;
    stat.switch = Some(FloatSwitch::new(d(2032, 11, 15), "USD-SOFR", 0.0128));
    stat.coupon_steps = vec![
        CouponStep::new(d(2028, 11, 15), 0.05),
        CouponStep::new(d(2030, 11, 15), 0.055),
    ];
    stat.sinking = vec![SinkingPayment::new(d(2024, 5, 15), 20.0)];
    stat
}

#[cfg(feature = "serde")]
#[test]
fn a_static_round_trips_with_every_optional_field() {
    let stat = every_field();
    let bytes = helixrs::persist::to_bytes(&stat).expect("a static saves");
    let back: BondStatic = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back, stat);

    let plain = ust();
    let bytes = helixrs::persist::to_bytes(&plain).expect("a static saves");
    let back: BondStatic = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back, plain);
}

#[cfg(feature = "serde")]
#[test]
fn a_saved_market_keeps_its_securities_and_their_aliases() {
    let market = MarketContext::new(d(2026, 9, 25))
        .with_securities([every_field(), bund().with_aliases(["BUND 2.6 2033"])])
        .expect("no conflict");
    let bytes = helixrs::persist::to_bytes(&market).expect("a market saves");
    let back: MarketContext = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back.contents(), market.contents());
    assert_eq!(back.security(UST).expect("held"), every_field());
    assert_eq!(
        back.security("BUND 2.6 2033").expect("held by alias"),
        bund().with_aliases(["BUND 2.6 2033"])
    );
    assert_eq!(back.security("UST 4.5 2033").expect("held"), every_field());
}

// --- A switch to floating ------------------------------------------------------

/// The UST's terms with a switch one year before maturity onto SOFR.
fn switched() -> BondStatic {
    ust().with_switch(FloatSwitch::new(d(2032, 11, 15), "USD-SOFR", 0.0128))
}

#[test]
fn a_switch_is_stated_and_read_back() {
    let market = MarketContext::new(d(2026, 9, 25))
        .with_securities([switched()])
        .expect("no conflict");
    let back = market.security(UST).expect("held");
    assert_eq!(back, switched());
    let switch = back.switch.expect("a switch");
    assert_eq!(
        (switch.date, switch.index.as_str(), switch.margin),
        (d(2032, 11, 15), "USD-SOFR", 0.0128)
    );
    assert_eq!(back.maturity, d(2033, 11, 15), "the real maturity");
}

#[cfg(feature = "serde")]
#[test]
fn a_switch_survives_saving() {
    let bytes = helixrs::persist::to_bytes(&switched()).expect("a static saves");
    let back: BondStatic = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back, switched());
}

#[test]
fn a_bond_with_a_switch_is_the_bullet_to_the_switch() {
    let mut to_switch = ust();
    to_switch.maturity = d(2032, 11, 15);
    let bond = FixedRateBond::from_security(&switched()).expect("a valid switch");
    assert_eq!(
        bond,
        FixedRateBond::from_security(&to_switch).expect("a valid static")
    );
    assert_eq!(bond.maturity(), d(2032, 11, 15));
}

#[test]
fn a_switch_outside_the_bond_life_is_refused_by_identifier() {
    for date in [
        d(2033, 11, 15),
        d(2034, 1, 1),
        d(2023, 11, 15),
        d(2020, 1, 1),
    ] {
        let stat = ust().with_switch(FloatSwitch::new(date, "USD-SOFR", 0.0128));
        let refused = FixedRateBond::from_security(&stat).expect_err("outside the life");
        assert_eq!(refused.instrument_id, UST);
        assert!(refused.to_string().contains("switch"), "{refused}");
    }
}

#[test]
fn a_switch_onto_an_unknown_index_is_refused_naming_it() {
    let stat = ust().with_switch(FloatSwitch::new(d(2032, 11, 15), "USD-NOPE", 0.0128));
    let refused = FixedRateBond::from_security(&stat).expect_err("an unknown index");
    assert_eq!(refused.instrument_id, UST);
    let text = refused.to_string();
    assert!(text.contains("USD-NOPE") && text.contains(UST), "{text}");
}

#[test]
fn a_call_on_or_after_the_switch_is_refused_by_identifier() {
    for date in [d(2032, 11, 15), d(2033, 5, 15)] {
        let mut stat = switched();
        stat.call_put_schedule = vec![par_call(date)];
        let refused = FixedRateBond::from_security(&stat).expect_err("a call at the switch");
        assert_eq!(refused.instrument_id, UST);
        assert!(refused.to_string().contains("switch"), "{refused}");
    }
    let mut early = switched();
    early.call_put_schedule = vec![par_call(d(2031, 11, 15))];
    assert!(
        FixedRateBond::from_security(&early).is_ok(),
        "a call before it"
    );
}

#[test]
fn a_switch_beside_an_explicit_schedule_is_refused() {
    let stat = switched().with_schedule(vec![d(2023, 11, 15), d(2033, 11, 15)]);
    let refused = FixedRateBond::from_security(&stat).expect_err("both");
    assert!(refused.to_string().contains("switch"), "{refused}");
}

// --- A step-up coupon --------------------------------------------------------

/// The UST's terms paying 4.5% to November 2028, 5% to November 2030, then 5.5%.
fn stepped() -> BondStatic {
    ust().with_coupon_steps(vec![
        CouponStep::new(d(2028, 11, 15), 0.05),
        CouponStep::new(d(2030, 11, 15), 0.055),
    ])
}

/// The UST's terms at one coupon for its whole life.
fn at(coupon: f64) -> FixedRateBond {
    let mut stat = ust();
    stat.coupon_rate = coupon;
    FixedRateBond::from_security(&stat).expect("a valid static")
}

#[test]
fn each_period_pays_the_rate_in_force_when_it_starts() {
    let bond = FixedRateBond::from_security(&stepped()).expect("valid steps");
    let flows = bond.dated_flows_per_100(d(2023, 11, 15));
    let coupon_on = |date: Date| {
        flows
            .iter()
            .find(|(paid, _)| *paid == date)
            .map(|(_, amount)| *amount)
            .expect("a coupon date")
    };
    assert!(
        (coupon_on(d(2028, 11, 15)) - 2.25).abs() < 1e-12,
        "before the first step"
    );
    assert!(
        (coupon_on(d(2029, 5, 15)) - 2.5).abs() < 1e-12,
        "from the first step"
    );
    assert!(
        (coupon_on(d(2031, 5, 15)) - 2.75).abs() < 1e-12,
        "from the second"
    );
    assert!(
        (coupon_on(d(2033, 11, 15)) - 102.75).abs() < 1e-12,
        "with the redemption"
    );
}

#[test]
fn accrued_is_at_the_current_periods_rate() {
    let bond = FixedRateBond::from_security(&stepped()).expect("valid steps");
    for (settle, coupon) in [
        (d(2026, 2, 1), 0.045),
        (d(2029, 2, 1), 0.05),
        (d(2031, 2, 1), 0.055),
    ] {
        assert!(
            (bond.accrued(settle) - at(coupon).accrued(settle)).abs() < 1e-12,
            "{settle}"
        );
    }
}

#[test]
fn no_steps_is_the_plain_fixed_bond() {
    let plain = FixedRateBond::from_security(&ust()).expect("a valid static");
    assert_eq!(plain, at(0.045));
    assert_eq!(
        plain
            .clone()
            .with_coupon_steps(Vec::new())
            .expect("no steps"),
        plain
    );
}

#[test]
fn a_step_up_bond_restates_its_static() {
    let bond = FixedRateBond::from_security(&stepped()).expect("valid steps");
    let stat = bond.to_static(UST).expect("statable");
    assert_eq!(stat.coupon_steps, stepped().coupon_steps);
    assert_eq!(FixedRateBond::from_static(&stat).expect("valid"), bond);
}

#[test]
fn steps_survive_the_security_master() {
    let market = MarketContext::new(d(2026, 9, 25))
        .with_securities([stepped()])
        .expect("no conflict");
    assert_eq!(market.security(UST).expect("held"), stepped());
}

#[cfg(feature = "serde")]
#[test]
fn steps_survive_saving() {
    let bytes = helixrs::persist::to_bytes(&stepped()).expect("a static saves");
    let back: BondStatic = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back, stepped());
    let bond = FixedRateBond::from_security(&stepped()).expect("valid steps");
    let bytes = helixrs::persist::to_bytes(&bond).expect("a bond saves");
    let back: FixedRateBond = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back, bond);
}

#[test]
fn steps_out_of_order_or_outside_the_life_are_refused_by_identifier() {
    for steps in [
        vec![CouponStep::new(d(2023, 11, 15), 0.05)],
        vec![CouponStep::new(d(2033, 11, 15), 0.05)],
        vec![
            CouponStep::new(d(2030, 11, 15), 0.05),
            CouponStep::new(d(2028, 11, 15), 0.055),
        ],
        vec![
            CouponStep::new(d(2028, 11, 15), 0.05),
            CouponStep::new(d(2028, 11, 15), 0.055),
        ],
        vec![CouponStep::new(d(2028, 11, 15), f64::NAN)],
    ] {
        let refused =
            FixedRateBond::from_security(&ust().with_coupon_steps(steps)).expect_err("refused");
        assert_eq!(refused.instrument_id, UST);
        assert!(refused.to_string().contains("coupon step"), "{refused}");
    }
}

// --- A sinking fund ----------------------------------------------------------

/// The UST's terms sinking 20 of each 100 original face in November 2030 and
/// 2031, the rest redeemed at maturity.
fn sinker() -> BondStatic {
    ust().with_sinking(vec![
        SinkingPayment::new(d(2030, 11, 15), 20.0),
        SinkingPayment::new(d(2031, 11, 15), 20.0),
    ])
}

#[test]
fn a_sinking_fund_is_the_bonds_notional_profile() {
    let bond = FixedRateBond::from_security(&sinker()).expect("a valid fund");
    assert!(bond.is_amortising());
    assert_eq!(bond.outstanding_fraction(d(2030, 11, 14)), 1.0);
    assert!((bond.outstanding_fraction(d(2030, 11, 15)) - 0.8).abs() < 1e-15);
    assert!((bond.outstanding_fraction(d(2032, 1, 1)) - 0.6).abs() < 1e-15);
    let flows = bond.dated_flows_per_100(d(2023, 11, 15));
    let paid = |date: Date| {
        flows
            .iter()
            .find(|(on, _)| *on == date)
            .map(|(_, amount)| *amount)
            .expect("a payment date")
    };
    assert!((paid(d(2030, 11, 15)) - (2.25 + 20.0)).abs() < 1e-12);
    assert!((paid(d(2031, 5, 15)) - 0.8 * 2.25).abs() < 1e-12);
    assert!((paid(d(2033, 11, 15)) - 0.6 * 102.25).abs() < 1e-12);
}

#[test]
fn a_sinker_restates_its_fund() {
    let bond = FixedRateBond::from_security(&sinker()).expect("a valid fund");
    let stat = bond.to_static(UST).expect("statable");
    assert_eq!(stat.sinking, sinker().sinking);
    assert_eq!(FixedRateBond::from_static(&stat).expect("valid"), bond);
}

#[test]
fn a_hand_built_profile_is_stated_as_a_sinking_fund() {
    let amortising = FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        d(2024, 1, 15),
        d(2026, 1, 15),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
    .with_amortisation(vec![1.0, 0.75, 0.5, 0.25])
    .expect("a profile");
    let stat = amortising.to_static("AMORT-1").expect("a fund states it");
    assert_eq!(
        stat.sinking,
        vec![
            SinkingPayment::new(d(2024, 7, 15), 25.0),
            SinkingPayment::new(d(2025, 1, 15), 25.0),
            SinkingPayment::new(d(2025, 7, 15), 25.0),
        ]
    );
}

#[cfg(feature = "serde")]
#[test]
fn a_sinking_fund_survives_saving() {
    let bytes = helixrs::persist::to_bytes(&sinker()).expect("a static saves");
    let back: BondStatic = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back, sinker());
}

#[test]
fn a_sinking_fund_it_cannot_state_is_refused_by_identifier() {
    for fund in [
        vec![SinkingPayment::new(d(2030, 12, 1), 20.0)],
        vec![SinkingPayment::new(d(2033, 11, 15), 20.0)],
        vec![
            SinkingPayment::new(d(2031, 11, 15), 20.0),
            SinkingPayment::new(d(2030, 11, 15), 20.0),
        ],
        vec![SinkingPayment::new(d(2030, 11, 15), 0.0)],
        vec![
            SinkingPayment::new(d(2030, 11, 15), 60.0),
            SinkingPayment::new(d(2031, 11, 15), 40.0),
        ],
    ] {
        let refused = FixedRateBond::from_security(&ust().with_sinking(fund)).expect_err("refused");
        assert_eq!(refused.instrument_id, UST);
        assert!(refused.to_string().contains("sinking"), "{refused}");
    }
}
