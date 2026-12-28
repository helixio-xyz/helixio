//! Inverse and quanto perpetuals through the same life as a linear one.
//! Expected figures are worked by hand in the comments or follow from an
//! identity. Everything is synthetic.

use helixrs::{
    DefinitionError, FundingIndex, FundingRate, FundingSource, InversePerpetual,
    InversePerpetualTerms, LedgerBalance, LedgerEvent, LedgerEventKind, LinearPerpetual,
    LinearPerpetualTerms, PerpetualContract, PerpetualDefinition, PerpetualDefinitionTerms,
    PerpetualError, PerpetualLedger, PerpetualPrices, QuantoPerpetual, QuantoPerpetualTerms,
    attribute_perpetual, value_perpetual,
};
use jiff::{SignedDuration, Timestamp};

const DAY: SignedDuration = SignedDuration::from_hours(24);

fn at(hour: i64) -> Timestamp {
    "2026-12-23T00:00:00Z".parse::<Timestamp>().unwrap() + SignedDuration::from_hours(hour)
}

#[track_caller]
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} is not {b}");
}

/// 100 USD a contract, paid in the coin.
fn inverse() -> InversePerpetual {
    InversePerpetual::new(InversePerpetualTerms {
        underlying: "BTC".into(),
        quote: "USD".into(),
        multiplier: 100.0,
        quantity_increment: Some(1.0),
    })
    .unwrap()
}

/// Two ETH a contract, paid at 0.005 BTC a USD: 0.01 BTC for each USD of move.
fn quanto() -> QuantoPerpetual {
    QuantoPerpetual::new(QuantoPerpetualTerms {
        underlying: "ETH".into(),
        quote: "USD".into(),
        settlement: "BTC".into(),
        multiplier: 2.0,
        conversion_rate: 0.005,
        quantity_increment: None,
    })
    .unwrap()
}

fn linear(multiplier: f64) -> LinearPerpetual {
    LinearPerpetual::new(LinearPerpetualTerms {
        underlying: "ETH".into(),
        quote: "BTC".into(),
        settlement: "BTC".into(),
        multiplier,
        quantity_increment: None,
    })
    .unwrap()
}

fn event(id: &str, hour: i64, settles: Option<f64>, kind: LedgerEventKind) -> LedgerEvent {
    LedgerEvent {
        id: id.into(),
        time: at(hour),
        sequence: 0,
        settlement_price: settles,
        kind,
    }
}

fn trade(quantity: f64, price: f64) -> LedgerEventKind {
    LedgerEventKind::Trade {
        quantity,
        price,
        fee: 0.0,
    }
}

/// Opened in two parts, settled, partly closed and closed.
fn life(sign: f64) -> Vec<LedgerEvent> {
    let exit = LedgerEventKind::Close {
        price: 40_000.0,
        fee: 0.001,
    };
    vec![
        event("open", 0, None, trade(sign * 100.0, 40_000.0)),
        event("add", 0, None, trade(sign * 300.0, 60_000.0)),
        event("settle", 2, Some(50_000.0), LedgerEventKind::Settlement),
        event("reduce", 6, None, trade(sign * -200.0, 62_500.0)),
        event("exit", 8, Some(50_000.0), exit),
    ]
}

/// Longs pay 0.01% an hour for four hours, and are then paid 0.02%.
fn rates() -> [FundingRate; 2] {
    [(0, 0.0001), (4, -0.0002)].map(|(hour, hourly_rate)| FundingRate {
        time: at(hour),
        hourly_rate,
        price: 50_000.0,
    })
}

fn source(rates: &[FundingRate]) -> FundingSource<'_> {
    FundingSource::Rates {
        rates,
        max_age: DAY,
    }
}

fn flat(contract: impl Into<PerpetualContract>) -> PerpetualLedger {
    PerpetualLedger::new(contract, at(0), LedgerBalance::default()).unwrap()
}

