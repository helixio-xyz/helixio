//! The price/yield relationship and the conventions that parameterise it.
//!
//! One pricing body serves nearly every yield a market quotes; what varies is
//! the [`YieldBasis`] it is read at. These tests hold that claim to account —
//! that the street conventions really are the same body at a different basis,
//! and that the two conventions which are *not* the body say so by producing
//! something the body cannot.

use crate::common::d;
use helixrs::instruments::bonds::{
    dirty_price_of_flows, dirty_price_of_flows_overlaid, in_final_coupon_period,
};
use helixrs::{
    DayCountFraction, FixedRateBond, Frequency, YieldBasis, clean_price, dirty_price,
    ise_simple_yield, japanese_simple_price, japanese_simple_yield, macaulay_duration, money_dv01,
    quoted_clean_price, quoted_yield, yield_from_dirty_price, yield_moments,
};

use helixrs::statics::calc_methods::{YieldKernel, YieldQuoteMethod};

use helixrs::statics::securities::StreetYieldConvention;

fn bond(frequency: Frequency) -> FixedRateBond {
    FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        d(2026, 1, 15),
        d(2031, 1, 15),
        0.05,
        frequency,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
}

// --- the basis is what varies -------------------------------------------------

/// A semiannual basis is not the annual one: a caller names a frequency as
/// well as a compounding.
#[test]
fn the_quoting_frequency_changes_the_price() {
    let b = bond(Frequency::Annual);
    let settle = d(2026, 1, 15);
    let y = 0.045;
    let annual: f64 = dirty_price(&b, y, settle, YieldBasis::compounded_at(1.0));
    let semi: f64 = dirty_price(&b, y, settle, YieldBasis::compounded_at(2.0));
    assert!(
        (annual - semi).abs() > 0.05,
        "an annual and a semiannual quote of the same number should differ: {annual} vs {semi}"
    );
}

/// The US street convention quotes semiannually whatever the bond pays, and
/// that is the whole reason the convention is carried as data.
#[test]
fn the_street_convention_overrides_the_bonds_own_frequency() {
    let b = bond(Frequency::Annual);
    let settle = d(2026, 1, 15);
    let y = 0.045;
    let street: f64 = dirty_price(
        &b,
        y,
        settle,
        StreetYieldConvention::UsStreet.basis(b.frequency),
    );
    let own: f64 = dirty_price(&b, y, settle, YieldBasis::compounded_at(2.0));
    assert_eq!(street, own, "the US street basis is semiannual");

    let default: f64 = dirty_price(
        &b,
        y,
        settle,
        StreetYieldConvention::Default.basis(b.frequency),
    );
    let native: f64 = dirty_price(&b, y, settle, YieldBasis::compounded(b.frequency));
    assert_eq!(default, native, "the default convention is the bond's own");
}

// --- the ISE convention: two arms of one body ---------------------------------

/// Inside the final coupon period the ISE quote is simple interest on ACT/365
/// over the one remaining flow. The market writes that as a closed form; this
/// checks the solve reproduces it, which is what makes "the closed form *is*
/// the body with a single term" a claim and not a slogan.
#[test]
fn the_ise_final_period_yield_is_the_single_flow_simple_yield() {
    let b = bond(Frequency::SemiAnnual);
    let settle = d(2030, 9, 20);
    assert!(
        in_final_coupon_period(&b, settle),
        "the fixture must settle inside the final period for this to be the ISE's simple arm"
    );

    let clean = 99.25;
    let got = ise_simple_yield(&b, clean, settle).expect("brackets");

    // The ISE's own arithmetic, written out: payoff over dirty, annualised on
    // ACT/365. Nothing here calls the library's pricing body.
    let dirty = clean + b.accrued(settle);
    let payoff: f64 = b
        .dated_flows_per_100(settle)
        .into_iter()
        .map(|(_, amount)| amount)
        .sum();
    let days = f64::from((b.maturity() - settle).get_days());
    let closed_form = (payoff / dirty - 1.0) * 365.0 / days;

    assert!(
        (got - closed_form).abs() < 1e-12,
        "ISE simple yield {got} vs the market's closed form {closed_form}"
    );
}

/// Before the final period the ISE is the ordinary periodic yield — the ISE
/// definition, and the reason this is a settlement-dependent branch rather than
/// a basis.
#[test]
fn the_ise_yield_before_the_final_period_is_the_periodic_yield() {
    let b = bond(Frequency::SemiAnnual);
    let settle = d(2028, 3, 10);
    assert!(!in_final_coupon_period(&b, settle));

    let clean = 97.5;
    let got = ise_simple_yield(&b, clean, settle).expect("brackets");
    let ytm = yield_from_dirty_price(
        &b,
        clean + b.accrued(settle),
        settle,
        YieldBasis::compounded(b.frequency),
    )
    .expect("brackets");
    assert_eq!(got, ytm, "outside the final period the ISE is plain YTM");
}

