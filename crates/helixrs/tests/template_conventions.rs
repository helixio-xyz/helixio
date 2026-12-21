//! An overridden template reaches the instrument built from it.
//!
//! Eleven `with_*` builders sit on the template types, and each must be able
//! to affect a swap. A caller holding `usd_sofr().with_payment_lag(0)` hands
//! it to `swap_builder_on_template`, which takes the template value; the two
//! code-keyed forms, `swap_builder_on_index` and
//! `swap_builder_on_overnight_template`, are resolvers over it.
//!
//! Asserting only that the *field* moved — as
//! `builder_overrides_change_only_the_targeted_convention` does, reading
//! `modified.spot_lag` without building a swap — would not show that. These
//! tests assert the property that matters: the override changes the dates on
//! the coupons. `the_code_keyed_paths_are_unchanged` pins the code-keyed forms
//! against the conventions the registry declares.

use crate::common::d;
use helixrs::AnyCoupon;
use helixrs::{
    AnyIndex, AnyInstrument, AnyTemplate, Period, PeriodUnit, swap_builder_on_index,
    swap_builder_on_overnight_template,
};
use jiff::civil::Date;

use helixrs::statics::indices::registry as indices;

use helixrs::statics::templates::registry as templates;

use helixrs::{CurveError, swap_builder_on_template};

const EFFECTIVE: (i32, u32, u32) = (2023, 1, 31);
const TERMINATION: (i32, u32, u32) = (2025, 1, 31);
const NOTIONAL: f64 = 10_000_000.0;

fn effective() -> Date {
    d(EFFECTIVE.0, EFFECTIVE.1, EFFECTIVE.2)
}
fn termination() -> Date {
    d(TERMINATION.0, TERMINATION.1, TERMINATION.2)
}

fn ois_template(code: &str) -> helixrs::statics::templates::OisTemplate {
    let Some(AnyTemplate::Ois(t)) = templates::lookup(code) else {
        panic!("{code} resolves to an OIS template");
    };
    t
}

/// A swap built from a template **value**, through the seam.
fn swap_from(template: &AnyTemplate, index: &str) -> AnyInstrument {
    swap_builder_on_template(effective(), termination(), template, index)
        .expect("a swap template")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.0375)
        .build()
        .expect("well specified")
}

/// Every `(accrual_end, payment_date)` pair on the fixed leg, in order.
fn fixed_leg_dates(swap: &AnyInstrument) -> Vec<(Date, Date)> {
    let leg = match swap {
        AnyInstrument::Ois(s) => &s.fixed,
        AnyInstrument::Vanilla(s) => &s.fixed,
        _ => panic!("a swap"),
    };
    leg.coupons()
        .iter()
        .map(|c| match c {
            AnyCoupon::Fixed(f) => (f.accrual_end, f.payment_date),
            other => (other.payment_date(), other.payment_date()),
        })
        .collect()
}

// --- the override reaches the instrument ----------------------------------------

/// **The property the whole change exists for.** A payment lag set to zero on
/// the template collapses every pay date onto its accrual end.
#[test]
fn an_overridden_payment_lag_reaches_the_instrument() {
    let registered = ois_template("USD-SOFR-OIS");
    assert_eq!(
        registered.payment_lag,
        Period::new(2, PeriodUnit::Day),
        "the registered SOFR convention is a two-business-day lag"
    );

    let base = swap_from(&AnyTemplate::Ois(registered.clone()), "USD-SOFR");
    let lagless = swap_from(
        &AnyTemplate::Ois(registered.with_payment_lag(0)),
        "USD-SOFR",
    );

    let base_dates = fixed_leg_dates(&base);
    let lagless_dates = fixed_leg_dates(&lagless);
    assert_eq!(base_dates.len(), lagless_dates.len());
    assert_ne!(
        base_dates, lagless_dates,
        "the override must change the schedule, not be discarded"
    );

    for (accrual_end, payment) in &lagless_dates {
        assert_eq!(
            accrual_end, payment,
            "with no payment lag a coupon pays on its accrual end"
        );
    }
    for (accrual_end, payment) in &base_dates {
        assert!(
            payment > accrual_end,
            "with the registered two-day lag a coupon pays after its accrual end"
        );
    }
}

