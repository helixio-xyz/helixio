//! The library assembled: build products, book them, value and risk them.
//!
//! Exercise valuation, risk attribution and mode agreement on a book built
//! through the public builders. The type annotations also check at compile
//! time that the book and builders are independent of the scalar type.

use crate::common::credit::cid;
use crate::common::{d, usd};
use helixrs::cashflows::legs::PaymentRule;
use helixrs::{AnyCoupon, AnyInstrument};
use helixrs::{
    Book, BusinessDayConvention, CollateralSpec, Curve, CurveId, DayCountFraction, Lens,
    MarketContext, MarketView, Measure, Period, PeriodUnit, PiecewiseDiscount, PricingView,
    ProductBuilder, ProductFamily, RiskAxis, RollConvention, Scalar, Scenario, Selector, Shift,
    StubPeriodType, Survival, Trade, market_data_needs, npv_under, report,
};
use jiff::civil::Date;

use helixrs::curves::survival::IsdaSurvival;

use helixrs::products::ScheduleConventions;

use helixrs::statics::calendars::center;

use helixrs::qad::{Adjoint, FirstOrderForward, SecondOrderForward, Tape};
use std::sync::Arc;

fn reference() -> Date {
    d(2026, 1, 1)
}
const IDX: &str = "USD-SOFR";
const ENTITY: &str = "ACME";

fn annual() -> ScheduleConventions {
    ScheduleConventions {
        frequency: Period::new(1, PeriodUnit::Year),
        calendar: center("USNY"),
        business_day: BusinessDayConvention::ModifiedFollowing,
        roll: RollConvention::Unadjusted,
        stub: StubPeriodType::ShortInitial,
    }
}

fn builder(family: ProductFamily, years: i32) -> ProductBuilder {
    ProductBuilder::new(family, usd(), reference(), d(2026 + years, 1, 1), annual())
        .with_notional(10_000_000.0)
        .with_day_count(DayCountFraction::Act360)
        .with_payment(PaymentRule::none())
}

/// A book assembled entirely through the builder.
fn assembled_book() -> Book {
    let swap = builder(ProductFamily::VanillaSwap, 5)
        .with_fixed_rate(0.0320)
        .with_index(IDX)
        .build()
        .expect("well specified");
    let ois = builder(ProductFamily::OvernightIndexedSwap, 3)
        .with_fixed_rate(0.0345)
        .with_index(IDX)
        .with_side(helixrs::Side::Payer)
        .build()
        .expect("well specified");
    let cds = builder(ProductFamily::CreditDefaultSwap, 5)
        .with_fixed_rate(0.0100)
        .with_reference(cid(ENTITY))
        .with_recovery(0.40)
        .build()
        .expect("well specified");

    Book::new()
        .with(Trade::new("RATES-001", swap, 1.0))
        .with(Trade::new("RATES-002", ois, 2.0))
        .with(Trade::new("CREDIT-001", cds, 1.0))
}

fn market() -> MarketContext {
    let curve = Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            reference(),
            &[
                (d(2027, 1, 1), 0.9700),
                (d(2029, 1, 1), 0.9000),
                (d(2031, 1, 1), 0.8400),
                (d(2036, 1, 1), 0.7000),
            ],
        )
        .expect("well formed"),
    ));
    let survival = Arc::new(Survival::Isda(
        IsdaSurvival::new(
            reference(),
            &[(d(2029, 1, 1), 0.0120), (d(2036, 1, 1), 0.0190)],
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    ));
    MarketContext::new(reference())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&curve))
        .with_projection(IDX, curve)
        .with_credit_curve(cid(ENTITY), survival, Some(0.40))
}

/// The containers and the builder take no scalar type
/// parameter.
///
/// Asserted by construction: one `Book` value is bound, then valued at three
/// modes through the same binding. If `Book` were `Book<R>` this could not
/// compile, because the three calls would need three different books.
#[test]
fn the_assembled_layers_take_no_scalar_type_parameter() {
    let book = assembled_book();
    let m = market();

    // One book. Three modes. The mode appears only at the call.
    #[allow(clippy::items_after_statements)]
    fn valued<R: Scalar>(book: &Book, m: &MarketContext) -> R {
        let lifted = m.lift::<R>();
        let view: MarketView<'_, R> = m.view(&lifted).expect("its own layout");
        book.npv_with(&view).expect("prices")
    }
    let passive: f64 = valued::<f64>(&book, &m);
    let forward1 = valued::<FirstOrderForward<f64>>(&book, &m).value();
    let forward2 = valued::<SecondOrderForward<f64>>(&book, &m).value();
    assert_eq!(passive, forward1);
    assert_eq!(passive, forward2);

    // And the builder itself: one builder value, one product, no mode anywhere.
    let b = builder(ProductFamily::VanillaSwap, 5)
        .with_fixed_rate(0.03)
        .with_index(IDX);
    let first = b.build().expect("well specified");
    let second = b.build().expect("well specified");
    assert_eq!(first, second, "building twice gave two different products");
}

