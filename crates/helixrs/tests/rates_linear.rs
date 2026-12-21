//! The rates linear family, verified: the forward-rate agreement, the STIR
//! future, the zero-coupon swap and the tenor basis swap, each against fixed
//! figures recorded at full precision, plus the
//! structural invariants each instrument carries.
//!
//! # The reference fixtures
//!
//! EUR: valuation 2026-01-02, ESTR OIS 1Y/2Y/5Y/10Y at
//! 2.30/2.45/2.62/2.80%, EURIBOR-3M IRS at 2.55/2.72/2.91/3.11%, EURIBOR-6M
//! IRS at 2.68/2.85/3.04/3.24% — the curves `dual_curve_calibration` checks
//! against a bootstrap written out by hand. USD: SOFR OIS
//! 1Y/2Y/5Y/10Y at 4.12/4.25/4.48/4.71%, self-discounting.
//!
//! Figures are at full precision; printed digits are their roundings. FRA
//! `6x9`: fixing 2026-07-02, accrual 2026-07-06→10-06, par
//! **0.024934124967087534**, NPV **−5185.09385552545**. Future, 10 short at
//! 95.94: accrual 2026-01-02→04-02, rate **0.04056705969647645**, price
//! **95.94329403035235**, NPV **−82.35075880875797**. ZCS 5Y payer, 10M at
//! 2.90%: NPV **9216.787702726642**, par **0.02918748921243952**, flows
//! **1,547,088.422606373** / **−1,536,574.4691614846**. The curve holds the
//! forward flat past its last pillar, and the 10Y calibration instrument's last index window
//! reads a day beyond it; `dual_curve_calibration` holds that curve to a
//! bootstrap written out by hand. Basis 5Y 3s6s, 10M: NPV at zero spread **−60221.76015076763**,
//! spread-leg bpv **4745.939223367471**, fair **0.0012689113222153195**.
//!
//! # Oracle
//!
//! Every figure above is one of Helixio's own values, pinned to detect
//! regressions. The curves under them are the ones `dual_curve_calibration`
//! holds to its by-hand bootstrap.

use crate::common::pricing::{every_mode, npv};
use crate::common::{d, eur, usd};
use std::sync::Arc;

use helixrs::cashflows::legs::NoCurve;
use helixrs::{
    AnyCoupon, AnyInstrument, Book, CurveId, Direction, Leg, MarketInputId, Trade,
    accumulated_float_leg, spot_effective_date, swap_builder_on_index,
};
use helixrs::{
    AnyTemplate, BusinessDayConvention, DayCountFraction, FixingStore, FxRates, Period, PeriodUnit,
};
use jiff::civil::Date;

use helixrs::MarketDataError;
use helixrs::statics::templates::registry;

use helixrs::{
    AccrualCompounding, Calibrated, CalibrationInstrument, CollateralSpec, Curve,
    ForwardRateAgreement, MarketContext, PiecewiseDiscount, Priceable, PricingError,
    PricingRiskFactors, RateFuture, Reset, TenorBasisSwap, Tolerance, YieldCurve, ZeroCouponSwap,
    calibrate_on, calibrate_with_on, fra_settlement, futures_convexity, futures_price,
};

fn months(n: i32) -> Period {
    Period::new(n, PeriodUnit::Month)
}

const VALUATION: (i32, u32, u32) = (2026, 1, 2);
const NOTIONAL: f64 = 10_000_000.0;
const TENORS: [i32; 4] = [1, 2, 5, 10];
const ESTR: [f64; 4] = [0.0230, 0.0245, 0.0262, 0.0280];
const EURIBOR_3M: [f64; 4] = [0.0255, 0.0272, 0.0291, 0.0311];
const EURIBOR_6M: [f64; 4] = [0.0268, 0.0285, 0.0304, 0.0324];
const SOFR: [f64; 4] = [0.0412, 0.0425, 0.0448, 0.0471];

fn valuation() -> Date {
    d(VALUATION.0, VALUATION.1, VALUATION.2)
}

// --- the fixtures ---------------------------------------------------------------

fn last_payment_date(swap: &AnyInstrument) -> Date {
    let legs = match swap {
        AnyInstrument::Vanilla(s) => [&s.fixed, &s.floating],
        AnyInstrument::Ois(s) => [&s.fixed, &s.floating],
        _ => panic!("a swap"),
    };
    legs.iter()
        .flat_map(|leg| leg.coupons().iter().map(AnyCoupon::payment_date))
        .max()
        .expect("a coupon")
}

