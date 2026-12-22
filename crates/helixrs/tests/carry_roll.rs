//! A book's carry and roll to a horizon, on today's market alone: cash paid
//! in the window, carry with forwards realised, roll on a static curve.
//!
//! Every market here is built from a quote sheet, so none has a data source:
//! the sheet is what the static curve rebuilds at the horizon.

use crate::common::d;

use helixrs::{
    AnyInstrument, Book, BookPnlError, CarryRollLeg, CollateralSpec, Horizon, MarketContext,
    QuoteSheet, Side, Termination, Trade, template,
};
use jiff::civil::Date;

fn today() -> Date {
    d(2026, 11, 20)
}

fn usd() -> CollateralSpec {
    CollateralSpec::Currency("USD".parse().unwrap())
}

/// Illustrative SOFR OIS par rates, made up for the test.
fn sheet(rates: [f64; 6]) -> QuoteSheet {
    let tenors = ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"];
    QuoteSheet::from_rows(
        tenors
            .iter()
            .zip(rates)
            .map(|(t, r)| ("USD-SOFR-OIS", *t, r)),
    )
    .unwrap()
}

fn upward() -> MarketContext {
    MarketContext::new(today())
        .with_recipe_quotes(
            usd(),
            &sheet([0.0372, 0.0362, 0.0361, 0.0368, 0.0389, 0.0405]),
        )
        .unwrap()
}

fn flat() -> MarketContext {
    MarketContext::new(today())
        .with_recipe_quotes(usd(), &sheet([0.04; 6]))
        .unwrap()
}

fn swap_at_par(market: &MarketContext, tenor: &str, side: Side) -> AnyInstrument {
    template("USD-SOFR-OIS")
        .unwrap()
        .swap(today())
        .unwrap()
        .with_maturity(tenor.parse::<Termination>().unwrap())
        .unwrap()
        .with_notional(100_000_000.0)
        .with_side(side)
        .at_par(market)
        .unwrap()
}

fn book(market: MarketContext, trades: Vec<(&str, AnyInstrument)>) -> Book {
    trades
        .into_iter()
        .fold(Book::new(), |b, (id, i)| b.with(Trade::new(id, i, 1.0)))
        .attach_market(market)
}

fn three_months() -> Horizon {
    "3M".parse().unwrap()
}

#[test]
fn a_tenor_horizon_is_read_from_the_market_date_and_the_legs_sum() {
    let m = upward();
    let fwd = swap_at_par(&m, "5Y5Y", Side::Receiver);
    let report = book(m, vec![("REC-5Y5Y", fwd)])
        .carry_roll(three_months(), 0.0015)
        .unwrap();
    assert_eq!(report.horizon, d(2027, 2, 20));
    let labels: Vec<&str> = report.legs.iter().map(|(l, _)| l.label()).collect();
    assert_eq!(labels, ["cash", "carry", "roll", "total"]);
    let sum = report.amount(CarryRollLeg::Cash)
        + report.amount(CarryRollLeg::Carry)
        + report.amount(CarryRollLeg::Roll);
    assert!((report.amount(CarryRollLeg::Total) - sum).abs() < 1e-9);
    assert!(report.assumed.is_empty(), "a swap book assumes no repo");
}

#[test]
fn a_horizon_not_after_the_market_date_is_refused_naming_both() {
    let m = upward();
    let fwd = swap_at_par(&m, "5Y5Y", Side::Receiver);
    let err = book(m, vec![("REC", fwd)])
        .carry_roll(Horizon::Date(today()), 0.0015)
        .unwrap_err();
    assert!(matches!(err, BookPnlError::HorizonNotAfter { .. }), "{err}");
    let text = err.to_string();
    assert!(text.contains("2026-11-20"), "{text}");
}

#[test]
fn a_forward_starter_at_par_carries_nothing_and_pays_no_cash() {
    let m = upward();
    let fwd = swap_at_par(&m, "5Y5Y", Side::Receiver);
    let report = book(m, vec![("REC-5Y5Y", fwd)])
        .carry_roll(three_months(), 0.0015)
        .unwrap();
    assert_eq!(report.amount(CarryRollLeg::Cash), 0.0);
    let carry_bp = report.bp(CarryRollLeg::Carry).unwrap();
    assert!(carry_bp.abs() < 0.01, "par rate unchanged: {carry_bp} bp");
}