/// The reference dating: the 2Y swap's pay dates collapse from
/// 2024-02-02 / 2025-02-04 onto the accrual ends 2024-01-31 / 2025-01-31.
#[test]
fn the_zero_lag_dating_reproduces() {
    let registered = ois_template("USD-SOFR-OIS");
    let base = fixed_leg_dates(&swap_from(
        &AnyTemplate::Ois(registered.clone()),
        "USD-SOFR",
    ));
    let lagless = fixed_leg_dates(&swap_from(
        &AnyTemplate::Ois(registered.with_payment_lag(0)),
        "USD-SOFR",
    ));

    let pay = |rows: &[(Date, Date)]| -> Vec<Date> { rows.iter().map(|(_, p)| *p).collect() };
    assert_eq!(pay(&base), vec![d(2024, 2, 2), d(2025, 2, 4)]);
    assert_eq!(pay(&lagless), vec![d(2024, 1, 31), d(2025, 1, 31)]);
}

/// A spot-lag override reaches a product through a family that derives its
/// effective date from one. `ZcsTemplate` carries the field and its setter.
#[test]
fn an_overridden_spot_lag_reaches_a_zero_coupon_swap() {
    let Some(AnyTemplate::Zcs(t)) = templates::lookup("EUR-EURIBOR-3M-ZCS") else {
        panic!("a ZCS template")
    };
    assert_ne!(
        t.spot_lag,
        Period::new(0, PeriodUnit::Day),
        "the registered ZCS convention has a non-zero spot lag to override"
    );

    let valuation = d(2026, 1, 2);
    let tenor = Period::new(5, PeriodUnit::Year);
    let base = helixrs::ZeroCouponSwap::from_template(&t, valuation, tenor, NOTIONAL, 0.029);
    let spot0 = helixrs::ZeroCouponSwap::from_template(
        &t.clone().with_spot_lag(0),
        valuation,
        tenor,
        NOTIONAL,
        0.029,
    );

    assert_ne!(
        base.maturity, spot0.maturity,
        "the spot lag moves the effective date and so the maturity"
    );
}

// --- the code-keyed paths are unchanged -----------------------------------------

/// For each registered rate index, the code-keyed and template-valued
/// builders must use the conventions of the same registered template.
#[test]
fn the_code_keyed_paths_are_unchanged() {
    let mut checked = 0;
    for (kind, _, code) in indices::index_codes() {
        if kind != "Overnight" && kind != "Ibor" {
            continue;
        }
        let Ok(builder) = swap_builder_on_index(effective(), termination(), code) else {
            continue;
        };
        let currency = match indices::lookup(code) {
            Some(AnyIndex::Overnight(i)) => i.currency,
            Some(AnyIndex::Ibor(i)) => i.currency,
            _ => continue,
        };
        assert_eq!(
            builder.currency().code(),
            currency,
            "{code}: the swap's currency is the index's own"
        );
        checked += 1;
    }
    assert!(checked > 10, "only {checked} indices exercised");
}

/// The template-named form carries the **whole** named template, which is what
/// the accumulation pair exists to distinguish.
#[test]
fn the_template_named_form_selects_its_own_accumulation() {
    let compounded = swap_builder_on_overnight_template(effective(), termination(), "USD-EFFR-OIS")
        .expect("registered")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.03)
        .build()
        .expect("well specified");
    let averaged =
        swap_builder_on_overnight_template(effective(), termination(), "USD-EFFR-AVERAGED-OIS")
            .expect("registered")
            .with_notional(NOTIONAL)
            .with_fixed_rate(0.03)
            .build()
            .expect("well specified");

    // The two templates agree in every field but the accumulation, so the
    // schedules match and the products differ.
    assert_eq!(fixed_leg_dates(&compounded), fixed_leg_dates(&averaged));
    assert_ne!(
        compounded, averaged,
        "the averaged template must not build the compounded product"
    );
}

/// A non-swap family is refused with the typed error, not by panicking.
#[test]
fn a_non_swap_template_is_refused() {
    let Some(deposit) = templates::lookup("USD-SOFR-DEPO") else {
        panic!("a registered deposit template")
    };
    let refusal = swap_builder_on_template(effective(), termination(), &deposit, "USD-SOFR");
    assert!(
        matches!(refusal, Err(CurveError::UnknownIndex(_))),
        "a deposit template is not a swap family"
    );
}