/// A par-swap ladder for `index` from its registered template, pillars at
/// each swap's final payment date.
fn ladder(index: &str, template: &str, quotes: &[f64]) -> Vec<CalibrationInstrument> {
    let (spot_lag, calendar, bdc) = match registry::lookup(template).expect("a registered template")
    {
        AnyTemplate::Ois(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        AnyTemplate::Vanilla(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        _ => panic!("a swap template"),
    };
    let spot = spot_effective_date(&calendar, valuation(), spot_lag, bdc);
    TENORS
        .iter()
        .zip(quotes)
        .map(|(years, quote)| {
            // Unadjusted: the schedule measures back from it and rolls it.
            let termination = calendar.advance(
                spot,
                Period::new(*years, PeriodUnit::Year),
                BusinessDayConvention::Unadjusted,
                false,
            );
            let swap = swap_builder_on_index(spot, termination, index)
                .expect("a registered index")
                .with_notional(NOTIONAL)
                .with_fixed_rate(*quote)
                .build()
                .expect("well specified");
            CalibrationInstrument::par(last_payment_date(&swap), swap, *quote)
        })
        .collect()
}

fn as_curve(c: &Calibrated) -> Curve {
    Curve::Piecewise(c.curve.clone())
}

/// ESTR discount, EURIBOR-3M and -6M projections.
fn eur_curves() -> (Curve, Curve, Curve) {
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let tol = Tolerance::default();
    let estr = calibrate_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &ladder("EUR-ESTR", "EUR-ESTR-OIS", &ESTR),
        &helixrs::CalibrationOptions {
            tolerance: tol,
            ..Default::default()
        },
    )
    .expect("the OIS ladder");
    let disc = as_curve(&estr);
    let e3m = calibrate_with_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &ladder("EUR-EURIBOR-3M", "EUR-EURIBOR-3M-IRS", &EURIBOR_3M),
        &disc,
        &helixrs::CalibrationOptions {
            tolerance: tol,
            ..Default::default()
        },
    )
    .expect("the 3M ladder");
    let e6m = calibrate_with_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &ladder("EUR-EURIBOR-6M", "EUR-EURIBOR-6M-IRS", &EURIBOR_6M),
        &disc,
        &helixrs::CalibrationOptions {
            tolerance: tol,
            ..Default::default()
        },
    )
    .expect("the 6M ladder");
    (disc, as_curve(&e3m), as_curve(&e6m))
}

fn eur_market() -> MarketContext {
    let (disc, e3m, e6m) = eur_curves();
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(disc))
        .with_projection("EUR-EURIBOR-3M", Arc::new(e3m))
        .with_projection("EUR-EURIBOR-6M", Arc::new(e6m))
}

/// The SOFR self-discounting curve.
fn sofr_curve() -> Curve {
    let out = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &ladder("USD-SOFR", "USD-SOFR-OIS", &SOFR),
        &helixrs::CalibrationOptions::default(),
    )
    .expect("the SOFR ladder");
    as_curve(&out)
}

/// A flat continuously-compounded curve referenced at `valuation`.
fn flat(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2036, 1, 2)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"))
}

/// SOFR projected; discounted on `discount`.
fn usd_market(discount: Curve) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount))
        .with_projection("USD-SOFR", Arc::new(sofr_curve()))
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

fn fra_template() -> helixrs::statics::templates::FraTemplate {
    let AnyTemplate::Fra(t) = registry::lookup("EUR-EURIBOR-3M-FRA").expect("registered") else {
        panic!("a FRA template")
    };
    t
}

fn fra(forward_start: Option<Period>, struck: f64) -> ForwardRateAgreement {
    ForwardRateAgreement::from_template(
        &fra_template(),
        valuation(),
        forward_start,
        NOTIONAL,
        struck,
    )
}

fn future(contracts: f64, traded: f64) -> RateFuture {
    let AnyTemplate::Future(t) = registry::lookup("USD-SOFR-3M-FUT").expect("registered") else {
        panic!("a future template")
    };
    RateFuture::from_template(&t, valuation(), contracts, traded)
        .with_position(helixrs::Position::Short)
}

fn zcs(fixed_rate: f64) -> ZeroCouponSwap {
    let AnyTemplate::Zcs(t) = registry::lookup("EUR-EURIBOR-3M-ZCS").expect("registered") else {
        panic!("a ZCS template")
    };
    ZeroCouponSwap::from_template(
        &t,
        valuation(),
        Period::new(5, PeriodUnit::Year),
        NOTIONAL,
        fixed_rate,
    )
}

/// The fixture's 3s6s: the spread received on the 3M leg against the 6M leg —
/// the template's legs in the other order.
fn basis(spread: f64) -> TenorBasisSwap {
    let AnyTemplate::TenorBasis(t) =
        registry::lookup("EUR-EURIBOR-6M-3M-BASIS").expect("registered")
    else {
        panic!("a basis template")
    };
    TenorBasisSwap::from_legs(
        &t.base,
        &t.spread,
        d(2026, 1, 6),
        d(2031, 1, 6),
        NOTIONAL,
        spread,
    )
    .expect("a basis swap")
}

/// A leg whose index code is not registered is refused by name, with the
/// codes that would have been accepted: a template is plain data, so a typo
/// in one is a reported error rather than a panic that takes the pricing
/// thread down.
#[test]
fn an_unknown_basis_index_is_refused_by_name() {
    let AnyTemplate::TenorBasis(t) =
        registry::lookup("EUR-EURIBOR-6M-3M-BASIS").expect("registered")
    else {
        panic!("a basis template")
    };
    let mut mistyped = t.spread.clone();
    mistyped.index_code = "EUR-EURIBOR-4M".to_owned();
    let err = TenorBasisSwap::from_legs(
        &mistyped,
        &t.base,
        d(2026, 1, 6),
        d(2031, 1, 6),
        NOTIONAL,
        0.001,
    )
    .expect_err("an unregistered index");
    let helixrs::CurveError::UnknownIndex(detail) = &err else {
        panic!("UnknownIndex, got {err:?}")
    };
    assert_eq!(detail.index, "EUR-EURIBOR-4M");
    assert!(detail.known.iter().any(|c| c == "EUR-EURIBOR-6M"));
    assert!(detail.known.iter().any(|c| c == "USD-SOFR"));

    // The same through the template calibration instrument builder, which has a typed error.
    let mut template = t.clone();
    template.base.index_code = "EUR-EURIBOR-4M".to_owned();
    let err = helixrs::products::tenor_basis_calibration_instrument(
        "EUR-TYPO",
        &AnyTemplate::TenorBasis(template),
        d(2026, 1, 6),
        Period::new(5, PeriodUnit::Year),
        0.001,
        NOTIONAL,
    )
    .expect_err("an unregistered index");
    assert!(err.to_string().contains("EUR-EURIBOR-4M"), "{err}");
}