#[test]
fn a_flat_curve_rolls_nothing() {
    let m = flat();
    let fwd = swap_at_par(&m, "5Y5Y", Side::Receiver);
    let report = book(m, vec![("REC-5Y5Y", fwd)])
        .carry_roll(three_months(), 0.0015)
        .unwrap();
    let roll_bp = report.bp(CarryRollLeg::Roll).unwrap();
    assert!(roll_bp.abs() < 0.01, "{roll_bp} bp");
}

#[test]
fn an_upward_curve_rolls_a_receiver_positive() {
    let m = upward();
    let fwd = swap_at_par(&m, "5Y5Y", Side::Receiver);
    let report = book(m, vec![("REC-5Y5Y", fwd)])
        .carry_roll(three_months(), 0.0015)
        .unwrap();
    assert!(report.amount(CarryRollLeg::Roll) > 0.0, "{report:?}");
    let dv01 = report.dv01.abs();
    assert!(dv01 > 0.0);
    let bp = report.bp(CarryRollLeg::Roll).unwrap();
    assert!((bp - report.amount(CarryRollLeg::Roll) / dv01).abs() < 1e-12);
}

#[test]
fn a_spot_swap_pays_its_coupon_inside_the_window() {
    let m = upward();
    // Annual coupons: carried 13 months, the first one pays inside.
    let spot = swap_at_par(&m, "2Y", Side::Receiver);
    let report = book(m, vec![("REC-2Y", spot)])
        .carry_roll(Horizon::Date(d(2027, 12, 31)), 0.0015)
        .unwrap();
    assert!(report.amount(CarryRollLeg::Cash) != 0.0, "{report:?}");
}

#[test]
fn a_market_with_no_quotes_has_nothing_to_roll() {
    let m = upward();
    let fwd = swap_at_par(&m, "5Y5Y", Side::Receiver);
    let curve = m.curve(&helixrs::CurveId::Discount(usd())).unwrap().clone();
    let hand_built = MarketContext::new(today()).with_discount(usd(), curve.0);
    let err = book(hand_built, vec![("REC", fwd)])
        .carry_roll(three_months(), 0.0015)
        .unwrap_err();
    assert!(matches!(err, BookPnlError::NothingToRoll { .. }), "{err}");
    assert!(err.to_string().contains("with_recipe_quotes"), "{err}");
}

#[test]
fn a_quote_sheet_market_keeps_its_sheet() {
    let fetched = upward().fetched().cloned().expect("the sheet is held");
    assert_eq!(fetched.strips.len(), 1);
    assert_eq!(fetched.strips[0].template, "USD-SOFR-OIS");
    assert_eq!(fetched.strips[0].entries.len(), 6);
}

#[test]
fn by_trade_the_values_sum_to_the_book() {
    let m = upward();
    let payer = swap_at_par(&m, "2Y2Y", Side::Payer);
    let receiver = swap_at_par(&m, "5Y", Side::Receiver);
    let b = book(m, vec![("PAY-2Y2Y", payer), ("RCV-5Y", receiver)]);
    let whole = b.carry_roll(three_months(), 0.0015).unwrap();
    let parts = b.carry_roll_by_trade(three_months(), 0.0015).unwrap();
    let (
        Some(helixrs::Column::Text(ids)),
        Some(helixrs::Column::Text(legs)),
        Some(helixrs::Column::Number(values)),
    ) = (
        parts.column("trade"),
        parts.column("leg"),
        parts.column("value"),
    )
    else {
        panic!("trade, leg and value columns")
    };
    assert_eq!(ids.len(), 8, "four rows per trade");
    assert_eq!(&ids[..1], ["PAY-2Y2Y"]);
    assert_eq!(&ids[4..5], ["RCV-5Y"]);
    for leg in [
        CarryRollLeg::Cash,
        CarryRollLeg::Carry,
        CarryRollLeg::Roll,
        CarryRollLeg::Total,
    ] {
        let sum: f64 = legs
            .iter()
            .zip(values)
            .filter(|(l, _)| l.as_str() == leg.label())
            .map(|(_, v)| v)
            .sum();
        assert!((sum - whole.amount(leg)).abs() < 1e-6, "{leg:?}");
    }
}

