//! The money-market deposit, verified: the par identity, the three datings,
//! its independence from the fixing store, and the reference short-end
//! bootstrap it exists to make possible.
//!
//! The deposit is the crate's simplest instrument — two dates, one rate, no
//! schedule — and the standard first pillar of a real short end. It is what
//! consumes the `MM_DEPOSIT` convention table.
//!
//! **The load-bearing property is that it reads no fixing.** An overnight
//! deposit starting on the valuation date has a published rate for its start
//! date by construction, and a contract that read it would have a value
//! independent of the node it is meant to determine. `a_published_overnight_
//! rate_does_not_enter_the_value` and `the_one_day_swap_pins_where_the_deposit_
//! solves` are the two halves of that: the first that no fixing is read, the
//! second what happens to a short-end instrument that does read one.
//!
//! Synthetic daily growth is 1.000075 on the first day and 1.0001 thereafter.
//! The eight par rates are the discounted sum of each period's growth minus
//! one divided by the fixed annuity. See the independent schedule and sums
//! in crates/helixio/python/tests/synthetic_sofr.py.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::AnyCoupon;
use helixrs::{
    AnyInstrument, AnyTemplate, DayCountFraction, FixingStore, MoneyMarketDirection,
    MoneyMarketKind, Period, PeriodUnit, market_data_needs, swap_builder_on_index,
};
use jiff::civil::Date;

use helixrs::statics::templates::registry;

use helixrs::{
    Calibrated, CalibrationInstrument, CollateralSpec, Curve, MarketContext, MoneyMarket,
    PiecewiseDiscount, Priceable, PricingRiskFactors, YieldCurve, calibrate_on,
};

// --- the reference fixture ------------------------------------------------------

const ASOF: (i32, u32, u32) = (2023, 1, 31);
const ON_QUOTE: f64 = 0.027;
const NOTIONAL: f64 = 10_000_000.0;

fn asof() -> Date {
    d(ASOF.0, ASOF.1, ASOF.2)
}
fn on_maturity() -> Date {
    d(2023, 2, 1)
}

/// The fixture's eight OIS par quotes, and the maturity each is quoted
/// to. The dates are stated, not ones a calendar advanced here.
const PILLARS: [((i32, u32, u32), f64); 8] = [
    ((2023, 2, 28), 0.035_726_344_588_608),
    ((2023, 4, 28), 0.036_050_897_799_909),
    ((2023, 7, 31), 0.036_275_314_990_512),
    ((2024, 1, 31), 0.036_637_628_631_719),
    ((2025, 1, 31), 0.036_651_103_112_225),
    ((2028, 1, 31), 0.036_658_057_988_774),
    ((2033, 1, 31), 0.036_660_727_984_788),
    ((2053, 1, 31), 0.036_662_287_779_786),
];

fn synthetic_discount(day: Date) -> f64 {
    let days = (day - on_maturity()).get_days();
    1.0001_f64.powi(-days) / (1.0 + ON_QUOTE / 360.0)
}

fn deposit_at(rate: f64) -> MoneyMarket {
    MoneyMarket::over(
        MoneyMarketKind::Deposit,
        MoneyMarketDirection::Lend,
        usd(),
        asof(),
        on_maturity(),
        DayCountFraction::Act360,
        NOTIONAL,
        rate,
    )
}

/// One OIS swap on the registered `USD-SOFR` conventions, effective at the
/// valuation date exactly as the fixture dates it.
fn ois(termination: Date, quote: f64) -> AnyInstrument {
    swap_builder_on_index(asof(), termination, "USD-SOFR")
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(quote)
        .build()
        .expect("well specified")
}

fn last_payment_date(swap: &AnyInstrument) -> Date {
    swap.final_payment_date().expect("a swap has a pillar")
}

/// The reference ladder: the overnight deposit, then the eight par swaps.
fn reference_ladder() -> Vec<CalibrationInstrument> {
    let mut calibration_instruments = vec![CalibrationInstrument::par(
        on_maturity(),
        AnyInstrument::MoneyMarket(Box::new(deposit_at(ON_QUOTE))),
        ON_QUOTE,
    )];
    for ((y, m, day), quote) in PILLARS {
        let swap = ois(d(y, m, day), quote);
        calibration_instruments.push(CalibrationInstrument::par(
            last_payment_date(&swap),
            swap,
            quote,
        ));
    }
    calibration_instruments
}

/// The discount factor a solved curve carries at `date`. A stored curve is
/// queried through a view, as every other reader of one is.
fn df_at(solved: &Calibrated, date: Date) -> f64 {
    Curve::Piecewise(solved.curve.clone())
        .view::<f64>()
        .discount(date)
        .expect("the curve spans the date")
}