// --- the seam -----------------------------------------------------------------

#[test]
fn a_missing_second_projection_names_its_key() {
    let (disc, e3m, _) = eur_curves();
    let no_6m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(disc))
        .with_projection("EUR-EURIBOR-3M", Arc::new(e3m));
    let lifted = no_6m.lift::<f64>();
    let view = no_6m.view(&lifted).expect("layout");
    let Err(err) = view.resolve(&basis(0.0).risk_factors().expect("declares")) else {
        panic!("a market without the 6M curve must not resolve")
    };
    match err {
        PricingError::MissingCurve { key, .. } => assert!(key.contains("EUR-EURIBOR-6M"), "{key}"),
        other => panic!("wrong error: {other}"),
    }
}

// --- the forward-rate agreement -------------------------------------------------

#[test]
fn the_fra_strip_reproduces() {
    let m = eur_market();
    let strip = [
        (
            None,
            (2026, 1, 2),
            (2026, 1, 6),
            (2026, 4, 7),
            0.024_933_263_328_240_58,
            -5_190.219_692_247_352,
            -5_191.531_018_319_528,
        ),
        (
            Some(3),
            (2026, 4, 1),
            (2026, 4, 7),
            (2026, 7, 7),
            0.024_933_263_328_240_58,
            -5_160.476_343_538_884,
            -5_191.531_018_319_528,
        ),
        (
            Some(6),
            (2026, 7, 2),
            (2026, 7, 6),
            (2026, 10, 6),
            0.024_934_124_967_087_534,
            -5_185.093_855_525_45,
            -5_246.030_427_443_442,
        ),
        (
            Some(9),
            (2026, 10, 2),
            (2026, 10, 6),
            (2027, 1, 6),
            0.024_934_124_967_087_534,
            -5_155.054_301_699_466,
            -5_246.030_427_443_442,
        ),
    ];
    for (start, fixing, s, e, par, value, settlement) in strip {
        let f = fra(start.map(months), 0.0270);
        assert_eq!(f.fixing_date, d(fixing.0, fixing.1, fixing.2));
        assert_eq!(f.accrual_start, d(s.0, s.1, s.2));
        assert_eq!(f.accrual_end, d(e.0, e.1, e.2));
        let fair = with_view(&f, &m, |v| f.par_rate(v).expect("prices"));
        let settle = with_view(&f, &m, |v| fra_settlement(&f, v).expect("prices"));
        assert!((fair - par).abs() < 1e-12, "{start:?}: par {fair} vs {par}");
        assert!(
            (settle - settlement).abs() < 1e-6,
            "{start:?}: settlement {settle} vs {settlement}"
        );
        let v = npv(&f, &m);
        assert!((v - value).abs() < 1e-6, "{start:?}: NPV {v} vs {value}");
    }
}

#[test]
fn a_fra_at_its_fair_rate_is_worthless_and_the_receiver_mirrors_the_payer() {
    let m = eur_market();
    let f = fra(Some(months(6)), 0.0270);
    let fair = with_view(&f, &m, |v| f.par_rate(v).expect("prices"));
    let at_par = fra(Some(months(6)), fair);
    assert!(npv(&at_par, &m).abs() < 1e-9, "{}", npv(&at_par, &m));
    // Struck below fair, the payer of the strike gains; the receiver is the mirror.
    let cheap = fra(Some(months(6)), 0.0200);
    assert!(npv(&cheap, &m) > 0.0);
    assert_eq!(
        npv(&cheap.clone().with_side(helixrs::Side::Receiver), &m),
        -npv(&cheap, &m)
    );
    // A contract whose settlement date has passed is worth nothing.
    let mut settled = fra(None, 0.0270);
    settled.accrual_start = d(2025, 12, 1);
    settled.fixing_date = d(2025, 11, 27);
    assert_eq!(npv(&settled, &m), 0.0);
}

/// A FRA fixing today reads the print once it has been published and
/// projects until then — the rule every coupon applies.
#[test]
fn a_fra_fixing_today_reads_the_print_once_it_is_out() {
    let m = eur_market();
    let mut f = fra(Some(months(6)), 0.0270);
    f.fixing_date = valuation();
    let projected = with_view(&f, &m, |v| f.par_rate(v).expect("projects"));
    let printed = m.clone().with_fixings(
        FixingStore::from_observations(&[(f.index.as_str(), valuation(), 0.0512)])
            .expect("well formed"),
    );
    let read = with_view(&f, &printed, |v| f.par_rate(v).expect("reads"));
    assert_eq!(read, 0.0512);
    assert!((projected - 0.0512).abs() > 1e-4, "projected {projected}");

    // The day after, the print is history and must be there.
    let mut stale = f.clone();
    stale.fixing_date = valuation() - jiff::Span::new().days(1);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&stale.risk_factors().expect("declares"))
        .expect("resolves");
    assert!(matches!(
        stale.par_rate(&resolved),
        Err(helixrs::PricingError::MarketData(_))
    ));
}

// --- the STIR future -------------------------------------------------------------

