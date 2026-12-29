//! Option strategies built from legs. Payoffs are worked by hand.

use helixrs::{
    InversePerpetual, InversePerpetualTerms, LinearPerpetual, LinearPerpetualTerms, ListedOption,
    ListedOptionTerms, OptionKind, OptionMarket, OptionPackage, OptionPackageError, PackageLeg,
    PositionContract, QuantoPerpetual, QuantoPerpetualTerms, SpotPair,
};
use jiff::{SignedDuration, Timestamp};

fn at(day: i64) -> Timestamp {
    "2026-01-01T08:00:00Z".parse::<Timestamp>().unwrap() + SignedDuration::from_hours(24 * day)
}

fn option(kind: OptionKind, strike: f64, day: i64) -> ListedOption {
    ListedOption::new(ListedOptionTerms {
        underlying: "SYN".into(),
        quote: "USD".into(),
        strike,
        expiry: at(day),
        kind,
        multiplier: 0.1,
    })
    .unwrap()
}

fn call(strike: f64) -> ListedOption {
    option(OptionKind::Call, strike, 30)
}

fn put(strike: f64) -> ListedOption {
    option(OptionKind::Put, strike, 30)
}

fn perpetual(multiplier: f64, increment: Option<f64>) -> LinearPerpetual {
    LinearPerpetual::new(LinearPerpetualTerms {
        underlying: "SYN".into(),
        quote: "USD".into(),
        settlement: "USD".into(),
        multiplier,
        quantity_increment: increment,
    })
    .unwrap()
}

fn spot() -> SpotPair {
    SpotPair::new("SYN", "USD").unwrap()
}

/// What each leg pays with the underlying at `price`.
fn payoff(package: &OptionPackage, price: f64) -> f64 {
    let prices: Vec<f64> = package
        .legs()
        .iter()
        .map(|leg| match &leg.contract {
            PositionContract::Option(option) => match option.terms().kind {
                OptionKind::Call => (price - option.terms().strike).max(0.0),
                OptionKind::Put => (option.terms().strike - price).max(0.0),
            },
            _ => price,
        })
        .collect();
    package.value(&prices).unwrap()
}

#[test]
fn every_strategy_pays_what_its_name_says() {
    // Two contracts of 0.1, so 0.2 units. Payoffs per unit at 80, 100 and 125.
    let cases: Vec<(&str, OptionPackage, [f64; 3])> = vec![
        (
            "straddle",
            OptionPackage::straddle(call(100.0), put(100.0), 2.0).unwrap(),
            [20.0, 0.0, 25.0],
        ),
        (
            "strangle",
            OptionPackage::strangle(put(90.0), call(110.0), 2.0).unwrap(),
            [10.0, 0.0, 15.0],
        ),
        (
            "call spread",
            OptionPackage::vertical(call(90.0), call(110.0), 2.0).unwrap(),
            [0.0, 10.0, 20.0],
        ),
        (
            "put spread",
            OptionPackage::vertical(put(110.0), put(90.0), 2.0).unwrap(),
            [20.0, 10.0, 0.0],
        ),
        (
            "butterfly",
            OptionPackage::butterfly(call(90.0), call(100.0), call(110.0), 2.0).unwrap(),
            [0.0, 10.0, 0.0],
        ),
        (
            "call condor",
            OptionPackage::condor(call(85.0), call(95.0), call(105.0), call(115.0), 2.0).unwrap(),
            [0.0, 10.0, 0.0],
        ),
        (
            "iron condor",
            OptionPackage::condor(put(85.0), put(95.0), call(105.0), call(115.0), 2.0).unwrap(),
            [-10.0, 0.0, -10.0],
        ),
        (
            "risk reversal",
            OptionPackage::risk_reversal(put(90.0), call(110.0), 2.0).unwrap(),
            [-10.0, 0.0, 15.0],
        ),
        (
            "covered call",
            OptionPackage::covered_call(spot(), call(110.0), 2.0).unwrap(),
            [80.0, 100.0, 110.0],
        ),
        (
            "protective put",
            OptionPackage::protective_put(perpetual(1.0, None), put(90.0), 2.0).unwrap(),
            [90.0, 100.0, 125.0],
        ),
        (
            "synthetic future",
            OptionPackage::synthetic_future(call(100.0), put(100.0), 2.0).unwrap(),
            [-20.0, 0.0, 25.0],
        ),
        (
            "calendar, both at intrinsic",
            OptionPackage::calendar(call(100.0), option(OptionKind::Call, 100.0, 60), 2.0).unwrap(),
            [0.0, 0.0, 0.0],
        ),
    ];
    for (name, package, expected) in cases {
        for (price, per_unit) in [80.0, 100.0, 125.0].into_iter().zip(expected) {
            let got = payoff(&package, price);
            assert!(
                (got - 0.2 * per_unit).abs() < 1e-12,
                "{name} at {price}: {got}"
            );
        }
    }
}

#[test]
fn a_calendar_sells_the_near_option_and_a_negative_quantity_sells_the_strategy() {
    let far = option(OptionKind::Call, 100.0, 60);
    let calendar = OptionPackage::calendar(call(100.0), far, 3.0).unwrap();
    let quantities = |package: &OptionPackage| {
        let legs = package.legs().iter();
        legs.map(|leg| leg.quantity).collect::<Vec<_>>()
    };
    assert_eq!(quantities(&calendar), [-3.0, 3.0]);
    let sold = OptionPackage::straddle(call(100.0), put(100.0), -3.0).unwrap();
    assert_eq!(quantities(&sold), [-3.0, -3.0]);
    // Cover for 5 options of 0.1 in a perpetual of 0.01 is 50 contracts.
    let covered = OptionPackage::covered_call(perpetual(0.01, None), call(110.0), 5.0).unwrap();
    assert!((covered.legs()[0].quantity - 50.0).abs() < 1e-12);
    assert_eq!(covered.legs()[1].quantity, -5.0);
}