#[test]
fn a_book_with_no_rate_risk_reports_no_bp() {
    let report = Book::new()
        .attach_market(upward())
        .carry_roll(three_months(), 0.0015)
        .unwrap();
    assert_eq!(report.dv01, 0.0);
    for (leg, _) in &report.legs {
        assert_eq!(report.bp(*leg), None);
    }
    let records = report.records();
    let Some(helixrs::Column::Number(bp)) = records.column("bp") else {
        panic!("a bp column")
    };
    assert!(bp.iter().all(|b| b.is_nan()), "empty, not infinite");
}

#[test]
fn a_swaptions_vols_are_held_and_listed() {
    use helixrs::statics::conventions::Side;
    use helixrs::{EuropeanSwaption, RateVolSurface, SwaptionUnderlying, VolConvention};
    let usd_ccy = "USD".parse().unwrap();
    let vols = RateVolSurface::new(
        vec![1.0, 5.0],
        vec![2.0, 10.0],
        &[vec![0.0100, 0.0110], vec![0.0105, 0.0115]],
        VolConvention::Normal,
    )
    .unwrap();
    let m = upward().with_swaption_vols(usd_ccy, vols);
    let underlying = match template("USD-SOFR-OIS")
        .unwrap()
        .swap(d(2027, 11, 22))
        .unwrap()
        .with_maturity("5Y".parse::<Termination>().unwrap())
        .unwrap()
        .with_notional(10_000_000.0)
        .with_side(Side::Payer)
        .with_fixed_rate(0.038)
        .build()
        .unwrap()
    {
        AnyInstrument::Ois(s) => SwaptionUnderlying::Ois(s),
        other => panic!("an OIS, not {}", other.product_name()),
    };
    let option = EuropeanSwaption::new(underlying, d(2027, 11, 20), 0.038, Side::Payer).unwrap();
    let report = book(
        m,
        vec![(
            "PAYER-1Y5Y",
            AnyInstrument::EuropeanSwaption(Box::new(option)),
        )],
    )
    .carry_roll(three_months(), 0.0015)
    .unwrap();
    assert!(
        report.held.iter().any(|h| h.contains("USD")),
        "the swaption vols are listed as held: {:?}",
        report.held
    );
}

// --- Sizing a position to a DV01 ------------------------------------------------------

fn bond() -> AnyInstrument {
    helixrs::FixedRateBond::bullet(
        "USD".parse().unwrap(),
        d(2025, 5, 15),
        d(2035, 5, 15),
        0.04,
        helixrs::Frequency::SemiAnnual,
        helixrs::DayCountFraction::ActActIcma,
        100.0,
    )
    .unwrap()
    .instrument()
}

fn dv01_of(book: &Book) -> f64 {
    let market = book.market_context().unwrap().clone();
    book.report_on(&market, &[helixrs::presets::DV01])
        .unwrap()
        .iter()
        .map(|r| r.value)
        .sum()
}

#[test]
fn a_forward_swap_is_sized_to_ten_thousand_of_dv01() {
    let m = upward();
    let fwd = swap_at_par(&m, "5Y5Y", Side::Receiver);
    let sized = Book::new()
        .attach_market(m)
        .add_by_dv01("REC-5Y5Y", fwd, 10_000.0)
        .unwrap();
    assert!((dv01_of(&sized).abs() - 10_000.0).abs() < 0.01);
    assert!(sized.trades()[0].quantity > 0.0);
}

#[test]
fn a_long_bond_against_a_payer_nets_to_no_dv01() {
    let m = upward();
    let payer = swap_at_par(&m, "10Y", Side::Payer);
    let sized = Book::new()
        .attach_market(m)
        .add_by_dv01("BOND", bond(), 10_000.0)
        .unwrap()
        .add_by_dv01("PAY-10Y", payer, 10_000.0)
        .unwrap();
    assert!(sized.trades().iter().all(|t| t.quantity > 0.0));
    assert!(dv01_of(&sized).abs() < 0.01, "{}", dv01_of(&sized));
    let bond_only = Book::new()
        .attach_market(upward())
        .add_by_dv01("BOND", bond(), 10_000.0)
        .unwrap();
    assert!((dv01_of(&bond_only).abs() - 10_000.0).abs() < 0.01);
}

#[test]
fn a_negative_target_holds_the_instrument_short() {
    let sized = Book::new()
        .attach_market(upward())
        .add_by_dv01("SHORT", bond(), -10_000.0)
        .unwrap();
    assert!(sized.trades()[0].quantity < 0.0);
}