#[test]
fn the_futures_position_reproduces() {
    let m = usd_market(sofr_curve());
    let f = future(10.0, 95.94);
    assert_eq!(f.accrual_start, d(2026, 1, 2));
    assert_eq!(f.accrual_end, d(2026, 4, 2));
    assert_eq!(f.price_point_value(), 2_500.0);
    assert_eq!(f.basis_point_value(), 250.0);
    assert_eq!(f.notional(), 10_000_000.0);
    let rate = with_view(&f, &m, |v| f.par_rate(v).expect("prices"));
    let price = with_view(&f, &m, |v| futures_price(&f, v).expect("prices"));
    assert!(
        (rate - 0.040_567_059_696_476_45).abs() < 1e-12,
        "rate {rate}"
    );
    assert!(
        (price - 95.943_294_030_352_35).abs() < 1e-9,
        "price {price}"
    );
    let value = npv(&f, &m);
    assert!((value + 82.350_758_808_757_97).abs() < 1e-8, "NPV {value}");
    // By hand: contracts × PPV × (model − traded), short.
    assert_eq!(value, -(price - 95.94) * 10.0 * 2_500.0);
    // Marked at the model price the position is worth nothing.
    assert!(npv(&future(10.0, price), &m).abs() < 1e-9);
}

#[test]
fn the_discount_curve_does_not_enter_the_future() {
    let f = future(10.0, 95.94);
    let low = npv(&f, &usd_market(flat(0.0010)));
    let high = npv(&f, &usd_market(flat(0.2000)));
    assert_eq!(low, high);
    // And the risk pass shows no row on the discount curve.
    let m = usd_market(flat(0.045));
    let book = Book::new()
        .with(Trade::new("SR3H26", AnyInstrument::RateFuture(f), 1.0))
        .reporting_in(usd());
    let (_, risk) = book.risk_on(&m).expect("values and risks");
    let discount_rows = risk
        .entries()
        .iter()
        .filter(|e| {
            matches!(
                &e.id,
                MarketInputId::CurveNode {
                    curve: CurveId::Discount(_),
                    ..
                }
            ) && e.value != 0.0
        })
        .count();
    assert_eq!(
        discount_rows, 0,
        "a margined future has no discount sensitivity"
    );
    let projection_rows = risk
        .entries()
        .iter()
        .filter(|e| {
            matches!(
                &e.id,
                MarketInputId::CurveNode {
                    curve: CurveId::Projection(_),
                    ..
                }
            ) && e.value != 0.0
        })
        .count();
    assert!(
        projection_rows > 0,
        "the rate is read off the projection curve"
    );
}

#[test]
fn the_convexity_adjustment_is_applied_in_the_calibration_orientation() {
    let m = usd_market(sofr_curve());
    let plus = future(10.0, 95.94).with_convexity_adjustment(0.0015);
    let minus = future(10.0, 95.94).with_convexity_adjustment(-0.0015);
    let (p, q) = (
        with_view(&plus, &m, |v| futures_price(&plus, v).expect("prices")),
        with_view(&minus, &m, |v| futures_price(&minus, v).expect("prices")),
    );
    // Rate up by the adjustment, price down by 100× it: negating moves the
    // price by exactly twice.
    assert!((q - p - 2.0 * 0.15).abs() < 1e-12, "{}", q - p);
}

// --- the averaged one-month future ------------------------------------------------

/// One `USD-SOFR-1M-FUT` contract over a stated month.
fn monthly(start: Date, end: Date) -> RateFuture {
    let AnyTemplate::Future(t) = registry::lookup("USD-SOFR-1M-FUT").expect("registered") else {
        panic!("a future template")
    };
    RateFuture::between(&t, start, end, 1.0, 100.0)
}

fn prints(future: &RateFuture) -> &[Reset] {
    let Some(AnyCoupon::MultiReset(strip)) = &future.overnight else {
        panic!("an averaged future")
    };
    &strip.resets
}

/// The same contract on its term forward.
fn on_term(future: &RateFuture) -> RateFuture {
    let mut term = future.clone();
    term.overnight = None;
    term
}

fn rate_of(future: &RateFuture, market: &MarketContext) -> Result<f64, PricingError> {
    with_view(future, market, |v| future.par_rate(v))
}

#[test]
fn a_month_opening_on_a_holiday_takes_the_previous_print() {
    // 1 January 2022 is a Saturday holiday: its first two days carry Friday
    // 31 December's print, whose own span runs to Monday 3 January.
    let f = monthly(d(2022, 1, 1), d(2022, 2, 1));
    let strip = prints(&f);
    let first = &strip[0];
    assert_eq!(first.fixing_date, d(2021, 12, 31));
    assert_eq!(
        (first.accrual_start, first.accrual_end, first.tau),
        (d(2022, 1, 1), d(2022, 1, 3), 2.0 / 360.0)
    );
    assert_eq!(
        (first.window.start, first.window.end, first.window.tau),
        (d(2021, 12, 31), d(2022, 1, 3), 3.0 / 360.0)
    );
    // The strip is contiguous and closes on the last day of the month.
    for pair in strip.windows(2) {
        assert_eq!(pair[0].window.end, pair[1].fixing_date);
        assert_eq!(pair[0].accrual_end, pair[1].accrual_start);
    }
    let last = strip.last().expect("a print");
    assert_eq!(
        (last.fixing_date, last.window.end),
        (d(2022, 1, 31), d(2022, 2, 1))
    );
    // Every calendar day of the month is counted exactly once.
    let total: f64 = strip.iter().map(|p| p.tau).sum();
    assert!((total - 31.0 / 360.0).abs() < 1e-15, "weights {total}");
    // CME SR1: 5,000,000 on a fixed twelfth.
    assert_eq!(f.notional(), 5_000_000.0);
    assert!((f.basis_point_value() - 5_000_000.0 / 12.0 / 10_000.0).abs() < 1e-12);
}

