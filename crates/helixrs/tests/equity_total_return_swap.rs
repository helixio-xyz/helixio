//! The equity total return swap, against the accrual arithmetic by hand: the
//! shares at spot against the start price, less the funding accrued in the
//! period under way, undiscounted.

use crate::common::{d, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::market::risk::{MarketInputId, axis_of};
use helixrs::marketdata::fixings::{FixingKey, FixingStore};
use helixrs::{
    AnyInstrument, Book, CollateralSpec, Curve, DayCountFraction, EquityTotalReturnSwap,
    FinancingError, MarketContext, PiecewiseDiscount, Priceable, PricingError, PricingRiskFactors,
    RiskAxis, Trade,
};

const NAME: &str = "ACME";

fn market(as_of: Date) -> MarketContext {
    market_with(as_of, &[])
}

/// The market with `prints` beside the SOFR fixing.
fn market_with(as_of: Date, prints: &[(&str, Date, f64)]) -> MarketContext {
    let mut fixings: Vec<(String, Date, f64)> = vec![("USD-SOFR".to_owned(), d(2026, 1, 2), 0.043)];
    fixings.extend(
        prints
            .iter()
            .map(|(key, date, p)| ((*key).to_owned(), *date, *p)),
    );
    let fixings: Vec<(FixingKey, Date, f64)> = fixings
        .into_iter()
        .map(|(k, date, v)| (FixingKey::from(k), date, v))
        .collect();
    let pillars: Vec<(Date, f64)> = [d(2028, 7, 1), d(2038, 7, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(as_of, date);
            (date, (-0.04 * t).exp())
        })
        .collect();
    let curve =
        Curve::Piecewise(PiecewiseDiscount::from_discount_factors(as_of, &pillars).expect("flat"));
    MarketContext::new(as_of)
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve))
        .with_fixings(FixingStore::from_observations_checked(&fixings).expect("well formed"))
        .with_equity_spot(NAME, 105.0)
        .expect("a spot")
}

/// 1,000 shares struck at 100, resetting 2 Jan and 2 Jul 2026, 0.5% fixed.
fn trs() -> EquityTotalReturnSwap {
    let mut trs = EquityTotalReturnSwap::new(
        NAME,
        usd(),
        1_000.0,
        100.0,
        vec![d(2026, 1, 2), d(2026, 7, 2), d(2027, 1, 4)],
    )
    .expect("well formed");
    trs.funding_gearing = 0.0;
    trs.funding_margin = 0.005;
    trs
}

fn npv(trs: &EquityTotalReturnSwap, m: &MarketContext) -> Result<f64, PricingError> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    trs.npv(&view.resolve(&trs.risk_factors().expect("declares"))?)
}

#[test]
fn under_way_it_is_the_return_less_the_accrued_funding() {
    // 90 days into the first period.
    let m = market(d(2026, 4, 2));
    let by_hand = 1_000.0 * 5.0 - 100_000.0 * 0.005 * 90.0 / 360.0;
    assert!((npv(&trs(), &m).unwrap() - by_hand).abs() < 1e-9);
    let mut payer = trs();
    payer.pay_total_return = true;
    assert!((npv(&payer, &m).unwrap() + by_hand).abs() < 1e-9);
    // A stated funding notional replaces quantity × initial price.
    let mut stated = trs();
    stated.funding_notional = Some(50_000.0);
    let expected = 5_000.0 - 50_000.0 * 0.005 * 90.0 / 360.0;
    assert!((npv(&stated, &m).unwrap() - expected).abs() < 1e-9);
}

#[test]
fn floating_funding_reads_the_fixing_at_the_period_start() {
    let m = market(d(2026, 4, 2));
    let mut floating = trs();
    floating.funding_gearing = 1.0;
    floating.funding_index = Some("USD-SOFR".to_owned());
    let by_hand = 5_000.0 - 100_000.0 * (0.043 + 0.005) * 90.0 / 360.0;
    assert!((npv(&floating, &m).unwrap() - by_hand).abs() < 1e-9);
    floating.funding_index = None;
    assert!(matches!(
        npv(&floating, &m),
        Err(PricingError::UnfixedFunding { .. })
    ));
}

#[test]
fn before_the_start_on_a_reset_and_after_the_end() {
    // Before the start: the initial price, nothing accrued.
    assert!((npv(&trs(), &market(d(2025, 12, 1))).unwrap() - 5_000.0).abs() < 1e-9);
    // On a later reset date: the print if published, else today's spot.
    assert!(npv(&trs(), &market(d(2026, 7, 2))).unwrap().abs() < 1e-9);
    let printed = market_with(d(2026, 7, 2), &[("EQ-ACME", d(2026, 7, 2), 103.0)]);
    assert!((npv(&trs(), &printed).unwrap() - 2_000.0).abs() < 1e-9);
    // Matured: nothing.
    assert_eq!(npv(&trs(), &market(d(2027, 1, 4))).unwrap(), 0.0);
}