#[test]
fn a_target_is_refused_when_zero_without_a_market_or_without_rate_risk() {
    use helixrs::SizingError;
    let zero = Book::new()
        .attach_market(upward())
        .add_by_dv01("X", bond(), 0.0)
        .unwrap_err();
    assert!(matches!(zero, SizingError::ZeroTarget { .. }), "{zero}");
    let no_market = Book::new().add_by_dv01("X", bond(), 10_000.0).unwrap_err();
    assert!(matches!(no_market, SizingError::NoMarket), "{no_market}");
    let fee = helixrs::Fee::new("USD".parse().unwrap(), today(), 1_000.0);
    let no_risk = Book::new()
        .attach_market(upward())
        .add_by_dv01("FEE", AnyInstrument::Fee(Box::new(fee)), 10_000.0)
        .unwrap_err();
    assert!(
        matches!(no_risk, SizingError::NoRateRisk { .. }),
        "{no_risk}"
    );
    assert!(no_risk.to_string().contains("Fee"), "{no_risk}");
}

// --- A bond's funding ----------------------------------------------------------------

#[test]
fn without_a_repo_curve_a_bond_funds_at_discount_plus_the_spread() {
    let b = Book::new()
        .attach_market(upward())
        .add_by_dv01("BOND", bond(), 10_000.0)
        .unwrap();
    let default = b.carry_roll(three_months(), 0.0015).unwrap();
    assert_eq!(
        default.assumed,
        ["repo(USD) = discount(USD) + 15bp flat".to_owned()]
    );
    let wider = b.carry_roll(three_months(), 0.0025).unwrap();
    assert_eq!(
        wider.assumed,
        ["repo(USD) = discount(USD) + 25bp flat".to_owned()]
    );
    assert!(
        wider.amount(CarryRollLeg::Carry) < default.amount(CarryRollLeg::Carry),
        "dearer funding carries less"
    );
}

#[test]
fn a_held_repo_curve_funds_the_bond_and_is_not_assumed() {
    let repo = std::sync::Arc::new(helixrs::Curve::Piecewise(
        helixrs::PiecewiseDiscount::from_discount_factors(
            today(),
            &[(d(2027, 11, 20), 0.96), (d(2036, 11, 20), 0.70)],
        )
        .unwrap(),
    ));
    let m = upward().with_repo_curve("USD", repo);
    let b = Book::new()
        .attach_market(m)
        .add_by_dv01("BOND", bond(), 10_000.0)
        .unwrap();
    let report = b.carry_roll(three_months(), 0.0015).unwrap();
    assert!(report.assumed.is_empty(), "{:?}", report.assumed);
}

#[test]
fn a_bond_carries_its_yield_over_its_funding() {
    let b = Book::new()
        .attach_market(upward())
        .add_by_dv01("BOND", bond(), 10_000.0)
        .unwrap();
    // Ten-year yield near 3.9% against three-month funding near 3.7%: a
    // positive pickup with no repo spread, a negative one at 100bp.
    let cheap = b.carry_roll(three_months(), 0.0).unwrap();
    let income = cheap.amount(CarryRollLeg::Cash) + cheap.amount(CarryRollLeg::Carry);
    assert!(income > 0.0, "{cheap:?}");
    let dear = b.carry_roll(three_months(), 0.01).unwrap();
    let income = dear.amount(CarryRollLeg::Cash) + dear.amount(CarryRollLeg::Carry);
    assert!(income < 0.0, "{dear:?}");
    let total = cheap.amount(CarryRollLeg::Total);
    let sum = cheap.amount(CarryRollLeg::Cash)
        + cheap.amount(CarryRollLeg::Carry)
        + cheap.amount(CarryRollLeg::Roll);
    assert!((total - sum).abs() < 1e-9);
}

// --- A bond trading ex-dividend ------------------------------------------------------

/// A 4% semi-annual bullet of a million face maturing on `maturity`, with
/// and without the South African rule: ex-dividend ten calendar days before
/// each coupon.
fn bullet_maturing(maturity: Date, ex_dividend: bool) -> AnyInstrument {
    use helixrs::statics::conventions::DayType;
    use helixrs::statics::securities::ExDivRule;
    let issued = maturity.with().year(maturity.year() - 20).build().unwrap();
    let bond = helixrs::FixedRateBond::bullet(
        "USD".parse().unwrap(),
        issued,
        maturity,
        0.04,
        helixrs::Frequency::SemiAnnual,
        helixrs::DayCountFraction::ActActIcma,
        1_000_000.0,
    )
    .unwrap();
    if ex_dividend {
        bond.with_ex_div(ExDivRule {
            days: 10,
            day_type: DayType::Calendar,
        })
        .instrument()
    } else {
        bond.instrument()
    }
}