#[test]
fn a_flat_curve_shows_the_averaging_convexity() {
    let curve = || Arc::new(flat(0.05));
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), curve())
        .with_projection("USD-SOFR", curve());
    // April 2026 opens on a business day, so no print is carried in.
    let averaged = monthly(d(2026, 4, 1), d(2026, 5, 1));
    let term = on_term(&averaged);
    let a = rate_of(&averaged, &m).expect("prices");
    let t = rate_of(&term, &m).expect("prices");
    // Compounding the prints beats averaging them by r²T/2 to leading order.
    // Each print compounds inside its own span, so the gap is short of that
    // by the spans' own share, `r²Σδ²/2τ`: a weekend print's three days.
    let tau = 30.0 / 360.0;
    let gap = t - a;
    let leading = a * a * tau / 2.0;
    let spans: f64 = prints(&averaged)
        .iter()
        .map(|p| p.window.tau * p.window.tau)
        .sum();
    let next = a * a * (tau - spans / tau) / 2.0;
    assert!(gap > 0.0, "term {t} averaged {a}");
    assert!((gap / leading - 1.0).abs() < 0.07, "gap {gap} vs {leading}");
    assert!((gap / next - 1.0).abs() < 0.01, "gap {gap} vs {next}");
    // About a basis point at 5% on a monthly contract.
    assert!(gap > 0.5e-4 && gap < 2e-4, "gap {gap}");
}

#[test]
fn a_past_print_reads_the_store_and_a_missing_one_refuses() {
    // January 2026 opens on New Year's Day; valued on 2 January, its first
    // print is 31 December, already published.
    let f = monthly(d(2026, 1, 1), d(2026, 2, 1));
    assert_eq!(prints(&f)[0].fixing_date, d(2025, 12, 31));
    let err = rate_of(&f, &usd_market(sofr_curve())).expect_err("a missing print");
    assert!(
        matches!(
            &err,
            PricingError::MarketData(MarketDataError::MissingFixing { index, date })
                if &**index == "USD-SOFR" && *date == d(2025, 12, 31)
        ),
        "{err:?}"
    );
    // The chain reaches the market-data error a lookup of the same print
    // raises: the valuation's failure names its cause.
    let cause = std::error::Error::source(&err).expect("a cause");
    assert!(
        matches!(
            cause.downcast_ref::<MarketDataError>(),
            Some(MarketDataError::MissingFixing { index, date })
                if &**index == "USD-SOFR" && *date == d(2025, 12, 31)
        ),
        "{cause:?}"
    );
    let with = |observations: &[(&str, Date, f64)]| {
        let m = usd_market(sofr_curve())
            .with_fixings(FixingStore::from_observations(observations).expect("a store"));
        rate_of(&f, &m).expect("prices")
    };
    // 31 December carries one day of the month, 1 January.
    let lo = with(&[("USD-SOFR", d(2025, 12, 31), 0.03)]);
    let hi = with(&[("USD-SOFR", d(2025, 12, 31), 0.05)]);
    assert!(((hi - lo) - 0.02 / 31.0).abs() < 1e-15, "{}", hi - lo);
    // Today's print, Friday 2 January over three days, is read once
    // published and projected until then.
    let today = |rate: f64| {
        with(&[
            ("USD-SOFR", d(2025, 12, 31), 0.04),
            ("USD-SOFR", d(2026, 1, 2), rate),
        ])
    };
    let projected = with(&[("USD-SOFR", d(2025, 12, 31), 0.04)]);
    assert!(((today(0.05) - today(0.03)) - 0.02 * 3.0 / 31.0).abs() < 1e-15);
    assert!(projected != today(0.05) && projected != today(0.03));
}

#[test]
fn a_term_template_is_unchanged() {
    let AnyTemplate::Future(t) = registry::lookup("USD-SOFR-3M-FUT").expect("registered") else {
        panic!("a future template")
    };
    assert_eq!(t.accumulation, Some(AccrualCompounding::Compounded));
    let f = future(10.0, 95.94);
    assert!(matches!(f.overnight, Some(AnyCoupon::Overnight(_))));
    // The template books the contract the bare constructor books, plus its
    // compounded strip.
    let bare = RateFuture::new(helixrs::RateFutureTerms {
        index: "USD-SOFR".into(),
        currency: usd(),
        accrual_start: d(2026, 1, 2),
        accrual_end: d(2026, 4, 2),
        day_count: DayCountFraction::Act360,
        contracts: 10.0,
        contract_notional: 1_000_000.0,
        contract_accrual: 0.25,
        traded_price: 95.94,
    })
    .with_position(helixrs::Position::Short);
    assert_eq!(on_term(&f), bare);
    // Wholly projected, the compounded strip telescopes to the term forward:
    // the rate the bare three-month accrual reads.
    let m = usd_market(sofr_curve());
    let rate = rate_of(&f, &m).expect("prices");
    let term = rate_of(&bare, &m).expect("prices");
    assert!((rate - term).abs() < 1e-15, "{rate:e} vs {term:e}");
    assert!(
        (rate - f64::from_bits(4_586_007_150_473_636_480)).abs() < 1e-15,
        "{rate:e}"
    );
}

