//! A cross-currency template of the caller's own.
//!
//! The registry states market conventions: EUR/USD is ESTR against SOFR, in
//! USD collateral, the USD notional resetting. The swap prices every other
//! shape too, and a custom template reaches them. These hold the
//! customisation to what the swap does: a leg starts from its index,
//! every convention overrides, either leg or neither resets, a template that
//! cannot price is refused where it is built, and a custom copy of a
//! registered template prices bit for bit as the registered one.

use crate::common::{d, eur, usd};
use std::sync::Arc;

use helixrs::statics::calendars::center;
use helixrs::statics::templates::xccy::{
    CsaSpec, XccyLegKind, XccyLegSide, XccyLegTemplate, XccySwapTemplate, eur_usd_estr_sofr_basis_q,
};
use helixrs::{
    AnyInstrument, BusinessDayConvention, CollateralSpec, CrossCurrencySwap, CurrencyPair, Curve,
    DayCountFraction, Direction, Frequency, FxRates, IborProjection, MarketContext, Period,
    PeriodUnit, PiecewiseDiscount, Priceable, PricingRiskFactors, XccyTemplateError,
    cross_currency_calibration_instruments,
};
use jiff::civil::Date;

const EUR_NOTIONAL: f64 = 90_000_000.0;
const FX_SPOT: f64 = 0.90;
const FX_RATE: f64 = 1.0 / FX_SPOT;

fn valuation() -> Date {
    d(2026, 1, 1)
}

fn flat(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2036, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"))
}

/// A EUR/USD market with every curve either swap here reads: ESTR and
/// Euribor 3M projections, SOFR, and EUR discounted under the USD CSA.
fn market() -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(0.040)))
        .with_discount(
            CollateralSpec::Named("EUR-CSA-USD".to_owned()),
            Arc::new(flat(0.025)),
        )
        .with_projection("USD-SOFR", Arc::new(flat(0.040)))
        .with_projection("EUR-ESTR", Arc::new(flat(0.028)))
        .with_projection("EUR-EURIBOR-3M", Arc::new(flat(0.031)))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), FX_RATE)])
                .expect("well formed"),
        )
}

fn npv<P: Priceable<f64> + PricingRiskFactors>(product: &P) -> f64 {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.npv(&resolved).expect("prices")
}

fn swap_on(template: &XccySwapTemplate, spread: f64) -> CrossCurrencySwap {
    CrossCurrencySwap::from_template(
        template,
        d(2026, 1, 6),
        d(2031, 1, 6),
        EUR_NOTIONAL,
        FX_RATE,
        spread,
    )
    .expect("a floating-floating template")
}

/// The registered EUR/USD template, stated from its two indices and the
/// joint calendar it registers.
fn custom_copy() -> XccySwapTemplate {
    let joint = center("EUTA,USNY");
    let eur_leg = XccyLegTemplate::on_index("EUR-ESTR")
        .expect("registered")
        .with_calendar(Arc::clone(&joint));
    let usd_leg = XccyLegTemplate::on_index("USD-SOFR")
        .expect("registered")
        .with_calendar(joint);
    XccySwapTemplate::custom(
        "MY-EUR-USD",
        eur_leg,
        usd_leg,
        CsaSpec::on("USD-SOFR").expect("overnight"),
    )
    .expect("two currencies")
    .with_resetting_leg(Some(XccyLegSide::Leg2))
}

#[test]
fn a_leg_takes_its_index_conventions() {
    let ibor = XccyLegTemplate::on_index("EUR-EURIBOR-3M").expect("registered");
    assert_eq!(ibor.currency, "EUR");
    assert!(matches!(ibor.kind, XccyLegKind::IborProjected));
    assert_eq!(ibor.frequency, Frequency::Quarterly);
    assert_eq!(ibor.day_count, DayCountFraction::Act360);
    assert_eq!(ibor.pay_delay, Period::new(0, PeriodUnit::Day));
    let ois = XccyLegTemplate::on_index("USD-SOFR").expect("registered");
    assert_eq!(ois.currency, "USD");
    assert!(matches!(ois.kind, XccyLegKind::OvernightCompounded { .. }));
    assert_eq!(ois.pay_delay, Period::new(2, PeriodUnit::Day));
    let six = XccyLegTemplate::on_index("EUR-EURIBOR-6M").expect("registered");
    assert_eq!(six.frequency, Frequency::SemiAnnual);
}