#[test]
fn an_inverse_long_and_short_match_a_cash_ledger_kept_by_hand() {
    // For the long, in BTC. The contracts are worth 40 000 USD in all.
    let by_hand = [
        (0.0, 0.0),
        (0.0, 0.0),
        // 10 000/40 000 + 30 000/60 000 − 40 000/50 000; 40 000/50 000 × 0.0001 × 2.
        (-0.05, -0.00016),
        // 20 000 × (1/50 000 − 1/62 500).
        (0.08, 0.0),
        // 20 000 × (1/50 000 − 1/40 000). Funding −0.8 × 0.0002 + 0.8 × 0.0004 on
        // 40 000 USD and 0.4 × 0.0004 on 20 000.
        (-0.1, 0.00032),
    ];
    for sign in [1.0, -1.0] {
        let rates = rates();
        let ledger = flat(inverse())
            .replay(&life(sign), Some(source(&rates)), at(12))
            .unwrap();
        for (entry, (trading, funding)) in ledger.entries().iter().zip(by_hand) {
            close(entry.trading, sign * trading);
            close(entry.funding, sign * funding);
        }
        // The harmonic average: 400 / (100/40 000 + 300/60 000).
        close(ledger.entries()[1].average_entry.unwrap(), 400.0 / 0.0075);
        let balance = ledger.balance();
        close(balance.cash, sign * (-0.07 + 0.00016) - 0.001);
        // From the entry, 1/E = 0.75/40 000: 0.375 − 0.32, then 0.375 − 0.5.
        close(balance.realised, sign * -0.07);
        assert_eq!((balance.quantity, balance.pending_funding), (0.0, 0.0));
        let again = ledger
            .replay(&life(sign), Some(source(&rates)), at(20))
            .unwrap();
        assert_eq!(again.balance(), balance);
    }
}

#[test]
fn an_inverse_position_is_worth_dollars_and_paid_in_coin() {
    let held = flat(inverse())
        .replay(&[event("a", 0, None, trade(400.0, 50_000.0))], None, at(1))
        .unwrap();
    let prices = PerpetualPrices {
        index: Some(40_000.0),
        mark: Some(62_500.0),
        ..PerpetualPrices::new(at(1))
    };
    let value = value_perpetual(&held, &prices, 8.0, DAY).unwrap();
    close(value.notional, 0.64);
    close(value.unrealised, 0.16);
    // −40 000/40 000 × 0.0001 × 8.
    close(value.funding_sensitivity.unwrap(), -0.0008);
    // One BTC held and 50 000 USD of contracts sold are worth 50 000 USD
    // together at any price.
    let hedge = flat(inverse())
        .replay(&[event("a", 0, None, trade(-500.0, 50_000.0))], None, at(1))
        .unwrap();
    for price in [10_000.0, 50_000.0, 200_000.0] {
        assert!(((1.0 + hedge.unrealised(price)) * price - 50_000.0).abs() < 1e-6);
    }
    let row = attribute_perpetual("T", "I", &flat(inverse()), &held, None, Some(62_500.0)).unwrap();
    assert_eq!(row.settlement, "BTC");
    close(row.total(), 0.16);
}

/// A quanto is a linear contract whose multiplier has the fixed rate in it.
#[test]
fn a_quanto_replays_as_a_linear_contract_at_its_fixed_rate() {
    let rates = rates();
    let run = |contract: PerpetualContract| {
        flat(contract)
            .replay(&life(1.0)[..4], Some(source(&rates)), at(7))
            .unwrap()
    };
    let (ours, twin) = (run(quanto().into()), run(linear(0.01).into()));
    let (a, b) = (ours.balance(), twin.balance());
    close(a.cash, b.cash);
    close(a.pending_funding, b.pending_funding);
    close(ours.equity(45_000.0), twin.equity(45_000.0));
    // 100 × 10 000 − 300 × 10 000, and 200 × 12 500, each at 0.01.
    close(a.trading_settled, -20_000.0 + 25_000.0);
    // 400 × 0.01 × 50 000 × 0.0001 an hour for two hours.
    close(a.funding_settled, -40.0);
    let projected = |ledger: &PerpetualLedger| {
        let accrual = ledger.project_funding(source(&rates), &[], at(9)).unwrap();
        accrual.closing_accrued
    };
    // 200 × 0.01 × 50 000 × 0.0002 × 2.
    close(projected(&ours), 40.0);
    close(projected(&ours), projected(&twin));
}