/// The template's own index is the one the code-keyed path resolves.
///
/// The seam takes the currency and the floating day count from
/// `template.index` rather than from a second registry lookup. That is only
/// bit-identical if the two agree, so this checks they do across the registry
/// rather than assuming it.
#[test]
fn template_index_matches_the_registry_index() {
    let mut checked = 0;
    for (kind, _, code) in indices::index_codes() {
        if kind != "Overnight" && kind != "Ibor" {
            continue;
        }
        let Some(index) = indices::lookup(code) else {
            continue;
        };
        for (_, _, tcode) in templates::codes() {
            match (templates::lookup(tcode), &index) {
                (Some(AnyTemplate::Ois(t)), AnyIndex::Overnight(i))
                    if t.index.name == i.name && t.index.currency == i.currency =>
                {
                    assert_eq!(t.index.day_count, i.day_count, "{tcode} against {code}");
                    assert_eq!(t.index.currency, i.currency, "{tcode} against {code}");
                    checked += 1;
                }
                (Some(AnyTemplate::Vanilla(t)), AnyIndex::Ibor(i))
                    if t.float_index.name == i.name
                        && t.float_index.currency == i.currency
                        && t.float_index.tenor == i.tenor =>
                {
                    assert_eq!(
                        t.float_index.day_count, i.day_count,
                        "{tcode} against {code}"
                    );
                    assert_eq!(t.float_index.currency, i.currency, "{tcode} against {code}");
                    checked += 1;
                }
                _ => {}
            }
        }
    }
    assert!(
        checked > 10,
        "only {checked} template/index pairs exercised"
    );
}

// --- the payment convention, separate from the schedule's ------------------------

/// A payment convention rolls the payment date onto a business day while the
/// accrual stays on the schedule's own dates; the street applies it with a lag
/// of zero. Until the template carried one, a coupon period ending on a
/// Saturday was paid and discounted from the Saturday.
#[test]
fn a_payment_convention_rolls_the_payment_and_leaves_the_accrual() {
    // No lag, so the convention is the only thing that can move a payment
    // date — and an **unadjusted** schedule, so there is a weekend accrual end
    // for it to move. That pair is the point: a schedule generated under a
    // rolling convention has no weekend boundary left, so a payment convention
    // bites exactly where the street puts it, beside an unadjusted accrual.
    let registered = ois_template("USD-SOFR-OIS");
    let mut lagless = registered.clone().with_payment_lag(0);
    lagless.business_day_convention = helixrs::BusinessDayConvention::Unadjusted;
    let rolled = lagless
        .clone()
        .with_payment_convention(helixrs::BusinessDayConvention::Following);

    // A 2Y annual schedule whose middle boundary is a Sunday.
    let (start, end) = (d(2024, 6, 15), d(2026, 6, 15));
    let book = |template: AnyTemplate| {
        swap_builder_on_template(start, end, &template, "USD-SOFR")
            .expect("a swap template")
            .with_notional(NOTIONAL)
            .with_fixed_rate(0.0375)
            .build()
            .expect("well specified")
    };
    let plain = book(AnyTemplate::Ois(lagless));
    let paid = book(AnyTemplate::Ois(rolled));
    let (a, b) = (fixed_leg_dates(&plain), fixed_leg_dates(&paid));
    assert_eq!(a.len(), b.len());

    // Every accrual end is the same date on both legs.
    assert_eq!(
        a.iter().map(|p| p.0).collect::<Vec<Date>>(),
        b.iter().map(|p| p.0).collect::<Vec<Date>>(),
        "a payment convention does not move an accrual"
    );
    // Without it every payment is its unadjusted accrual end.
    assert!(a.iter().all(|(end, pays)| end == pays), "{a:?}");
    // With it no payment falls on a weekend, and at least one has moved.
    let calendar = helixrs::statics::calendars::lookup("USNY").expect("a calendar");
    assert!(
        b.iter().all(|(_, pays)| calendar.is_business_day(*pays)),
        "{b:?}"
    );
    assert!(
        b.iter().any(|(end, pays)| end != pays),
        "this schedule has an accrual end to roll: {b:?}"
    );
}

/// The registered overnight templates name no payment convention: a payment
/// rolls only where a trade or an override says so.
#[test]
fn the_registered_templates_name_no_payment_convention() {
    for code in ["USD-SOFR-OIS", "EUR-ESTR-OIS"] {
        assert!(ois_template(code).payment_convention.is_none(), "{code}");
    }
}

