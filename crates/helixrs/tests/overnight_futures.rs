//! Rate futures on overnight indices, verified.
//!
//! A listed contract is booked by its delivery month — an IMM quarter or a
//! calendar month — and settles on its reference period's overnight rate,
//! compounded (SR3, SONIA, €STR) or averaged (SR1, Fed Funds), the realised
//! days read from the fixings and the rest projected. A contract wholly in the
//! future is the telescoped term forward exactly; one inside its period is
//! not, and a day that should have printed and did not is reported by name.

use crate::common::d;
use std::sync::Arc;

use helixrs::AnyTemplate;
use helixrs::statics::templates::{FutureTemplate, registry};
use helixrs::{
    AnyCoupon, AnyInstrument, CollateralSpec, Curve, FixingStore, MarketContext, PiecewiseDiscount,
    Priceable, PricingError, PricingRiskFactors, RateFuture, RateFutureError, YieldCurve,
};
use jiff::civil::Date;

fn template(code: &str) -> FutureTemplate {
    let Some(AnyTemplate::Future(t)) = registry::lookup(code) else {
        panic!("{code} is a future template")
    };
    t
}

fn contract(code: &str, year: i32, month: u32) -> RateFuture {
    RateFuture::for_contract(&template(code), year, month, 1.0, 95.0).expect("a listed month")
}

/// A curve sloping from 4.3% to 3.9% referenced at `asof`.
fn curve(asof: Date) -> Curve {
    let pillars: Vec<(Date, f64)> = [
        (30_i32, 0.043_f64),
        (180, 0.041),
        (365, 0.040),
        (1095, 0.039),
    ]
    .iter()
    .map(|(days, z)| {
        let t = f64::from(*days) / 365.0;
        (
            asof + jiff::Span::new().days(i64::from(*days)),
            (-z * t).exp(),
        )
    })
    .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(asof, &pillars).expect("ordered"))
}

fn market(asof: Date, fixings: FixingStore) -> MarketContext {
    let c = Arc::new(curve(asof));
    let usd = CollateralSpec::Currency("USD".parse().expect("a currency"));
    MarketContext::new(asof)
        .with_discount(usd, c.clone())
        .with_projection("USD-SOFR", c)
        .with_fixings(fixings)
}

fn futures_rate(future: &RateFuture, m: &MarketContext) -> Result<f64, PricingError> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&future.risk_factors().expect("declares"))
        .expect("resolves");
    future.par_rate(&resolved)
}

/// Every realised day of `future` as of `asof`, printed at `rate`, except
/// `skip`.
fn realised(future: &RateFuture, asof: Date, rate: f64, skip: Option<Date>) -> FixingStore {
    let product = AnyInstrument::RateFuture(future.clone());
    let rows: Vec<(String, Date)> = product
        .fixings_needed(asof)
        .into_iter()
        .filter(|(_, date)| Some(*date) != skip && *date < asof)
        .collect();
    let observations: Vec<(&str, Date, f64)> = rows
        .iter()
        .map(|(i, date)| (i.as_str(), *date, rate))
        .collect();
    FixingStore::from_observations(&observations).expect("well formed")
}

// --- the listed contract ---------------------------------------------------------

#[test]
fn a_quarterly_contract_runs_imm_to_imm() {
    let sr3 = contract("USD-SOFR-3M-FUT", 2027, 3);
    assert_eq!(
        (sr3.accrual_start, sr3.accrual_end),
        (d(2027, 3, 17), d(2027, 6, 16))
    );
    let sonia = contract("GBP-SONIA-3M-FUT", 2026, 12);
    assert_eq!(
        (sonia.accrual_start, sonia.accrual_end),
        (d(2026, 12, 16), d(2027, 3, 17))
    );
}

#[test]
fn a_monthly_contract_runs_over_its_month() {
    let sr1 = contract("USD-SOFR-1M-FUT", 2027, 2);
    assert_eq!(
        (sr1.accrual_start, sr1.accrual_end),
        (d(2027, 2, 1), d(2027, 3, 1))
    );
    let ff = contract("USD-EFFR-1M-FUT", 2026, 12);
    assert_eq!(
        (ff.accrual_start, ff.accrual_end),
        (d(2026, 12, 1), d(2027, 1, 1))
    );
}

