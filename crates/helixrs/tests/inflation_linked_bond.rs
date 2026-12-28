//! The inflation-linked bond, verified against fixed recorded figures: the
//! growth ladder, the deflation floor, fixings-first indexation on the lagged
//! date only, the seam's typed refusal, inflation risk rows, and cross-mode
//! identity.
//!
//! # The reference fixture
//!
//! Valuation 2026-07-01,
//! a 1.875% USCPI linker, base 250, 3-month lag, ACT/ACT.ICMA semiannual,
//! 2026-01-15→2036-01-15 on 100 face; flat 4% discount; index nodes
//! `250·(1+g)^{i−½}` at each 1 January 2026…2037, linear levels. At full
//! precision: NPV at g = −2 / 0 / 2 / 5 %: **82.59263599657875 /
//! 83.83680627482957 / 99.00014186476804 / 126.71974973273981**; floored vs
//! unfloored at −3 / −1 %: 82.01749927194635 / 65.205538440296 and
//! 83.19852106982083 / 77.11700351237467; a fixing of 400 at 2026-04-15 →
//! **99.56572031109219**, at 2026-10-15 → **99.54532171583845**, at
//! 2026-04-01 → unchanged.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.

use crate::common::pricing::npv;
use crate::common::{d, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::{AnyInstrument, Book, DayCountFraction, FixingStore, Frequency, RiskAxis, Trade};

use helixrs::market::risk::axis_of;

use helixrs::qad::{Adjoint, FirstOrderForward, Tape};
use helixrs::{
    CollateralSpec, Curve, Inflation, InflationLinkedBond, LevelInterpolation, MarketContext,
    PiecewiseDiscount, PiecewiseInflation, Priceable, PricingError, PricingRiskFactors,
};

const INDEX: &str = "USCPI";
const BASE: f64 = 250.0;

fn valuation() -> Date {
    d(2026, 7, 1)
}
fn maturity() -> Date {
    d(2036, 1, 15)
}

fn discount() -> Curve {
    let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), maturity());
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &[(maturity(), (-0.04 * t).exp())])
            .expect("curve"),
    )
}

fn inflation(growth: f64) -> Inflation {
    let nodes: Vec<(Date, f64)> = (0..12)
        .map(|i| {
            (
                d(2026 + i, 1, 1),
                BASE * (1.0 + growth).powf(f64::from(i) - 0.5),
            )
        })
        .collect();
    Inflation::Piecewise(
        PiecewiseInflation::new(
            valuation(),
            &nodes,
            LevelInterpolation::Linear,
            DayCountFraction::Act365Fixed,
        )
        .expect("curve"),
    )
}

fn linker() -> InflationLinkedBond {
    InflationLinkedBond::new(
        usd(),
        INDEX,
        BASE,
        0.01875,
        3,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
        d(2026, 1, 15),
        maturity(),
    )
    .expect("well formed")
}

fn market(growth: f64, fixings: &[(Date, f64)]) -> MarketContext {
    let mut m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_inflation_curve(INDEX, Arc::new(inflation(growth)));
    if !fixings.is_empty() {
        let observations: Vec<(&str, Date, f64)> = fixings
            .iter()
            .map(|(date, level)| (INDEX, *date, *level))
            .collect();
        m = m.with_fixings(FixingStore::from_observations(&observations).expect("well formed"));
    }
    m
}

fn ratio_at(bond: &InflationLinkedBond, market: &MarketContext, date: Date) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");
    bond.index_ratio(&resolved, date).expect("ratio")
}

#[test]
fn the_growth_ladder_and_index_ratios_reproduce() {
    for (growth, reference) in [
        (-0.02, 82.592_635_996_578_75),
        (0.0, 83.836_806_274_829_57),
        (0.02, 99.000_141_864_768_04),
        (0.05, 126.719_749_732_739_81),
    ] {
        let value = npv(&linker(), &market(growth, &[]));
        assert!(
            (value - reference).abs() < 1e-9,
            "growth {growth}: {value} vs {reference}"
        );
    }
    let m = market(0.02, &[]);
    let settlement = ratio_at(&linker(), &m, d(2026, 7, 2));
    let terminal = ratio_at(&linker(), &m, maturity());
    assert!(
        (settlement - 0.995_08).abs() < 5e-6,
        "settlement ratio {settlement}"
    );
    assert!(
        (terminal - 1.201_93).abs() < 5e-6,
        "terminal ratio {terminal}"
    );
}