/// The branch really is a branch: the two arms disagree, so which one applies
/// is a fact about settlement and not a rounding detail.
#[test]
fn the_two_ise_arms_are_different_numbers() {
    let b = bond(Frequency::SemiAnnual);
    let inside = d(2030, 9, 20);
    let clean = 99.25;
    let simple_arm = ise_simple_yield(&b, clean, inside).expect("brackets");
    let periodic = yield_from_dirty_price(
        &b,
        clean + b.accrued(inside),
        inside,
        YieldBasis::compounded(b.frequency),
    )
    .expect("brackets");
    assert!(
        (simple_arm - periodic).abs() > 1e-6,
        "the simple and periodic arms should not coincide: {simple_arm} vs {periodic}"
    );
}

// --- the Japanese simple yield: the one true outsider -------------------------

/// Closed form both directions, so the round trip is exact rather than
/// converged. An implementation that reached for a solver could not assert
/// this.
#[test]
fn the_japanese_simple_yield_inverts_exactly() {
    let b = bond(Frequency::SemiAnnual);
    let settle = d(2027, 6, 30);
    for clean in [88.0, 95.5, 100.0, 104.25, 112.0] {
        let y = japanese_simple_yield(&b, clean, settle);
        let back = japanese_simple_price(&b, y, settle);
        assert!(
            (back - clean).abs() < 1e-12,
            "JGB round trip {clean} -> {y} -> {back}"
        );
    }
}

/// It is linear in the clean price and discounts nothing, which is why it is
/// not the body at some basis: at par it is exactly the coupon, whatever the
/// term.
#[test]
fn the_japanese_simple_yield_at_par_is_the_coupon() {
    let b = bond(Frequency::SemiAnnual);
    for settle in [d(2026, 1, 15), d(2028, 7, 1), d(2030, 1, 15)] {
        let y = japanese_simple_yield(&b, 100.0, settle);
        assert!(
            (y - b.coupon).abs() < 1e-15,
            "at par the JGB simple yield is the coupon: {y} vs {}",
            b.coupon
        );
    }
}

// --- dispatch -----------------------------------------------------------------

/// The quote method a security carries reaches the arithmetic. Each method
/// lands on its own kernel and each kernel produces its own number.
#[test]
fn every_quote_method_reaches_its_own_arithmetic() {
    let b = bond(Frequency::SemiAnnual);
    let settle = d(2028, 3, 10);
    let clean = 97.5;

    let mut seen: Vec<f64> = Vec::new();
    for method in [
        YieldQuoteMethod::Compound,
        YieldQuoteMethod::SimpleInterest,
        YieldQuoteMethod::JapaneseSimple,
    ] {
        let kernel = method.kernel(b.frequency, StreetYieldConvention::Default);
        let y = quoted_yield(&b, clean, settle, kernel).expect("brackets");
        assert!(y.is_finite(), "{method:?} produced {y}");
        seen.push(y);
    }
    for (i, a) in seen.iter().enumerate() {
        for bq in &seen[i + 1..] {
            assert!(
                (a - bq).abs() > 1e-9,
                "two quote methods produced the same number: {a} and {bq}"
            );
        }
    }
}

/// Price and yield invert through the dispatch, for every kernel.
#[test]
fn the_quoted_price_inverts_the_quoted_yield() {
    let b = bond(Frequency::SemiAnnual);
    let settle = d(2028, 3, 10);
    let clean = 97.5;
    for kernel in [
        YieldKernel::Discounted(YieldBasis::compounded(b.frequency)),
        YieldKernel::Discounted(YieldBasis::compounded_at(2.0)),
        YieldKernel::Discounted(YieldBasis::simple()),
        YieldKernel::Ise,
        YieldKernel::JapaneseSimple,
    ] {
        let y = quoted_yield(&b, clean, settle, kernel).expect("brackets");
        let back = quoted_clean_price(&b, y, settle, kernel);
        assert!(
            (back - clean).abs() < 1e-9,
            "{kernel:?}: {clean} -> {y} -> {back}"
        );
    }
}

/// The ISE dispatch inverts inside the final period too — the arm the branch
/// exists for.
#[test]
fn the_ise_dispatch_inverts_inside_the_final_period() {
    let b = bond(Frequency::SemiAnnual);
    let settle = d(2030, 9, 20);
    let clean = 99.25;
    let y = quoted_yield(&b, clean, settle, YieldKernel::Ise).expect("brackets");
    let back = quoted_clean_price(&b, y, settle, YieldKernel::Ise);
    assert!((back - clean).abs() < 1e-9, "{clean} -> {y} -> {back}");
}