#[test]
fn the_reference_monthly_contracts_reprice_on_its_curve() {
    // A recorded 2021-10-25 SOFR bootstrap, log-linear: its nodes through
    // June 2022.
    let today = d(2021, 10, 25);
    let nodes = [
        (d(2021, 12, 1), 0.999_932_169_087_293_5),
        (d(2022, 1, 1), 0.999_865_009_379_855),
        (d(2022, 2, 1), 0.999_790_815_376_109_1),
        (d(2022, 3, 1), 0.999_727_830_685_547_2),
        (d(2022, 6, 15), 0.999_362_942_745_942_1),
    ];
    let curve = || {
        Arc::new(Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(today, &nodes).expect("a curve"),
        ))
    };
    let m = MarketContext::new(today)
        .with_discount(CollateralSpec::Currency(usd()), curve())
        .with_projection("USD-SOFR", curve());
    // Each contract's price as read back off that curve. Three are their quotes
    // to 2e-12 in rate; December is not. Its last print, 31 December, spans to
    // 3 January, past its own node and into the segment January's node sets
    // after it: on the final curve December's TERM rate sits on its 99.922
    // quote, and its average is 1.73e-6 away.
    let contracts = [
        (d(2021, 11, 1), d(2021, 12, 1), 99.933_999_999_797_32),
        (d(2021, 12, 1), d(2022, 1, 1), 99.921_824_175_500_1),
        (d(2022, 1, 1), d(2022, 2, 1), 99.913_999_999_863_1),
        (d(2022, 2, 1), d(2022, 3, 1), 99.918_999_999_988_39),
    ];
    let mut misses = Vec::new();
    for (start, end, price) in contracts {
        let averaged = monthly(start, end);
        let rate = rate_of(&averaged, &m).expect("prices");
        let quoted = (100.0 - price) / 100.0;
        assert!(
            (rate - quoted).abs() < 1e-12,
            "{start}: {rate:e} vs {quoted:e}"
        );
        let term = on_term(&averaged);
        misses.push(rate_of(&term, &m).expect("prices") - rate);
    }
    // The term rate misses the ordinary months by the averaging convexity,
    // ~2e-8, and the two either side of the holiday by ~1.8e-6.
    for (miss, lo, hi) in [
        (misses[0], 1e-8, 3e-8),
        (misses[1], -2e-6, -1.5e-6),
        (misses[2], 1.5e-6, 2e-6),
        (misses[3], 1e-8, 3e-8),
    ] {
        assert!(miss > lo && miss < hi, "{misses:?}");
    }
}

// --- the zero-coupon swap --------------------------------------------------------

#[test]
fn the_zero_coupon_swap_reproduces() {
    let m = eur_market();
    let s = zcs(0.0290);
    assert_eq!(s.effective, d(2026, 1, 6));
    assert_eq!(s.maturity, d(2031, 1, 6));
    let value = npv(&s, &m);
    assert!((value - 9_216.787_702_726_642).abs() < 1e-6, "NPV {value}");
    let par = with_view(&s, &m, |v| s.par_rate(v).expect("prices"));
    assert!((par - 0.029_187_489_212_439_52).abs() < 1e-12, "par {par}");
    let float = with_view(&s, &m, |v| s.floating_amount(v).expect("prices"));
    assert!(
        (float - 1_547_088.422_606_373).abs() < 1e-6,
        "float {float}"
    );
    let fixed = s.fixed_amount(0.0290);
    assert!(
        (fixed - 1_536_574.469_161_484_6).abs() < 1e-6,
        "fixed {fixed}"
    );
    // The receiver is the mirror.
    assert_eq!(
        npv(&s.clone().with_side(helixrs::Side::Receiver), &m),
        -value
    );
}

#[test]
fn par_is_worthless_and_the_telescope_does_not_close() {
    let m = eur_market();
    let s = zcs(0.0290);
    let par = with_view(&s, &m, |v| s.par_rate(v).expect("prices"));
    let at_par = s.clone().with_fixed_rate(par);
    assert!(npv(&at_par, &m).abs() < 1e-6, "{}", npv(&at_par, &m));
    // The windows do not tile the accruals, so the product of index-window
    // forwards is not the discount-factor ratio: the gap is recorded.
    let (_, e3m, _) = eur_curves();
    let v = e3m.view::<f64>();
    let telescoped = NOTIONAL
        * (v.discount(s.effective).expect("in range") / v.discount(s.maturity).expect("in range")
            - 1.0);
    let float = with_view(&s, &m, |view| s.floating_amount(view).expect("prices"));
    assert!(
        (float - telescoped - 113.530).abs() < 5e-4,
        "gap {}",
        float - telescoped
    );
    // No margin lives inside a compounding side.
    assert!(matches!(
        with_view(&s, &m, |view| s.par_spread(view)),
        Err(PricingError::UnsupportedForProduct { .. })
    ));
}

// --- the tenor basis swap --------------------------------------------------------

#[test]
fn the_basis_swap_reproduces() {
    let m = eur_market();
    let at_zero = basis(0.0);
    let value = npv(&at_zero, &m);
    assert!((value + 60_221.760_150_767_63).abs() < 1e-6, "NPV {value}");
    let bpv = with_view(&at_zero, &m, |v| {
        at_zero.spread_leg.bpv(&v.disc).expect("prices")
    });
    assert!((bpv - 4_745.939_223_367_471).abs() < 1e-6, "bpv {bpv}");
    let fair = with_view(&at_zero, &m, |v| at_zero.par_spread(v).expect("prices"));
    assert!(
        (fair - 0.001_268_911_322_215_319_5).abs() < 1e-12,
        "fair {fair}"
    );
    // The breakeven by hand: −NPV / annuity.
    assert!((fair + value / (bpv / 1e-4)).abs() < 1e-15);
}

#[test]
fn the_basis_swap_is_affine_in_its_spread_and_worthless_at_par() {
    let m = eur_market();
    let at = |s: f64| npv(&basis(s), &m);
    let (lo, mid, hi) = (at(0.0), at(0.001), at(0.002));
    assert!(
        (hi - 2.0 * mid + lo).abs() < 1e-9 * mid.abs(),
        "{}",
        hi - 2.0 * mid + lo
    );
    let fair = with_view(&basis(0.0005), &m, |v| {
        basis(0.0005).par_spread(v).expect("prices")
    });
    assert!(at(fair).abs() < 1e-6, "at par: {}", at(fair));
}

