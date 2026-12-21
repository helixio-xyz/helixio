//! The trading surface a caller reaches without a tape: `Book::report` on the
//! thread's warm tape, a product lens resolved from a runtime name, and the
//! measure spelling that keys a report row.

use crate::common::{d, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::{DayCountFraction, FlatHazard, RiskAxis, Survival, swap_builder_on_index};

use helixrs::statics::templates::credit::cds_standard;

use helixrs::trading::Row;

use helixrs::qad::Tape;
use helixrs::{
    AnyInstrument, Book, CollateralSpec, CreditDefaultSwap, Curve, Lens, MarketContext, Measure,
    PiecewiseDiscount, Trade, report,
};

fn reference() -> Date {
    d(2026, 1, 1)
}

fn market() -> MarketContext {
    let curve = Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            reference(),
            &[
                (d(2027, 1, 1), 0.97),
                (d(2029, 1, 1), 0.90),
                (d(2031, 1, 1), 0.84),
                (d(2036, 1, 1), 0.70),
            ],
        )
        .expect("well formed"),
    ));
    MarketContext::new(reference())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&curve))
        .with_projection("USD-SOFR", curve)
        .with_credit_curve(
            "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
            Arc::new(Survival::FlatHazard(
                FlatHazard::new(reference(), 0.02, DayCountFraction::Act365Fixed)
                    .expect("well formed"),
            )),
            Some(0.4),
        )
}

fn swap(termination: Date, rate: f64) -> AnyInstrument {
    swap_builder_on_index(reference(), termination, "USD-SOFR")
        .expect("registered")
        .with_notional(10_000_000.0)
        .with_fixed_rate(rate)
        .build()
        .expect("well specified")
}

fn book() -> Book {
    Book::new()
        .with(Trade::new("RATES-001", swap(d(2031, 1, 1), 0.032), 1.0))
        .with(Trade::new("RATES-002", swap(d(2029, 1, 1), 0.030), -1.0))
        .with(Trade::new(
            "CREDIT-001",
            AnyInstrument::Cds(
                CreditDefaultSwap::standard(
                    &cds_standard(),
                    reference(),
                    "ACME",
                    usd(),
                    5,
                    10_000_000.0,
                )
                .with_coupon(0.01)
                .build()
                .expect("a standard contract"),
            ),
            1.0,
        ))
}

#[test]
fn the_books_report_is_the_free_report_on_a_caller_tape() {
    let measures = [
        Measure::Npv,
        Measure::delta(RiskAxis::Rate),
        Measure::delta(RiskAxis::Credit),
        Measure::delta(RiskAxis::Fx),
    ];
    let (book, m) = (book(), market());
    let mut tape = Tape::<f64>::empty();
    let with_tape: Vec<Row> = report(&book, &m, &mut tape, &measures).expect("reports");
    let warm = book.report_on(&m, &measures).expect("reports");
    assert_eq!(warm, with_tape);
    // Twice on the same thread: the warm tape is reused, the rows identical.
    assert_eq!(book.report_on(&m, &measures).expect("reports"), warm);
    let (npv, _) = book.risk_on(&m).expect("risks");
    assert_eq!(warm[0].value, npv);
    assert_eq!(warm[3].value, 0.0, "a USD book has no FX delta");
}

#[test]
fn a_product_lens_resolves_from_a_runtime_name() {
    let book = book();
    let cds = Lens::product("CreditDefaultSwap").expect("a product");
    assert_eq!(cds, Lens::Product(helixrs::ProductKind::Cds));
    assert_eq!(book.through(&cds).len(), 1);
    assert_eq!(book.through(&cds.clone().excluding()).len(), 2);
    assert_eq!(Lens::product("Swaption"), None);
    for name in AnyInstrument::PRODUCT_NAMES {
        assert!(Lens::product(name).is_some(), "{name}");
    }
    // The loop above walks `PRODUCT_NAMES` and resolves through `PRODUCT_NAMES`,
    // so on its own it cannot fail. What it has to be paired with is the other
    // direction: a name an arm actually returns must resolve.
    for trade in book.trades() {
        let name = trade.instrument.product_name();
        assert!(
            Lens::product(name).is_some(),
            "{name} is a name an arm returns but no lens resolves",
        );
    }
}

/// The two statements of the product list agree, and adding a product is a
/// deliberate act rather than a silent one.
///
/// The match the compiler checks and the constant it does not are generated
/// from one list, so a product cannot be priceable but unnameable. This pins
/// the count so an added arm has to come past a reviewer, and rejects a name
/// entered twice.
#[test]
fn the_product_list_is_stated_once() {
    let names = AnyInstrument::PRODUCT_NAMES;
    assert_eq!(names.len(), 59, "a product was added or removed");
    let mut sorted = names.to_vec();
    sorted.sort_unstable();
    let before = sorted.len();
    sorted.dedup();
    assert_eq!(before, sorted.len(), "a product name is spelled twice");
    assert!(
        names.iter().all(|n| !n.is_empty()),
        "a product name is empty",
    );
}