#[test]
fn a_leg_is_priced_alone_and_the_package_is_their_sum() {
    let package = OptionPackage::strangle(put(90.0), call(110.0), 2.0).unwrap();
    assert_eq!(
        (package.settlement(), package.underlyings()),
        ("USD", vec!["SYN"])
    );
    let legs: f64 = package.legs()[0].value(3.0) + package.legs()[1].value(4.0);
    assert_eq!(package.value(&[3.0, 4.0]).unwrap(), legs);
    assert_eq!(
        package.value(&[3.0]),
        Err(OptionPackageError::PriceCount { legs: 2, prices: 1 })
    );
}

#[test]
fn contracts_that_do_not_make_the_strategy_are_refused() {
    let needs = |refused: Result<OptionPackage, OptionPackageError>, text: &str| {
        let message = refused.unwrap_err().to_string();
        assert!(message.contains(text), "{message}");
    };
    needs(
        OptionPackage::straddle(put(100.0), call(100.0), 1.0),
        "one put and one call",
    );
    needs(
        OptionPackage::straddle(call(100.0), put(90.0), 1.0),
        "one strike",
    );
    needs(
        OptionPackage::strangle(put(110.0), call(90.0), 1.0),
        "strikes that rise",
    );
    needs(
        OptionPackage::vertical(call(90.0), put(110.0), 1.0),
        "two calls or two puts",
    );
    needs(
        OptionPackage::vertical(call(90.0), call(90.0), 1.0),
        "different strikes",
    );
    needs(
        OptionPackage::calendar(call(90.0), call(90.0), 1.0),
        "expiring first",
    );
    needs(
        OptionPackage::butterfly(call(90.0), put(100.0), call(110.0), 1.0),
        "three calls or three puts",
    );
    needs(
        OptionPackage::condor(call(85.0), put(95.0), call(105.0), call(115.0), 1.0),
        "two puts below two calls",
    );
    needs(
        OptionPackage::straddle(call(100.0), option(OptionKind::Put, 100.0, 60), 1.0),
        "one expiry",
    );
    needs(
        OptionPackage::covered_call(spot(), put(100.0), 1.0),
        "a call",
    );
    let other = SpotPair::new("OTHER", "USD").unwrap();
    needs(
        OptionPackage::protective_put(other, put(100.0), 1.0),
        "the option's underlying",
    );
    needs(
        OptionPackage::covered_call(call(90.0), call(100.0), 1.0),
        "a spot or perpetual leg",
    );
    needs(
        OptionPackage::straddle(call(100.0), put(100.0), 0.0),
        "not zero",
    );
    needs(
        OptionPackage::straddle(call(100.0), put(100.0), f64::NAN),
        "finite",
    );
    needs(
        OptionPackage::new(vec![PackageLeg::new(spot(), 1.0)]),
        "at least one option",
    );
    needs(OptionPackage::new(vec![]), "at least one option");
    let euro = SpotPair::new("SYN", "EUR").unwrap();
    needs(
        OptionPackage::new(vec![
            PackageLeg::new(call(90.0), 1.0),
            PackageLeg::new(euro, 1.0),
        ]),
        "one asset",
    );
    // 3 × 0.1 units is not a whole number of steps of 0.25.
    needs(
        OptionPackage::covered_call(perpetual(1.0, Some(0.25)), call(100.0), 3.0),
        "increments",
    );
}

#[test]
fn an_options_delta_matches_a_central_difference() {
    for kind in [OptionKind::Call, OptionKind::Put] {
        let option = option(kind, 100.0, 30);
        let market = |forward| OptionMarket {
            time: at(0),
            forward,
            vol: 0.6,
            discount: 0.99,
        };
        let price = |forward| option.model_price(&market(forward), at(0)).unwrap();
        // The truncation error is h²/6 times a third derivative of about 1e-3.
        let h = 1e-3;
        let bumped = (price(103.0 + h) - price(103.0 - h)) / (2.0 * h);
        let delta = option.delta(&market(103.0), at(0)).unwrap();
        assert!((delta - bumped).abs() < 1e-9, "{delta} is not {bumped}");
        let expected = if kind == OptionKind::Call { 0.99 } else { 0.0 };
        assert_eq!(option.delta(&market(103.0), at(30)).unwrap(), expected);
        assert!(option.delta(&market(103.0), at(31)).is_err());
    }
}

#[test]
fn a_package_refuses_an_inverse_or_quanto_perpetual_leg() {
    // A package values a leg as size times price, which these do not follow.
    let inverse = InversePerpetual::new(InversePerpetualTerms {
        underlying: "SYN".into(),
        quote: "USD".into(),
        multiplier: 100.0,
        quantity_increment: None,
    })
    .unwrap();
    let legs = vec![
        PackageLeg::new(inverse, 1.0),
        PackageLeg::new(call(100.0), -1.0),
    ];
    assert_eq!(
        OptionPackage::new(legs),
        Err(OptionPackageError::NonLinearPerpetual { kind: "inverse" })
    );

    let quanto = QuantoPerpetual::new(QuantoPerpetualTerms {
        underlying: "SYN".into(),
        quote: "USD".into(),
        settlement: "BTC".into(),
        multiplier: 1.0,
        conversion_rate: 0.05,
        quantity_increment: None,
    })
    .unwrap();
    let legs = vec![
        PackageLeg::new(quanto, 1.0),
        PackageLeg::new(call(100.0), -1.0),
    ];
    assert_eq!(
        OptionPackage::new(legs),
        Err(OptionPackageError::NonLinearPerpetual { kind: "quanto" })
    );
}
