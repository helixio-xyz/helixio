//! `rate_quotes(CURVE)`: a scenario leg that moves the par quotes a rate
//! curve was calibrated from and bootstraps the curve again, in the form it
//! was solved in.
//!
//! Two fixtures. A USD SOFR curve, self-discounting and pinned as both the
//! USD discount and the SOFR projection, solved from a one-month deposit, a
//! three-month STIR future, a six-by-twelve FRA and par OIS swaps at 2Y, 5Y
//! and 10Y — every par calibration instrument kind the re-strike sets. And an EUR set: an ESTR
//! OIS discount and a EURIBOR-3M projection solved over it. The reference
//! for every shape is the ladder calibrated by hand from the moved quotes;
//! the first order is the par ladder's.

use crate::common::{d, eur, usd, valuation};
use std::sync::Arc;

use helixrs::market::store::PinnedCurve;
use helixrs::statics::templates::registry;
use helixrs::{
    Aggregation, AnyInstrument, AnyTemplate, Basis, Book, CalibrationInstrument, CollateralSpec,
    Curve, CurveId, DayCountFraction, MarketContext, Period, PeriodUnit, RiskAxis, RiskFrame,
    Scale, Scenario, ScenarioError, Selector, Shift, ShiftType, Trade, calibrate_on,
    calibrate_with_on, npv_under, par_calibration_instruments, spot_effective_date,
    swap_builder_on_index,
};

const NOTIONAL: f64 = 10_000_000.0;
/// Deposit, future (as its futures rate), FRA, then OIS 2Y/5Y/10Y.
const USD_QUOTES: [f64; 6] = [0.0400, 0.0410, 0.0420, 0.0430, 0.0440, 0.0450];
const ESTR: [f64; 4] = [0.0230, 0.0245, 0.0262, 0.0280];
const EURIBOR_3M: [f64; 4] = [0.0255, 0.0272, 0.0291, 0.0311];

fn usd_discount() -> CurveId {
    CurveId::Discount(CollateralSpec::Currency(usd()))
}
fn years(n: i32) -> Period {
    Period::new(n, PeriodUnit::Year)
}

fn deposit(rate: f64) -> AnyInstrument {
    AnyInstrument::MoneyMarket(Box::new(helixrs::MoneyMarket::over(
        helixrs::MoneyMarketKind::Deposit,
        helixrs::MoneyMarketDirection::Lend,
        usd(),
        valuation(),
        d(2026, 2, 2),
        DayCountFraction::Act360,
        NOTIONAL,
        rate,
    )))
}
fn future(rate: f64) -> AnyInstrument {
    AnyInstrument::RateFuture(helixrs::RateFuture::new(helixrs::RateFutureTerms {
        index: "USD-SOFR".into(),
        currency: usd(),
        accrual_start: d(2026, 4, 2),
        accrual_end: d(2026, 7, 2),
        day_count: DayCountFraction::Act360,
        contracts: 1.0,
        contract_notional: 1_000_000.0,
        contract_accrual: 0.25,
        traded_price: 100.0 - 100.0 * rate,
    }))
}
fn fra(rate: f64) -> AnyInstrument {
    AnyInstrument::Fra(helixrs::ForwardRateAgreement {
        index: "USD-SOFR".into(),
        currency: usd(),
        collateral: CollateralSpec::Currency(usd()),
        accrual_start: d(2026, 7, 2),
        accrual_end: d(2027, 1, 4),
        fixing_date: d(2026, 6, 30),
        day_count: DayCountFraction::Act360,
        notional: NOTIONAL,
        struck_rate: rate,
        side: helixrs::Side::Payer,
    })
}
fn usd_ladder(quotes: &[f64]) -> Vec<CalibrationInstrument> {
    let mut calibration_instruments = vec![
        CalibrationInstrument::par(d(2026, 2, 2), deposit(quotes[0]), quotes[0]),
        CalibrationInstrument::par(d(2026, 7, 2), future(quotes[1]), quotes[1]),
        CalibrationInstrument::par(d(2027, 1, 4), fra(quotes[2]), quotes[2]),
    ];
    let tenors = [years(2), years(5), years(10)];
    calibration_instruments.extend(
        par_calibration_instruments("USD-SOFR-OIS", valuation(), &tenors, &quotes[3..], NOTIONAL)
            .expect("swaps"),
    );
    calibration_instruments
}
fn solve_usd(quotes: &[f64]) -> PinnedCurve {
    calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &usd_ladder(quotes),
        &helixrs::CalibrationOptions::default(),
    )
    .expect("the USD ladder solves")
    .into()
}
fn usd_market(quotes: &[f64]) -> MarketContext {
    let pinned = solve_usd(quotes);
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), pinned.clone())
        .with_projection("USD-SOFR", pinned)
}