#[test]
fn a_seasoned_period_starts_from_the_equity_fixing() {
    // 60 days into the second period, which reset at 103.
    let m = market_with(d(2026, 8, 31), &[("EQ-ACME", d(2026, 7, 2), 103.0)]);
    let by_hand = 1_000.0 * (105.0 - 103.0) - 100_000.0 * 0.005 * 60.0 / 360.0;
    assert!((npv(&trs(), &m).unwrap() - by_hand).abs() < 1e-9);
}

#[test]
fn dividends_in_the_period_enter_the_return() {
    // ex-dates in (2 Jan, 2 Apr] count; on the start or after today do not.
    let m = market_with(
        d(2026, 4, 2),
        &[
            ("DIV-ACME", d(2026, 1, 2), 9.0),
            ("DIV-ACME", d(2026, 2, 13), 0.75),
            ("DIV-ACME", d(2026, 4, 2), 0.5),
            ("DIV-ACME", d(2026, 4, 3), 9.0),
            ("DIV-OTHER", d(2026, 3, 2), 9.0),
        ],
    );
    let by_hand = 1_000.0 * (5.0 + 1.25) - 100_000.0 * 0.005 * 90.0 / 360.0;
    assert!((npv(&trs(), &m).unwrap() - by_hand).abs() < 1e-9);
    // Paid net of a 15% withholding, the return carries 85% of each.
    let net = trs().with_dividend_payout(0.85).expect("a ratio");
    let by_hand = 1_000.0 * (5.0 + 0.85 * 1.25) - 100_000.0 * 0.005 * 90.0 / 360.0;
    assert!((npv(&net, &m).unwrap() - by_hand).abs() < 1e-9);
    assert!(trs().with_dividend_payout(-0.1).is_err());
    // A dividend key names its equity.
    assert!(
        FixingStore::from_observations_checked(&[(FixingKey::from("DIV-"), d(2026, 7, 2), 1.0)])
            .is_err()
    );
}

#[test]
fn what_it_cannot_price_is_refused() {
    // A seasoned period with no print at its reset names the key.
    let missing = npv(&trs(), &market(d(2026, 8, 31))).expect_err("no print");
    assert!(missing.to_string().contains("EQ-ACME"), "{missing}");
    // An equity key names its equity.
    assert!(
        FixingStore::from_observations_checked(&[(FixingKey::from("EQ-"), d(2026, 7, 2), 1.0)])
            .is_err()
    );
    let mut other = trs();
    other.names = vec!["OTHER".to_owned()];
    assert!(matches!(
        npv(&other, &market(d(2026, 4, 2))),
        Err(PricingError::MissingEquitySpot { .. })
    ));
    for (q, p) in [(0.0, 100.0), (1_000.0, -1.0), (f64::NAN, 100.0)] {
        assert_eq!(
            EquityTotalReturnSwap::new(NAME, usd(), q, p, vec![d(2026, 1, 2), d(2026, 7, 2)]),
            Err(FinancingError::NonPositiveEquityTerms)
        );
    }
    assert_eq!(
        EquityTotalReturnSwap::new(NAME, usd(), 1.0, 1.0, vec![d(2026, 1, 2)]),
        Err(FinancingError::MalformedResets)
    );
}

/// 1,000 ACME struck at 100 and 500 BETA struck at 40, as `trs()` otherwise.
fn basket() -> EquityTotalReturnSwap {
    let mut trs = EquityTotalReturnSwap::basket(
        vec![
            (NAME.to_owned(), 1_000.0, 100.0),
            ("BETA".to_owned(), 500.0, 40.0),
        ],
        usd(),
        vec![d(2026, 1, 2), d(2026, 7, 2), d(2027, 1, 4)],
    )
    .expect("well formed");
    trs.funding_gearing = 0.0;
    trs.funding_margin = 0.005;
    trs
}

#[test]
fn a_basket_sums_its_constituents() {
    let m = market(d(2026, 4, 2))
        .with_equity_spot("BETA", 42.0)
        .expect("a spot");
    let by_hand = 1_000.0 * 5.0 + 500.0 * 2.0 - 120_000.0 * 0.005 * 90.0 / 360.0;
    assert!((npv(&basket(), &m).unwrap() - by_hand).abs() < 1e-9);
    // A missing constituent spot names it.
    assert!(matches!(
        npv(&basket(), &market(d(2026, 4, 2))),
        Err(PricingError::MissingEquitySpot { name }) if name == "BETA"
    ));
    // Each name is its own delta.
    let book = Book::new()
        .with(Trade::new(
            "TRS-B",
            AnyInstrument::EquityTotalReturnSwap(Box::new(basket())),
            1.0,
        ))
        .reporting_in(usd());
    let (_, risk) = book.risk_on(&m).expect("risks");
    let deltas: Vec<_> = risk
        .entries()
        .iter()
        .filter(|e| axis_of(&e.id) == Some(RiskAxis::Equity))
        .map(|e| (e.id.clone(), e.value))
        .collect();
    assert_eq!(deltas.len(), 2);
    for (name, q) in [(NAME, 1_000.0), ("BETA", 500.0)] {
        let id = MarketInputId::EquitySpot {
            name: name.to_owned(),
        };
        assert!(
            deltas.iter().any(|(i, v)| *i == id && (v - q).abs() < 1e-9),
            "{deltas:?}"
        );
    }
    // An empty basket or a repeated name is refused.
    let resets = vec![d(2026, 1, 2), d(2026, 7, 2)];
    assert_eq!(
        EquityTotalReturnSwap::basket(Vec::new(), usd(), resets.clone()),
        Err(FinancingError::MalformedEquityBasket)
    );
    assert_eq!(
        EquityTotalReturnSwap::basket(
            vec![(NAME.to_owned(), 1.0, 1.0), (NAME.to_owned(), 2.0, 1.0)],
            usd(),
            resets
        ),
        Err(FinancingError::MalformedEquityBasket)
    );
}