// --- identity ---------------------------------------------------------------------

#[test]
fn the_family_values_identically_in_every_mode() {
    let m = eur_market();
    for (name, (a, b, c)) in [
        ("fra", every_mode(&fra(Some(months(6)), 0.0270), &m)),
        ("zcs", every_mode(&zcs(0.0290), &m)),
        ("basis", every_mode(&basis(0.0005), &m)),
        (
            "future",
            every_mode(&future(10.0, 95.94), &usd_market(sofr_curve())),
        ),
    ] {
        assert_eq!(a, b, "{name}: passive vs forward");
        assert_eq!(a, c, "{name}: passive vs reverse");
    }
}

// --- a zero-coupon swap's legs are the sides it prices -------------------------

/// **The gate.** Each leg a zero-coupon swap hands out values the way the swap
/// uses it — not to a tolerance.
///
/// Before a leg knew how its coupons combine, `legs()` handed out the floating
/// strip and `Leg::npv` *summed* it, while the swap took the product. On this
/// fixture the two were about a pound apart on ten million over five years: a
/// ratio of 1.0000, which is exactly what makes it dangerous. A caller building
/// risk on the leg would have been building it on a second valuation path.
#[test]
fn each_leg_of_a_zero_coupon_swap_values_as_the_swap_uses_it() {
    let s = zcs(0.0290);
    let m = eur_market();
    let (fixed_leg, floating_leg) = {
        let legs = AnyInstrument::Zcs(Box::new(s.clone()));
        let legs = legs.legs().expect("a zero-coupon swap declares two legs");
        assert_eq!(legs.len(), 2, "fixed then floating");
        (legs[0].clone(), legs[1].clone())
    };

    // The legs carry the trade's own directions: a payer pays fixed and
    // receives floating. The swap's `*_amount` helpers are **unsigned** — they
    // read the leg's accumulated amount, which carries no direction — so each
    // leg's own value is that amount signed by the side it is on.
    assert_eq!(
        (fixed_leg.direction(), floating_leg.direction()),
        (Direction::Pay, Direction::Receive),
        "a payer pays fixed and receives floating"
    );

    let float_pv = with_view(&s, &m, |v| {
        floating_leg
            .npv::<f64, _>(&v.disc, v, &v.fixings)
            .expect("prices")
    });
    let swap_float_pv = with_view(&s, &m, |v| {
        let amount = s.floating_amount(v).expect("projects");
        amount * v.disc.discount(s.maturity).expect("a factor")
    });
    assert_eq!(
        float_pv, swap_float_pv,
        "the floating leg does not value the way the swap uses it"
    );

    let fixed_pv = with_view(&s, &m, |v| {
        fixed_leg
            .npv::<f64, _>(&v.disc, v, &v.fixings)
            .expect("prices")
    });
    let swap_fixed_pv = with_view(&s, &m, |v| {
        -s.fixed_amount(s.fixed_rate()) * v.disc.discount(s.maturity).expect("a factor")
    });
    assert_eq!(
        fixed_pv, swap_fixed_pv,
        "the fixed leg likewise, on the side the swap puts it"
    );

    // And the two sides compose into the whole swap — by **sum**, because each
    // leg already carries its own sign. Not bit-identical, and for a stated
    // reason: the swap discounts the *difference* once, where summing the legs
    // discounts each side and adds — the same quantity associated differently,
    // which costs a few parts in 1e12.
    let composed = float_pv + fixed_pv;
    let whole = npv(&s, &m);
    assert!(
        (composed - whole).abs() <= 1e-9 * whole.abs(),
        "the legs do not compose into the swap: {composed} vs {whole}"
    );

    // A receiver is the other side, and its legs are flipped with it rather
    // than the orientation being remembered only in `side`.
    let r = zcs(0.0290).with_side(helixrs::Side::Receiver);
    let legs = AnyInstrument::Zcs(Box::new(r));
    let legs = legs.legs().expect("two legs");
    assert_eq!(
        (legs[0].direction(), legs[1].direction()),
        (Direction::Receive, Direction::Pay),
        "a receiver receives fixed and pays floating"
    );
}

/// The distinction the accumulation exists for: summing a zero-coupon leg's
/// coupons is a *different number* from compounding them, so a leg that did not
/// know which rule it follows could not be right for both.
#[test]
fn summing_a_zero_coupon_strip_is_not_compounding_it() {
    let s = zcs(0.0290);
    let m = eur_market();
    let compounded = with_view(&s, &m, |v| {
        s.floating
            .npv::<f64, _>(&v.disc, v, &v.fixings)
            .expect("prices")
    });
    // The same coupons, told to pay separately.
    let summed_leg = Leg::new(s.floating.coupons().to_vec(), s.floating.direction());
    let summed = with_view(&s, &m, |v| {
        summed_leg
            .npv::<f64, _>(&v.disc, v, &v.fixings)
            .expect("prices")
    });
    // Materially different money. How *close* they are is a property of the
    // curve — on a flat one the gap is parts per million, on this fixture's
    // shape it is under a percent — so the assertion is on the money, which is
    // wrong either way, rather than on a ratio that would only hold here.
    assert!(
        (compounded - summed).abs() > 1.0,
        "the two rules gave the same money ({compounded} vs {summed}), so this \
         fixture cannot tell them apart — pick one that can"
    );
}