/// A par-swap ladder for `index` from its registered template.
fn eur_ladder(index: &str, template: &str, quotes: &[f64]) -> Vec<CalibrationInstrument> {
    let (spot_lag, calendar, bdc) = match registry::lookup(template).expect("a registered template")
    {
        AnyTemplate::Ois(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        AnyTemplate::Vanilla(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        _ => panic!("a swap template"),
    };
    let spot = spot_effective_date(&calendar, valuation(), spot_lag, bdc);
    [1, 2, 5, 10]
        .iter()
        .zip(quotes)
        .map(|(n, quote)| {
            let termination = calendar.advance(spot, years(*n), bdc, false);
            let swap = swap_builder_on_index(spot, termination, index)
                .expect("a registered index")
                .with_notional(NOTIONAL)
                .with_fixed_rate(*quote)
                .build()
                .expect("well specified");
            CalibrationInstrument::par(swap.final_payment_date().expect("a pillar"), swap, *quote)
        })
        .collect()
}
fn estr_curve(quotes: &[f64]) -> helixrs::Calibrated {
    calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &eur_ladder("EUR-ESTR", "EUR-ESTR-OIS", quotes),
        &helixrs::CalibrationOptions::default(),
    )
    .expect("the ESTR ladder")
}
fn euribor_over(discount: &Curve, quotes: &[f64]) -> helixrs::Calibrated {
    calibrate_with_on(
        &helixrs::MarketContext::new(valuation()),
        &eur_ladder("EUR-EURIBOR-3M", "EUR-EURIBOR-3M-IRS", quotes),
        discount,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("the 3M ladder")
}
fn eur_market(estr: &[f64], euribor: &[f64]) -> MarketContext {
    let disc = estr_curve(estr);
    let held = Curve::Piecewise(disc.curve.clone());
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), disc)
        .with_projection("EUR-EURIBOR-3M", euribor_over(&held, euribor))
}

fn parameters(market: &MarketContext) -> Vec<f64> {
    market.lift::<f64>().parameters().to_vec()
}
/// A seven-year SOFR swap at 4.3% and a short 3M future.
fn book() -> Book {
    let swap = swap_builder_on_index(d(2026, 1, 6), d(2033, 1, 6), "USD-SOFR")
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.043)
        .build()
        .expect("well specified");
    Book::new()
        .with(Trade::new("sofr-7y", swap, 1.0))
        .with(Trade::new("fut", future(0.0405), -20.0))
}
fn value(market: &MarketContext) -> f64 {
    book().risk_on(market).expect("prices").0
}
fn leg(shift: Shift) -> Scenario {
    Scenario::new("rate quotes").with(Selector::rate_quotes(usd_discount()), shift)
}
fn moved(by: impl Fn(usize, &CalibrationInstrument) -> f64) -> Vec<f64> {
    usd_ladder(&USD_QUOTES)
        .iter()
        .enumerate()
        .map(|(i, r)| by(i, r))
        .collect()
}

#[test]
fn a_parallel_quote_shift_is_the_calibration_from_moved_quotes() {
    let base = usd_market(&USD_QUOTES);
    let shocked = base
        .under(&leg(Shift::Parallel(0.0010)))
        .expect("re-solves");
    let quotes = moved(|_, r| r.quote + 0.0010);
    let by_hand = usd_market(&quotes);
    assert_eq!(
        parameters(&shocked),
        parameters(&by_hand),
        "the leg re-solves the moved ladder bit for bit"
    );
    assert_eq!(
        npv_under(&book(), &base, &leg(Shift::Parallel(0.0010))).expect("values"),
        value(&by_hand)
    );
    let refit = shocked.curve_refit(&usd_discount()).expect("a refit");
    assert_eq!(refit.quotes(), quotes);
    assert!(
        (value(&shocked) - value(&base)).abs() > 1.0,
        "the book moves"
    );
}