/// What the product needs is derived from the product.
#[test]
fn market_data_needs_come_from_the_assembled_product() {
    let swap = builder(ProductFamily::VanillaSwap, 5)
        .with_fixed_rate(0.03)
        .with_index(IDX)
        .build()
        .expect("well specified");
    let needs = market_data_needs(&swap).expect("declares");
    assert_eq!(needs.projection, Some(IDX));
    assert_eq!(*needs.discount, CollateralSpec::Currency(usd()));
    assert!(needs.credit_entity.is_none());

    let cds = builder(ProductFamily::CreditDefaultSwap, 5)
        .with_fixed_rate(0.01)
        .with_reference(cid(ENTITY))
        .build()
        .expect("well specified");
    let needs = market_data_needs(&cds).expect("declares");
    assert_eq!(needs.credit_entity, Some(&cid(ENTITY)));
    // No fixed recovery was given, so the trade needs the market's — derived,
    // not declared.
    assert!(needs.needs_market_recovery);
}

/// The builder's CDS carries the standard premium leg — the one
/// `CreditDefaultSwap::standard_on` builds: the final period accrues one day
/// more than the plain fraction and pays on the rolled maturity, and the
/// upfront settles three business days after the trade. A plain fixed leg
/// here would price the same trade differently by the path it came in on.
#[test]
fn the_builder_builds_the_standard_premium_leg() {
    let AnyInstrument::Cds(cds) = builder(ProductFamily::CreditDefaultSwap, 5)
        .with_fixed_rate(0.0100)
        .with_reference(cid(ENTITY))
        .build()
        .expect("well specified")
    else {
        panic!("a CDS")
    };
    let coupons = cds.premium.coupons();
    let AnyCoupon::Fixed(last) = coupons.last().expect("a coupon") else {
        panic!("a fixed coupon")
    };
    let plain = DayCountFraction::Act360.year_fraction(last.accrual_start, last.accrual_end);
    assert_eq!(last.accrual, plain + 1.0 / 360.0);
    // 1 January 2031 is New Year's Day, so the schedule's own adjustment
    // already moved the maturity to the Thursday; the payment stays on it.
    assert_eq!(last.accrual_end, d(2031, 1, 2));
    assert_eq!(last.payment_date, d(2031, 1, 2));
    // Every earlier coupon accrues the plain fraction.
    for coupon in &coupons[..coupons.len() - 1] {
        let AnyCoupon::Fixed(c) = coupon else {
            panic!("a fixed coupon")
        };
        assert_eq!(
            c.accrual,
            DayCountFraction::Act360.year_fraction(c.accrual_start, c.accrual_end)
        );
    }
    // Stepped in on 1 January 2026, so traded on 31 December 2025 and
    // settled three New York business days later.
    assert_eq!(cds.cash_settlement, Some(d(2026, 1, 6)));
}

/// A product missing a term its family requires is refused, not built wrong.
#[test]
fn an_underspecified_product_is_refused() {
    assert!(
        builder(ProductFamily::VanillaSwap, 5)
            .with_fixed_rate(0.03)
            .build()
            .is_err(),
        "a swap with no index was built anyway"
    );
    assert!(
        builder(ProductFamily::CreditDefaultSwap, 5)
            .with_fixed_rate(0.01)
            .build()
            .is_err(),
        "a credit trade with no entity was built anyway"
    );
}

/// The assembled book values identically in every mode.
#[test]
fn the_assembled_book_values_identically_in_every_mode() {
    let book = assembled_book();
    let m = market();

    let lifted = m.lift::<f64>();
    let passive: f64 = book
        .npv_with(&m.view(&lifted).expect("layout"))
        .expect("prices");

    let mut tape = Tape::<f64>::empty();
    let reverse = {
        let _rec = tape.record();
        let l = m.lift::<Adjoint<f64>>();
        book.npv_with(&m.view(&l).expect("layout"))
            .expect("prices")
            .value()
    };
    let l1 = m.lift::<FirstOrderForward<f64>>();
    let forward = book
        .npv_with(&m.view(&l1).expect("layout"))
        .expect("prices")
        .value();

    assert_eq!(passive, reverse);
    assert_eq!(passive, forward);
}