#[test]
fn changing_the_index_changes_the_kind_and_the_currency() {
    let leg = XccyLegTemplate::on_index("USD-SOFR")
        .expect("registered")
        .with_frequency(Frequency::Monthly)
        .with_index("EUR-EURIBOR-3M")
        .expect("registered");
    assert_eq!(leg.currency, "EUR");
    assert_eq!(leg.index_code, "EUR-EURIBOR-3M");
    assert!(matches!(leg.kind, XccyLegKind::IborProjected));
    // Every convention the caller set is kept.
    assert_eq!(leg.frequency, Frequency::Monthly);
}

#[test]
fn a_custom_copy_of_a_registered_template_prices_bit_for_bit() {
    let registered = eur_usd_estr_sofr_basis_q();
    let copy = custom_copy();
    for spread in [0.0, -0.0015] {
        let a = swap_on(&registered, spread);
        let b = swap_on(&copy, spread);
        assert_eq!(a, b, "the same swap");
        assert_eq!(npv(&a).to_bits(), npv(&b).to_bits());
    }
    // And the ladder built on the value is the ladder built on the code.
    let tenors = [
        Period::new(2, PeriodUnit::Year),
        Period::new(5, PeriodUnit::Year),
    ];
    let quotes = [-0.001, -0.002];
    let by_code = cross_currency_calibration_instruments(
        "EUR-USD-ESTR-SOFR-BASIS",
        valuation(),
        &tenors,
        &quotes,
        EUR_NOTIONAL,
        FX_RATE,
    )
    .expect("builds");
    let by_value = cross_currency_calibration_instruments(
        &copy,
        valuation(),
        &tenors,
        &quotes,
        EUR_NOTIONAL,
        FX_RATE,
    )
    .expect("builds");
    for (a, b) in by_code.iter().zip(&by_value) {
        assert_eq!(a.pillar, b.pillar);
        assert_eq!(npv(&*a.instrument).to_bits(), npv(&*b.instrument).to_bits());
    }
}

#[test]
fn either_leg_or_neither_resets() {
    let registered = eur_usd_estr_sofr_basis_q();
    assert_eq!(registered.resetting_leg(), Some(XccyLegSide::Leg2));
    // The EUR leg is quoted, so it is received: resetting it resets the
    // receive side.
    let eur_resets = registered
        .clone()
        .with_resetting_leg(Some(XccyLegSide::Leg1));
    assert_eq!(eur_resets.resetting_leg(), Some(XccyLegSide::Leg1));
    assert_eq!(
        swap_on(&eur_resets, 0.0).resetting_leg,
        Some(Direction::Receive)
    );
    assert_eq!(
        swap_on(&registered, 0.0).resetting_leg,
        Some(Direction::Pay)
    );
    let constant = registered.clone().with_resetting_leg(None);
    assert_eq!(constant.resetting_leg(), None);
    assert_eq!(swap_on(&constant, 0.0).resetting_leg, None);
    // Three different contracts, three different values.
    let (usd, eur, none) = (
        npv(&swap_on(&registered, -0.0015)),
        npv(&swap_on(&eur_resets, -0.0015)),
        npv(&swap_on(&constant, -0.0015)),
    );
    assert!(
        usd != eur && eur != none && usd != none,
        "{usd} {eur} {none}"
    );
}