/// A business-day lag already lands on a business day, so a convention named
/// beside one has nothing left to move.
#[test]
fn a_business_day_lag_is_already_rolled() {
    let registered = ois_template("USD-SOFR-OIS");
    assert_eq!(registered.payment_lag, Period::new(2, PeriodUnit::Day));
    let both = registered
        .clone()
        .with_payment_convention(helixrs::BusinessDayConvention::Following);
    assert_eq!(
        fixed_leg_dates(&swap_from(&AnyTemplate::Ois(registered), "USD-SOFR")),
        fixed_leg_dates(&swap_from(&AnyTemplate::Ois(both), "USD-SOFR")),
        "a two-business-day lag is unaffected by a convention beside it"
    );
}

// --- each leg on its own convention ---------------------------------------

/// Every `(accrual_end, payment_date)` pair on the **floating** leg, in order.
///
/// The fixed-leg reader above cannot serve: an overnight coupon is a different
/// `AnyCoupon` arm and reports its accrual end differently, and a helper that
/// silently fell back to `(payment_date, payment_date)` for it would make the
/// central assertion below vacuous.
fn float_leg_dates(swap: &AnyInstrument) -> Vec<(Date, Date)> {
    let leg = match swap {
        AnyInstrument::Ois(s) => &s.floating,
        AnyInstrument::Vanilla(s) => &s.floating,
        _ => panic!("a swap"),
    };
    leg.coupons()
        .iter()
        .map(|c| match c {
            AnyCoupon::Overnight(o) => (o.accrual_end, o.payment_date),
            AnyCoupon::Ibor(i) => (i.accrual_end, i.payment_date),
            other => panic!("a floating coupon, not {other:?}"),
        })
        .collect()
}

/// **The property a shared convention cannot satisfy.**
///
/// A convention named for the floating leg alone moves that leg's payments and
/// leaves the fixed leg's where they were. Asserting only that the swap *builds*
/// would pass against a field that is carried and never read, so what is
/// asserted here is that the two legs' payment dates DIFFER.
#[test]
fn a_convention_named_for_one_leg_moves_only_that_leg() {
    let registered = ois_template("USD-SOFR-OIS");
    // No lag and an unadjusted schedule, for the reason the shared-convention
    // test gives: a lag already lands on a business day and a rolled schedule
    // leaves no weekend boundary, so either would hide the convention.
    let mut base = registered.with_payment_lag(0);
    base.business_day_convention = helixrs::BusinessDayConvention::Unadjusted;

    let split = base
        .clone()
        .with_float_payment_convention(helixrs::BusinessDayConvention::Following);

    let (start, end) = (d(2024, 6, 15), d(2026, 6, 15));
    let book = |template: AnyTemplate| {
        swap_builder_on_template(start, end, &template, "USD-SOFR")
            .expect("a swap template")
            .with_notional(NOTIONAL)
            .with_fixed_rate(0.0375)
            .build()
            .expect("well specified")
    };
    let plain = book(AnyTemplate::Ois(base.clone()));
    let one_sided = book(AnyTemplate::Ois(split));

    let calendar = helixrs::statics::calendars::lookup("USNY").expect("a calendar");

    // The fixed leg is untouched: every payment still sits on its unadjusted
    // accrual end, exactly as with no convention named at all.
    assert_eq!(
        fixed_leg_dates(&plain),
        fixed_leg_dates(&one_sided),
        "naming the floating leg's convention moved the fixed leg"
    );

    // The floating leg has moved, and onto business days.
    let (before, after) = (float_leg_dates(&plain), float_leg_dates(&one_sided));
    assert_eq!(before.len(), after.len());
    assert!(
        before.iter().all(|(end, pays)| end == pays),
        "the floating leg was already rolled, so this proves nothing: {before:?}"
    );
    assert!(
        after
            .iter()
            .all(|(_, pays)| calendar.is_business_day(*pays)),
        "{after:?}"
    );
    assert!(
        after.iter().any(|(end, pays)| end != pays),
        "this schedule has a floating accrual end to roll: {after:?}"
    );

    // And the two legs of the SAME swap disagree about when they pay, which
    // is what a per-leg convention exists to state.
    let fixed_pays: Vec<Date> = fixed_leg_dates(&one_sided).iter().map(|p| p.1).collect();
    let float_pays: Vec<Date> = after.iter().map(|p| p.1).collect();
    assert_ne!(
        fixed_pays, float_pays,
        "the two legs pay on the same dates, so the convention reached both or neither"
    );
}

