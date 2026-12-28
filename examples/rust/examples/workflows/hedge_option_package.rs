//! Hedging an option package with a perpetual through expiry, in four steps.
//!
//! The Rust twin of `examples/python/workflows/hedge_option_package.py`: a
//! straddle hedged once a day, its P&L by cause, the margin of each hedge trade,
//! and the total reconciled to the legs, the hedge and the interest.
//!
//! Run:  cargo run -p helixio-examples --example workflows-hedge_option_package

use helixrs::{
    DeltaHedgeReport, FundingRate, FundingSource, HedgeAttribution, LedgerEvent, LedgerEventKind,
    LegExecution, LegObservation, LinearPerpetual, LinearPerpetualTerms, ListedOption,
    ListedOptionTerms, MarkPrice, OptionKind, OptionMarket, OptionPackage, PackageObservation,
    PerpetualHedge, Result, replay_delta_hedge,
};
use jiff::{SignedDuration, Timestamp};

const DAYS: i64 = 4;

fn split(a: &HedgeAttribution) -> String {
    [
        ("delta", a.delta),
        ("gamma", a.gamma),
        ("theta", a.theta),
        ("volatility", a.volatility),
        ("financing", a.financing),
        ("funding", a.funding),
        ("execution", a.execution),
        ("residual", a.residual),
    ]
    .map(|(cause, amount)| format!("{cause} {amount:.2}"))
    .join(", ")
}