fn legs_to(instrument: AnyInstrument, horizon: Horizon) -> [f64; 4] {
    let report = book(upward(), vec![("BOND", instrument)])
        .carry_roll(horizon, 0.0015)
        .unwrap();
    [
        CarryRollLeg::Cash,
        CarryRollLeg::Carry,
        CarryRollLeg::Roll,
        CarryRollLeg::Total,
    ]
    .map(|leg| report.amount(leg))
}

/// The coupon of 15 January 2027 pays inside the three months, and neither
/// end of the window is ex-dividend: the rule changes nothing, so the bond
/// is paid its coupon as the same bond without the rule is.
#[test]
fn an_ex_dividend_bond_is_paid_the_coupon_inside_the_window() {
    let with_rule = legs_to(bullet_maturing(d(2037, 1, 15), true), three_months());
    let without = legs_to(bullet_maturing(d(2037, 1, 15), false), three_months());
    assert!((with_rule[0] - 20_000.0).abs() < 1e-6, "{with_rule:?}");
    for (a, b) in with_rule.iter().zip(without) {
        assert!((a - b).abs() < 1e-6, "{with_rule:?} against {without:?}");
    }
}

/// On 10 January the bond has gone ex the coupon of the 15th: its value
/// there no longer holds it, and the holder since November is still owed
/// it. The coupon is cash, and the total is the cum-dividend bond's to
/// within the five days the coupon is still to wait.
#[test]
fn a_coupon_gone_ex_by_the_horizon_is_still_the_holders() {
    let horizon = || Horizon::Date(d(2027, 1, 10));
    let with_rule = legs_to(bullet_maturing(d(2037, 1, 15), true), horizon());
    let without = legs_to(bullet_maturing(d(2037, 1, 15), false), horizon());
    assert!((with_rule[0] - 20_000.0).abs() < 1e-6, "{with_rule:?}");
    assert_eq!(without[0], 0.0, "not yet paid: {without:?}");
    assert!(
        (with_rule[3] - without[3]).abs() < 20.0,
        "{with_rule:?} against {without:?}"
    );
}

/// Bought on 20 November, past the ex-dividend date of the coupon of the
/// 25th, the bond is worth nothing of that coupon and is paid nothing of it.
#[test]
fn a_coupon_forgone_at_the_start_is_not_paid() {
    let with_rule = legs_to(bullet_maturing(d(2036, 11, 25), true), three_months());
    let without = legs_to(bullet_maturing(d(2036, 11, 25), false), three_months());
    assert_eq!(with_rule[0], 0.0, "{with_rule:?}");
    assert!((without[0] - 20_000.0).abs() < 1e-6, "{without:?}");
}

/// A futures contract whose window starts before the horizon reads SOFR prints
/// in between when the static curve is rebuilt there: they are taken at
/// today's forecast, as the book's own prints are.
#[test]
fn a_contract_started_by_the_horizon_rolls_on_forecast_prints() {
    let as_of = d(2026, 12, 20);
    // Illustrative quotes, made up for the test.
    let sheet = QuoteSheet::from_rows([
        ("USD-SOFR-DEPO", "1D", 0.0395),
        ("USD-SOFR-3M-FUT", "MAR27", 96.225),
        ("USD-SOFR-3M-FUT", "JUN27", 96.310),
        ("USD-SOFR-OIS", "2Y", 0.03745),
        ("USD-SOFR-OIS", "5Y", 0.03768),
        ("USD-SOFR-OIS", "10Y", 0.03951),
        ("USD-SOFR-OIS", "30Y", 0.04052),
    ])
    .unwrap();
    let m = MarketContext::new(as_of)
        .with_recipe_quotes(usd(), &sheet)
        .unwrap();
    let fwd = template("USD-SOFR-OIS")
        .unwrap()
        .swap(as_of)
        .unwrap()
        .with_maturity("5Y5Y".parse::<Termination>().unwrap())
        .unwrap()
        .at_par(&m)
        .unwrap();
    let report = Book::new()
        .attach_market(m)
        .add_by_dv01("REC-5Y5Y", fwd, 10_000.0)
        .unwrap()
        .carry_roll(three_months(), 0.0015)
        .expect("the MAR27 contract, started on 17 March, rolls on forecast prints");
    assert_eq!(report.horizon, d(2027, 3, 20));
}