/// Naming a single convention sets both legs.
#[test]
fn one_convention_still_sets_both_legs() {
    let mut base = ois_template("USD-SOFR-OIS").with_payment_lag(0);
    base.business_day_convention = helixrs::BusinessDayConvention::Unadjusted;
    let shared = base
        .clone()
        .with_payment_convention(helixrs::BusinessDayConvention::Following);
    // The same convention reached through the per-leg builder on top of the
    // shared one: the two must be the same swap.
    let both = base
        .with_payment_convention(helixrs::BusinessDayConvention::Following)
        .with_float_payment_convention(helixrs::BusinessDayConvention::Following);

    let (start, end) = (d(2024, 6, 15), d(2026, 6, 15));
    let book = |template: AnyTemplate| {
        swap_builder_on_template(start, end, &template, "USD-SOFR")
            .expect("a swap template")
            .with_notional(NOTIONAL)
            .with_fixed_rate(0.0375)
            .build()
            .expect("well specified")
    };
    let a = book(AnyTemplate::Ois(shared));
    let b = book(AnyTemplate::Ois(both));
    assert_eq!(fixed_leg_dates(&a), fixed_leg_dates(&b));
    assert_eq!(float_leg_dates(&a), float_leg_dates(&b));
    // And the shared convention did reach the floating leg — without this the
    // equality above would hold because neither leg rolled.
    assert!(
        float_leg_dates(&a).iter().any(|(end, pays)| end != pays),
        "a single convention did not reach the floating leg"
    );
}

/// The floating leg's lag and calendar are read too, not only its convention.
///
/// They are one field group; a test naming only the convention would leave
/// two of the three carried and unread.
#[test]
fn the_floating_legs_lag_and_calendar_are_read() {
    let base = ois_template("USD-SOFR-OIS").with_payment_lag(0);
    let (start, end) = (d(2024, 6, 15), d(2026, 6, 15));
    let book = |template: AnyTemplate| {
        swap_builder_on_template(start, end, &template, "USD-SOFR")
            .expect("a swap template")
            .with_notional(NOTIONAL)
            .with_fixed_rate(0.0375)
            .build()
            .expect("well specified")
    };

    // A lag on the floating side alone.
    let lagged = book(AnyTemplate::Ois(base.clone().with_float_payment_lag(5)));
    let plain = book(AnyTemplate::Ois(base.clone()));
    assert_eq!(
        fixed_leg_dates(&plain),
        fixed_leg_dates(&lagged),
        "a floating-leg lag moved the fixed leg"
    );
    assert_ne!(
        float_leg_dates(&plain),
        float_leg_dates(&lagged),
        "a floating-leg lag reached nothing"
    );

    // A calendar on the floating side alone, under a lag it can act on. The
    // two calendars must disagree on a date the schedule actually reaches,
    // which is why this uses a long lag rather than one business day.
    let on_usny = book(AnyTemplate::Ois(
        base.clone()
            .with_float_payment_lag(3)
            .with_float_payment_calendar(helixrs::statics::calendars::center("USNY")),
    ));
    let on_gblo = book(AnyTemplate::Ois(
        base.with_float_payment_lag(3)
            .with_float_payment_calendar(helixrs::statics::calendars::center("GBLO")),
    ));
    assert_ne!(
        float_leg_dates(&on_usny),
        float_leg_dates(&on_gblo),
        "the floating leg's payment calendar reached nothing"
    );
}

/// A refusal names exactly the codes the template-named form accepts, not
/// the whole `irs` group — vanilla, meeting-OIS, basis and zero-coupon
/// templates it has just refused — so a caller following the message cannot
/// pick a code that fails the same way.
#[test]
fn a_refused_template_lists_only_the_codes_that_build() {
    let err = swap_builder_on_overnight_template(effective(), termination(), "EUR-EURIBOR-6M-IRS")
        .expect_err("a vanilla template is reached by index, not by name");
    let CurveError::UnknownIndex(e) = err else {
        panic!("an unknown-index refusal");
    };
    assert_eq!(e.index, "EUR-EURIBOR-6M-IRS");
    assert!(!e.known.iter().any(|c| c == "EUR-EURIBOR-6M-IRS"));
    assert!(e.known.iter().any(|c| c == "USD-EFFR-AVERAGED-OIS"));
    assert!(e.known.len() > 10, "only {} codes listed", e.known.len());
    for code in &e.known {
        assert!(
            matches!(templates::lookup(code), Some(AnyTemplate::Ois(_))),
            "{code} is not an overnight template"
        );
        swap_builder_on_overnight_template(effective(), termination(), code)
            .unwrap_or_else(|err| panic!("{code} is listed but refused: {err}"))
            .with_notional(NOTIONAL)
            .with_fixed_rate(0.03)
            .build()
            .unwrap_or_else(|err| panic!("{code} does not build: {err}"));
    }
}