/// A price no yield reproduces is a typed error, not a NaN. The discounted
/// kernel is the only one that can fail this way.
#[test]
fn an_unreachable_price_through_the_dispatch_is_a_typed_error() {
    let b = bond(Frequency::SemiAnnual);
    let settle = d(2028, 3, 10);
    let kernel = YieldKernel::Discounted(YieldBasis::compounded(b.frequency));
    let err = quoted_yield(&b, -50.0, settle, kernel);
    assert!(err.is_err(), "a negative clean price should not solve");
}

// --- the basis does not change what it should not ------------------------------

/// Clean plus accrued is dirty on every basis: the basis governs discounting,
/// never accrual.
#[test]
fn the_basis_never_touches_accrual() {
    let b = bond(Frequency::SemiAnnual);
    let settle = d(2028, 3, 10);
    let y = 0.05;
    for basis in [
        YieldBasis::compounded(b.frequency),
        YieldBasis::compounded_at(1.0),
        YieldBasis::continuous(),
        YieldBasis::simple(),
    ] {
        let dirty: f64 = dirty_price(&b, y, settle, basis);
        let clean: f64 = clean_price(&b, y, settle, basis);
        assert!((dirty - clean - b.accrued(settle)).abs() < 1e-12);
    }
}

// --- Macaulay duration: the seeded overlay ------------------------------------

/// The claim the mechanism rests on: Macaulay duration is the PV-weighted mean
/// time. Computed here directly from the flows, with no seeding and no call
/// into the pricing body's derivative.
#[test]
fn macaulay_is_the_pv_weighted_mean_time() {
    let b = bond(Frequency::SemiAnnual);
    let settle = d(2027, 4, 1);
    let y = 0.048;
    for basis in [
        YieldBasis::compounded(b.frequency),
        YieldBasis::compounded_at(1.0),
        YieldBasis::continuous(),
        YieldBasis::simple(),
    ] {
        let got = macaulay_duration(&b, y, settle, basis);

        let flows = b.timed_flows_per_100(settle, None);
        let mut pv_total = 0.0;
        let mut weighted = 0.0;
        for &(t, amount) in &flows {
            let pv: f64 = dirty_price_of_flows(&[(t, amount)], y, basis);
            pv_total += pv;
            weighted += t * pv;
        }
        let direct = weighted / pv_total;
        assert!(
            (got - direct).abs() < 1e-12,
            "{basis:?}: seeded {got} vs direct {direct}"
        );
    }
}

/// The overlay is inert at zero: seeding it must not move a price. If it did,
/// every existing number would shift the moment the mechanism was introduced.
#[test]
fn the_overlay_is_exactly_inert_at_zero() {
    let b = bond(Frequency::SemiAnnual);
    let settle = d(2027, 4, 1);
    let flows = b.timed_flows_per_100(settle, None);
    for basis in [
        YieldBasis::compounded(b.frequency),
        YieldBasis::continuous(),
        YieldBasis::simple(),
    ] {
        let plain: f64 = dirty_price_of_flows(&flows, 0.048, basis);
        let overlaid: f64 = dirty_price_of_flows_overlaid(&flows, 0.048, basis, 0.0_f64);
        assert_eq!(plain, overlaid, "{basis:?}: the overlay moved the price");
    }
}

/// Under periodic compounding the textbook conversion holds, so the seeded
/// number is recognisably Macaulay duration and not something else wearing the
/// name.
#[test]
fn macaulay_matches_the_textbook_conversion_where_that_conversion_is_defined() {
    let b = bond(Frequency::SemiAnnual);
    let settle = d(2027, 4, 1);
    let y = 0.048;
    let basis = YieldBasis::compounded(b.frequency);
    let got = macaulay_duration(&b, y, settle, basis);
    let converted =
        yield_moments(&b, y, settle, basis).modified_duration() * (1.0 + y / basis.per_year);
    assert!(
        (got - converted).abs() < 1e-10,
        "seeded {got} vs the textbook conversion {converted}"
    );
}