/// One pass produces the value and every axis, and each
/// axis sums only its own class.
#[test]
fn one_pass_over_the_assembled_book_produces_every_measure() {
    let book = assembled_book();
    let m = market();
    let mut tape = Tape::<f64>::empty();

    let rows = report(
        &book,
        &m,
        &mut tape,
        &[
            Measure::Npv,
            Measure::delta(RiskAxis::Rate),
            Measure::delta(RiskAxis::Credit),
            Measure::delta(RiskAxis::Fx),
        ],
    )
    .expect("values and risks");

    assert_eq!(rows.len(), 4);
    let rate = rows[1].value;
    let credit = rows[2].value;
    let fx = rows[3].value;

    assert!(rate != 0.0, "a book of swaps reported no rate delta");
    assert!(
        credit != 0.0,
        "a book holding a CDS reported no credit delta"
    );
    assert_eq!(fx, 0.0, "a book with no FX exposure reported an FX delta");
}

/// A lens partitions the book, and the parts sum to the whole.
#[test]
fn lenses_partition_the_book() {
    let book = assembled_book();
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");

    let rates = Lens::IdPrefix("RATES-".into());
    let credit = rates.clone().excluding();

    let whole: f64 = book.npv_with(&view).expect("prices");
    let a: f64 = book.through(&rates).npv_with(&view).expect("prices");
    let b: f64 = book.through(&credit).npv_with(&view).expect("prices");

    assert_eq!(book.through(&rates).len(), 2);
    assert_eq!(book.through(&credit).len(), 1);
    assert!(
        (a + b - whole).abs() < 1e-9,
        "the parts {a} + {b} do not make the whole {whole}"
    );

    // A lens asks what a trade is, so it needs no market at all.
    assert_eq!(book.through(&Lens::Currency(usd())).len(), book.len());
    assert_eq!(
        book.through(&Lens::Product(helixrs::ProductKind::Cds))
            .len(),
        1
    );
}

/// A scenario shifts the caller's lift, and the stored market is untouched — so
/// the unshocked value is unchanged afterwards.
#[test]
fn a_scenario_leaves_the_stored_market_alone() {
    let book = assembled_book();
    let m = market();

    let lifted = m.lift::<f64>();
    let before: f64 = book
        .npv_with(&m.view(&lifted).expect("layout"))
        .expect("prices");

    let shocked =
        npv_under(&book, &m, &Scenario::parallel("PARALLEL_10BP", -0.001)).expect("prices");
    assert!(shocked != before, "the scenario moved nothing");

    let lifted = m.lift::<f64>();
    let after: f64 = book
        .npv_with(&m.view(&lifted).expect("layout"))
        .expect("prices");
    assert_eq!(before, after, "the scenario mutated the stored market");
}

/// A rates scenario's value is exactly the value of moving every rate
/// curve's zero rate by the shift, by hand. The book holds a CDS and the
/// market a credit curve; neither contributes to the scenario move.
///
/// Shifting the **discount** curve's log discount factors alone would leave
/// the projection curve — the one a swap's forwards come from — untouched. On
/// this book that answers −140,131.81 where moving both curves' rates gives
/// −152,202.27.
#[test]
fn a_rates_scenario_is_the_zero_rate_move_by_hand() {
    let book = assembled_book();
    let m = market();
    let shift = 0.001;

    let shocked =
        npv_under(&book, &m, &Scenario::parallel("PARALLEL_10BP", shift)).expect("prices");

    // The same move performed by hand: rebuild both rate curves with every
    // zero rate `shift` higher — `DF(t) · exp(−shift·τ)` — and leave the
    // credit curve alone.
    let pillars = [
        (d(2027, 1, 1), 0.9700),
        (d(2029, 1, 1), 0.9000),
        (d(2031, 1, 1), 0.8400),
        (d(2036, 1, 1), 0.7000),
    ];
    let raised: Vec<(jiff::civil::Date, f64)> = pillars
        .iter()
        .map(|(date, df)| {
            let tau = DayCountFraction::Act365Fixed.year_fraction(reference(), *date);
            (*date, df * (-shift * tau).exp())
        })
        .collect();
    let by_hand_curve = Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(reference(), &raised).expect("well formed"),
    ));
    let survival = Arc::new(Survival::Isda(
        IsdaSurvival::new(
            reference(),
            &[(d(2029, 1, 1), 0.0120), (d(2036, 1, 1), 0.0190)],
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    ));
    let by_hand_market = MarketContext::new(reference())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&by_hand_curve))
        .with_projection(IDX, by_hand_curve)
        .with_credit_curve(cid(ENTITY), survival, Some(0.40));
    let lifted = by_hand_market.lift::<f64>();
    let by_hand: f64 = book
        .npv_with(&by_hand_market.view(&lifted).expect("layout"))
        .expect("prices");

    assert!(
        (shocked - by_hand).abs() < 1e-8,
        "the scenario is not the zero-rate move: {shocked} vs {by_hand}"
    );
}