#[test]
fn an_inverse_funding_index_is_per_unit_of_the_quote() {
    let level = |hour, value| FundingIndex {
        time: at(hour),
        value,
    };
    // The rate of 0.0001 an hour at 50 000, as BTC per USD of notional.
    let levels = [level(0, 0.0), level(2, 2.0 * 0.0001 / 50_000.0)];
    let open = [event("a", 0, None, trade(400.0, 50_000.0))];
    let by_index = flat(inverse())
        .replay(&open, Some(FundingSource::Index(&levels)), at(2))
        .unwrap();
    close(by_index.balance().pending_funding, -0.00016);
}

/// Equity is what the trades cost and the size is worth, however often an
/// inverse position settles or moves between accounts.
#[test]
fn settlements_and_transfers_never_change_what_an_inverse_position_earns() {
    let send = LedgerEventKind::Transfer {
        quantity: -150.0,
        price: 55_000.0,
        average_entry: None,
        received_settlement_price: None,
    };
    let events = [
        event("a", 0, None, trade(100.0, 40_000.0)),
        event("b", 1, Some(45_000.0), trade(250.0, 47_000.0)),
        event("x", 2, None, send),
        event("s", 3, Some(52_000.0), LedgerEventKind::Settlement),
        event("c", 4, None, trade(-300.0, 44_000.0)),
    ];
    let ledger = flat(inverse()).replay(&events, None, at(5)).unwrap();
    let worth = |quantity: f64, price: f64| quantity * 100.0 / price;
    // Every size bought is worth its cost at its price and the rest at 48 000.
    let earned = worth(100.0, 40_000.0) + worth(250.0, 47_000.0)
        - worth(150.0, 55_000.0)
        - worth(300.0, 44_000.0)
        + worth(100.0, 48_000.0);
    close(ledger.balance().quantity, -100.0);
    let total = ledger.equity(48_000.0) + ledger.balance().unsettled_transferred;
    close(total, earned);
}

#[test]
fn a_definition_gives_the_kind_its_settlement_asset_makes_it() {
    let define = |settlement: &str, conversion_rate| {
        let terms = PerpetualDefinitionTerms {
            settlement: Some(settlement.into()),
            multiplier: Some(1.0),
            conversion_rate,
            quantity_increment: Some(0.0),
            ..PerpetualDefinitionTerms::new("Venue", "1", "ETH-PERP", at(0), "ETH", "USD")
        };
        PerpetualDefinition::new(terms).unwrap().contract()
    };
    assert!(matches!(
        define("USD", None),
        Ok(PerpetualContract::Linear(_))
    ));
    assert!(matches!(
        define("ETH", None),
        Ok(PerpetualContract::Inverse(_))
    ));
    assert!(matches!(
        define("BTC", Some(0.01)),
        Ok(PerpetualContract::Quanto(_))
    ));
    assert!(matches!(
        define("BTC", None),
        Err(DefinitionError::NotStated {
            term: "conversion_rate",
            ..
        })
    ));
}

#[test]
fn terms_and_sizes_are_checked() {
    assert!(inverse().check_quantity(3.0).is_ok());
    assert!(matches!(
        inverse().check_quantity(0.5),
        Err(PerpetualError::OffIncrement { .. })
    ));
    let changed = |change: fn(&mut QuantoPerpetualTerms)| {
        let mut terms = quanto().terms().clone();
        change(&mut terms);
        QuantoPerpetual::new(terms).unwrap_err()
    };
    assert!(matches!(
        changed(|t| t.settlement = "USD".into()),
        PerpetualError::SettlementNotThird { .. }
    ));
    assert!(matches!(
        changed(|t| t.conversion_rate = 0.0),
        PerpetualError::NotPositive { .. }
    ));
    let blank = InversePerpetualTerms {
        quote: " ".into(),
        ..inverse().terms().clone()
    };
    assert_eq!(
        InversePerpetual::new(blank),
        Err(PerpetualError::BlankName { term: "quote" })
    );
}