#[test]
fn the_floor_is_an_option_on_the_terminal_index() {
    for (growth, floored_ref, unfloored_ref) in [
        (-0.03, 82.017_499_271_946_35, 65.205_538_440_296),
        (-0.01, 83.198_521_069_820_83, 77.117_003_512_374_67),
    ] {
        let m = market(growth, &[]);
        let floored = npv(&linker(), &m);
        let unfloored = npv(&linker().with_redemption_floor(false), &m);
        assert!(
            (floored - floored_ref).abs() < 1e-9,
            "floored {growth}: {floored}"
        );
        assert!(
            (unfloored - unfloored_ref).abs() < 1e-9,
            "unfloored {growth}: {unfloored}"
        );
        assert!(floored > unfloored);
    }
    // Once the index ends above its base the floor is worth exactly nothing.
    for growth in [0.0, 0.02] {
        let m = market(growth, &[]);
        assert_eq!(
            npv(&linker(), &m),
            npv(&linker().with_redemption_floor(false), &m)
        );
    }
}

#[test]
fn a_published_fixing_beats_the_curve_on_the_lagged_date_only() {
    let unfixed = npv(&linker(), &market(0.02, &[]));
    for (observation, reference) in [
        (d(2026, 4, 15), 99.565_720_311_092_19),
        // A print dated after the valuation date is not yet published on it:
        // the market's history holds it, and a valuation as of 2026-07-01 does
        // not read it.
        (d(2026, 10, 15), unfixed),
        (d(2026, 4, 1), unfixed),
    ] {
        let value = npv(&linker(), &market(0.02, &[(observation, 400.0)]));
        assert!(
            (value - reference).abs() < 1e-9,
            "fixing at {observation}: {value} vs {reference}"
        );
    }
}

/// The linker with its real twin paying down a fifth of the face at each of
/// the last four coupon dates before maturity, the last fifth at maturity.
fn sinking_linker() -> InflationLinkedBond {
    let mut profile = vec![1.0; 12];
    profile.extend([0.8, 0.8, 0.6, 0.6, 0.4, 0.4, 0.2, 0.2]);
    linker().with_amortisation(profile).expect("a profile")
}

/// Every principal payment of an amortising linker is indexed at its
/// period's ratio, as UK amortising index-linked debt repays: with every
/// ratio at one the linker is its real twin; a profile of ones is the bullet;
/// and below the base each paydown is floored at par while the coupons stay
/// indexed — the table's `pv` summing to the value throughout.
#[test]
fn an_amortising_linker_indexes_every_principal_payment() {
    use helixrs::PiecewiseDiscount;
    use helixrs::instruments::bonds::curve_npv;

    let bond = sinking_linker();
    // A flat index: every ratio is exactly one.
    let flat = market(0.0, &[]);
    let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), maturity());
    let disc =
        PiecewiseDiscount::from_discount_factors(valuation(), &[(maturity(), (-0.04 * t).exp())])
            .expect("curve");
    let real = curve_npv::<f64, _>(&bond.real, &disc.view::<f64>(), valuation()).expect("values");
    let value = npv(&bond, &flat);
    assert!((value - real).abs() < 1e-12, "{value} vs real twin {real}");

    let ones = linker().with_amortisation(vec![1.0; 20]).expect("ones");
    let m = market(0.02, &[]);
    assert_eq!(npv(&ones, &m), npv(&linker(), &m));

    for growth in [0.02, -0.03] {
        let m = market(growth, &[]);
        let records = table(&bond, &m);
        let pv: f64 = numbers(&records, "pv").iter().sum();
        let value = npv(&bond, &m);
        assert!(
            (pv - value).abs() < 1e-9,
            "{growth}: pv {pv} vs npv {value}"
        );
        let kinds = texts(&records, "kind");
        let amounts = numbers(&records, "amount");
        let redemptions: Vec<f64> = kinds
            .iter()
            .zip(amounts)
            .filter(|(k, _)| *k == "Redemption")
            .map(|(_, a)| *a)
            .collect();
        assert_eq!(redemptions.len(), 5, "four paydowns and the maturity");
        for amount in redemptions {
            if growth < 0.0 {
                assert!((amount - 20.0).abs() < 1e-12, "floored at par: {amount}");
            } else {
                assert!(amount > 20.0, "indexed: {amount}");
            }
        }
    }
}