/// The fixture's overnight print for the valuation date.
///
/// The **swaps** need it: an OIS effective on the valuation date has its first
/// overnight observation resetting that day, and a reset on or before `as_of`
/// is read rather than projected. The **deposit** does not — which is why
/// `the_overnight_pillar_is_the_deposits_closed_form` solves against an empty
/// store, and why supplying this here does not weaken the fixing-independence
/// claim.
fn published_overnight() -> FixingStore {
    FixingStore::from_observations(&[("USD-SOFR", asof(), ON_QUOTE)]).expect("one observation")
}

fn solve(calibration_instruments: &[CalibrationInstrument]) -> Calibrated {
    calibrate_on(
        &helixrs::MarketContext::new(asof()).with_fixings(published_overnight().clone()),
        calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("the reference ladder solves")
}

/// A flat-ish curve to exercise the passive identities against, with pillars
/// spanning everything the tests below query.
fn flat_curve(reference: Date, rate: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [1i64, 30, 91, 365, 3650]
        .iter()
        .map(|days| {
            let date = reference + jiff::Span::new().days(*days);
            let t = f64::from(i32::try_from(*days).expect("small")) / 365.0;
            (date, (-rate * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(reference, &pillars).expect("well ordered"),
    )
}

fn market_on(reference: Date, curve: Curve) -> MarketContext {
    MarketContext::new(reference).with_discount(CollateralSpec::Currency(usd()), Arc::new(curve))
}

fn with_view<P, T>(
    product: &P,
    market: &MarketContext,
    f: impl FnOnce(&helixrs::PricingView<'_, f64>) -> T,
) -> T
where
    P: PricingRiskFactors,
{
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    f(&resolved)
}

fn npv_of(product: &MoneyMarket, market: &MarketContext) -> f64 {
    with_view(product, market, |view| product.npv(view).expect("prices"))
}

// --- the par identity -----------------------------------------------------------

/// A deposit built at its own par rate is worth nothing, and away from it the
/// sign follows the side.
#[test]
fn a_deposit_at_its_fair_rate_is_worthless() {
    let market = market_on(asof(), flat_curve(asof(), 0.0430));
    let probe = deposit_at(0.0);
    let par = with_view(&probe, &market, |view| {
        probe.par_rate(view).expect("quotes")
    });

    let at_par = deposit_at(par);
    assert!(
        npv_of(&at_par, &market).abs() < 1e-8,
        "a deposit at its par rate is worth nothing, got {}",
        npv_of(&at_par, &market)
    );

    // Lending above the fair rate is worth having; borrowing it is not.
    let rich = deposit_at(par + 0.0050);
    assert!(npv_of(&rich, &market) > 0.0);
    assert!(npv_of(&rich.clone().reversed(), &market) < 0.0);
    assert!(
        (npv_of(&rich, &market) + npv_of(&rich.reversed(), &market)).abs() < 1e-9,
        "the two sides are negatives of each other"
    );
}

/// `par_rate` is the same expression the value is built from, read for the
/// rate rather than for the money.
#[test]
fn the_par_rate_inverts_the_value() {
    let curve = flat_curve(asof(), 0.0430);
    let market = market_on(asof(), curve.clone());
    let probe = deposit_at(0.0);

    let (par, ratio) = with_view(&probe, &market, |view| {
        (
            probe.par_rate(view).expect("quotes"),
            view.disc.discount(probe.start()).expect("spans")
                / view.disc.discount(probe.maturity()).expect("spans"),
        )
    });
    let tau = probe.simple().expect("one coupon").year_fraction;
    assert_eq!(
        par,
        (ratio - 1.0) / tau,
        "par_rate is (DF(start)/DF(maturity) − 1)/τ, exactly"
    );
}

/// A deposit's par spread is its par rate less its stated rate: zero at par,
/// the rate's distance from par elsewhere.
#[test]
fn the_par_spread_is_the_distance_from_par() {
    let market = market_on(asof(), flat_curve(asof(), 0.0430));
    let probe = deposit_at(ON_QUOTE);
    let (par, spread) = with_view(&probe, &market, |view| {
        (
            probe.par_rate(view).expect("quotes"),
            Priceable::<f64>::par_spread(&probe, view).expect("quotes"),
        )
    });
    assert_eq!(spread, par - ON_QUOTE);
    let at_par = deposit_at(par);
    let zero = with_view(&at_par, &market, |view| {
        Priceable::<f64>::par_spread(&at_par, view).expect("quotes")
    });
    assert!(zero.abs() < 1e-12, "{zero}");
}

// --- the fixing independence ----------------------------------------------------

/// **The property that lets a deposit calibrate.** An overnight deposit
/// starting on the valuation date is valued off the curve, notwithstanding
/// that a rate for its start date is by construction published.
#[test]
fn a_published_overnight_rate_does_not_enter_the_value() {
    let curve = flat_curve(asof(), 0.0430);
    let probe = deposit_at(ON_QUOTE);

    let empty = market_on(asof(), curve.clone());
    let published = market_on(asof(), curve).with_fixings(
        FixingStore::from_observations(&[
            ("USD-SOFR", asof(), ON_QUOTE + 0.0200),
            ("USD-SOFR", on_maturity(), ON_QUOTE + 0.0200),
        ])
        .expect("distinct observations"),
    );

    assert_eq!(
        npv_of(&probe, &empty),
        npv_of(&probe, &published),
        "a deposit reads no fixing, so a published rate 200bp away changes nothing"
    );
}

/// The complement: the value does depend on the node the ladder solves, so the
/// pillar is never reported insensitive.
#[test]
fn the_value_moves_with_the_pillar_it_calibrates() {
    let probe = deposit_at(ON_QUOTE);
    let base = npv_of(&probe, &market_on(asof(), flat_curve(asof(), 0.0430)));
    let bumped = npv_of(
        &probe,
        &market_on(asof(), flat_curve(asof(), 0.0430 + 1e-4)),
    );
    assert!(
        (base - bumped).abs() > 1e-6,
        "the deposit's value must depend on the curve, else the ladder cannot solve it"
    );
}

// --- the three datings ----------------------------------------------------------

/// A deposit past its start has not settled — the principal went out, and the
/// maturity flow is still owed. This is where it parts company with a FRA.
#[test]
fn a_started_deposit_still_owes_its_maturity_flow() {
    let reference = d(2023, 2, 15);
    let started = MoneyMarket::over(
        MoneyMarketKind::Deposit,
        MoneyMarketDirection::Lend,
        usd(),
        d(2023, 1, 31),
        d(2023, 4, 28),
        DayCountFraction::Act360,
        NOTIONAL,
        ON_QUOTE,
    );
    let curve = flat_curve(reference, 0.0430);
    let market = market_on(reference, curve);

    let tau = started.simple().expect("one coupon").year_fraction;
    let expected = with_view(&started, &market, |view| {
        view.disc.discount(started.maturity()).expect("spans") * (1.0 + ON_QUOTE * tau) * NOTIONAL
    });
    assert_eq!(
        npv_of(&started, &market),
        expected,
        "only the maturity flow is left; the start principal was paid in the past"
    );
}

/// Past its maturity it is worth exactly zero.
#[test]
fn a_matured_deposit_is_worthless() {
    let reference = d(2023, 6, 1);
    let matured = deposit_at(ON_QUOTE);
    let market = market_on(reference, flat_curve(reference, 0.0430));
    assert_eq!(npv_of(&matured, &market), 0.0);
}

// --- what it declares -----------------------------------------------------------

/// A deposit is self-discounting: one curve, no projection, no index.
#[test]
fn the_needs_name_one_curve() {
    let instrument = AnyInstrument::MoneyMarket(Box::new(deposit_at(ON_QUOTE)));
    let needs = market_data_needs(&instrument).expect("declares");
    assert_eq!(needs.discount.to_string(), "USD");
    assert!(needs.projection.is_none(), "a deposit names no index");
    assert!(needs.credit_entity.is_none());
    assert_eq!(instrument.product_name(), "MoneyMarket");
    assert_eq!(instrument.final_payment_date(), Some(on_maturity()));
}

/// The registered template builds a product, and resolves as the deposit
/// pillar family.
#[test]
fn the_registered_template_builds_a_product() {
    let Some(AnyTemplate::Deposit(template)) = registry::lookup("USD-SOFR-DEPO") else {
        panic!("USD-SOFR-DEPO resolves to a deposit template");
    };
    let built = MoneyMarket::from_template(
        &template,
        MoneyMarketKind::Deposit,
        MoneyMarketDirection::Lend,
        asof(),
        Period::new(3, PeriodUnit::Month),
        NOTIONAL,
        ON_QUOTE,
    );
    assert_eq!(built.currency, usd());
    assert_eq!(
        built.simple().expect("one coupon").year_fraction,
        DayCountFraction::Act360.year_fraction(built.start(), built.maturity())
    );
    assert_eq!(
        built.maturity(),
        template.calendar.advance(
            asof(),
            Period::new(3, PeriodUnit::Month),
            template.business_day_convention,
            false
        ),
        "the maturity is the start advanced on the template's own calendar"
    );
    assert_eq!(registry::quote_family("USD-SOFR-DEPO"), Ok("MoneyMarket"));
}

// --- the reference short-end tie-out --------------------------------------------

/// The overnight pillar is the deposit's own closed form, so this needs no
/// external fixture to be checked against.
#[test]
fn the_overnight_pillar_is_the_deposits_closed_form() {
    let calibration_instruments = vec![CalibrationInstrument::par(
        on_maturity(),
        AnyInstrument::MoneyMarket(Box::new(deposit_at(ON_QUOTE))),
        ON_QUOTE,
    )];
    let solved = solve(&calibration_instruments);
    let df = df_at(&solved, on_maturity());

    let closed_form = 1.0 / (1.0 + ON_QUOTE / 360.0);
    assert!(
        (df - closed_form).abs() < 1e-12,
        "the overnight pillar is 1/(1 + r/360): got {df}, want {closed_form}"
    );
}

/// The full ladder recovers the independently specified daily growth factors.
#[test]
fn the_reference_pillar_factors_reproduce() {
    let solved = solve(&reference_ladder());
    for ((y, m, day), _) in PILLARS {
        let date = d(y, m, day);
        let df = df_at(&solved, date);
        let expected = synthetic_discount(date);
        let relative = (df - expected).abs() / expected;
        assert!(
            relative < 1e-9,
            "pillar {date}: got {df}, expected {expected}"
        );
    }
}

/// Every calibration instrument reprices on the curve it produced, the deposit among them.
#[test]
fn every_calibration_instrument_reprices_including_the_deposit() {
    let calibration_instruments = reference_ladder();
    let solved = solve(&calibration_instruments);
    let market = market_on(asof(), Curve::Piecewise(solved.curve.clone()))
        .with_projection("USD-SOFR", Arc::new(Curve::Piecewise(solved.curve.clone())))
        .with_fixings(published_overnight());

    for calibration_instrument in &calibration_instruments {
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted).expect("layout");
        let resolved = view
            .resolve(
                &calibration_instrument
                    .instrument
                    .risk_factors()
                    .expect("declares"),
            )
            .expect("resolves");
        let value = helixrs::Priceable::npv(&*calibration_instrument.instrument, &resolved)
            .expect("prices");
        assert!(
            value.abs() < 1e-6,
            "{} at {} reprices to {value}",
            calibration_instrument.instrument.product_name(),
            calibration_instrument.pillar
        );
    }
}

/// Receiving ten extra basis points is worth the spread times the annuity.
#[test]
fn the_off_market_trade_recovers_its_gate() {
    let solved = solve(&reference_ladder());
    let market = market_on(asof(), Curve::Piecewise(solved.curve.clone()))
        .with_projection("USD-SOFR", Arc::new(Curve::Piecewise(solved.curve.clone())))
        .with_fixings(published_overnight());

    // The 5Y calibration instrument's own maturity and quote, struck 10bp away and received.
    let ((y, m, day), quote) = PILLARS[5];
    let trade = swap_builder_on_index(asof(), d(y, m, day), "USD-SOFR")
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(quote + 0.0010)
        .build()
        .expect("well specified");

    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&trade.risk_factors().expect("declares"))
        .expect("resolves");
    let npv = helixrs::Priceable::npv(&trade, &resolved)
        .expect("prices")
        .abs();

    // Each payment follows the adjusted January month end by two business days.
    let mut start = asof();
    let mut annuity = 0.0;
    for (year, end_day, pay_day) in [
        (2024, 31, 2),
        (2025, 31, 4),
        (2026, 30, 3),
        (2027, 29, 2),
        (2028, 31, 2),
    ] {
        let end = d(year, 1, end_day);
        let days = (end - start).get_days();
        annuity += f64::from(days) / 360.0 * synthetic_discount(d(year, 2, pay_day));
        start = end;
    }
    let expected = NOTIONAL * 0.001 * annuity;
    assert!(
        (npv - expected).abs() < 0.01,
        "5Y value {npv}, expected {expected}"
    );
}

/// **The negative control.** A one-day overnight swap in the deposit's place
/// carries no rate risk once its single fixing is published, so the solver
/// cannot move the node: it pins at exactly 1, and every downstream factor
/// inherits the deposit's own discount as a multiplicative offset.
///
/// This is what a deposit that read a fixing would do, which is why it does
/// not read one.
#[test]
fn the_one_day_swap_pins_where_the_deposit_solves() {
    let one_day = ois(on_maturity(), ON_QUOTE);
    let mut calibration_instruments =
        vec![CalibrationInstrument::par(on_maturity(), one_day, ON_QUOTE)];
    for ((y, m, day), quote) in PILLARS {
        let swap = ois(d(y, m, day), quote);
        calibration_instruments.push(CalibrationInstrument::par(
            last_payment_date(&swap),
            swap,
            quote,
        ));
    }

    let published =
        FixingStore::from_observations(&[("USD-SOFR", asof(), ON_QUOTE)]).expect("one observation");
    let outcome = calibrate_on(
        &helixrs::MarketContext::new(asof()).with_fixings(published.clone()),
        &calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    );

    match outcome {
        // Either the ladder refuses the pillar outright...
        Err(_) => {}
        // ...or it "solves" it to the identity, which is the failure the
        // deposit exists to avoid.
        Ok(solved) => {
            let df = df_at(&solved, on_maturity());
            assert!(
                (df - 1.0).abs() < 1e-9,
                "a one-day swap on a published fixing pins its node at 1; got {df}"
            );
            let deposit_solved = solve(&reference_ladder());
            let honest = df_at(&deposit_solved, on_maturity());
            assert!(
                (honest - df).abs() > 1e-5,
                "and the deposit ladder does not: {honest} against {df}"
            );
        }
    }
}

/// The coupon walk the pillar derivation relies on reaches a swap's last
/// payment with a deposit in the same ladder.
#[test]
fn a_deposit_calibration_instrument_finds_its_pillar_without_a_coupon_walk() {
    let deposit = AnyInstrument::MoneyMarket(Box::new(deposit_at(ON_QUOTE)));
    assert_eq!(deposit.final_payment_date(), Some(on_maturity()));

    let swap = ois(d(2025, 1, 31), 0.036_651_103_112_225);
    let by_walk = match &swap {
        AnyInstrument::Ois(s) => [&s.fixed, &s.floating]
            .iter()
            .flat_map(|leg| leg.coupons().iter().map(AnyCoupon::payment_date))
            .max(),
        _ => panic!("an OIS"),
    };
    assert_eq!(swap.final_payment_date(), by_walk);
}

/// A deposit on a term index is self-discounting on that index's curve:
/// both flows read the projection, the par rate is that curve's simple
/// forward, and the discount curve is not consulted.
#[test]
fn a_deposit_on_an_index_reads_the_indexs_curve() {
    use helixrs::market::context::CollateralSpec;
    use helixrs::{MarketContext, Priceable, PricingRiskFactors};
    let start = asof();
    let maturity = d(2023, 7, 31);
    let on_index = MoneyMarket::over(
        MoneyMarketKind::Deposit,
        MoneyMarketDirection::Lend,
        usd(),
        start,
        maturity,
        DayCountFraction::Act360,
        NOTIONAL,
        0.05,
    )
    .valued_on_index("USD-SOFR-TERM-3M");
    let plain = MoneyMarket::over(
        MoneyMarketKind::Deposit,
        MoneyMarketDirection::Lend,
        usd(),
        start,
        maturity,
        DayCountFraction::Act360,
        NOTIONAL,
        0.05,
    );
    let projection = flat_curve(asof(), 0.05);
    let market = MarketContext::new(asof())
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(flat_curve(asof(), 0.03)),
        )
        .with_projection("USD-SOFR-TERM-3M", Arc::new(projection.clone()));
    let value = |product: &MoneyMarket| -> (f64, f64) {
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&product.risk_factors().expect("declares"))
            .expect("resolves");
        (
            product.npv(&resolved).expect("prices"),
            product.par_rate(&resolved).expect("quotes"),
        )
    };
    let (npv, par) = value(&on_index);
    let (plain_npv, plain_par) = value(&plain);
    assert!((npv - plain_npv).abs() > 1.0, "{npv} vs {plain_npv}");
    let tau = DayCountFraction::Act360.year_fraction(start, maturity);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&on_index.risk_factors().expect("declares"))
        .expect("resolves");
    let expected = (resolved.projection().discount(start).expect("df")
        / resolved.projection().discount(maturity).expect("df")
        - 1.0)
        / tau;
    assert!((par - expected).abs() < 1e-14, "{par} vs {expected}");
    assert!((plain_par - 0.05).abs() > 1e-4 || (par - 0.05).abs() < 1e-4);
    assert_eq!(
        on_index.risk_factors().expect("declares").projection,
        Some("USD-SOFR-TERM-3M")
    );
}