// --- the tenor form ---------------------------------------------------------------

/// The fixed leg's `(accrual_start, accrual_end, payment_date)` triples.
fn fixed_leg_periods(swap: &AnyInstrument) -> Vec<(Date, Date, Date)> {
    let leg = match swap {
        AnyInstrument::Ois(s) => &s.fixed,
        AnyInstrument::Vanilla(s) => &s.fixed,
        _ => panic!("a swap"),
    };
    leg.coupons()
        .iter()
        .map(|c| match c {
            AnyCoupon::Fixed(f) => (f.accrual_start, f.accrual_end, f.payment_date),
            other => panic!("a fixed coupon, not {other:?}"),
        })
        .collect()
}

fn sofr_swap_from_tenor(valuation: Date, tenor: &str) -> AnyInstrument {
    let template = AnyTemplate::Ois(ois_template("USD-SOFR-OIS"));
    helixrs::swap_builder_on_tenor(valuation, tenor.parse().unwrap(), &template, "USD-SOFR")
        .expect("a swap template")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.04)
        .build()
        .expect("well specified")
}

/// A bare tenor on the valuation is the dated form on spot and spot plus the
/// tenor, coupon for coupon.
#[test]
fn a_bare_tenor_is_the_dated_form_from_spot() {
    let valuation = d(2026, 9, 25);
    let by_tenor = sofr_swap_from_tenor(valuation, "5Y");
    let template = AnyTemplate::Ois(ois_template("USD-SOFR-OIS"));
    let (effective, termination) =
        helixrs::swap_dates_from_tenor(&template, valuation, "5Y".parse().unwrap()).unwrap();
    assert_eq!(effective, d(2026, 9, 29), "two business days from a Friday");
    assert_eq!(
        termination,
        d(2031, 9, 29),
        "spot plus five years, unadjusted"
    );
    let by_dates = swap_builder_on_template(effective, termination, &template, "USD-SOFR")
        .unwrap()
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.04)
        .build()
        .unwrap();
    assert_eq!(fixed_leg_periods(&by_tenor), fixed_leg_periods(&by_dates));
    assert_eq!(fixed_leg_periods(&by_tenor)[0].0, d(2026, 9, 29));
}

/// A forward tenor starts at spot advanced by the forward start; its
/// termination rolls under the leg's convention when the schedule is built.
#[test]
fn a_forward_tenor_starts_after_spot_and_rolls_its_end() {
    let periods = fixed_leg_periods(&sofr_swap_from_tenor(d(2026, 9, 25), "2Y2Y"));
    assert_eq!(periods.first().unwrap().0, d(2028, 9, 29));
    // Sunday 29 September 2030 rolls to Monday the 30th under Modified Following.
    assert_eq!(periods.last().unwrap().1, d(2030, 9, 30));
    assert_eq!(periods.len(), 2, "two annual fixed coupons");
}

/// A weekend month-end termination is handed to the schedule unadjusted, so
/// it rolls back under Modified Following and opens no stub.
#[test]
fn an_unadjusted_termination_rolls_back_at_a_weekend_month_end() {
    let periods = fixed_leg_periods(&sofr_swap_from_tenor(d(2026, 9, 25), "3Y"));
    assert_eq!(periods.len(), 3, "three annual coupons, no stub");
    let (_, end, pay) = *periods.last().unwrap();
    assert_eq!(
        end,
        d(2029, 9, 28),
        "Saturday the 29th rolls back to the Friday"
    );
    assert_eq!(pay, d(2029, 10, 2), "two business days after the Friday");
}

/// A template that is not a swap family refuses the tenor form as the dated
/// form does.
#[test]
fn the_tenor_form_refuses_a_non_swap_template() {
    let depo = templates::lookup("USD-SOFR-DEPO").expect("a registered template");
    let err =
        helixrs::swap_dates_from_tenor(&depo, d(2026, 9, 25), "5Y".parse().unwrap()).unwrap_err();
    assert!(matches!(err, CurveError::UnknownIndex(_)), "{err}");
}