/// The sovereign street conventions quote a bullet; an amortising real twin
/// is refused by name rather than read as one.
#[test]
fn a_street_quote_refuses_an_amortising_real_twin() {
    use helixrs::instruments::bonds::linker::{LinkerQuoteError, anbima_price_from_real_yield};
    use helixrs::statics::calc_methods::LinkerConvention;
    use helixrs::statics::calendars::WeekendsOnly;

    let err = anbima_price_from_real_yield(
        &sinking_linker(),
        LinkerConvention::AnbimaBus252,
        0.06,
        valuation(),
        4_000.0,
        &WeekendsOnly,
    )
    .expect_err("refuses");
    assert!(matches!(err, LinkerQuoteError::AmortisingRealTwin), "{err}");
    assert!(err.to_string().contains("amortising"), "{err}");
}

#[test]
fn a_missing_inflation_curve_names_its_index() {
    let bare = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()));
    let lifted = bare.lift::<f64>();
    let view = bare.view(&lifted).expect("layout");
    let Err(err) = view.resolve(&linker().risk_factors().expect("declares")) else {
        panic!("a market without the inflation curve must not resolve")
    };
    match err {
        PricingError::MissingCurve { key, .. } => assert!(key.contains(INDEX), "{key}"),
        other => panic!("wrong error: {other}"),
    }
}

#[test]
fn the_linker_carries_inflation_risk() {
    let m = market(0.02, &[]);
    let book = Book::new()
        .with(Trade::new(
            "TIPS-001",
            AnyInstrument::InflationLinkedBond(Box::new(linker())),
            1.0,
        ))
        .reporting_in(usd());
    let (value, risk) = book.risk_on(&m).expect("values and risks");
    assert!((value - npv(&linker(), &m)).abs() < 1e-9);
    let inflation_rows = risk
        .entries()
        .iter()
        .filter(|e| axis_of(&e.id) == Some(RiskAxis::Inflation) && e.value != 0.0)
        .count();
    assert!(inflation_rows > 0, "no inflation rows");
    assert!(
        risk.total_on(RiskAxis::Inflation) > 0.0,
        "a linker is long its index"
    );
}

#[test]
fn the_linker_values_identically_in_every_mode() {
    let m = market(0.02, &[(d(2026, 4, 15), 400.0)]);
    let product = linker();
    let factors = product.risk_factors().expect("declares");
    let passive: f64 = {
        let lifted = m.lift::<f64>();
        Priceable::<f64>::npv(
            &product,
            &m.view(&lifted)
                .expect("layout")
                .resolve(&factors)
                .expect("resolves"),
        )
        .expect("prices")
    };
    let forward_mode: f64 = {
        let lifted = m.lift::<FirstOrderForward<f64>>();
        let out: FirstOrderForward<f64> = product
            .npv(
                &m.view(&lifted)
                    .expect("layout")
                    .resolve(&factors)
                    .expect("resolves"),
            )
            .expect("prices");
        out.value()
    };
    let reverse: f64 = {
        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let mut lifted = m.lift::<Adjoint<f64>>();
        lifted.register(&mut tape);
        let out: Adjoint<f64> = product
            .npv(
                &m.view(&lifted)
                    .expect("layout")
                    .resolve(&factors)
                    .expect("resolves"),
            )
            .expect("prices");
        out.value()
    };
    assert_eq!(passive, forward_mode);
    assert_eq!(passive, reverse);
}