#[test]
fn an_off_cycle_month_is_refused_by_name() {
    let err = RateFuture::for_contract(&template("USD-SOFR-3M-FUT"), 2027, 4, 1.0, 95.0)
        .expect_err("April is off the quarterly cycle");
    assert_eq!(
        err,
        RateFutureError::OffCycleMonth {
            template: "USD-SOFR-3M-FUT".into(),
            month: 4
        }
    );
    assert!(err.to_string().contains("USD-SOFR-3M-FUT"));
    assert!(RateFuture::for_contract(&template("USD-SOFR-1M-FUT"), 2027, 13, 1.0, 95.0).is_err());
}

#[test]
fn the_contract_specifications_give_the_published_bp_values() {
    for (code, month, bpv) in [
        ("USD-SOFR-1M-FUT", 2, 5_000_000.0 / 12.0 * 1e-4),
        ("USD-EFFR-1M-FUT", 2, 5_000_000.0 / 12.0 * 1e-4),
        ("USD-SOFR-3M-FUT", 3, 25.0),
        ("GBP-SONIA-3M-FUT", 3, 25.0),
        ("EUR-ESTR-3M-FUT", 3, 25.0),
        ("CHF-SARON-3M-FUT", 3, 25.0),
        ("CAD-CORRA-3M-FUT", 3, 25.0),
        ("EUR-EURIBOR-3M-FUT", 3, 25.0),
    ] {
        let f = contract(code, 2027, month);
        assert!(
            (f.basis_point_value() - bpv).abs() < 1e-9,
            "{code}: {}",
            f.basis_point_value()
        );
    }
    // 41.67 USD per basis point, as the CME rulebook states it.
    assert!((contract("USD-SOFR-1M-FUT", 2027, 2).basis_point_value() - 41.67).abs() < 0.005);
}

#[test]
fn an_overnight_contract_carries_its_strip_and_a_term_one_does_not() {
    assert!(contract("USD-SOFR-3M-FUT", 2027, 3).overnight.is_some());
    assert!(contract("USD-SOFR-1M-FUT", 2027, 3).overnight.is_some());
    assert!(contract("EUR-EURIBOR-3M-FUT", 2027, 3).overnight.is_none());
}

// --- the settlement rate --------------------------------------------------------

#[test]
fn a_contract_wholly_ahead_is_the_telescoped_forward() {
    let asof = d(2026, 7, 15);
    let m = market(asof, FixingStore::new());
    let sr3 = contract("USD-SOFR-3M-FUT", 2026, 9);
    let owner = curve(asof);
    let c = owner.view::<f64>();
    let tau = helixrs::DayCountFraction::Act360.year_fraction(sr3.accrual_start, sr3.accrual_end);
    let ratio: f64 = c.discount(sr3.accrual_start).expect("prices")
        / c.discount(sr3.accrual_end).expect("prices");
    let rate = futures_rate(&sr3, &m).expect("prices");
    assert!((rate - (ratio - 1.0) / tau).abs() < 1e-14, "{rate}");
}

#[test]
fn a_compounded_contract_in_its_period_reads_the_realised_days() {
    let asof = d(2026, 7, 15);
    let sr3 = contract("USD-SOFR-3M-FUT", 2026, 6);
    assert!(sr3.accrual_start < asof && asof < sr3.accrual_end);
    let m = market(asof, realised(&sr3, asof, 0.05, None));
    let rate = futures_rate(&sr3, &m).expect("prices");

    // By hand: realised days at 5%, then one telescoped run from today.
    let owner = curve(asof);
    let c = owner.view::<f64>();
    let Some(AnyCoupon::Overnight(strip)) = &sr3.overnight else {
        panic!("a compounded strip")
    };
    let mut growth = 1.0_f64;
    for obs in strip.observations.iter().filter(|o| o.start < asof) {
        growth *= 1.0 + 0.05 * obs.tau;
    }
    growth *= c.discount(asof).expect("prices") / c.discount(sr3.accrual_end).expect("prices");
    let expected = (growth - 1.0) / strip.total_tau;
    assert!((rate - expected).abs() < 1e-14, "{rate} vs {expected}");

    // Starting at the valuation date would omit the realised days.
    let ignored =
        (c.discount(asof).expect("prices") / c.discount(sr3.accrual_end).expect("prices") - 1.0)
            / helixrs::DayCountFraction::Act360.year_fraction(sr3.accrual_start, sr3.accrual_end);
    assert!(
        (rate - ignored).abs() > 1e-4,
        "realised days must move the rate"
    );
}