#[test]
fn its_delta_is_the_quantity_on_the_equity_axis() {
    let m = market(d(2026, 4, 2));
    let book = Book::new()
        .with(Trade::new(
            "TRS-1",
            AnyInstrument::EquityTotalReturnSwap(Box::new(trs())),
            1.0,
        ))
        .reporting_in(usd());
    let (_, risk) = book.risk_on(&m).expect("risks");
    let on_equity: Vec<_> = risk
        .entries()
        .iter()
        .filter(|e| axis_of(&e.id) == Some(RiskAxis::Equity))
        .collect();
    assert_eq!(on_equity.len(), 1);
    assert_eq!(
        on_equity[0].id,
        MarketInputId::EquitySpot {
            name: NAME.to_owned()
        }
    );
    assert!(
        (on_equity[0].value - 1_000.0).abs() < 1e-9,
        "{}",
        on_equity[0].value
    );
}

#[test]
fn overnight_funding_compounds_the_prints_to_date() {
    use helixrs::cashflows::legs::ObservationConventions;
    use helixrs::instruments::financing::OvernightFunding;
    use helixrs::statics::calendars::center;
    use helixrs::statics::conventions::AccrualCompounding;
    let calendar = center("USNY");
    let (start, today) = (d(2026, 1, 2), d(2026, 4, 2));
    // SOFR at 4.3% on every New York business day of the period so far.
    let mut days = Vec::new();
    let mut day = start;
    while day < today {
        days.push(day);
        day = calendar.next_business_day(day + jiff::Span::new().days(1));
    }
    let prints: Vec<(&str, Date, f64)> =
        days[1..].iter().map(|&d| ("USD-SOFR", d, 0.043)).collect();
    let m = market_with(today, &prints);
    let funded = |accumulation| {
        trs()
            .with_overnight_funding(
                "USD-SOFR",
                0.002,
                OvernightFunding {
                    accumulation,
                    conventions: ObservationConventions::default(),
                    calendar: "USNY".to_string(),
                    index_day_count: DayCountFraction::Act360,
                },
            )
            .expect("overnight funding")
    };
    // By hand: each business day's print over the days to the next, capped
    // at today, compounded; the margin on the period's ACT/360 fraction.
    let weights: Vec<f64> = days
        .iter()
        .zip(days[1..].iter().copied().chain([today]))
        .map(|(a, b)| f64::from((b - *a).get_days()) / 360.0)
        .collect();
    let growth: f64 = weights.iter().map(|w| 1.0 + 0.043 * w).product();
    let margin = 0.002 * 90.0 / 360.0;
    let asset = 1_000.0 * 5.0;
    let compounded = asset - 100_000.0 * (growth - 1.0 + margin);
    assert!((npv(&funded(AccrualCompounding::Compounded), &m).unwrap() - compounded).abs() < 1e-9);
    let averaged = asset - 100_000.0 * (0.043 * weights.iter().sum::<f64>() + margin);
    assert!((npv(&funded(AccrualCompounding::Simple), &m).unwrap() - averaged).abs() < 1e-9);
    // A lockout needs the whole period; a period valued to date cannot apply it.
    let locked = trs().with_overnight_funding(
        "USD-SOFR",
        0.0,
        OvernightFunding {
            accumulation: AccrualCompounding::Compounded,
            conventions: ObservationConventions {
                cutoff: 2,
                ..ObservationConventions::default()
            },
            calendar: "USNY".to_string(),
            index_day_count: DayCountFraction::Act360,
        },
    );
    assert_eq!(
        locked.unwrap_err(),
        FinancingError::MalformedOvernightFunding
    );
}

/// The side is set by name: the payer's value is the receiver's, reversed.
#[test]
fn the_side_setter_is_the_flag() {
    let swap = EquityTotalReturnSwap::new(
        NAME,
        usd(),
        1_000.0,
        100.0,
        vec![d(2026, 1, 2), d(2026, 7, 2)],
    )
    .expect("terms");
    assert!(!swap.pay_total_return);
    assert!(
        swap.clone()
            .with_side(helixrs::TotalReturnSide::Payer)
            .pay_total_return
    );
    assert!(
        !swap
            .with_side(helixrs::TotalReturnSide::Payer)
            .with_side(helixrs::TotalReturnSide::Receiver)
            .pay_total_return
    );
}