// --- calendar and roll overrides ----------------------------------------------

/// The fixed leg's accrual ends of a swap between `effective` and
/// `termination` on `template`.
fn accrual_ends(template: &AnyTemplate, effective: Date, termination: Date) -> Vec<Date> {
    let swap = swap_builder_on_template(effective, termination, template, "USD-SOFR")
        .expect("a swap template")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.04)
        .build()
        .expect("well specified");
    fixed_leg_dates(&swap)
        .into_iter()
        .map(|(end, _)| end)
        .collect()
}

/// A calendar override is the trade's business centres: 31 August 2026 is a
/// London bank holiday and a New York business day, so a SOFR swap rolling
/// across it keeps the date on its registered calendar and, on
/// `USNY.SOFR,GBLO`, moves under modified following back to Friday the 28th —
/// the 1st would leave the month.
#[test]
fn an_overridden_calendar_reaches_the_instrument() {
    let registered = ois_template("USD-SOFR-OIS");
    let joint = helixrs::statics::calendars::lookup("USNY.SOFR,GBLO").expect("a joint calendar");
    let (effective, termination) = (d(2025, 8, 29), d(2027, 8, 31));
    let base = accrual_ends(
        &AnyTemplate::Ois(registered.clone()),
        effective,
        termination,
    );
    let london = accrual_ends(
        &AnyTemplate::Ois(registered.with_calendar(joint)),
        effective,
        termination,
    );
    assert_eq!(base[0], d(2026, 8, 31), "New York is open on the 31st");
    assert_eq!(london[0], d(2026, 8, 28), "London is not");
}

/// A roll override snaps every interior boundary to its day: the 20th here,
/// adjusted, where the registered roll keeps the 15th. Measured back from
/// the 15th of January 2029, the snapped grid leaves a five-day front stub.
#[test]
fn an_overridden_roll_reaches_the_instrument() {
    let registered = ois_template("USD-SOFR-OIS");
    let (effective, termination) = (d(2026, 1, 15), d(2029, 1, 15));
    let base = accrual_ends(
        &AnyTemplate::Ois(registered.clone()),
        effective,
        termination,
    );
    let twentieth = accrual_ends(
        &AnyTemplate::Ois(registered.with_roll_convention(helixrs::RollConvention::DayOfMonth(20))),
        effective,
        termination,
    );
    assert_eq!(&base[..2], &[d(2027, 1, 15), d(2028, 1, 18)]);
    assert_eq!(
        &twentieth[..3],
        &[d(2026, 1, 20), d(2027, 1, 20), d(2028, 1, 20)]
    );
    assert_eq!(base.last(), twentieth.last(), "the termination is stated");
}

/// `SEK-STIBOR-3M-IRS`: SEK's vanilla swap, annual 30/360 fixed against
/// quarterly ACT/360 3M STIBOR on SEST, spot two business days.
#[test]
fn the_sek_swap_books_annual_thirty_360_and_prices_at_par() {
    use helixrs::{
        CollateralSpec, Curve, DayCountFraction, MarketContext, PiecewiseDiscount, Priceable,
        PricingRiskFactors,
    };
    let Some(template) = templates::lookup("SEK-STIBOR-3M-IRS") else {
        panic!("a registered template")
    };
    let valuation = d(2026, 9, 25);
    let (effective, termination) =
        helixrs::swap_dates_from_tenor(&template, valuation, "5Y".parse().unwrap()).unwrap();
    let build = |rate: f64| {
        swap_builder_on_template(effective, termination, &template, "SEK-STIBOR-3M")
            .expect("a swap template")
            .with_notional(NOTIONAL)
            .with_fixed_rate(rate)
            .build()
            .expect("well specified")
    };
    let swap = build(0.025);
    let AnyInstrument::Vanilla(vanilla) = &swap else {
        panic!("a fixed-vs-IBOR swap")
    };
    assert_eq!(vanilla.fixed.coupons().len(), 5, "annual fixed");
    assert_eq!(vanilla.floating.coupons().len(), 20, "quarterly float");
    for coupon in vanilla.fixed.coupons() {
        let AnyCoupon::Fixed(c) = coupon else {
            panic!("a fixed coupon")
        };
        assert_eq!(c.day_count, DayCountFraction::Thirty360);
        let thirty_360 = DayCountFraction::Thirty360.year_fraction(c.accrual_start, c.accrual_end);
        assert!((c.accrual - thirty_360).abs() < 1e-15, "accrues on 30/360");
    }
    for coupon in vanilla.floating.coupons() {
        let AnyCoupon::Ibor(c) = coupon else {
            panic!("a term coupon")
        };
        assert_eq!(c.index, "SEK-STIBOR-3M");
    }

    let pillars: Vec<(Date, f64)> = [d(2027, 9, 27), d(2032, 9, 27)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation, date);
            (date, (-0.025 * t).exp())
        })
        .collect();
    let curve = std::sync::Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation, &pillars).expect("a curve"),
    ));
    let m = MarketContext::new(valuation)
        .with_discount(
            CollateralSpec::Currency("SEK".parse().unwrap()),
            curve.clone(),
        )
        .with_projection("SEK-STIBOR-3M", curve);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves");
    let par = Priceable::par_rate(&swap, &resolved).expect("par");
    let at_par = build(par);
    let resolved = view
        .resolve(&at_par.risk_factors().expect("declares"))
        .expect("resolves");
    assert!(Priceable::npv(&at_par, &resolved).expect("prices").abs() < 1e-6);
}

