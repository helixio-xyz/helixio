//! Perpetual trades from booking to close and a venue's statement, in five
//! steps.
//!
//! The Rust twin of
//! `examples/python/workflows/reconcile_perpetual_subaccount.py`: definitions
//! read on a date, a long and a short through a change in the sign of funding,
//! the views of funding, each kind of price, and a statement that differs.
//!
//! The definitions are from Derive's public documentation and instrument
//! metadata, read on 28 December 2026. Everything else is made up.
//!
//! Run:  cargo run -p helixio-examples --example workflows-reconcile_perpetual_subaccount

use helixrs::{
    FundingRate, FundingSource, LedgerBalance, LedgerEvent, LedgerEventKind, PerpetualDefinition,
    PerpetualDefinitionTerms, PerpetualDefinitions, PerpetualLedger, PerpetualPrices, Result,
    SubaccountStatement, TermEvidence, attribute_perpetual, reconcile_subaccount, value_perpetual,
};
use jiff::{SignedDuration, Timestamp};

// Each source and when it was read. The definitions are taken as in force from the
// last reading, since none of the sources says since when its terms have held.
const MARKETS: (&str, &str) = ("docs.derive.xyz/perpetuals", "2026-12-28T12:52:08Z");
const FUNDING: (&str, &str) = ("docs.derive.xyz/perp-funding", "2026-12-28T12:52:08Z");
const METADATA: (&str, &str) = (
    "api.derive.xyz/v3/public/get_instrument",
    "2026-12-28T12:52:22Z",
);
const PRODUCTS: (&str, &str) = ("docs.derive.xyz/supported-products", "2026-12-28T13:12:59Z");

fn time(text: &str) -> Timestamp {
    text.parse().expect("a real time")
}

fn derive(coin: &str, step: f64) -> Result<PerpetualDefinition> {
    let step_text = step.to_string();
    let index = format!("{coin}-USD");
    let mark = "spot + 30 minute TWAP of perp less spot";
    let readings = [
        ("settlement", "USDC", PRODUCTS),
        ("multiplier", "size x spot", FUNDING),
        ("quantity_increment", &step_text, METADATA),
        ("index_source", &index, METADATA),
        ("mark_source", mark, PRODUCTS),
        ("funding_interval_hours", "settled continuously", PRODUCTS),
        ("interest_rate", "0.00125% / hour", MARKETS),
        ("interest_bound", "0.00625%", MARKETS),
        ("convergence_hours", "16 hours", MARKETS),
        ("convergence_hours", "8", FUNDING),
        ("max_rate", "0.017123% / hour", MARKETS),
        ("max_rate", "0.057% per hour", FUNDING),
        ("max_rate", "0.000171232876", METADATA),
        ("min_rate", "-0.017123% / hour", MARKETS),
        ("min_rate", "-0.057% per hour", FUNDING),
        ("min_rate", "-0.000171232876", METADATA),
    ];
    let evidence = readings
        .into_iter()
        .map(|(term, value, (source, read_at))| TermEvidence {
            term: term.into(),
            value: value.into(),
            source: source.into(),
            read_at: time(read_at),
        })
        .collect();
    let instrument = format!("{coin}-PERP");
    Ok(PerpetualDefinition::new(PerpetualDefinitionTerms {
        settlement: Some("USDC".into()),
        multiplier: Some(1.0),
        quantity_increment: Some(step),
        index_source: Some(index.clone()),
        mark_source: Some(mark.into()),
        funding_interval_hours: Some(0.0),
        interest_rate: Some(0.000_012_5),
        interest_bound: Some(0.000_062_5),
        unresolved: vec![
            "convergence_hours".into(),
            "max_rate".into(),
            "min_rate".into(),
        ],
        evidence,
        ..PerpetualDefinitionTerms::new("Derive", "1", instrument, time(PRODUCTS.1), coin, "USDC")
    })?)
}