#[test]
fn an_override_reaches_the_swap() {
    // The shape: Euribor 3M against SOFR, the EUR leg quoted and
    // resetting.
    let euribor = eur_usd_estr_sofr_basis_q()
        .with_leg(
            XccyLegSide::Leg1,
            XccyLegTemplate::on_index("EUR-EURIBOR-3M").expect("registered"),
        )
        .expect("two currencies")
        .with_resetting_leg(Some(XccyLegSide::Leg1));
    let swap = swap_on(&euribor, 0.0);
    assert_eq!(swap.recv.index.as_deref(), Some("EUR-EURIBOR-3M"));
    assert_eq!(swap.resetting_leg, Some(Direction::Receive));
    assert_ne!(npv(&swap), npv(&swap_on(&eur_usd_estr_sofr_basis_q(), 0.0)));
    // A replaced leg keeps resetting on its side.
    let replaced = eur_usd_estr_sofr_basis_q()
        .with_leg(
            XccyLegSide::Leg2,
            XccyLegTemplate::on_index("USD-SOFR").expect("registered"),
        )
        .expect("two currencies");
    assert_eq!(replaced.resetting_leg(), Some(XccyLegSide::Leg2));
}

#[test]
fn an_unpriceable_template_is_refused_where_it_is_built() {
    assert_eq!(
        XccyLegTemplate::on_index("NOPE").err(),
        Some(XccyTemplateError::UnknownIndex {
            code: "NOPE".to_owned()
        })
    );
    assert!(matches!(
        XccyLegTemplate::on_index("UK-RPI"),
        Err(XccyTemplateError::NotARateIndex { .. })
    ));
    assert!(matches!(
        CsaSpec::on("EUR-EURIBOR-3M"),
        Err(XccyTemplateError::NotOvernight { .. })
    ));
    let eur = || XccyLegTemplate::on_index("EUR-ESTR").expect("registered");
    let one = XccySwapTemplate::custom(
        "EUR-EUR",
        eur(),
        XccyLegTemplate::on_index("EUR-EURIBOR-3M").expect("registered"),
        CsaSpec::on("EUR-ESTR").expect("overnight"),
    );
    assert_eq!(
        one.err(),
        Some(XccyTemplateError::OneCurrency {
            currency: "EUR".to_owned()
        })
    );
    assert!(matches!(
        eur_usd_estr_sofr_basis_q().with_leg(XccyLegSide::Leg2, eur()),
        Err(XccyTemplateError::OneCurrency { .. })
    ));
}

#[test]
fn a_term_leg_reads_its_index_or_its_own_period() {
    use helixrs::BusinessDayConvention;
    // Rolled Following, some quarters end past a month end, where the
    // index's own quarter does not.
    let on = |projection| {
        let euribor = XccyLegTemplate::on_index("EUR-EURIBOR-3M")
            .expect("registered")
            .with_business_day_convention(BusinessDayConvention::Following)
            .with_projection(projection);
        eur_usd_estr_sofr_basis_q()
            .with_leg(XccyLegSide::Leg1, euribor)
            .expect("two currencies")
    };
    let index = npv(&swap_on(&on(IborProjection::IndexTenor), -0.0015));
    let accrual = npv(&swap_on(&on(IborProjection::AccrualPeriod), -0.0015));
    assert_ne!(index, accrual);
    // The default is the index's tenor: the reading every registered
    // template already had.
    let default = XccyLegTemplate::on_index("EUR-EURIBOR-3M")
        .expect("registered")
        .with_business_day_convention(BusinessDayConvention::Following);
    assert_eq!(default.projection, IborProjection::IndexTenor);
    assert_eq!(
        "par".parse::<IborProjection>(),
        Ok(IborProjection::AccrualPeriod)
    );
}