// --- one index-ratio path -----------------------------------------------------

/// The ratio equals the observed index level from the pricing view divided by the base.
#[test]
fn the_extracted_observation_reproduces_the_recorded_ratios() {
    let bond = linker();
    let m = market(0.02, &[]);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");

    for (date, reference) in [(d(2026, 7, 2), 0.995_08), (maturity(), 1.201_93)] {
        let level = resolved
            .observed_index_level(INDEX, 3, date, "a test")
            .expect("a level");
        let through_the_view = level / BASE;
        assert_eq!(
            through_the_view,
            bond.index_ratio(&resolved, date).expect("ratio"),
            "the bond's ratio is not the view's level over the base"
        );
        assert!(
            (through_the_view - reference).abs() < 5e-6,
            "{date}: {through_the_view} vs the recorded {reference}"
        );
    }
}

/// The lag rule is one rule: the bond's `lagged` and the free
/// `lagged_observation` agree over a swept grid, including the month lengths
/// that make whole-month subtraction interesting.
#[test]
fn the_lag_is_one_rule() {
    let bond = linker();
    for lag in [0u32, 1, 2, 3, 8, 12] {
        let with_lag = InflationLinkedBond::new(
            usd(),
            INDEX,
            BASE,
            0.01875,
            lag,
            Frequency::SemiAnnual,
            DayCountFraction::ActActIcma,
            100.0,
            d(2026, 1, 15),
            maturity(),
        )
        .expect("well formed");
        for (y, mth, day) in [
            (2026, 3, 31),
            (2026, 1, 31),
            (2028, 2, 29),
            (2027, 12, 15),
            (2030, 5, 1),
        ] {
            let date = d(y, mth, day);
            assert_eq!(
                with_lag.lagged(date),
                helixrs::curves::inflation::lagged_observation(date, lag),
                "lag {lag} at {date}"
            );
        }
    }
    // And the fixture's own three-month lag reads the month three before.
    assert_eq!(bond.lagged(d(2026, 7, 15)), d(2026, 4, 15));
}

/// A published fixing takes precedence over the curve only at the lagged date.
#[test]
fn the_extracted_observation_reads_a_fixing_before_the_curve() {
    let bond = linker();
    let observation = bond.lagged(d(2026, 7, 15));
    let m = market(0.02, &[(observation, 400.0)]);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");

    assert_eq!(
        resolved
            .observed_index_level(INDEX, 3, d(2026, 7, 15), "a test")
            .expect("a level"),
        400.0,
        "the published fixing did not displace the curve"
    );
    // A neighbouring flow, whose own lagged date carries no print, still projects.
    let projected = resolved
        .observed_index_level(INDEX, 3, d(2027, 1, 15), "a test")
        .expect("a level");
    assert!(
        (projected - 400.0).abs() > 1.0,
        "a fixing at one observation leaked into another: {projected}"
    );
}

// --- the payment calendar ----------------------------------------------------

/// The linker's schedule under a payment calendar, and the dates that roll.
///
/// `2026-01-15` → `2036-01-15` semiannual puts four coupon dates on a weekend,
/// so a calendar that keeps weekends is enough to make the seam bite. Asserted
/// rather than assumed: a roll that did not happen would make every test below
/// pass by saying nothing.
fn rolled_linker() -> (InflationLinkedBond, Vec<Date>) {
    let calendar = helixrs::statics::calendars::lookup("TARGET").expect("a calendar");
    let bond = linker().with_payment_calendar(calendar, helixrs::BusinessDayConvention::Following);
    let moved: Vec<Date> = (0..20)
        .map(|i| {
            let year = 2026 + (i + 1) / 2;
            let month = if (i + 1) % 2 == 0 { 1 } else { 7 };
            d(year, month, 15)
        })
        .filter(|date| bond.real.payment_date(*date) != *date)
        .collect();
    assert!(
        !moved.is_empty(),
        "no payment date rolled, so the calendar tests below would be vacuous"
    );
    (bond, moved)
}