#[test]
fn a_measure_spells_itself_once() {
    for measure in [
        Measure::Npv,
        Measure::delta(RiskAxis::Rate),
        Measure::delta(RiskAxis::FxVol),
    ] {
        let spelled = measure.to_string();
        assert_eq!(spelled.parse::<Measure>().expect("round trips"), measure);
    }
    assert_eq!(
        "delta:security_spread".parse::<Measure>().expect("parses"),
        Measure::delta(RiskAxis::SecuritySpread)
    );
    assert_eq!(Measure::Npv.to_string(), "npv");
    let err = "gamma:rate".parse::<Measure>().expect_err("not a measure");
    assert!(err.to_string().contains("delta:<axis>"), "{err}");
    assert!("delta:vega".parse::<Measure>().is_err());
}

/// A book that cannot be valued names the trade that failed, and the refusal
/// underneath is still the one the pricer raised.
#[test]
fn a_books_refusal_names_the_trade() {
    let curve = Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(reference(), &[(d(2036, 1, 1), 0.70)])
            .expect("well formed"),
    ));
    // Discounting only: no SOFR projection for the swaps.
    let bare =
        MarketContext::new(reference()).with_discount(CollateralSpec::Currency(usd()), curve);
    let book = Book::new().with(Trade::new("SWAP-001", swap(d(2031, 1, 1), 0.03), 1.0));

    let err = book
        .npv_with(&bare.view(&bare.lift::<f64>()).expect("a view"))
        .expect_err("no projection");
    assert_eq!(err.trade(), Some("SWAP-001"));
    match err.root() {
        helixrs::PricingError::MissingCurve { key, .. } => {
            assert!(key.contains("USD-SOFR"), "{key}");
        }
        other => panic!("unexpected root {other:?}"),
    }
    assert!(err.to_string().starts_with("trade SWAP-001: "), "{err}");

    // A risk pass reports the same trade.
    let risk = book.risk_on(&bare).expect_err("no projection");
    match risk {
        helixrs::RiskError::Pricing(p) => assert_eq!(p.trade(), Some("SWAP-001")),
        other => panic!("unexpected {other:?}"),
    }
}

/// `&`, `|` and `!` on a lens are its `and`, `or` and `excluding`.
#[test]
fn lens_operators_are_the_named_combinators() {
    use helixrs::Lens;
    let (usd, desk) = (
        Lens::Currency(helixrs::Currency::USD),
        Lens::IdPrefix("UST".to_owned()),
    );
    assert_eq!(usd.clone() & desk.clone(), usd.clone().and(desk.clone()));
    assert_eq!(usd.clone() | desk.clone(), usd.clone().or(desk.clone()));
    assert_eq!(!usd.clone(), usd.clone().excluding());
    assert_eq!(
        !(usd.clone() & desk.clone()) | Lens::All,
        usd.and(desk).excluding().or(Lens::All)
    );
}

/// A scenario builder takes what converts into a selector: the typed key
/// gives the leg the stated selector gives, and a spelling is parsed first.
#[test]
fn scenario_builders_take_what_converts_into_a_selector() {
    use helixrs::{CurveId, RiskAxis, Scenario, Selector};
    let curve = CurveId::Projection("USD-SOFR".to_owned());
    assert_eq!(
        Scenario::new("x").shift(RiskAxis::Rate, 1e-4),
        Scenario::new("x").shift(Selector::Axis(RiskAxis::Rate), 1e-4)
    );
    assert_eq!(
        Scenario::new("x").slope(curve.clone(), 0.0, 1e-4, 5.0),
        Scenario::new("x").slope(Selector::Curve(curve.clone()), 0.0, 1e-4, 5.0)
    );
    let parsed = Selector::try_from("projection(USD-SOFR)").expect("a selector");
    assert_eq!(parsed, Selector::Curve(curve));
    assert_eq!(
        Scenario::parallel("x", 1e-4),
        Scenario::new("x").shift(RiskAxis::Rate, 1e-4)
    );
    assert!(Selector::try_from("no such selector").is_err());
}

/// `Book::risk_frame` is `Book::risk` with the market it read, owned: the
/// same value, the same vector, and readings through its frame that match a
/// frame borrowed by hand.
#[test]
fn the_books_risk_frame_owns_the_pass() {
    use helixrs::{Aggregation, Basis, RiskFrame, Scale};
    let market = market();
    let book = book().attach_market(market);
    let (npv, risk) = book.risk(None).expect("risks");
    let owned = book.risk_frame(None).expect("risks");
    assert_eq!(owned.npv().to_bits(), npv.to_bits());
    assert_eq!(owned.risk(), &risk);

    let by_hand = RiskFrame::new(&risk, npv, owned.market());
    let read = |frame: RiskFrame<'_>| {
        frame
            .read(RiskAxis::Rate, Basis::Zero, Aggregation::Total, Scale::Unit)
            .expect("reads")
    };
    assert_eq!(read(owned.frame()), read(by_hand));

    // A book with no market has nothing to frame, and says so.
    assert!(self::book().risk_frame(None).is_err());
    let (risk_back, npv_back, _) = owned.into_parts();
    assert_eq!((risk_back, npv_back.to_bits()), (risk, npv.to_bits()));
}