#[test]
fn a_realised_day_missing_is_reported_by_date() {
    let asof = d(2026, 7, 15);
    let sr3 = contract("USD-SOFR-3M-FUT", 2026, 6);
    let gap = d(2026, 7, 1);
    let m = market(asof, realised(&sr3, asof, 0.05, Some(gap)));
    match futures_rate(&sr3, &m) {
        Err(PricingError::MarketData(e)) => assert!(e.to_string().contains("2026-07-01"), "{e}"),
        other => panic!("expected the missing day, got {other:?}"),
    }
}

#[test]
fn an_averaged_contract_averages_rather_than_compounds() {
    let asof = d(2026, 7, 15);
    let sr1 = contract("USD-SOFR-1M-FUT", 2026, 7);
    let m = market(asof, realised(&sr1, asof, 0.05, None));
    let rate = futures_rate(&sr1, &m).expect("prices");

    // By hand: Σ rᵢτᵢ / Στ — realised at 5%, the rest each print's own
    // forward over its span, weighted by the days it covers.
    let owner = curve(asof);
    let c = owner.view::<f64>();
    let Some(AnyCoupon::MultiReset(strip)) = &sr1.overnight else {
        panic!("an averaged strip")
    };
    let sum: f64 = strip
        .resets
        .iter()
        .map(|r| {
            let rate = if r.fixing_date < asof {
                0.05
            } else {
                let w = r.window;
                (c.discount(w.start).expect("prices") / c.discount(w.end).expect("prices") - 1.0)
                    / w.tau
            };
            rate * r.tau
        })
        .sum();
    let expected = sum / strip.accrual;
    assert!((rate - expected).abs() < 1e-14, "{rate} vs {expected}");

    // The same month compounded is a different number.
    let compounded = RateFuture::new(helixrs::RateFutureTerms {
        index: "USD-SOFR".into(),
        currency: "USD".parse().expect("a currency"),
        accrual_start: sr1.accrual_start,
        accrual_end: sr1.accrual_end,
        day_count: helixrs::DayCountFraction::Act360,
        contracts: 1.0,
        contract_notional: 5_000_000.0,
        contract_accrual: 1.0 / 12.0,
        traded_price: 95.0,
    })
    .with_overnight_accumulation(helixrs::AccrualCompounding::Compounded);
    let other = futures_rate(&compounded, &m).expect("prices");
    assert!(other > rate, "compounding {other} exceeds averaging {rate}");
}

#[test]
fn a_contract_in_its_month_reports_its_realised_days() {
    let asof = d(2026, 7, 15);
    let sr1 = AnyInstrument::RateFuture(contract("USD-SOFR-1M-FUT", 2026, 7));
    let needed = sr1.fixings_needed(asof);
    // July 2026's USNY business days before the 15th, 3 July (Independence
    // Day observed) excluded. The 15th is the as-of date: its print is read
    // when published and projected otherwise, so a store does not need it.
    let expected: Vec<Date> = [1, 2, 6, 7, 8, 9, 10, 13, 14]
        .into_iter()
        .map(|day| d(2026, 7, day))
        .collect();
    assert_eq!(
        needed,
        expected
            .into_iter()
            .map(|date| ("USD-SOFR".to_owned(), date))
            .collect::<Vec<_>>()
    );
}

// --- when a listed contract stops trading, and what it trades in -----------------