/// A curve that discounts nothing, so the only thing an NPV can report is the
/// sum of the indexed amounts.
fn undiscounted() -> Curve {
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &[(maturity(), 1.0)]).expect("curve"),
    )
}

/// Rolling a payment must not re-observe
/// the index: the flow is earned by its accrual period and paid later, so the
/// indexed amount is the same one.
///
/// Discounting is switched off, which is what makes the assertion sharp — with
/// `DF ≡ 1` a later payment date cannot move the value by itself, so any
/// difference at all is the observation having moved with it.
#[test]
fn a_rolled_payment_pays_the_same_indexed_amount() {
    let (rolled, moved) = rolled_linker();
    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(undiscounted()))
        .with_inflation_curve(INDEX, Arc::new(inflation(0.02)));
    let plain = npv(&linker(), &market);
    let paid_late = npv(&rolled, &market);
    assert_eq!(
        plain,
        paid_late,
        "{} payment dates rolled ({moved:?}) and the indexed amounts moved with \
         them: the observation is reading the payment date, not the accrual end",
        moved.len()
    );
}

/// The other half: the calendar is not inert. Under a curve that does discount,
/// paying later is worth less, and the difference is the discounting alone.
#[test]
fn a_rolled_payment_is_discounted_from_the_later_date() {
    let (rolled, moved) = rolled_linker();
    let market = market(0.02, &[]);
    let plain = npv(&linker(), &market);
    let paid_late = npv(&rolled, &market);
    assert!(
        paid_late < plain,
        "paying {} flows later ({moved:?}) was not worth less: {paid_late} vs {plain}",
        moved.len()
    );
}

/// Without a calendar the accrual end *is* the payment date, so every date
/// stays where it is. The ladder above asserts the values; this asserts the
/// equality directly, at the flow level.
#[test]
fn no_payment_calendar_leaves_every_date_where_it_was() {
    let bond = linker();
    for (accrual_end, payment, _) in bond.real.accrued_flows_per_100(valuation()) {
        assert_eq!(
            accrual_end, payment,
            "a bond with no payment calendar moved a payment date"
        );
    }
}

// --- the cashflow table ------------------------------------------------------

fn table(bond: &InflationLinkedBond, market: &MarketContext) -> helixrs::Records {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");
    helixrs::instrument_cashflow_records(
        &AnyInstrument::InflationLinkedBond(Box::new(bond.clone())),
        &resolved,
    )
    .expect("a linker tables its flows")
}

fn numbers<'a>(records: &'a helixrs::Records, name: &str) -> &'a [f64] {
    match records.iter().find(|(n, _)| *n == name) {
        Some((_, helixrs::Column::Number(v))) => v,
        _ => panic!("no number column {name}"),
    }
}

fn texts<'a>(records: &'a helixrs::Records, name: &str) -> &'a [String] {
    match records.iter().find(|(n, _)| *n == name) {
        Some((_, helixrs::Column::Text(v))) => v,
        _ => panic!("no text column {name}"),
    }
}