/// Money DV01 is the per-100 figure scaled by face, and nothing more.
#[test]
fn money_dv01_scales_by_face() {
    let settle = d(2027, 4, 1);
    let y = 0.048;
    let small = bond(Frequency::SemiAnnual);
    let basis = YieldBasis::compounded(small.frequency);
    let per_100 = yield_moments(&small, y, settle, basis).dv01();

    let large = FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        d(2026, 1, 15),
        d(2031, 1, 15),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        10_000_000.0,
    )
    .expect("well formed");
    let money = money_dv01(&large, y, settle, basis);
    assert!(
        (money - per_100 * 100_000.0).abs() < 1e-6,
        "money DV01 {money} vs per-100 {per_100} scaled by face/100"
    );
}

// --- the day count the yield is spoken on -------------------------------------

/// A yield is quoted on a day count of its own, which the yield solve takes as
/// an argument. The bond accrues on 30/360; quoted on
/// Act/360 it is a different number, and each reprices its own quote.
#[test]
fn the_yield_day_count_is_the_basis_own() {
    let b = bond(Frequency::SemiAnnual);
    let settle = d(2026, 1, 15);
    // A coupon date, so the clean price is the dirty one.
    assert_eq!(b.accrued(settle), 0.0);
    let dirty = 98.0;
    let own = YieldBasis::compounded(Frequency::SemiAnnual);
    // Fixed yields this test pins for this bond and clean price, one per day
    // counter, all semiannually compounded.
    for (day_count, reference) in [
        (DayCountFraction::Thirty360, 0.054_625_133_875_791_806),
        (DayCountFraction::Act360, 0.053_842_266_258_220_54),
        (DayCountFraction::Act365Fixed, 0.054_600_192_129_465_396),
    ] {
        let basis = own.on(day_count);
        let y = yield_from_dirty_price(&b, dirty, settle, basis).expect("solves");
        assert!(
            (y - reference).abs() < 1e-12,
            "{day_count:?}: {y} vs {reference}"
        );
        // And the yield reprices the quote it was solved from.
        let back: f64 = dirty_price(&b, y, settle, basis);
        assert!((back - dirty).abs() < 1e-9, "{day_count:?}: {back}");
    }
    // Naming the bond's own day count is naming nothing at all.
    let named = yield_from_dirty_price(&b, dirty, settle, own.on(DayCountFraction::Thirty360))
        .expect("solves");
    let absent = yield_from_dirty_price(&b, dirty, settle, own).expect("solves");
    assert_eq!(named, absent);
    // A different day count is a different yield.
    let act360 = yield_from_dirty_price(&b, dirty, settle, own.on(DayCountFraction::Act360))
        .expect("solves");
    assert!((act360 - absent).abs() > 1e-4, "{act360} vs {absent}");
}

/// Absent, the day count is the bond's own and every measure is unmoved.
#[test]
fn a_basis_naming_no_day_count_moves_nothing() {
    for frequency in [Frequency::SemiAnnual, Frequency::Annual] {
        let b = bond(frequency);
        let settle = d(2026, 4, 20);
        let own = YieldBasis::compounded(frequency);
        let named = own.on(DayCountFraction::Thirty360);
        let y = 0.045;
        assert_eq!(
            dirty_price::<f64>(&b, y, settle, own),
            dirty_price::<f64>(&b, y, settle, named)
        );
        assert_eq!(
            clean_price::<f64>(&b, y, settle, own),
            clean_price::<f64>(&b, y, settle, named)
        );
        assert_eq!(
            macaulay_duration(&b, y, settle, own),
            macaulay_duration(&b, y, settle, named)
        );
        assert_eq!(
            money_dv01(&b, y, settle, own),
            money_dv01(&b, y, settle, named)
        );
        let m = yield_moments(&b, y, settle, own);
        let n = yield_moments(&b, y, settle, named);
        assert_eq!(
            (m.price, m.first, m.second),
            (n.price, n.first, n.second),
            "the whole pricing pass"
        );
        assert_eq!(
            yield_from_dirty_price(&b, 98.0, settle, own).expect("solves"),
            yield_from_dirty_price(&b, 98.0, settle, named).expect("solves")
        );
    }
}

/// An ACT/ACT.ICMA bond reads its anchor scheme only on its own basis: a
/// caller naming a day count is asking for that day count, not for a period
/// count.
#[test]
fn a_named_day_count_replaces_the_icma_anchor() {
    let b = FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        d(2026, 1, 15),
        d(2031, 1, 15),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed");
    let settle = d(2026, 4, 20);
    let own = YieldBasis::compounded(Frequency::SemiAnnual);
    let anchored = b.timed_flows_per_100(settle, None);
    let plain = b.timed_flows_per_100(settle, Some(DayCountFraction::ActActIcma));
    // Same day count named, but the anchor scheme is the bond's own reading and
    // a named day count is measured directly: the times differ.
    assert_ne!(anchored[0].0, plain[0].0);
    // The amounts never move — a day count says when a flow is discounted
    // from, never what it pays.
    assert_eq!(
        anchored.iter().map(|f| f.1).collect::<Vec<f64>>(),
        plain.iter().map(|f| f.1).collect::<Vec<f64>>()
    );
    // And the yield differs accordingly.
    let a = yield_from_dirty_price(&b, 98.0, settle, own).expect("solves");
    let p = yield_from_dirty_price(&b, 98.0, settle, own.on(DayCountFraction::ActActIcma))
        .expect("solves");
    assert!((a - p).abs() > 0.0, "{a} vs {p}");
}