/// A month-end swap under Following runs on month ends and rolls only its
/// dates, as a mark-to-market basis ladder does. Spot 30 April 2025
/// plus three years is Sunday 30 April 2028, and 1 May is a TARGET holiday,
/// so the swap matures on Tuesday 2 May. Dating the maturity with the
/// money-market end/end rule instead gives Friday 28 April, and an
/// already-rolled maturity is no month-end anchor, so the schedule would roll
/// on the 2nd with a two-day front stub.
#[test]
fn a_month_end_swap_under_following_rolls_its_dates_not_its_roll() {
    let target = center("EUTA");
    let following = |leg: XccyLegTemplate| {
        leg.with_calendar(Arc::clone(&target))
            .with_business_day_convention(BusinessDayConvention::Following)
            .with_end_of_month(true)
            .with_pay_delay(0)
    };
    let template = eur_usd_estr_sofr_basis_q()
        .with_leg(
            XccyLegSide::Leg1,
            following(XccyLegTemplate::on_index("EUR-EURIBOR-3M").expect("registered")),
        )
        .expect("two currencies")
        .with_leg(
            XccyLegSide::Leg2,
            following(XccyLegTemplate::on_index("USD-SOFR").expect("registered")),
        )
        .expect("two currencies")
        .with_spot_lag_days(3);
    // Sunday 27 April 2025: three TARGET days later is Wednesday the 30th.
    let calibration_instruments = cross_currency_calibration_instruments(
        &template,
        d(2025, 4, 27),
        &[Period::new(3, PeriodUnit::Year)],
        &[0.0],
        EUR_NOTIONAL,
        FX_RATE,
    )
    .expect("builds");
    assert_eq!(
        calibration_instruments[0].pillar,
        d(2028, 5, 2),
        "the maturity rolls Following"
    );
    let AnyInstrument::CrossCurrency(swap) = &*calibration_instruments[0].instrument else {
        panic!("a cross-currency calibration instrument")
    };
    let starts: Vec<Date> = AnyInstrument::CrossCurrency(swap.clone())
        .legs()
        .expect("two legs")[0]
        .coupons()
        .iter()
        .filter_map(helixrs::AnyCoupon::accrual_start)
        .take(5)
        .collect();
    assert_eq!(
        starts,
        [
            d(2025, 4, 30),
            d(2025, 7, 31),
            d(2025, 10, 31),
            // Saturday 31 January rolled Following, not back to the 30th.
            d(2026, 2, 2),
            d(2026, 4, 30),
        ],
        "month-end boundaries, each rolled Following"
    );
}

/// A par coupon forwards between its index's value dates: Good Friday
/// 14 April 2028 is a Fed business day and a US government-securities
/// holiday, so a Term SOFR leg rolled on the Fed calendar accrues to the
/// 14th and reads its forward to Monday the 17th, on the index's Act/360.
#[test]
fn a_par_leg_forwards_between_its_indexs_value_dates() {
    use helixrs::statics::indices::{AnyIndex, registry};
    let Some(AnyIndex::Ibor(term)) = registry::lookup("USD-SOFR-TERM-3M") else {
        panic!("registered")
    };
    let window = helixrs::cashflows::legs::par_fixing_window(&term, d(2028, 1, 14), d(2028, 4, 14));
    assert_eq!((window.start, window.end), (d(2028, 1, 14), d(2028, 4, 17)));
    assert!((window.tau - 94.0 / 360.0).abs() < 1e-15);
    // The same window on a cross-currency leg projected over its accrual.
    let fed = helixrs::statics::calendars::center("USNY.FED");
    let term_leg = XccyLegTemplate::on_index("USD-SOFR-TERM-3M")
        .expect("registered")
        .with_calendar(fed)
        .with_business_day_convention(helixrs::BusinessDayConvention::Following)
        .with_projection(IborProjection::AccrualPeriod);
    let template = eur_usd_estr_sofr_basis_q()
        .with_leg(XccyLegSide::Leg2, term_leg)
        .expect("two currencies");
    let swap = CrossCurrencySwap::from_template(
        &template,
        d(2028, 1, 14),
        d(2029, 1, 14),
        EUR_NOTIONAL,
        FX_RATE,
        0.0,
    )
    .expect("a floating-floating template");
    let usd_leg = [helixrs::Direction::Pay, helixrs::Direction::Receive]
        .into_iter()
        .map(|side| swap.leg(side))
        .find(|leg| leg.currency == usd())
        .expect("a USD leg");
    let april = usd_leg
        .coupons
        .coupons()
        .iter()
        .find_map(|c| match c {
            helixrs::cashflows::coupons::AnyCoupon::Ibor(c) if c.accrual_end == d(2028, 4, 14) => {
                c.fixing_window
            }
            _ => None,
        })
        .expect("the coupon to 14 April, with a window");
    assert_eq!((april.start, april.end), (window.start, window.end));
}