#[allow(clippy::too_many_lines)]
fn main() -> Result<()> {
    let start = time("2026-12-29T00:00:00Z");
    let after = |hours| start + SignedDuration::from_hours(hours);

    // --- 1. The definitions in force ---------------------------------------------
    let definitions = PerpetualDefinitions::new([derive("BTC", 0.0001)?, derive("ETH", 0.001)?])?;
    let btc = definitions.in_force("Derive", "1", "BTC-PERP", start)?;
    let eth = definitions.in_force("Derive", "1", "ETH-PERP", start)?;
    let step = btc.contract()?.terms().quantity_increment.unwrap_or(0.0);
    println!(
        "{}: step {step}, index {}",
        btc.terms().instrument,
        btc.index_source()?
    );
    if let Err(refusal) = btc.funding_policy() {
        println!("refused: {refusal}");
    }
    if let Err(refusal) = definitions.in_force("Derive", "1", "BTC-PERP", after(-24)) {
        println!("refused: {refusal}");
    }

    // --- 2. Both trades ----------------------------------------------------------
    // Longs pay 0.001% an hour for three hours, and are then paid 0.002%.
    let rates = |index| {
        [(0, 0.000_01), (3, -0.000_02)].map(|(hour, hourly_rate)| FundingRate {
            time: after(hour),
            hourly_rate,
            price: index,
        })
    };
    let (btc_rates, eth_rates) = (rates(60_000.0), rates(3_000.0));
    let source = |rates| FundingSource::Rates {
        rates,
        max_age: SignedDuration::from_hours(24),
    };
    let event = |id: &str, hours, sequence, settlement_price, kind| LedgerEvent {
        id: id.into(),
        time: after(hours),
        sequence,
        settlement_price,
        kind,
    };
    let trade = |quantity, price, fee| LedgerEventKind::Trade {
        quantity,
        price,
        fee,
    };
    let exit = |price, fee| LedgerEventKind::Close { price, fee };
    let cash = LedgerEventKind::Cash { amount: 20_000.0 };
    let posted = LedgerEventKind::Collateral { amount: 5_000.0 };
    let interest = LedgerEventKind::Borrowing { amount: 1.25 };
    let long_events = [
        event("b1", 0, 0, None, trade(2.0, 60_000.0, 36.0)),
        event("b2", 0, 1, None, cash),
        event("b3", 6, 0, Some(60_990.0), trade(-0.5, 61_000.0, 9.15)),
        event("b4", 8, 0, Some(60_810.0), exit(60_800.0, 27.36)),
    ];
    let short_events = [
        event("e1", 0, 0, None, trade(-10.0, 3_000.0, 9.0)),
        event("e2", 0, 1, None, posted),
        event("e3", 6, 0, Some(2_902.0), trade(4.0, 2_900.0, 3.48)),
        event("e4", 7, 0, None, interest),
        event("e5", 8, 0, Some(2_979.0), exit(2_980.0, 5.36)),
    ];
    let nothing = LedgerBalance::default();
    let long_open = PerpetualLedger::new(btc.contract()?, start, nothing)?;
    let short_open = PerpetualLedger::new(eth.contract()?, start, nothing)?;
    let long = long_open.replay(&long_events, Some(source(&btc_rates)), after(12))?;
    let short = short_open.replay(&short_events, Some(source(&eth_rates)), after(12))?;
    for ledger in [&long, &short] {
        for row in ledger.entries() {
            println!(
                "{} {}: trading {:.2}, funding {:.2}, held {:.1}, cash {:.2}",
                row.event.id,
                row.event.kind.name(),
                row.trading,
                row.funding,
                row.quantity,
                row.cash
            );
        }
    }
    let again = long.replay(&long_events, Some(source(&btc_rates)), after(13))?;
    println!(
        "delivered again: cash {:.2}, pending funding {:.2}",
        again.balance().cash,
        again.balance().pending_funding
    );

    // --- 3. Funding before the close ---------------------------------------------
    let early = long_open.replay(&long_events[..3], Some(source(&btc_rates)), after(7))?;
    let projected = early.project_funding(source(&btc_rates), &[], after(15))?;
    println!(
        "funding settled {:.2}, pending {:.2}, cumulative {:.2}, next 8 hours {:.2}",
        early.balance().funding_settled,
        early.balance().pending_funding,
        early.cumulative_funding(),
        projected.closing_accrued
    );

    // --- 4. Each kind of price ---------------------------------------------------
    let prices = PerpetualPrices {
        index: Some(60_900.0),
        last: Some(61_050.0),
        mid: Some(61_010.0),
        mark: Some(61_000.0),
        theoretical: Some(60_930.0),
        ..PerpetualPrices::new(after(7))
    };
    let value = value_perpetual(&early, &prices, 8.0, SignedDuration::ZERO)?;
    let rows = value.records();
    let kinds = rows["kind"].text().expect("text");
    let number = |name: &str| rows[name].numbers().expect("numbers");
    for (i, kind) in kinds.iter().enumerate() {
        println!(
            "{kind} {:.2}: basis {:.2}, P&L from entry {:.2}",
            number("price")[i],
            number("basis")[i],
            number("unrealised")[i]
        );
    }
    println!(
        "fair basis {:.2}, funding for +1 bp an hour {:.2}",
        value.fair_basis.unwrap_or(f64::NAN),
        value.funding_sensitivity.unwrap_or(f64::NAN)
    );

    // --- 5. The trades and the statement -----------------------------------------
    let trades = [
        attribute_perpetual("T1", "BTC-PERP", &long_open, &long, None, None)?,
        attribute_perpetual("T2", "ETH-PERP", &short_open, &short, None, None)?,
    ];
    for t in &trades {
        println!(
            "{} {:.2} = trading {:.2} + funding {:.2} - fees {:.2} - borrowing {:.2}; \
             collateral moved {:.2}",
            t.trade,
            t.total(),
            t.trading(),
            t.funding(),
            t.fees,
            t.borrowing,
            t.collateral_moved
        );
    }
    let statement = SubaccountStatement {
        opening_cash: Some(0.0),
        trading_settled: Some(2_220.0),
        funding_settled: Some(5.08),
        fees: Some(90.35),
        borrowing: Some(1.25),
        cash_moved: Some(20_000.0),
        closing_cash: Some(22_133.48),
        ..SubaccountStatement::new("42", "USDC", start, after(12))
    };
    let report = reconcile_subaccount(&trades, &statement)?;
    for line in report.differences(0.005) {
        println!(
            "{}: trades {:.2}, statement {:.2}, difference {:.2}",
            line.item,
            line.trades,
            line.statement.unwrap_or(f64::NAN),
            line.difference().unwrap_or(f64::NAN)
        );
    }
    let kept: Vec<&str> = report.trades.iter().map(|t| t.trade.as_str()).collect();
    println!("trades kept: {}", kept.join(", "));
    Ok(())
}
