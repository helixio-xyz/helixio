//! Synthetic window with a flat 100% annual volatility.
use helixrs::{
    CryptoOption, DeltaConvention, IntradayFixing, IntradayFixings, ListedOption,
    ListedOptionTerms, ListedVolSlice, ListedVolSurface, OptionKind, OptionQuoteConvention,
    SettlementWindow, SviParameters,
};
use jiff::{SignedDuration, Timestamp};

fn time(minutes: i64) -> Timestamp {
    "2026-12-25T07:30:00Z".parse::<Timestamp>().unwrap() + SignedDuration::from_mins(minutes)
}

fn option(kind: OptionKind, strike: f64) -> CryptoOption {
    let listed = ListedOption::new(ListedOptionTerms {
        underlying: "BTC".into(),
        quote: "USDC".into(),
        expiry: time(30),
        strike,
        kind,
        multiplier: 1.,
    })
    .unwrap();
    CryptoOption::new(listed, time(25), "BTC/USD".into(), "USDC".into(), "USDC").unwrap()
}

fn history(rows: &[(i64, f64)]) -> IntradayFixings {
    IntradayFixings::new(
        rows.iter()
            .map(|&(minute, value)| IntradayFixing {
                series: "BTC/USD".into(),
                source: "synthetic".into(),
                effective_at: time(minute),
                published_at: time(minute),
                revision: 1,
                value,
                confidence: None,
            })
            .collect(),
    )
    .unwrap()
}
fn surface() -> ListedVolSurface {
    ListedVolSurface::new(
        "BTC",
        "USDC",
        DeltaConvention::Fwd,
        vec![ListedVolSlice {
            time: time(-30),
            expiry: time(30),
            forward: 100.,
            discount: 1.,
            quote_convention: OptionQuoteConvention::Vol,
            svi: SviParameters::new(1. / 8760., 0., 0., 0., 1.).unwrap(),
        }],
    )
    .unwrap()
}

#[test]
fn boundaries_and_payment_reference() {
    let window = SettlementWindow::default();
    // First 15 minutes average 100. The second half averages 104.
    let spot = history(&[(0, 96.), (5, 102.), (15, 104.), (30, 500.)]);
    let official = history(&[(30, 103.)]);
    for (kind, payoff) in [(OptionKind::Call, 2.), (OptionKind::Put, 0.)] {
        let contract = option(kind, 100.);
        let value = |at| {
            window
                .value(
                    &contract,
                    at,
                    &spot,
                    SignedDuration::from_mins(15),
                    Some(&surface()),
                    Some(&official),
                )
                .unwrap()
        };
        for at in [time(-1), time(0)] {
            let v = value(at);
            assert_eq!(
                (
                    v.elapsed_weight,
                    v.remaining_weight,
                    v.running_average,
                    v.venue_reference
                ),
                (0., 1., None, 100.)
            );
            assert!(v.fair_value > 0. && v.fair_value < v.venue_mark);
        }
        let mid = value(time(15));
        assert_eq!(
            (
                mid.elapsed_weight,
                mid.remaining_weight,
                mid.running_average,
                mid.venue_reference
            ),
            (0.5, 0.5, Some(100.), 100.)
        );
        assert!(mid.official.is_none());
        let last = value(time(30) - SignedDuration::from_nanos(1));
        assert!((last.remaining_weight - 1e-9 / 1800.).abs() < 1e-25);
        assert!((last.fair_value - payoff).abs() < 1e-10 && last.delta.abs() < 1e-12);
        let end = value(time(30));
        assert_eq!(
            (
                end.elapsed_weight,
                end.remaining_weight,
                end.venue_reference
            ),
            (1., 0., 102.)
        );
        assert_eq!((end.fair_value, end.venue_mark), (payoff, payoff));
        assert_eq!(
            (end.delta, end.gamma, end.vega, end.theta),
            (0., 0., 0., 0.)
        );
        assert_eq!((end.official, end.difference), (Some(103.), Some(1.)));
    }
}

#[test]
fn gaps_are_errors_and_known_exercise_is_linear() {
    let window = SettlementWindow::default();
    let age = SignedDuration::from_mins(15);
    for (kind, payoff, delta) in [(OptionKind::Call, 60., 0.5), (OptionKind::Put, 0., 0.)] {
        let contract = option(kind, 40.);
        let value = |spot: &IntradayFixings| {
            window.value(&contract, time(15), spot, age, Some(&surface()), None)
        };
        for (minute, error) in [(1, "missing"), (-1, "stale")] {
            let msg = value(&history(&[(minute, 100.)])).unwrap_err();
            assert!(msg.contains(error) && msg.contains("07:"), "{msg}");
        }
        let v = value(&history(&[(0, 100.)])).unwrap();
        assert_eq!(
            (v.fair_value, v.delta, v.gamma, v.vega),
            (payoff, delta, 0., 0.)
        );
    }
}