#[test]
fn a_leg_stated_on_an_index_value_fixes_and_projects_on_it() {
    use helixrs::cashflows::coupons::AnyCoupon;
    use helixrs::statics::indices::{AnyIndex, IborIndex};
    // A USD term index the registry never carried: fixing on its accrual
    // start, every day a business day.
    let index = IborIndex::new(helixrs::IborIndexTerms {
        name: "TEST".into(),
        currency: helixrs::Currency::USD,
        tenor: Period::new(3, PeriodUnit::Month),
        day_count: DayCountFraction::Act360,
        fixing_calendar: center("EVERYDAY"),
        fixing_lag_days: 0,
        business_day_convention: BusinessDayConvention::Unadjusted,
        end_of_month: false,
    });
    assert_eq!(index.code(), "USD-TEST-3M");
    let usd_leg = XccyLegTemplate::on(AnyIndex::Ibor(index), "USD-TEST-3M").expect("a term index");
    let template = eur_usd_estr_sofr_basis_q()
        .with_leg(XccyLegSide::Leg2, usd_leg)
        .expect("two currencies");
    let swap = CrossCurrencySwap::from_template(
        &template,
        d(2027, 2, 3),
        d(2028, 2, 3),
        EUR_NOTIONAL,
        FX_RATE,
        0.0,
    )
    .expect("a floating-floating template");
    let usd = [Direction::Pay, Direction::Receive]
        .into_iter()
        .map(|side| swap.leg(side))
        .find(|leg| leg.currency == usd())
        .expect("a USD leg");
    assert_eq!(usd.index.as_deref(), Some("USD-TEST-3M"));
    for coupon in usd.coupons.coupons() {
        let AnyCoupon::Ibor(c) = coupon else {
            panic!("a term coupon")
        };
        assert_eq!(
            c.fixing_date,
            Some(c.accrual_start),
            "no lag, every day a business day"
        );
    }
    // It prices under its own key, and the registry is not consulted.
    let m = market().with_projection("USD-TEST-3M", Arc::new(flat(0.045)));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves under its own code");
    let value = swap.npv(&resolved).expect("prices");
    assert!(value.is_finite() && value != 0.0);
    assert!(
        matches!(
            XccyLegTemplate::on(
                helixrs::statics::indices::registry::lookup("UK-RPI").expect("registered"),
                "UK-RPI"
            ),
            Err(XccyTemplateError::NotARateIndex { .. })
        ),
        "a price index is refused"
    );
}

#[test]
fn an_overnight_leg_observes_its_index_not_the_joint_calendar() {
    // The registered EUR/USD legs roll on EUTA,USNY. ESTR prints on Monday 5
    // July 2027, the US Independence Day holiday, so the EUR leg observes it.
    let swap = swap_on(&eur_usd_estr_sofr_basis_q(), 0.0);
    let observed = |ccy: helixrs::Currency| {
        let leg = [Direction::Pay, Direction::Receive]
            .into_iter()
            .map(|side| swap.leg(side))
            .find(|leg| leg.currency == ccy)
            .expect("a leg in the currency");
        leg.coupons.coupons().iter().any(|c| match c {
            helixrs::cashflows::coupons::AnyCoupon::Overnight(c) => {
                c.observations.iter().any(|o| o.start == d(2027, 7, 5))
            }
            _ => false,
        })
    };
    assert!(observed(eur()));
    assert!(!observed(usd()));
}

/// With no CSA each leg discounts on its own currency's curve: the EUR leg
/// on `discount(EUR)`, not `discount(EUR-CSA-USD)`.
#[test]
fn a_swap_on_its_own_curves_drops_the_csa() {
    let collateralised = swap_on(&eur_usd_estr_sofr_basis_q(), -0.0015);
    let own = collateralised.clone().on_own_curves().expect("deliverable");
    for leg in [&own.pay, &own.recv] {
        assert_eq!(leg.collateral, CollateralSpec::Currency(leg.currency));
    }
    let eur_leg = if collateralised.pay.currency == eur() {
        &collateralised.pay
    } else {
        &collateralised.recv
    };
    assert_ne!(eur_leg.collateral, CollateralSpec::Currency(eur()));
}