/// The bond's readings are methods under the Python spellings and arguments.
#[test]
fn the_bonds_readings_are_methods_on_the_bond() {
    use helixrs::{PriceBasis, YieldQuoteConvention};
    let b = bond(Frequency::SemiAnnual);
    let settlement = d(2027, 3, 10);
    let clean = b.price(
        0.045,
        settlement,
        PriceBasis::Clean,
        YieldQuoteConvention::UsStreet,
        None,
    );
    let dirty = b.price(
        0.045,
        settlement,
        PriceBasis::Dirty,
        YieldQuoteConvention::UsStreet,
        None,
    );
    assert!((dirty - clean - b.accrued(settlement)).abs() < 1e-12);
    let back = b
        .yield_(
            clean,
            settlement,
            PriceBasis::Clean,
            YieldQuoteConvention::UsStreet,
            None,
        )
        .expect("inverts");
    assert!((back - 0.045).abs() < 1e-12, "{back}");
    // A day-count override reaches the kernel and moves the price.
    let overridden = b.price(
        0.045,
        settlement,
        PriceBasis::Clean,
        YieldQuoteConvention::UsStreet,
        Some(DayCountFraction::Act360),
    );
    assert!((overridden - clean).abs() > 1e-9);
    // The moments read under the same convention.
    let moments = b
        .yield_moments(0.045, settlement, YieldQuoteConvention::UsStreet, None)
        .expect("a basis");
    assert_eq!(
        b.modified_duration(0.045, settlement, YieldQuoteConvention::UsStreet, None)
            .unwrap(),
        moments.modified_duration()
    );
    let macaulay = b
        .macaulay_duration(0.045, settlement, YieldQuoteConvention::UsStreet, None)
        .unwrap();
    assert!(moments.modified_duration() < macaulay && macaulay > 0.0);
    assert!(
        b.convexity(0.045, settlement, YieldQuoteConvention::UsStreet, None)
            .unwrap()
            > 0.0
    );
    assert_eq!(
        b.money_dv01(0.045, settlement, YieldQuoteConvention::UsStreet, None)
            .unwrap(),
        moments.money_dv01(b.face())
    );
    assert_eq!(
        b.money_duration(0.045, settlement, YieldQuoteConvention::UsStreet, None)
            .unwrap(),
        moments.money_duration(b.face())
    );
    assert!(
        b.dv01(0.045, settlement, YieldQuoteConvention::UsStreet, None)
            .unwrap()
            > 0.0
    );
    // A convention with no single basis refuses the moments by name.
    let refused = b
        .yield_moments(0.045, settlement, YieldQuoteConvention::Ise, None)
        .unwrap_err();
    assert_eq!(refused.convention(), "Ise");
}

/// The flows table and the bullet's instrument are the bond's own readings.
#[test]
fn the_bonds_flows_and_instrument_are_its_own() {
    use helixrs::{PriceBasis, YieldQuoteConvention};
    let b = bond(Frequency::SemiAnnual);
    let settlement = d(2027, 3, 10);
    // The flows table discounts to the dirty price at the bond's own basis.
    let flows = b.flows(settlement, None);
    assert_eq!(
        flows.columns().collect::<Vec<_>>(),
        ["accrual_end", "payment_date", "time", "amount"]
    );
    let y = 0.05;
    let own = b.price(
        y,
        settlement,
        PriceBasis::Dirty,
        YieldQuoteConvention::Default,
        None,
    );
    let discounted: f64 = flows["time"]
        .numbers()
        .unwrap()
        .iter()
        .zip(flows["amount"].numbers().unwrap())
        .map(|(t, a)| a / (1.0 + y / 2.0).powf(2.0 * t))
        .sum();
    assert!(
        (discounted - own).abs() < 1e-9 * own,
        "{discounted} vs {own}"
    );
    // The bullet books itself as the empty-schedule callable.
    assert_eq!(b.coupon(), 0.05);
    assert_eq!(b.face(), 100.0);
    assert!(matches!(
        b.instrument(),
        helixrs::AnyInstrument::Callable(_)
    ));
}