#[test]
fn a_self_discounting_curve_moves_in_both_roles() {
    let base = usd_market(&USD_QUOTES);
    let shocked = base
        .under(&leg(Shift::Parallel(0.0010)))
        .expect("re-solves");
    let projection = CurveId::Projection("USD-SOFR".into());
    let (disc, _) = shocked.curve(&usd_discount()).expect("held");
    let (proj, ladder) = shocked.curve(&projection).expect("held");
    assert_eq!(disc, proj, "one curve under both roles");
    assert!(ladder.is_some(), "the projection keeps a ladder");
    assert!(Arc::ptr_eq(
        shocked.curve_refit(&usd_discount()).expect("a refit"),
        shocked.curve_refit(&projection).expect("a refit")
    ));
    // Naming the projection role moves the same curve.
    let by_projection = base
        .under(
            &Scenario::new("proj").with(Selector::rate_quotes(projection), Shift::Parallel(0.0010)),
        )
        .expect("re-solves");
    assert_eq!(parameters(&by_projection), parameters(&shocked));
}

#[test]
fn a_projection_curve_re_solves_over_its_held_discount() {
    let base = eur_market(&ESTR, &EURIBOR_3M);
    let projection = CurveId::Projection("EUR-EURIBOR-3M".into());
    let shocked = base
        .under(&Scenario::new("3m up").with(
            Selector::rate_quotes(projection.clone()),
            Shift::Parallel(0.0005),
        ))
        .expect("re-solves");
    let up: Vec<f64> = EURIBOR_3M.iter().map(|q| q + 0.0005).collect();
    assert_eq!(parameters(&shocked), parameters(&eur_market(&ESTR, &up)));
    let discount = CurveId::Discount(CollateralSpec::Currency(eur()));
    assert_eq!(
        shocked.curve(&discount).expect("held").0,
        base.curve(&discount).expect("held").0,
        "the discount is unmoved"
    );
    // Moving the discount's quotes leaves the projection solved over the old
    // one: the dependent curve is not re-solved.
    let disc_up = base
        .under(&Scenario::new("estr up").with(
            Selector::rate_quotes(discount.clone()),
            Shift::Parallel(0.0005),
        ))
        .expect("re-solves");
    assert_eq!(
        disc_up.curve(&projection).expect("held").0,
        base.curve(&projection).expect("held").0
    );
    let estr_up: Vec<f64> = ESTR.iter().map(|q| q + 0.0005).collect();
    assert_eq!(
        *disc_up.curve(&discount).expect("held").0,
        Curve::Piecewise(estr_curve(&estr_up).curve)
    );
}

#[test]
fn a_zero_shift_is_the_identity_and_keeps_the_layout() {
    let base = usd_market(&USD_QUOTES);
    let shocked = base.under(&leg(Shift::Parallel(0.0))).expect("re-solves");
    let (v0, v1) = (value(&base), value(&shocked));
    assert!((v0 - v1).abs() <= 1e-10 * v0.abs().max(1.0), "{v0} vs {v1}");
    let ids = |m: &MarketContext| {
        let lifted = m.lift::<f64>();
        m.view(&lifted).expect("layout").input_ids()
    };
    assert_eq!(ids(&base), ids(&shocked));
    assert_eq!(value(&base), v0, "the base is untouched");
}

#[test]
fn a_small_shift_is_the_par_ladder_first_order() {
    let base = usd_market(&USD_QUOTES);
    let (npv0, risk) = book().risk_on(&base).expect("prices");
    let total = RiskFrame::new(&risk, npv0, &base)
        .read(RiskAxis::Rate, Basis::Par, Aggregation::Total, Scale::Unit)
        .expect("a par reading")[0]
        .1;
    let at = |h: f64| npv_under(&book(), &base, &leg(Shift::Parallel(h))).expect("values");
    let h = 1e-5;
    let central = (at(h) - at(-h)) / (2.0 * h);
    assert!(
        (central - total).abs() <= 1e-6 * total.abs(),
        "central {central} vs par total {total}"
    );
}

#[test]
fn a_bucket_moves_only_its_calibration_instrument() {
    let base = usd_market(&USD_QUOTES);
    let calibration_instruments = usd_ladder(&USD_QUOTES);
    let five = calibration_instruments[4].pillar;
    let shocked = base
        .under(&leg(Shift::Bucket {
            from: five - jiff::Span::new().days(10),
            to: five + jiff::Span::new().days(10),
            shift: 0.0005,
        }))
        .expect("re-solves");
    let quotes = moved(|i, r| if i == 4 { r.quote + 0.0005 } else { r.quote });
    assert_eq!(parameters(&shocked), parameters(&usd_market(&quotes)));
}