/// Each exchange's rule, read against the reference period `for_contract`
/// resolves: SR3, SONIA, SARON and CRA the business day before the quarter
/// ends; EURIBOR at its fixing, two business days before the
/// quarter starts; SR1 and Fed Funds the month's last business day. €STR's
/// rule is not sourced, so it is not stated.
#[test]
fn a_listed_contract_states_its_last_trading_day() {
    let last = |code: &str, month: u32| {
        template(code)
            .last_trading_day(2026, month)
            .expect("on cycle")
    };
    assert_eq!(
        template("USD-SOFR-3M-FUT").reference_period(2026, 3),
        Ok((d(2026, 3, 18), d(2026, 6, 17)))
    );
    assert_eq!(last("USD-SOFR-3M-FUT", 3), Some(d(2026, 6, 16)));
    assert_eq!(last("GBP-SONIA-3M-FUT", 3), Some(d(2026, 6, 16)));
    assert_eq!(last("CHF-SARON-3M-FUT", 3), Some(d(2026, 6, 16)));
    // The June CORRA contract ends on the third Wednesday of September.
    // The previous Canadian business day is Tuesday the 15th.
    assert_eq!(last("CAD-CORRA-3M-FUT", 6), Some(d(2026, 9, 15)));
    assert_eq!(last("EUR-EURIBOR-3M-FUT", 3), Some(d(2026, 3, 16)));
    assert_eq!(last("USD-SOFR-1M-FUT", 5), Some(d(2026, 5, 29)));
    assert_eq!(last("USD-EFFR-1M-FUT", 5), Some(d(2026, 5, 29)));
    assert_eq!(last("EUR-ESTR-3M-FUT", 3), None);
    assert!(
        template("USD-SOFR-3M-FUT")
            .last_trading_day(2026, 4)
            .is_err(),
        "off cycle"
    );
}

/// SR3 trades in quarter ticks from the business day after the Friday
/// before the third Wednesday of the fourth month preceding its last day —
/// for the March 2026 contract (last day 16 June), Tuesday 17 February, the
/// Monday being Presidents' Day — and in half ticks before. ICE SONIA narrows
/// on the first business day of the month before its last day.
#[test]
fn a_listed_contract_states_its_tick() {
    let tick = |code: &str, as_of| template(code).tick_size(2026, 3, as_of).expect("on cycle");
    assert_eq!(tick("USD-SOFR-3M-FUT", d(2026, 1, 15)), Some(0.005));
    assert_eq!(tick("USD-SOFR-3M-FUT", d(2026, 2, 16)), Some(0.005));
    assert_eq!(tick("USD-SOFR-3M-FUT", d(2026, 2, 17)), Some(0.0025));
    assert_eq!(tick("GBP-SONIA-3M-FUT", d(2026, 4, 30)), Some(0.005));
    assert_eq!(tick("GBP-SONIA-3M-FUT", d(2026, 5, 1)), Some(0.0025));
    assert_eq!(tick("CHF-SARON-3M-FUT", d(2026, 5, 1)), None);
}

/// The sourced monthly rule is stated even where the matrix has no template
/// for the contract yet: ICE's 1M contracts narrow for the front contract on
/// the first business day of the calendar month before its last trading day.
/// The SR1 template stands in for the rule; its own tick is unstated, and the
/// sourced values are exercised through it.
#[test]
fn the_sourced_monthly_rule_states_its_window() {
    // ICE 1M: the window opens on the first business day of the month before
    // the last trading day (February for the March contract; the 1st is a
    // Sunday here too).
    let front = helixrs::statics::templates::TickRule::FrontFromMonthBefore {
        near: 0.0025,
        far: 0.005,
    };
    let tick = |as_of| {
        let mut t = template("USD-SOFR-1M-FUT");
        t.tick = front;
        t.tick_size(2026, 3, as_of).expect("on cycle")
    };
    assert_eq!(tick(d(2026, 2, 1)), Some(0.005));
    assert_eq!(tick(d(2026, 2, 2)), Some(0.0025));
}

/// A template with no stated exchange calendar rolls its listing dates on the
/// fixing calendar; one that names an exchange calendar rolls on it instead.
#[test]
fn the_exchange_calendar_stands_in_or_supersedes() {
    use helixrs::statics::calendars::lookup as calendar;
    let fixing = template("USD-SOFR-1M-FUT").calendar;
    let sr1 = template("USD-SOFR-1M-FUT");
    assert!(
        std::sync::Arc::ptr_eq(sr1.trading_calendar(), &fixing),
        "the fixing calendar stands in"
    );

    let exchange = calendar("GBLO").expect("a registered center");
    let mut t = template("USD-SOFR-1M-FUT");
    t.exchange_calendar = Some(exchange.clone());
    assert!(
        std::sync::Arc::ptr_eq(t.trading_calendar(), &exchange),
        "the exchange calendar supersedes"
    );
}