#[allow(clippy::too_many_lines)] // the walk is written out on purpose
fn main() -> Result<()> {
    let start: Timestamp = "2026-12-21T08:00:00Z".parse().expect("a real time");
    let at = |day| start + SignedDuration::from_hours(24 * day);
    let tenth = |size: f64| (size * 10.0).round() / 10.0;

    // --- 1. The package and its hedge --------------------------------------------
    let option = |kind| {
        ListedOption::new(ListedOptionTerms {
            underlying: "ETH".into(),
            quote: "USDC".into(),
            strike: 3_000.0,
            expiry: at(DAYS),
            kind,
            multiplier: 1.0,
        })
    };
    let (call, put) = (option(OptionKind::Call)?, option(OptionKind::Put)?);
    let package = OptionPackage::straddle(call.clone(), put.clone(), 10.0)?;
    let perpetual = LinearPerpetual::new(LinearPerpetualTerms {
        underlying: "ETH".into(),
        quote: "USDC".into(),
        settlement: "USDC".into(),
        multiplier: 1.0,
        quantity_increment: Some(0.1),
    })?;

    let forwards = [3_010.0, 3_080.0, 2_960.0, 3_120.0, 3_150.0];
    let marks = [3_008.0, 3_079.0, 2_961.0, 3_121.0, 3_150.0];
    let vols = [0.60, 0.62, 0.66, 0.60, 0.60];

    let (mut events, mut observations) = (Vec::new(), Vec::new());
    let mut held = 0.0;
    for (((day, forward), mark), vol) in (0..).zip(forwards).zip(marks).zip(vols) {
        let now = at(day);
        let market = OptionMarket {
            time: now,
            forward,
            vol,
            discount: (-0.04 * call.expiry_years(now)).exp(),
        };
        // The options are marked 2 above the model until they settle.
        let above = if day < DAYS { 2.0 } else { 0.0 };
        let mut legs = Vec::new();
        for option in [&call, &put] {
            legs.push(Some(LegObservation {
                mark: MarkPrice {
                    time: now,
                    price: option.model_price(&market, now)? + above,
                },
                market: Some(market),
            }));
        }
        observations.push(PackageObservation {
            time: now,
            legs,
            hedge_marks: vec![Some(MarkPrice {
                time: now,
                price: mark,
            })],
            financing_rate: 0.05,
        });
        let event = |id: String, kind| LedgerEvent {
            id,
            time: now,
            sequence: 0,
            settlement_price: None,
            kind,
        };
        if day == DAYS {
            let close = LedgerEventKind::Close {
                price: mark + 1.0,
                fee: 2.0,
            };
            events.push(event("close".into(), close));
            continue;
        }
        let delta = 10.0 * (call.delta(&market, now)? + put.delta(&market, now)?);
        let trade = -tenth(delta) - held;
        held += trade;
        let kind = LedgerEventKind::Trade {
            quantity: tenth(trade),
            price: mark + 1.0_f64.copysign(trade),
            fee: 2.0,
        };
        events.push(event(format!("h{}", day + 1), kind));
        println!("day {day}: package delta {delta:.2}, hedge {held:.1}");
    }

    // --- 2. The P&L by cause -----------------------------------------------------
    let paid = |entry_price| LegExecution {
        entry_price,
        entry_fee: 5.0,
        ..LegExecution::default()
    };
    let executions = [paid(82.0), paid(72.0)];
    let rates = [FundingRate {
        time: start,
        hourly_rate: 0.000_01,
        price: 3_000.0,
    }];
    let replay = |given: &[LedgerEvent]| -> Result<DeltaHedgeReport> {
        let hedge = PerpetualHedge {
            contract: &perpetual,
            events: given,
            funding: Some(FundingSource::Rates {
                rates: &rates,
                max_age: SignedDuration::from_hours(24 * 30),
            }),
            initial_margin_rate: 0.05,
            maintenance_margin_rate: 0.03,
        };
        Ok(replay_delta_hedge(
            &package,
            &executions,
            &[hedge],
            &observations,
            at(DAYS + 1),
            SignedDuration::ZERO,
        )?)
    };
    let report = replay(&events)?;
    println!("{} periods", report.records().len());
    for (day, period) in report.periods.iter().enumerate() {
        println!(
            "day {day}: P&L {:.2} = {}",
            period.pnl,
            split(&period.attribution)
        );
    }
    let whole = report.attribution();
    println!(
        "total {:.2} {} = {}",
        report.total(),
        report.settlement,
        split(&whole)
    );
    assert!((whole.total() - report.total()).abs() < 1e-6);

    // --- 3. The margin of each hedge trade ---------------------------------------
    println!("{} hedge trades", report.rebalance_records().len());
    for row in &report.rebalances {
        println!(
            "{}: hedge {:.1} to {:.1}, initial margin {:.2} to {:.2} ({:+.2}), maintenance margin \
             {:.2} to {:.2} ({:+.2})",
            row.id,
            row.quantity_before,
            row.quantity_after,
            row.initial_margin_before,
            row.initial_margin_after,
            row.initial_margin_after - row.initial_margin_before,
            row.maintenance_margin_before,
            row.maintenance_margin_after,
            row.maintenance_margin_after - row.maintenance_margin_before
        );
    }

    // --- 4. Reconciled, and closed once ------------------------------------------
    println!("{} legs", report.leg_records().len());
    for leg in &report.legs {
        println!(
            "{}: paid {:.2}, settled {:.2}, fees {:.2}, P&L {:.2}",
            leg.label, leg.entry_cash, leg.exit_cash, leg.fees, leg.pnl
        );
    }
    let hedge = report.hedge("ETH").expect("ETH is hedged");
    assert_eq!(hedge.closed_at, Some(at(DAYS)));
    println!(
        "hedge P&L {:.2}, interest {:.2}",
        hedge.pnl, report.interest
    );
    let legs: f64 = report.legs.iter().map(|leg| leg.pnl).sum();
    println!(
        "legs, hedge and interest {:.2}",
        legs + hedge.pnl + report.interest
    );
    let twice = replay(&[events.clone(), events].concat())?;
    let twice = twice.hedge("ETH").expect("ETH is hedged");
    let closes = twice
        .ledger
        .entries()
        .iter()
        .filter(|entry| matches!(entry.event.kind, LedgerEventKind::Close { .. }))
        .count();
    println!(
        "events given twice: {closes} close, hedge P&L {:.2}",
        twice.pnl
    );
    Ok(())
}