#[test]
fn a_slope_moves_each_calibration_instrument_by_its_pillar_years() {
    let base = usd_market(&USD_QUOTES);
    let shocked = base
        .under(&leg(Shift::Slope {
            level: 0.0,
            per_year: 0.0002,
            pivot_years: 5.0,
        }))
        .expect("re-solves");
    let quotes = moved(|_, r| {
        let tau = DayCountFraction::Act365Fixed.year_fraction(valuation(), r.pillar);
        r.quote + 0.0002_f64.mul_add(tau - 5.0, 0.0)
    });
    assert_eq!(parameters(&shocked), parameters(&usd_market(&quotes)));
}

#[test]
fn a_relative_leg_scales_every_quote() {
    let base = usd_market(&USD_QUOTES);
    let shocked = base
        .under(&Scenario::new("x1.1").with_shift_type(
            Selector::rate_quotes(usd_discount()),
            Shift::Parallel(0.1),
            ShiftType::Relative,
        ))
        .expect("re-solves");
    let quotes = moved(|_, r| r.quote * 1.1);
    assert_eq!(parameters(&shocked), parameters(&usd_market(&quotes)));
}

#[test]
fn a_futures_calibration_instrument_moves_its_rate_and_its_price_the_other_way() {
    let base = usd_market(&USD_QUOTES);
    let shocked = base
        .under(&leg(Shift::Bucket {
            from: d(2026, 7, 2),
            to: d(2026, 7, 2),
            shift: 0.0010,
        }))
        .expect("re-solves");
    let refit = shocked.curve_refit(&usd_discount()).expect("a refit");
    let AnyInstrument::RateFuture(f) = &*refit.calibration_instruments[1].instrument else {
        panic!("the future calibration instrument");
    };
    assert_eq!(
        refit.calibration_instruments[1].quote,
        USD_QUOTES[1] + 0.0010
    );
    assert_eq!(f.traded_price, 100.0 - 100.0 * (USD_QUOTES[1] + 0.0010));
    assert!(f.traded_price < 100.0 - 100.0 * USD_QUOTES[1]);
}

#[test]
fn basis_calibration_instruments_re_strike_as_the_template_at_the_quote() {
    let tenors = [years(2), years(5)];
    let xccy = |q: f64| {
        helixrs::cross_currency_calibration_instruments(
            "EUR-USD-ESTR-SOFR-BASIS",
            valuation(),
            &tenors,
            &[q, q],
            NOTIONAL,
            1.1,
        )
        .expect("calibration_instruments")
    };
    for (calibration_instrument, by_hand) in xccy(-0.0010).iter().zip(xccy(-0.0025)) {
        let moved = calibration_instrument
            .requoted(-0.0025)
            .expect("a spread calibration instrument");
        assert_eq!(moved.instrument, by_hand.instrument);
        assert_eq!(moved.quote, -0.0025);
    }
    let Some(AnyTemplate::TenorBasis(t)) = registry::lookup("EUR-EURIBOR-6M-3M-BASIS") else {
        panic!("a tenor basis template");
    };
    let basis = |s: f64| {
        AnyInstrument::TenorBasis(Box::new(
            helixrs::TenorBasisSwap::from_template(&t, d(2026, 1, 6), d(2031, 1, 6), NOTIONAL, s)
                .expect("a basis swap"),
        ))
    };
    let calibration_instrument =
        CalibrationInstrument::spread(d(2031, 1, 8), basis(0.0010), 0.0010);
    assert_eq!(
        *calibration_instrument
            .requoted(0.0012)
            .expect("a spread calibration instrument")
            .instrument,
        basis(0.0012)
    );
    // A par calibration instrument on an instrument with no quoted scalar is refused.
    let cap = CalibrationInstrument::par(d(2031, 1, 8), basis(0.0010), 0.0010);
    assert!(cap.requoted(0.001).is_err());
}

#[test]
fn a_curve_with_no_ladder_is_refused_by_name() {
    let pinned = solve_usd(&USD_QUOTES);
    let bare = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(pinned.curve()));
    let err = bare
        .under(&leg(Shift::Parallel(0.001)))
        .expect_err("no quotes to move");
    assert!(
        matches!(&err, ScenarioError::NoQuotes { selector } if selector == "rate_quotes(discount(USD))"),
        "{err:?}"
    );
    assert!(err.to_string().contains("no ladder"), "{err}");
    // A zero-rate shock re-pins bare, so its quotes are gone too.
    let shocked = usd_market(&USD_QUOTES)
        .under(&Scenario::parallel("up", 0.001))
        .expect("shocks");
    assert!(matches!(
        shocked.under(&leg(Shift::Parallel(0.001))),
        Err(ScenarioError::NoQuotes { .. })
    ));
}

