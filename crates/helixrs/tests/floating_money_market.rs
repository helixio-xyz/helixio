//! A loan paying a term or overnight index plus a margin.

use crate::common::pricing::try_npv;
use crate::common::{d, eur, usd};
use std::sync::Arc;

use helixrs::cashflows::legs::{LegTerms, PaymentRule, ibor_leg_on_index};
use helixrs::curves::survival::PiecewiseSurvival;
use helixrs::statics::indices::registry as index_registry;
use helixrs::{
    AnyCoupon, AnyIndex, AnyInstrument, CollateralSpec, Column, Curve, DayCountFraction, Direction,
    FixingStore, MarketContext, MoneyMarket, MoneyMarketDirection, MoneyMarketKind,
    PiecewiseDiscount, Priceable, PricingRiskFactors, Records, Schedule, Survival,
    instrument_cashflow_records,
};
use jiff::civil::Date;

const NOTIONAL: f64 = 1_000_000.0;
const MARGIN: f64 = 0.015;

fn flat(valuation: Date, zero: f64) -> Curve {
    let t: f64 = DayCountFraction::Act365Fixed.year_fraction(valuation, d(2032, 1, 1));
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation, &[(d(2032, 1, 1), (-zero * t).exp())])
            .expect("curve"),
    )
}

fn npv<P: Priceable<f64> + PricingRiskFactors>(product: &P, market: &MarketContext) -> f64 {
    try_npv(product, market).expect("prices")
}

// --- a term index -------------------------------------------------------------------

fn eur_valuation() -> Date {
    d(2026, 1, 2)
}
fn quarterly() -> Schedule {
    let dates = (0..=8_u32)
        .map(|i| {
            d(
                2026 + i32::try_from(i / 4).expect("small"),
                1 + 3 * (i % 4),
                6,
            )
        })
        .collect();
    Schedule::from_dates(dates).expect("a schedule")
}
fn eur_market() -> MarketContext {
    MarketContext::new(eur_valuation())
        .with_discount(
            CollateralSpec::Currency(eur()),
            Arc::new(flat(eur_valuation(), 0.025)),
        )
        .with_projection("EUR-EURIBOR-3M", Arc::new(flat(eur_valuation(), 0.028)))
}
fn euribor_loan() -> MoneyMarket {
    MoneyMarket::floating(
        MoneyMarketKind::Loan,
        MoneyMarketDirection::Lend,
        eur(),
        &quarterly(),
        DayCountFraction::Act360,
        NOTIONAL,
        "EUR-EURIBOR-3M",
        MARGIN,
    )
    .expect("a term index")
}

fn records_of(instrument: &AnyInstrument, m: &MarketContext) -> Records {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    instrument_cashflow_records(instrument, &resolved).expect("tables")
}
fn numbers<'a>(records: &'a Records, name: &str) -> &'a [f64] {
    match records.iter().find(|(n, _)| *n == name) {
        Some((_, Column::Number(v))) => v,
        _ => panic!("{name} is not a number column"),
    }
}

#[test]
fn a_term_money_market_pays_the_forward_plus_its_spread() {
    let m = eur_market();
    let loan = euribor_loan();
    // The IBOR leg on the same schedule without a margin projects the forward.
    let Some(AnyIndex::Ibor(index)) = index_registry::lookup("EUR-EURIBOR-3M") else {
        panic!("a registered term index")
    };
    let terms = LegTerms {
        notional: NOTIONAL,
        day_count: DayCountFraction::Act360,
        currency: eur(),
        direction: Direction::Receive,
        payment: PaymentRule::none(),
    };
    let forward_leg = ibor_leg_on_index(&quarterly(), &terms, &index, 1.0, 0.0);
    let instrument = AnyInstrument::MoneyMarket(Box::new(loan.clone()));
    let forward = records_of(
        &AnyInstrument::MoneyMarket(Box::new(MoneyMarket {
            servicing: forward_leg,
            ..loan.clone()
        })),
        &m,
    );
    let records = records_of(&instrument, &m);
    let (amounts, forwards) = (numbers(&records, "amount"), numbers(&forward, "amount"));
    let accruals: Vec<f64> = loan
        .servicing
        .coupons()
        .iter()
        .filter_map(|c| match c {
            AnyCoupon::Ibor(c) => Some(c.accrual),
            _ => None,
        })
        .collect();
    assert_eq!(accruals.len(), 8);
    // Row 0 is the drawdown; rows 1..=8 the interest, before the repayment.
    for (i, tau) in accruals.iter().enumerate() {
        let expected = forwards[i + 1] + MARGIN * NOTIONAL * tau;
        assert!(
            (amounts[i + 1] - expected).abs() < 1e-8,
            "period {i}: {} vs {expected}",
            amounts[i + 1]
        );
    }
    let pv: f64 = numbers(&records, "pv").iter().sum();
    let value = npv(&loan, &m);
    assert!((pv - value).abs() < 1e-8, "{pv} vs {value}");
}

