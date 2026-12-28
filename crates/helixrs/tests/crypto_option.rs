//! Synthetic contracts. Two contracts of 1.5 units move three cash units per point.
use helixrs::{
    Column, CryptoOption, CryptoOptionLedger, ListedOption, ListedOptionTerms, OptionKind,
};
use jiff::{SignedDuration, Timestamp};

fn expiry() -> Timestamp {
    "2026-12-25T08:00:00Z".parse().unwrap()
}
fn cutoff() -> Timestamp {
    expiry() - SignedDuration::from_mins(5)
}
fn listed(coin: &str, kind: OptionKind, quote: &str) -> ListedOption {
    ListedOption::new(ListedOptionTerms {
        underlying: coin.into(),
        kind,
        quote: quote.into(),
        strike: 100.0,
        expiry: expiry(),
        multiplier: 1.5,
    })
    .unwrap()
}

#[test]
fn signed_cash_before_at_and_after_expiry() {
    for coin in ["BTC", "ETH"] {
        for (kind, payoffs) in [
            (OptionKind::Call, [0., 0., 60.]),
            (OptionKind::Put, [30., 0., 0.]),
        ] {
            for side in [1., -1.] {
                for (index, payoff) in [90., 100., 120.].into_iter().zip(payoffs) {
                    let contract = CryptoOption::new(
                        listed(coin, kind, "USDC"),
                        cutoff(),
                        format!("{coin}/USD"),
                        "USDC".into(),
                        "USDC",
                    )
                    .unwrap();
                    let mut ledger = CryptoOptionLedger::new(contract);
                    let size = side * 2.;
                    ledger.fill("trade", cutoff(), size, 4., 1.).unwrap();
                    assert_eq!(ledger.value(5.), side * 15.);
                    assert_eq!(ledger.cash("USDC"), -12. * side - 1.);
                    for _ in 0..2 {
                        ledger.fill("trade", cutoff(), size, 4., 1.).unwrap();
                        ledger
                            .settle("expiry", expiry(), -size, Some(index))
                            .unwrap();
                        assert_eq!(ledger.quantity(), 0.);
                        assert_eq!(ledger.value(999.), 0.);
                        assert_eq!(ledger.cash("USDC"), side * (payoff - 12.) - 1.);
                        let rows = ledger.records();
                        assert_eq!(
                            rows.column("kind"),
                            Some(&Column::Text(vec![
                                "premium".into(),
                                "fee".into(),
                                "settlement".into()
                            ]))
                        );
                        assert_eq!(
                            rows.column("amount"),
                            Some(&Column::Number(vec![-12. * side, -1., side * payoff]))
                        );
                    }
                    assert!(
                        ledger
                            .settle("other", expiry(), -size, Some(index))
                            .is_err()
                    );
                    assert!(
                        ledger
                            .settle("expiry", expiry(), -size, Some(index + 1.))
                            .is_err()
                    );
                }
            }
        }
    }
}

#[test]
fn refusals_preserve_cash_and_position() {
    let contract = CryptoOption::new(
        listed("BTC", OptionKind::Call, "USDC"),
        cutoff(),
        "Composite BTC/USD".into(),
        "USD".into(),
        "USDC",
    )
    .unwrap();
    let mut ledger = CryptoOptionLedger::new(contract);
    ledger.fill("a", cutoff(), 3., 4., 1.).unwrap();
    ledger.fill("b", cutoff(), -1., 2., 1.).unwrap();
    let tick = SignedDuration::from_nanos(1);
    let error = ledger.fill("a", cutoff(), 2., 4., 1.).unwrap_err();
    assert_eq!(error.to_string(), "conflicting event id");
    let error = ledger.fill("c", cutoff() + tick, 1., 4., 1.).unwrap_err();
    assert_eq!(error.to_string(), "fill after trading cutoff");
    let error = ledger
        .settle("s", expiry() - tick, -2., Some(120.))
        .unwrap_err();
    assert_eq!(error.to_string(), "settlement before expiry");
    let error = ledger.settle("s", expiry(), -2., None).unwrap_err();
    assert_eq!(error.to_string(), "missing final index");
    for fixing in [f64::NAN, -1.] {
        let error = ledger.settle("s", expiry(), -2., Some(fixing)).unwrap_err();
        assert_eq!(error.to_string(), "final index must be finite and positive");
    }
    let error = ledger.settle("s", expiry(), -1., Some(120.)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "settlement must offset the whole holding"
    );
    assert_eq!(ledger.quantity(), 2.);
    assert_eq!(ledger.cash("USD"), -15.);
    assert_eq!(ledger.cash("USDC"), -2.);
    ledger
        .settle(
            "s",
            expiry() + SignedDuration::from_secs(1),
            -2.,
            Some(120.),
        )
        .unwrap();
    assert_eq!(ledger.cash("USDC"), 58.);
    assert_eq!(ledger.cash("USD"), -15.);
}

#[test]
fn invalid_terms() {
    let option = listed("ETH", OptionKind::Put, "USD");
    let make = |time, index: &str, cash| {
        CryptoOption::new(option.clone(), time, index.into(), "USD".into(), cash)
    };
    assert!(make(expiry(), "ETH/USD", "USD").is_ok());
    assert!(make(expiry() + SignedDuration::from_nanos(1), "ETH/USD", "USD").is_err());
    for index in ["", "BTC/USD", "ETH/EUR", "USD/ETH"] {
        assert!(make(cutoff(), index, "USD").is_err());
    }
    assert!(make(cutoff(), "ETH/USD", "USDC").is_err());
    assert!(
        CryptoOption::new(
            listed("ETH", OptionKind::Call, "ETH"),
            cutoff(),
            "ETH/USD".into(),
            "USD".into(),
            "ETH"
        )
        .is_err()
    );
}

fn fractional_position() -> CryptoOptionLedger {
    let contract = CryptoOption::new(
        listed("ETH", OptionKind::Put, "USD"),
        cutoff(),
        "ETH/USD".into(),
        "USD".into(),
        "USD",
    )
    .unwrap();
    let mut ledger = CryptoOptionLedger::new(contract);
    ledger.fill("a", cutoff(), 0.1, 2., 0.).unwrap();
    ledger.fill("b", cutoff(), 0.2, 2., 0.).unwrap();
    ledger
}

#[test]
fn fractional_fills_trade_back_to_flat() {
    let mut ledger = fractional_position();
    ledger.fill("c", cutoff(), -0.3, 2., 0.).unwrap();
    assert_eq!(ledger.quantity(), 0.);
    assert_eq!(ledger.value(1000.), 0.);
    let before = ledger.records();
    let error = ledger.settle("s", expiry(), 0., Some(90.)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "settlement must offset the whole holding"
    );
    assert_eq!(ledger.records().column("kind"), before.column("kind"));
}

#[test]
fn fractional_fills_close_without_dust() {
    let mut ledger = fractional_position();
    assert!(ledger.settle("s", expiry(), -0.29999, Some(90.)).is_err());
    ledger.settle("s", expiry(), -0.3, Some(90.)).unwrap();
    assert_eq!(ledger.quantity(), 0.);
    assert!((ledger.cash("USD") - 3.6).abs() < 1e-14);
}