/// A dated shape on a curve with no dated pillar — flat here, fitted or
/// meeting-dated alike — is laid on a tenor grid rather than dropped: a slope
/// with no tilt and a bucket over every date both move the book as the
/// parallel shift does. Neither leaves it where it was.
#[test]
fn a_dated_shape_moves_a_curve_with_no_dated_pillar() {
    let book = assembled_book();
    let curve =
        Arc::new(Curve::flat(reference(), 0.04, DayCountFraction::Act365Fixed).expect("flat"));
    let survival = Arc::new(Survival::Isda(
        IsdaSurvival::new(
            reference(),
            &[(d(2029, 1, 1), 0.0120), (d(2036, 1, 1), 0.0190)],
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    ));
    let m = MarketContext::new(reference())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&curve))
        .with_projection(IDX, curve)
        .with_credit_curve(cid(ENTITY), survival, Some(0.40));
    let rate = Selector::Axis(RiskAxis::Rate);
    let base = npv_under(&book, &m, &Scenario::new("none")).expect("prices");
    let parallel = npv_under(&book, &m, &Scenario::parallel("par", 0.001)).expect("prices") - base;
    assert!(
        parallel.abs() > 1.0,
        "the parallel shift moved nothing: {parallel}"
    );
    for (name, shape) in [
        (
            "slope",
            Shift::Slope {
                level: 0.001,
                per_year: 0.0,
                pivot_years: 5.0,
            },
        ),
        (
            "bucket",
            Shift::Bucket {
                from: reference(),
                to: d(2100, 1, 1),
                shift: 0.001,
            },
        ),
    ] {
        let moved = npv_under(&book, &m, &Scenario::new(name).with(rate.clone(), shape))
            .expect("prices")
            - base;
        assert!(
            (moved - parallel).abs() < 1e-6 * parallel.abs(),
            "{name}: {moved} vs parallel {parallel}"
        );
    }
}

/// On a Nelson-Siegel curve the rate delta is the parallel move: the level
/// `β0` alone, not every coefficient summed as if each were one, which would
/// read about 1.9× a 1bp bump on a 7Y swap.
#[test]
fn a_fitted_curves_rate_delta_is_the_parallel_bump() {
    use helixrs::curves::parametric::NelsonSiegel;
    let book = assembled_book();
    let curve = Arc::new(Curve::NelsonSiegel(
        NelsonSiegel::new(reference(), 0.03, -0.01, 0.02, 2.0).expect("well formed"),
    ));
    let survival = Arc::new(Survival::Isda(
        IsdaSurvival::new(
            reference(),
            &[(d(2029, 1, 1), 0.0120), (d(2036, 1, 1), 0.0190)],
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    ));
    let m = MarketContext::new(reference())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&curve))
        .with_projection(IDX, curve)
        .with_credit_curve(cid(ENTITY), survival, Some(0.40));
    let mut tape = Tape::<f64>::empty();
    let delta =
        report(&book, &m, &mut tape, &[Measure::delta(RiskAxis::Rate)]).expect("risks")[0].value;
    let h = 1e-4;
    let up = npv_under(&book, &m, &Scenario::parallel("up", h)).expect("prices");
    let down = npv_under(&book, &m, &Scenario::parallel("down", -h)).expect("prices");
    let bumped = (up - down) / (2.0 * h);
    assert!(
        (delta - bumped).abs() < 1e-4 * bumped.abs(),
        "delta {delta} vs bumped {bumped}"
    );
}

/// Every rate-axis row belongs to
/// a curve the book actually named.
#[test]
fn every_reported_row_belongs_to_a_curve_the_book_named() {
    let book = assembled_book();
    let m = market();
    let mut tape = Tape::<f64>::empty();
    let (_, risk) = book.risk_with(&m, &mut tape).expect("values and risks");

    assert!(
        !risk.is_empty(),
        "an assembled book reported no risk at all"
    );

    let discount = CurveId::Discount(CollateralSpec::Currency(usd()));
    let projection = CurveId::Projection(IDX.to_owned());
    let credit = CurveId::Credit(cid(ENTITY));

    for entry in risk.entries() {
        if let Some(curve) = entry.id.curve() {
            assert!(
                *curve == discount || *curve == projection || *curve == credit,
                "the book reported risk on {curve}, which it never named"
            );
        }
    }
    // And the curves it did name are represented.
    assert!(!risk.on_curve(&credit).is_empty(), "no credit rows");
}

/// The single-curve view the pricers see resolves from the same declaration the
/// builder derived — assembly and resolution agree.
#[test]
fn resolution_agrees_with_what_the_builder_declared() {
    let swap = builder(ProductFamily::VanillaSwap, 5)
        .with_fixed_rate(0.03)
        .with_index(IDX)
        .build()
        .expect("well specified");
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");

    let needs = market_data_needs(&swap).expect("declares");
    let resolved: PricingView<'_, f64> = view.resolve(&needs).expect("resolves");
    // The projection curve resolved is the one the declaration named.
    assert!(
        resolved.fwd.is_some(),
        "a declared projection did not resolve"
    );
}