#[test]
fn a_tagged_floater_at_zero_hazard_is_the_floater() {
    let credit: helixrs::CreditCurveId = "ACME/SeniorUnSec/XR14/EUR".parse().expect("an identity");
    let pillars: Vec<(Date, f64)> = (1..=8).map(|i| (d(2026 + i, 1, 2), 1.0)).collect();
    let survival = Survival::Piecewise(
        PiecewiseSurvival::new(eur_valuation(), &pillars, DayCountFraction::Act365Fixed)
            .expect("survival"),
    );
    let m = eur_market().with_credit_curve(credit.clone(), Arc::new(survival), Some(0.4));
    let untagged = npv(&euribor_loan(), &m);
    let tagged = npv(
        &euribor_loan()
            .credit_linked(credit)
            .expect("on the discount curve"),
        &m,
    );
    assert!(
        (tagged - untagged).abs() < 1e-12 * NOTIONAL,
        "{tagged} vs {untagged}"
    );
}

// --- an overnight index -----------------------------------------------------------

fn seasoned() -> Date {
    d(2026, 2, 2)
}
fn sofr_loan() -> MoneyMarket {
    let schedule =
        Schedule::from_dates(vec![d(2026, 1, 2), d(2026, 4, 2), d(2026, 7, 2)]).expect("dates");
    MoneyMarket::floating(
        MoneyMarketKind::Loan,
        MoneyMarketDirection::Lend,
        usd(),
        &schedule,
        DayCountFraction::Act360,
        NOTIONAL,
        "USD-SOFR",
        MARGIN,
    )
    .expect("an overnight index")
}
fn sofr_market(fixing: Option<f64>) -> MarketContext {
    let curve = flat(seasoned(), 0.04);
    let m = MarketContext::new(seasoned())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve.clone()))
        .with_projection("USD-SOFR", Arc::new(curve));
    let Some(rate) = fixing else { return m };
    let days: Vec<Date> = d(2026, 1, 2)
        .series(jiff::Span::new().days(1))
        .take_while(|day| *day < seasoned())
        .collect();
    let observations: Vec<(&str, Date, f64)> =
        days.iter().map(|day| ("USD-SOFR", *day, rate)).collect();
    m.with_fixings(FixingStore::from_observations(&observations).expect("well formed"))
}

#[test]
fn a_seasoned_overnight_money_market_reads_its_fixings() {
    let low = npv(&sofr_loan(), &sofr_market(Some(0.04)));
    let high = npv(&sofr_loan(), &sofr_market(Some(0.05)));
    // A month of prints one point higher is worth about N · 1% · 31/360,
    // discounted to the April payment.
    let estimate = NOTIONAL * 0.01 * 31.0 / 360.0 * (-0.04_f64 * 59.0 / 365.0).exp();
    assert!(
        ((high - low) / estimate - 1.0).abs() < 0.05,
        "{high} - {low} vs {estimate}"
    );
    assert!(
        try_npv(&sofr_loan(), &sofr_market(None)).is_err(),
        "a missing print is reported"
    );
}