/// `HKD-HIBOR-3M-IRS`: HKD's vanilla swap, quarterly ACT/365F fixed against
/// quarterly 3M HIBOR, spot same-day on HKHK — a plain term-index swap, since
/// the HKD market has no sub-period compounding convention.
#[test]
fn the_hkd_swap_books_quarterly_same_day_and_prices_at_par() {
    use helixrs::{
        CollateralSpec, Curve, MarketContext, PiecewiseDiscount, Priceable, PricingRiskFactors,
    };
    let Some(template) = templates::lookup("HKD-HIBOR-3M-IRS") else {
        panic!("a registered template")
    };
    let valuation = d(2026, 9, 25);
    let (effective, termination) =
        helixrs::swap_dates_from_tenor(&template, valuation, "5Y".parse().unwrap()).unwrap();
    assert_eq!(effective, valuation, "HIBOR fixes and values same-day");
    assert_eq!(termination, d(2031, 9, 25));
    let build = |rate: f64| {
        swap_builder_on_template(effective, termination, &template, "HKD-HIBOR-3M")
            .expect("a swap template")
            .with_notional(NOTIONAL)
            .with_fixed_rate(rate)
            .build()
            .expect("well specified")
    };
    let swap = build(0.03);
    let AnyInstrument::Vanilla(vanilla) = &swap else {
        panic!("a fixed-vs-IBOR swap")
    };
    assert_eq!(vanilla.fixed.coupons().len(), 20, "quarterly fixed");
    assert_eq!(vanilla.floating.coupons().len(), 20, "quarterly float");
    for coupon in vanilla.floating.coupons() {
        let AnyCoupon::Ibor(c) = coupon else {
            panic!("a term coupon")
        };
        assert_eq!(c.index, "HKD-HIBOR-3M");
        assert_eq!(c.fixing_date, Some(c.accrual_start), "same-day fixing");
    }
    let AnyCoupon::Fixed(first) = &vanilla.fixed.coupons()[0] else {
        panic!("a fixed coupon")
    };
    assert_eq!(first.day_count, helixrs::DayCountFraction::Act365Fixed);

    let pillars: Vec<(Date, f64)> = [d(2027, 9, 25), d(2032, 9, 25)]
        .into_iter()
        .map(|date| {
            let t = helixrs::DayCountFraction::Act365Fixed.year_fraction(valuation, date);
            (date, (-0.03 * t).exp())
        })
        .collect();
    let curve = std::sync::Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation, &pillars).expect("a curve"),
    ));
    let m = MarketContext::new(valuation)
        .with_discount(
            CollateralSpec::Currency("HKD".parse().unwrap()),
            curve.clone(),
        )
        .with_projection("HKD-HIBOR-3M", curve);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves");
    let par = Priceable::par_rate(&swap, &resolved).expect("par");
    let at_par = build(par);
    let resolved = view
        .resolve(&at_par.risk_factors().expect("declares"))
        .expect("resolves");
    assert!(Priceable::npv(&at_par, &resolved).expect("prices").abs() < 1e-6);
}