/// The fixed side accrues its rate over the life; it is not a strip of one.
/// `(1 + K)^τ` and `1 + K·τ` are different numbers and the market means the
/// first.
#[test]
fn the_fixed_side_accrues_rather_than_compounding_a_strip_of_one() {
    let s = zcs(0.0290);
    let accrued = s.fixed_amount(0.0290);
    let as_a_strip = {
        let strip =
            accumulated_float_leg(s.fixed.coupons().to_vec(), s.fixed.direction(), s.maturity);
        strip
            .accumulated_amount::<f64, _>(&NoCurve, &FixingStore::new().view::<f64>(), valuation())
            .expect("a fixed coupon needs no market")
    };
    assert!(
        (accrued - as_a_strip).abs() > 1.0,
        "compounded accrual and a one-period strip agreed, so the fixture cannot \
         tell them apart: {accrued} vs {as_a_strip}"
    );
    assert!(
        accrued > as_a_strip,
        "compounding over five years earns more"
    );
}

/// The stated adjustment reads back as a rate, and a contract with none
/// reads zero.
#[test]
fn the_convexity_adjustment_reads_back() {
    let m = usd_market(sofr_curve());
    let stated = future(10.0, 95.94).with_convexity_adjustment(0.0015);
    let plain = future(10.0, 95.94);
    let read = |f: &RateFuture| with_view(f, &m, |v| futures_convexity(f, v).expect("reads"));
    assert!((read(&stated) - 0.0015).abs() < 1e-15, "{}", read(&stated));
    assert_eq!(read(&plain), 0.0);
}

/// Differentiate with respect to the published decimal fixing. At settlement
/// the signed amount has no discount-curve dependence.
#[test]
fn fra_settlement_fixing_derivatives_match_the_quotient_rule() {
    use helixrs::qad::SecondOrderForward;
    let market = eur_market();
    for (side, sign) in [(helixrs::Side::Payer, 1.), (helixrs::Side::Receiver, -1.)] {
        for rate in [0., 0.027, 0.0512] {
            let mut f = fra(Some(months(6)), 0.027);
            f.side = side;
            f.fixing_date = valuation();
            let m = market.clone().with_fixings(
                FixingStore::from_observations(&[(f.index.as_str(), valuation(), rate)])
                    .expect("fixing"),
            );
            let mut lifted = m.lift::<SecondOrderForward<f64>>();
            for p in lifted.parameters_mut() {
                *p = SecondOrderForward::variable(p.value());
            }
            let view = m.view(&lifted).expect("layout");
            let v = view
                .resolve(&f.risk_factors().expect("factors"))
                .expect("resolve");
            let y = fra_settlement(&f, &v).expect("settlement");
            let tau = f.year_fraction();
            let d = 1. + rate * tau;
            let numerator = sign * NOTIONAL * tau * (1. + f.struck_rate * tau);
            for (actual, expected) in [
                (y.first_derivative(), numerator / d.powi(2)),
                (y.second_derivative(), -2. * tau * numerator / d.powi(3)),
            ] {
                assert!(
                    (actual - expected).abs() <= 1e-12 * expected.abs().max(1.),
                    "{actual} vs {expected}"
                );
            }
            if rate == f.struck_rate {
                assert_eq!(y.value(), 0.);
            }
            check_fra_chain(&f, &m, sign);
        }
        let mut f = fra(Some(months(6)), 0.027);
        f.side = side;
        check_fra_chain(&f, &market, sign);
        f.fixing_date = valuation() - jiff::Span::new().days(1);
        assert!(matches!(
            with_view(&f, &market, |v| fra_settlement(&f, v)),
            Err(PricingError::MarketData(_))
        ));
        f.accrual_end = f.accrual_start;
        assert_eq!(
            with_view(&f, &market, |v| fra_settlement(&f, v)).expect("empty accrual"),
            0.
        );
    }
}

fn check_fra_chain(f: &ForwardRateAgreement, m: &MarketContext, sign: f64) {
    use helixrs::qad::{Adjoint, Tape};
    let mut tape = Tape::empty();
    let _rec = tape.record();
    let mut lifted = m.lift::<Adjoint<f64>>();
    lifted.register(&mut tape);
    let view = m.view(&lifted).expect("layout");
    let v = view
        .resolve(&f.risk_factors().expect("factors"))
        .expect("resolve");
    let r = f.par_rate(&v).expect("rate");
    assert!(r.is_recorded());
    let tau = f.year_fraction();
    let reference = ((r - f.struck_rate) * tau) / (r * tau + 1.) * (sign * f.notional);
    let actual = fra_settlement(f, &v).expect("settlement");
    assert_eq!(reference.value().to_bits(), actual.value().to_bits());
    let mut gradient = |out: Adjoint<f64>| {
        tape.clear_adjoints();
        out.set_adjoint(&mut tape, 1.);
        tape.sweep();
        lifted
            .parameters()
            .iter()
            .map(|p| p.adjoint(&tape).to_bits())
            .collect::<Vec<_>>()
    };
    assert_eq!(gradient(reference), gradient(actual));
}

#[test]
fn trade_quantity_does_not_scale_a_par_rate_or_hide_a_missing_fixing() {
    let m = eur_market();
    let mut f = fra(Some(months(6)), 0.027);
    for quantity in [1., 0., -1., 0.5] {
        let trade = Trade::new("fra", AnyInstrument::Fra(f.clone()), quantity);
        with_view(&f, &m, |v| {
            assert_eq!(
                trade.par_rate(v).expect("trade").to_bits(),
                f.par_rate(v).expect("instrument").to_bits()
            );
        });
    }
    f.fixing_date = valuation() - jiff::Span::new().days(1);
    for quantity in [0., 1.] {
        let trade = Trade::new("fra", AnyInstrument::Fra(f.clone()), quantity);
        assert!(matches!(
            with_view(&f, &m, |v| Priceable::npv(&trade, v)),
            Err(PricingError::MarketData(_))
        ));
    }
}