/// A linker hands back the table of its indexed flows, and it
/// reconciles to the price on both sides of the floor.
#[test]
fn a_linker_tables_its_indexed_flows() {
    for growth in [0.02, -0.03] {
        let m = market(growth, &[]);
        let bond = linker();
        let records = table(&bond, &m);
        let pv: f64 = numbers(&records, "pv").iter().sum();
        let value = npv(&bond, &m);
        assert!(
            (pv - value).abs() < 1e-9,
            "{growth}: pv {pv} against npv {value}"
        );

        let kinds = texts(&records, "kind");
        assert_eq!(kinds.last().map(String::as_str), Some("Redemption"));
        assert!(kinds[..kinds.len() - 1].iter().all(|k| k == "Indexed"));
        let (rate, notional, tau, amount) = (
            numbers(&records, "rate"),
            numbers(&records, "notional"),
            numbers(&records, "year_fraction"),
            numbers(&records, "amount"),
        );
        for i in 0..kinds.len() - 1 {
            assert!((amount[i] - notional[i] * tau[i] * rate[i]).abs() < 1e-12);
        }
        // The first coupon's rate is the real coupon times its period's ratio.
        let first_end = match records.iter().find(|(n, _)| *n == "accrual_end") {
            Some((_, helixrs::Column::Date(v))) => v[0].expect("an accrual end"),
            _ => panic!("no accrual_end column"),
        };
        let ratio = ratio_at(&bond, &m, first_end);
        assert!((rate[0] - 0.01875 * ratio).abs() < 1e-15);

        // Below its base at maturity the floored redemption pays par.
        let redemption = *amount.last().expect("rows");
        if growth < 0.0 {
            assert_eq!(redemption, 100.0, "floored");
        } else {
            assert!(redemption > 100.0, "indexed: {redemption}");
        }
    }
}

#[test]
fn a_tagged_linker_refuses_a_table() {
    let tagged = AnyInstrument::InflationLinkedBond(Box::new(
        linker().issued_by("ACME/SeniorUnSec/XR14/USD".parse().unwrap()),
    ));
    assert!(helixrs::refuses_a_cashflow_table(&tagged).is_some());
    let untagged = AnyInstrument::InflationLinkedBond(Box::new(linker()));
    assert!(helixrs::refuses_a_cashflow_table(&untagged).is_none());
}

#[test]
fn a_linker_states_its_own_observation_convention() {
    use helixrs::statics::indices::price::IndexInterpolation;
    // US CPI-U is registered interpolated: restating it changes nothing,
    // reading flat moves a bond dated mid-month. (An unregistered index
    // states no convention, so the test's own `USCPI` would read as given.)
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_inflation_curve("US-CPI-U", Arc::new(inflation(0.025)));
    let on = |interpolation: Option<IndexInterpolation>| {
        let mut bond = InflationLinkedBond::new(
            usd(),
            "US-CPI-U",
            BASE,
            0.01875,
            3,
            Frequency::SemiAnnual,
            DayCountFraction::ActActIcma,
            100.0,
            d(2026, 1, 15),
            maturity(),
        )
        .expect("well formed");
        if let Some(interpolation) = interpolation {
            bond = bond.with_interpolation(interpolation);
        }
        npv(&bond, &m)
    };
    let plain = on(None);
    let restated = on(Some(IndexInterpolation::Interpolated));
    let flat = on(Some(IndexInterpolation::Month));
    assert_eq!(restated.to_bits(), plain.to_bits());
    assert!((flat - plain).abs() > 1e-6, "{flat} vs {plain}");
}

/// A linker's index ratio reads its lagged observation through the shared
/// refusal. The index is registered, so its observation is a monthly print: a
/// June 2026 coupon at a three-month lag observes March 2026, which the index
/// printed before the store's May print. The store holds February and May, so
/// March is refused by name rather than read off the curve.
#[test]
fn a_missing_print_the_index_published_is_refused_on_the_linker() {
    const CPI: &str = "US-CPI-U";
    let bond = InflationLinkedBond::new(
        usd(),
        CPI,
        BASE,
        0.01875,
        3,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
        d(2026, 1, 15),
        maturity(),
    )
    .expect("well formed");
    let store =
        FixingStore::from_observations(&[(CPI, d(2026, 2, 1), 240.0), (CPI, d(2026, 5, 1), 241.0)])
            .expect("prints");
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_inflation_curve(CPI, Arc::new(inflation(0.02)))
        .with_fixings(store);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");
    match bond.index_ratio(&resolved, d(2026, 6, 15)) {
        Err(PricingError::MarketData(helixrs::MarketDataError::MissingFixing { index, date })) => {
            assert_eq!(&*index, CPI);
            assert_eq!(date, d(2026, 3, 1));
        }
        other => panic!("expected a refusal naming US-CPI-U 2026-03-01, got {other:?}"),
    }
}