#[test]
fn a_ladder_that_does_not_solve_is_refused_naming_the_leg() {
    let base = usd_market(&USD_QUOTES);
    // The deposit rate pushed to -200%: no positive discount factor prices it.
    let err = base
        .under(&leg(Shift::Bucket {
            from: d(2026, 2, 2),
            to: d(2026, 2, 2),
            shift: -20.0,
        }))
        .expect_err("does not solve");
    assert!(
        matches!(&err, ScenarioError::Refit { selector, .. } if selector == "rate_quotes(discount(USD))"),
        "{err:?}"
    );
}

#[test]
fn a_market_without_the_curve_is_carried_through() {
    let base = usd_market(&USD_QUOTES);
    let shocked = base
        .under(&Scenario::new("eur").with(
            Selector::rate_quotes(CurveId::Discount(CollateralSpec::Currency(eur()))),
            Shift::Parallel(0.01),
        ))
        .expect("nothing to move");
    assert_eq!(parameters(&shocked), parameters(&base));
}

#[test]
fn the_selector_spells_and_parses() {
    let selector: Selector = "rate_quotes(discount(USD))".parse().expect("parses");
    assert_eq!(selector, Selector::rate_quotes(usd_discount()));
    assert_eq!(selector.to_string(), "rate_quotes(discount(USD))");
    assert_eq!(
        " rate_quotes( projection(USD-SOFR) ) "
            .parse::<Selector>()
            .expect("trims"),
        Selector::rate_quotes(CurveId::Projection("USD-SOFR".into()))
    );
    for bad in [
        "rate_quotes()",
        "rate_quotes(credit(ACME/SeniorUnSec/XR14/USD))",
        "rate_quotes(USD)",
    ] {
        let err = bad.parse::<Selector>().expect_err("not a rate curve");
        assert!(err.to_string().contains("rate_quotes(CURVE)"), "{err}");
    }
    assert_ne!(
        "discount(USD)".parse::<Selector>().expect("a curve"),
        selector
    );
}

/// A future quoted on a sheet with a convexity adjustment keeps it when the
/// curve is solved again from moved quotes: the forward moves by the shift
/// and still sits below the futures rate by the adjustment.
#[test]
fn a_futures_convexity_adjustment_survives_the_re_solve() {
    let adjustment = 0.000_05;
    let price = 96.00;
    let sheet = helixrs::QuoteSheet::new()
        .with_convexity(
            "USD-SOFR-3M-FUT",
            helixrs::Locator::Contract("SEP27".to_owned()),
            price,
            adjustment,
        )
        .with("USD-SOFR-OIS", helixrs::Locator::Tenor(years(4)), 0.0425);
    let base = MarketContext::new(d(2026, 11, 18))
        .with_recipe_quotes(CollateralSpec::Currency(usd()), &sheet)
        .expect("binds");
    let forward = |market: &MarketContext| {
        let (start, end) = (d(2027, 9, 15), d(2027, 12, 15));
        let (curve, _) = market.curve(&usd_discount()).expect("pinned");
        let view = curve.view::<f64>();
        let tau = DayCountFraction::Act360.year_fraction(start, end);
        let (a, b) = (
            helixrs::YieldCurve::discount(&view, start).unwrap(),
            helixrs::YieldCurve::discount(&view, end).unwrap(),
        );
        (a / b - 1.0) / tau
    };
    let rate = (100.0 - price) / 100.0;
    assert!((forward(&base) - (rate - adjustment)).abs() < 1e-9);

    let shocked = base
        .under(&leg(Shift::Parallel(0.0010)))
        .expect("re-solves");
    let refit = shocked.curve_refit(&usd_discount()).expect("a refit");
    let AnyInstrument::RateFuture(f) = &*refit.calibration_instruments[0].instrument else {
        panic!("the future calibration instrument");
    };
    assert_eq!(f.convexity_adjustment, adjustment);
    assert!((forward(&shocked) - (rate + 0.0010 - adjustment)).abs() < 1e-9);
}