// --- Cash from products whose value is not their cashflow table ------------------

/// What `product` returns over three months, cash and in total.
fn cash_and_total(product: AnyInstrument) -> (f64, f64) {
    let report = book(flat(), vec![("T", product)])
        .carry_roll(three_months(), 0.0)
        .unwrap();
    (
        report.amount(CarryRollLeg::Cash),
        report.amount(CarryRollLeg::Total),
    )
}

/// A right nobody would use changes neither what a bond pays nor, by more
/// than the lattice's own error, what it returns.
#[test]
fn a_call_schedule_does_not_lose_the_coupon() {
    let bullet = || {
        helixrs::FixedRateBond::bullet(
            "USD".parse().unwrap(),
            d(2025, 12, 15),
            d(2030, 12, 15),
            0.05,
            helixrs::Frequency::SemiAnnual,
            helixrs::DayCountFraction::ActActIcma,
            1_000_000.0,
        )
        .unwrap()
    };
    let (coupon, plain) = cash_and_total(bullet().instrument());
    assert!((coupon - 25_000.0).abs() < 1e-6, "{coupon}");
    let unused = helixrs::CallableBond::new(
        bullet(),
        vec![helixrs::Callability::call(d(2029, 12, 15), 1_000.0)],
    );
    let market = flat()
        .with_pinned_input(
            helixrs::hull_white_mean_reversion_label("USD".parse().unwrap()),
            0.03,
        )
        .with_pinned_input(
            helixrs::hull_white_sigma_label("USD".parse().unwrap()),
            0.005,
        );
    let report = book(
        market,
        vec![("CALL", AnyInstrument::Callable(Box::new(unused)))],
    )
    .carry_roll(three_months(), 0.0)
    .unwrap();
    assert!((report.amount(CarryRollLeg::Cash) - coupon).abs() < 1e-6);
    assert!(
        (report.amount(CarryRollLeg::Total) - plain).abs() < 50.0,
        "{report:?} against {plain}"
    );
}

// --- Inputs pinned by hand ---------------------------------------------------------

/// Flat USD and EUR curves with the spot pinned by hand, where `spot` says so.
fn two_currencies(spot: Option<f64>) -> MarketContext {
    let euro = QuoteSheet::from_rows(
        ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"].map(|t| ("EUR-ESTR-OIS", t, 0.02)),
    )
    .unwrap();
    let market = flat()
        .with_recipe_quotes(CollateralSpec::Currency("EUR".parse().unwrap()), &euro)
        .unwrap();
    match spot {
        Some(rate) => market.with_fx_rates(
            helixrs::FxRates::from_quotes(&[("EUR/USD".parse().unwrap(), rate)]).unwrap(),
        ),
        None => market,
    }
}

fn euro_forward() -> AnyInstrument {
    AnyInstrument::FxForward(helixrs::FxForward::new(
        "EUR".parse().unwrap(),
        "USD".parse().unwrap(),
        1_000_000.0,
        1.10,
        d(2028, 1, 14),
    ))
}

/// A hand-pinned spot is held and listed. On flat curves, held at one spot,
/// a forward accrues and has nothing to roll down.
#[test]
fn a_hand_pinned_spot_is_held_and_listed() {
    let report = book(two_currencies(Some(1.16)), vec![("FWD", euro_forward())])
        .carry_roll(three_months(), 0.0)
        .unwrap();
    assert!(
        report.held.contains(&"fx(EUR/USD)".to_owned()),
        "{:?}",
        report.held
    );
    assert_eq!(report.amount(CarryRollLeg::Cash), 0.0);
    // The rate gap on 1.16m for three months, about 5,700, earned long the
    // lower-yielding currency.
    let carry = report.amount(CarryRollLeg::Carry);
    assert!((-6_500.0..-4_500.0).contains(&carry), "{carry}");
    assert!(
        report.amount(CarryRollLeg::Roll).abs() < 25.0,
        "{:?}",
        report.legs
    );
}

/// A spot nothing holds is still refused.
#[test]
fn a_spot_no_one_pinned_is_still_missing() {
    let refused = book(two_currencies(None), vec![("FWD", euro_forward())])
        .carry_roll(three_months(), 0.0)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("EUR"), "{refused}");
}
