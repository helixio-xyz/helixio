//! A CMS rate is the index swap's forward adjusted by linear TSR.
//!
//! These hold the scenarios that need no reference: the forward is the index swap's own par
//! rate, no variance means no adjustment, and the refusals.
//!
//! # Oracle
//!
//! Where a figure is pinned to its bits, it is one of Helixio's own values,
//! pinned to detect regressions.

use crate::common::{d, eur, valuation};
use std::sync::Arc;

use helixrs::OptionKind;
use helixrs::market::cms::{SwapIndex, SwapIndexError, cms_option, cms_rate};
use helixrs::{
    CollateralSpec, Curve, DayCountFraction, MarketContext, PiecewiseDiscount, Priceable,
    PricingRiskFactors, RateVolSurface, VolConvention,
};
use jiff::civil::Date;

fn curve(zero: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 2), d(2045, 1, 2)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-zero * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("a curve"),
    ))
}
fn flat(vol: f64, convention: VolConvention) -> RateVolSurface {
    RateVolSurface::new(
        vec![0.25, 1.0, 5.0],
        vec![1.0, 30.0],
        &[vec![vol; 2], vec![vol; 2], vec![vol; 2]],
        convention,
    )
    .expect("a flat surface")
}
fn market(vol: f64, convention: VolConvention) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), curve(0.024))
        .with_projection("EUR-EURIBOR-6M", curve(0.027))
        .with_swaption_vols(eur(), flat(vol, convention))
}
fn index() -> SwapIndex {
    SwapIndex::new("EUR-EURIBOR-6M-IRS", "10Y".parse().expect("a tenor")).expect("an index")
}

/// The rate, read off `market` for a fixing two years out paid a year later.
fn read(market: &MarketContext) -> helixrs::market::cms::CmsRate<f64> {
    let index = index();
    let projection = index.projection();
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&index.risk_factors(&projection))
        .expect("resolves");
    cms_rate(&index, d(2028, 1, 3), d(2029, 1, 5), 0.01, &resolved).expect("a rate")
}

#[test]
fn the_forward_is_the_index_swaps_par_rate() {
    let m = market(0.0080, VolConvention::Normal);
    let got = read(&m);
    let swap = index().underlying(d(2028, 1, 3)).expect("a swap");
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves");
    let par: f64 = swap.par_rate(&resolved).expect("a par rate");
    assert!(
        (got.forward - par).abs() < 1e-15,
        "{} against {par}",
        got.forward
    );
}

#[test]
fn no_variance_no_adjustment() {
    for convention in [VolConvention::Normal, VolConvention::Lognormal] {
        // The surface refuses a zero node, so the vol is 1e-9: a variance of
        // about 1e-18, far under the bound.
        let got = read(&market(1e-9, convention));
        assert!(
            (got.rate - got.forward).abs() < 1e-15,
            "{convention:?}: {got:?}"
        );
    }
}

#[test]
fn paid_after_its_fixing_the_rate_is_adjusted_upward() {
    // A payment after the fixing is worth more when rates rise with the
    // annuity falling: a positive slope, so a positive adjustment, growing
    // with the variance.
    let low = read(&market(0.0040, VolConvention::Normal));
    let high = read(&market(0.0080, VolConvention::Normal));
    let lift = |r: &helixrs::market::cms::CmsRate<f64>| r.rate - r.forward;
    assert!(lift(&low) > 0.0, "{low:?}");
    // Variance is quadratic in the vol, so doubling it quadruples the lift.
    assert!(
        (lift(&high) / lift(&low) - 4.0).abs() < 1e-9,
        "{low:?} {high:?}"
    );
}

#[test]
fn a_fixed_or_unknown_index_is_refused() {
    let m = market(0.0080, VolConvention::Normal);
    let index = index();
    let projection = index.projection();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&index.risk_factors(&projection))
        .expect("resolves");
    // A fixing before today is a print, not a model value.
    assert!(cms_rate(&index, d(2025, 12, 31), d(2027, 1, 5), 0.01, &resolved).is_err());
    // One today has no variance left: the rate is the forward.
    let today = cms_rate(&index, valuation(), d(2027, 1, 5), 0.01, &resolved).expect("a rate");
    assert!((today.rate - today.forward).abs() < 1e-15, "{today:?}");
    assert!(matches!(
        SwapIndex::new("USD-SOFR-OIS", "10Y".parse().expect("a tenor")),
        Err(SwapIndexError::NotAFixedIborTemplate { .. })
    ));
}

// --- the product -------------------------------------------------------------

use helixrs::FixingStore;
use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg};
use helixrs::market::cms::{CmsSwap, CmsSwapError};
use helixrs::{Direction, Leg, Period, PeriodUnit, Schedule, StubPeriodType};

fn schedule(from: Date, years: i32, months: i32) -> Schedule {
    Schedule::builder(
        from,
        helixrs::dates::from_ymd(i32::from(from.year()) + years, 1, 6).expect("a date"),
        Period::new(months, PeriodUnit::Month),
        helixrs::statics::calendars::center("EUTA").as_ref(),
    )
    .with_stub(StubPeriodType::ShortFinal)
    .build()
    .expect("a schedule")
}

fn fixed(direction: Direction) -> Leg {
    fixed_rate_leg(
        &schedule(d(2027, 1, 6), 3, 12),
        &LegTerms {
            notional: 1_000_000.0,
            day_count: DayCountFraction::Thirty360,
            currency: eur(),
            direction,
            payment: PaymentRule::none(),
        },
        0.03,
    )
}

fn swap() -> CmsSwap {
    CmsSwap::new(helixrs::CmsSwapTerms {
        index: index(),
        schedule: &schedule(d(2027, 1, 6), 3, 3),
        day_count: DayCountFraction::Act360,
        notional: 1_000_000.0,
        gearing: 1.0,
        spread: 0.0010,
        mean_reversion: 0.01,
        direction: Direction::Receive,
        other: fixed(Direction::Pay),
    })
    .expect("a CMS swap")
}

#[test]
fn the_swap_is_its_cms_coupons_and_the_other_leg() {
    let m = market(0.0080, VolConvention::Normal);
    let s = swap();
    let index = index();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&s.risk_factors().expect("declares"))
        .expect("resolves");
    let by_hand: f64 = s
        .periods
        .iter()
        .map(|p| {
            let rate = cms_rate(&index, p.fixing, p.accrual_end, 0.01, &resolved)
                .expect("a rate")
                .rate;
            let df: f64 = helixrs::YieldCurve::discount(&resolved.disc, p.accrual_end).expect("df");
            1_000_000.0 * p.year_fraction * (rate + 0.0010) * df
        })
        .sum::<f64>()
        + s.other
            .npv(&resolved.disc, &resolved, &resolved.fixings)
            .expect("fixed leg");
    let value: f64 = s.npv(&resolved).expect("a value");
    assert!((value - by_hand).abs() < 1e-7, "{value} against {by_hand}");

    // At its par spread the swap is worth nothing.
    let spread: f64 = s.par_spread(&resolved).expect("a spread");
    let at_par = swap().with_spread(spread);
    let resolved = view
        .resolve(&at_par.risk_factors().expect("declares"))
        .expect("resolves");
    let zero: f64 = at_par.npv(&resolved).expect("a value");
    assert!(zero.abs() < 1e-6, "{zero}");
}

#[test]
fn the_index_is_keyed_by_template_and_tenor() {
    let ten = index();
    assert_eq!(ten.code(), "EUR-EURIBOR-6M-IRS-10Y");
    // The tenor in its largest exact unit, so a 120M index reads 10Y prints.
    let months =
        SwapIndex::new("EUR-EURIBOR-6M-IRS", "120M".parse().expect("a tenor")).expect("an index");
    assert_eq!(months.code(), ten.code());
    // A typed key is checked: the registered template in its casing, and the
    // tenor as the code writes it.
    let publish =
        |key: &str| FixingStore::from_observations_checked(&[(key.into(), d(2025, 12, 31), 0.03)]);
    assert!(publish("EUR-EURIBOR-6M-IRS-10Y").is_ok());
    for refused in [
        "EUR-EURIBOR-6M-IRS-120M",
        "eur-euribor-6m-irs-10Y",
        "USD-SOFR-OIS-10Y",
        "EUR-EURIBOR-6M-IRS",
    ] {
        assert!(publish(refused).is_err(), "{refused}");
    }
}

#[test]
fn the_swap_refuses_what_it_cannot_price() {
    let same = CmsSwap::new(helixrs::CmsSwapTerms {
        index: index(),
        schedule: &schedule(d(2027, 1, 6), 3, 3),
        day_count: DayCountFraction::Act360,
        notional: 1_000_000.0,
        gearing: 1.0,
        spread: 0.0,
        mean_reversion: 0.01,
        direction: Direction::Pay,
        other: fixed(Direction::Pay),
    });
    assert!(matches!(same, Err(CmsSwapError::SameSide)));
    // A swap already running has a CMS coupon fixed in the past.
    let seasoned = CmsSwap::new(helixrs::CmsSwapTerms {
        index: index(),
        schedule: &schedule(d(2025, 7, 7), 3, 3),
        day_count: DayCountFraction::Act360,
        notional: 1_000_000.0,
        gearing: 1.0,
        spread: 0.0,
        mean_reversion: 0.01,
        direction: Direction::Receive,
        other: fixed(Direction::Pay),
    })
    .expect("a CMS swap");
    let m = market(0.0080, VolConvention::Normal);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&seasoned.risk_factors().expect("declares"))
        .expect("resolves");
    // A reset before today must have been published.
    let err = seasoned.npv(&resolved).expect_err("a missing print");
    assert!(err.to_string().contains("EUR-EURIBOR-6M-IRS-10Y"), "{err}");
}

#[test]
fn a_seasoned_swap_reads_its_past_resets() {
    let seasoned = |from| {
        CmsSwap::new(helixrs::CmsSwapTerms {
            index: index(),
            schedule: &schedule(from, 3, 3),
            day_count: DayCountFraction::Act360,
            notional: 1_000_000.0,
            gearing: 1.0,
            spread: 0.0,
            mean_reversion: 0.01,
            direction: Direction::Receive,
            other: fixed(Direction::Pay),
        })
        .expect("a CMS swap")
    };
    let s = seasoned(d(2025, 7, 7));
    let paid: Vec<_> = s
        .periods
        .iter()
        .filter(|p| p.fixing < valuation() && p.accrual_end > valuation())
        .collect();
    assert_eq!(paid.len(), 1, "{paid:?}");
    let print = 0.0312;
    let value_at = |rate: f64| {
        let m = market(0.0080, VolConvention::Normal).with_fixings(
            FixingStore::from_observations_checked(&[((&index()).into(), paid[0].fixing, rate)])
                .expect("a print"),
        );
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&s.risk_factors().expect("declares"))
            .expect("resolves");
        let v: f64 = s.npv(&resolved).expect("a value");
        let df: f64 =
            helixrs::YieldCurve::discount(&resolved.disc, paid[0].accrual_end).expect("df");
        (v, df)
    };
    // The print is paid as is: one basis point more on it moves the value by
    // exactly the coupon's notional, accrual and discount factor.
    let (low, df) = value_at(print);
    let (high, _) = value_at(print + 1e-4);
    let expected = 1_000_000.0 * paid[0].year_fraction * 1e-4 * df;
    assert!(
        ((high - low) - expected).abs() < 1e-9,
        "{} against {expected}",
        high - low
    );
}

// --- replication off a smile ----------------------------------------------------

const SPREADS: [f64; 7] = [-0.02, -0.01, -0.005, 0.0, 0.005, 0.01, 0.02];

/// A cube over the forward: the same smile at every expiry and tenor, with
/// one node of it moved by `bump` at (expiry `bumped.0`, tenor `bumped.1`,
/// spread `bumped.2`).
fn cube(
    smile: [f64; 7],
    convention: VolConvention,
    bumped: (usize, usize, usize),
    bump: f64,
) -> RateVolSurface {
    let mut cells = vec![vec![smile.to_vec(); 2]; 2];
    cells[bumped.0][bumped.1][bumped.2] += bump;
    RateVolSurface::cube(
        vec![1.0, 5.0],
        vec![5.0, 20.0],
        SPREADS.to_vec(),
        &cells,
        convention,
    )
    .expect("a cube")
    .over_the_forward()
}

fn on(surface: RateVolSurface) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), curve(0.024))
        .with_projection("EUR-EURIBOR-6M", curve(0.027))
        .with_swaption_vols(eur(), surface)
}

#[test]
fn a_flat_smile_prices_as_the_at_the_money_surface() {
    for (vol, convention) in [
        (0.0080, VolConvention::Normal),
        (0.25, VolConvention::Lognormal),
    ] {
        let flat_rate = read(&market(vol, convention)).rate;
        let smiled = read(&on(cube([vol; 7], convention, (0, 0, 0), 0.0))).rate;
        assert!(
            (smiled - flat_rate).abs() < 1e-14,
            "{convention:?}: {smiled} vs {flat_rate}"
        );
    }
}

#[test]
fn a_skew_moves_the_adjustment_and_its_vega_lands_on_the_wings() {
    use helixrs::{AnyInstrument, Book, MarketInputId, RiskAxis, Trade};
    let smile = [0.0110, 0.0110, 0.0095, 0.0080, 0.0085, 0.0090, 0.0090];
    let skewed = on(cube(smile, VolConvention::Normal, (0, 0, 0), 0.0));
    let flat = read(&market(0.0080, VolConvention::Normal));
    let got = read(&skewed);
    assert_eq!(got.forward, flat.forward);
    assert!(
        (got.rate - flat.rate).abs() > 1e-6,
        "the skew should move the adjustment: {} vs {}",
        got.rate,
        flat.rate
    );

    // The swap's vega lands on each smile column as its own node, and the
    // adjoint on a wing node agrees with a central difference.
    let book = Book::new().with(Trade::new(
        "CMS",
        AnyInstrument::CmsSwap(Box::new(swap())),
        1.0,
    ));
    let (_, risk) = book.risk_on(&skewed).expect("risks");
    let nodes = risk.on_axis(RiskAxis::RateVol);
    assert_eq!(nodes.len(), 28, "2 expiries x 2 tenors x 7 spreads");
    let wing = MarketInputId::RateVolNode {
        currency: eur(),
        expiry_bp: 10_000,
        tenor_bp: 50_000,
        spread_bp: Some(-100),
    };
    let adjoint = nodes
        .iter()
        .find(|e| e.id == wing)
        .map(|e| e.value)
        .expect("the -100bp node");
    let h = 1e-6;
    let value = |bump: f64| {
        let m = on(cube(smile, VolConvention::Normal, (0, 0, 1), bump));
        book.risk_on(&m).expect("a value").0
    };
    let central = (value(h) - value(-h)) / (2.0 * h);
    assert!(adjoint.abs() > 1.0, "a wing node carries vega: {adjoint}");
    assert!(
        (adjoint - central).abs() < 1e-5 * adjoint.abs().max(1.0),
        "{adjoint} vs {central}"
    );
    assert_eq!(wing.to_string(), "rate vol EUR 1y x 5y @ -100bp");
}

/// A smile quoted at spreads to the forward: a skew and a wing.
fn smile_market() -> MarketContext {
    let spreads = vec![-0.02, -0.01, -0.005, 0.0, 0.005, 0.01, 0.02];
    let smile = vec![0.31, 0.31, 0.27, 0.25, 0.24, 0.26, 0.26];
    let surface = RateVolSurface::cube(
        vec![1.0, 5.0],
        vec![5.0, 20.0],
        spreads,
        &vec![vec![smile; 2]; 2],
        VolConvention::Lognormal,
    )
    .expect("a cube")
    .over_the_forward();
    market(0.25, VolConvention::Lognormal).with_swaption_vols(eur(), surface)
}

fn option(market: &MarketContext, fixing: Date, strike: f64, kind: OptionKind) -> f64 {
    let index = index();
    let projection = index.projection();
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&index.risk_factors(&projection))
        .expect("resolves");
    cms_option(&index, fixing, d(2029, 1, 5), 0.01, strike, kind, &resolved).expect("an option")
}

/// A caplet less a floorlet at one strike is the CMS rate less
/// the strike, on every surface, at and away from the money.
#[test]
fn parity_reprices_the_rate() {
    for m in [
        market(0.0080, VolConvention::Normal),
        market(0.25, VolConvention::Lognormal),
        smile_market(),
    ] {
        let rate = read(&m).rate;
        for strike in [rate - 0.015, rate - 0.004, rate, rate + 0.006, rate + 0.02] {
            let cap = option(&m, d(2028, 1, 3), strike, OptionKind::Call);
            let floor = option(&m, d(2028, 1, 3), strike, OptionKind::Put);
            assert!(cap > 0.0 && floor > 0.0, "{cap} {floor}");
            assert!(
                (cap - floor - (rate - strike)).abs() < 1e-12,
                "at {strike}: {cap} - {floor} against {}",
                rate - strike
            );
        }
    }
}

/// A caplet is worth more than the plain Black or Bachelier caplet on the
/// forward when the slope is positive: the convexity the rate carries is in
/// the option too.
#[test]
fn a_caplet_carries_the_convexity() {
    let m = market(0.0080, VolConvention::Normal);
    let got = read(&m);
    let strike = got.forward;
    let cap = option(&m, d(2028, 1, 3), strike, OptionKind::Call);
    let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), d(2028, 1, 3));
    let plain = 0.0080 * t.sqrt() / (2.0 * std::f64::consts::PI).sqrt();
    assert!(cap > plain, "{cap} against {plain}");
}

/// Fixing today, an option is its intrinsic value.
#[test]
fn fixing_today_an_option_is_intrinsic() {
    let m = market(0.0080, VolConvention::Normal);
    let index = index();
    let projection = index.projection();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&index.risk_factors(&projection))
        .expect("resolves");
    let today = cms_rate(&index, valuation(), d(2027, 1, 5), 0.01, &resolved).expect("a rate");
    let strike = today.forward - 0.003;
    let cap = cms_option(
        &index,
        valuation(),
        d(2027, 1, 5),
        0.01,
        strike,
        OptionKind::Call,
        &resolved,
    )
    .expect("an option");
    let floor = cms_option(
        &index,
        valuation(),
        d(2027, 1, 5),
        0.01,
        strike,
        OptionKind::Put,
        &resolved,
    )
    .expect("an option");
    assert!((cap - 0.003).abs() < 1e-15 && floor == 0.0, "{cap} {floor}");
}

/// A CMS swap capped out of reach is the plain swap; capped at the money it
/// is worth less to the receiver, floored more.
#[test]
fn a_collar_out_of_reach_is_the_plain_swap() {
    use helixrs::cashflows::coupons::{Collar, RatePayoff};
    use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg};
    use helixrs::market::cms::CmsSwap;
    use helixrs::statics::schedules::Schedule;
    let m = market(0.0080, VolConvention::Normal);
    let dates: Vec<Date> = (0..=5).map(|y| d(2027 + y, 1, 5)).collect();
    let schedule = Schedule { dates };
    let fixed = fixed_rate_leg(
        &schedule,
        &LegTerms {
            notional: 1e7,
            day_count: DayCountFraction::Thirty360,
            currency: eur(),
            direction: helixrs::Direction::Pay,
            payment: PaymentRule::none(),
        },
        0.03,
    );
    let plain = CmsSwap::new(helixrs::CmsSwapTerms {
        index: index(),
        schedule: &schedule,
        day_count: DayCountFraction::Act360,
        notional: 1e7,
        gearing: 1.0,
        spread: 0.0,
        mean_reversion: 0.01,
        direction: helixrs::Direction::Receive,
        other: fixed,
    })
    .expect("a CMS swap");
    let with = |payoff: RatePayoff| plain.clone().with_payoff(payoff).expect("a payoff");
    let value = |swap: &CmsSwap| {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&swap.risk_factors().expect("declares"))
            .expect("resolves");
        swap.npv(&resolved).expect("a value")
    };
    let base = value(&plain);
    let far = value(&with(RatePayoff::Collar(
        Collar::new(Some(1.0), None).expect("a collar"),
    )));
    assert!((far - base).abs() < 1e-8, "{far} against {base}");
    let capped = value(&with(RatePayoff::Collar(
        Collar::new(Some(0.03), None).expect("a collar"),
    )));
    let floored = value(&with(RatePayoff::Collar(
        Collar::new(None, Some(0.03)).expect("a collar"),
    )));
    assert!(capped < base && floored > base, "{capped} {base} {floored}");
}

fn coupon(
    market: &MarketContext,
    gearing: f64,
    spread: f64,
    payoff: Option<&helixrs::cashflows::coupons::RatePayoff>,
) -> f64 {
    let index = index();
    let projection = index.projection();
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&index.risk_factors(&projection))
        .expect("resolves");
    helixrs::cms_coupon_rate(
        &index,
        d(2028, 1, 3),
        d(2029, 1, 5),
        0.01,
        gearing,
        spread,
        payoff,
        &resolved,
    )
    .expect("a coupon rate")
}

/// One CMS coupon with no payoff is the CMS rate, geared and
/// spread.
#[test]
fn a_plain_coupon_is_the_cms_rate() {
    let m = smile_market();
    let rate = read(&m).rate;
    assert_eq!(coupon(&m, 1.0, 0.0, None), rate);
    assert!((coupon(&m, 2.0, 0.001, None) - (2.0 * rate + 0.001)).abs() < 1e-15);
}

/// A naked cash call and put at one strike pay the cash whatever the rate
/// does: their call spreads sum to the spread's width by parity.
#[test]
fn a_call_and_put_digital_pay_the_cash() {
    use helixrs::cashflows::coupons::{Digital, DigitalStrike, RatePayoff};
    for m in [market(0.0080, VolConvention::Normal), smile_market()] {
        let strike = read(&m).rate + 0.002;
        let side = |long| DigitalStrike {
            strike,
            payoff: Some(0.01),
            long,
        };
        let both = RatePayoff::Digital(
            Digital::new(
                Some(side(true)),
                Some(side(true)),
                true,
                Digital::DEFAULT_GAP,
            )
            .expect("a digital"),
        );
        let paid = coupon(&m, 1.0, 0.0, Some(&both));
        assert!((paid - 0.01).abs() < 1e-10, "{paid}");
        // A lone call is worth less than the cash and more than nothing.
        let call = RatePayoff::Digital(
            Digital::new(Some(side(true)), None, true, Digital::DEFAULT_GAP).expect("a digital"),
        );
        let alone = coupon(&m, 1.0, 0.0, Some(&call));
        assert!(alone > 0.0 && alone < 0.01, "{alone}");
    }
}

// --- CMS coupons in a leg --------------------------------------------------------

/// A fixed leg paying 3% and a CMS 10Y leg received over the same annual
/// schedule, as a swap assembled from legs, and `CmsSwap` on the same terms.
fn legs_and_cms_swap(
    payoff: Option<helixrs::cashflows::coupons::RatePayoff>,
) -> (helixrs::AnyInstrument, helixrs::AnyInstrument) {
    use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg};
    use helixrs::market::cms::CmsSwap;
    use helixrs::statics::schedules::Schedule;
    let schedule = Schedule {
        dates: (0..=5).map(|y| d(2027 + y, 1, 5)).collect(),
    };
    let terms = |direction| LegTerms {
        notional: 1e7,
        day_count: DayCountFraction::Act360,
        currency: eur(),
        direction,
        payment: PaymentRule::none(),
    };
    let fixed = fixed_rate_leg(
        &schedule,
        &LegTerms {
            day_count: DayCountFraction::Thirty360,
            ..terms(helixrs::Direction::Pay)
        },
        0.03,
    );
    let mut cms = helixrs::cms_leg(
        &schedule,
        &terms(helixrs::Direction::Receive),
        &index(),
        1.0,
        0.0,
        0.01,
    );
    let mut swap = CmsSwap::new(helixrs::CmsSwapTerms {
        index: index(),
        schedule: &schedule,
        day_count: DayCountFraction::Act360,
        notional: 1e7,
        gearing: 1.0,
        spread: 0.0,
        mean_reversion: 0.01,
        direction: helixrs::Direction::Receive,
        other: fixed.clone(),
    })
    .expect("a CMS swap");
    if let Some(payoff) = payoff {
        cms = cms.with_payoff(payoff);
        swap = swap.with_payoff(payoff).expect("a payoff");
    }
    let from_legs = helixrs::products::swap_from_legs(fixed, cms, CollateralSpec::Currency(eur()))
        .expect("a swap from legs");
    (from_legs, helixrs::AnyInstrument::CmsSwap(Box::new(swap)))
}

fn npv_of(
    product: &helixrs::AnyInstrument,
    m: &MarketContext,
) -> Result<f64, helixrs::PricingError> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted)?;
    helixrs::Book::new()
        .with(helixrs::Trade::new("S", product.clone(), 1.0))
        .npv_with(&view)
        .map_err(|e| e.root().clone())
}

/// A CMS coupon lives in a leg, and a swap from a fixed leg and a
/// CMS leg is `CmsSwap` on the same terms — plain, and capped.
#[test]
fn a_swap_from_legs_is_the_cms_swap() {
    use helixrs::cashflows::coupons::{Collar, RatePayoff};
    for m in [market(0.0080, VolConvention::Normal), smile_market()] {
        for payoff in [
            None,
            Some(RatePayoff::Collar(
                Collar::new(Some(0.031), Some(0.02)).expect("a collar"),
            )),
        ] {
            let (legs, swap) = legs_and_cms_swap(payoff);
            let (a, b) = (
                npv_of(&legs, &m).expect("a value"),
                npv_of(&swap, &m).expect("a value"),
            );
            assert!((a - b).abs() < 1e-10 * 1e7, "{a} against {b}");
        }
    }
}

/// A CMS coupon priced off a curve alone is refused, naming the swaption vols
/// it needs; a market without them refuses the swap the same way.
#[test]
fn a_cms_coupon_needs_the_swaption_vols() {
    use helixrs::cashflows::legs::NoCurve;
    let (legs, _) = legs_and_cms_swap(None);
    let helixrs::AnyInstrument::Vanilla(swap) = &legs else {
        panic!("a vanilla swap from legs");
    };
    let coupon = &swap.floating.coupons()[0];
    let m = market(0.0080, VolConvention::Normal);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves");
    let refused = coupon.rate_with(&NoCurve, &resolved.fixings, valuation());
    assert!(
        matches!(refused, Err(helixrs::cashflows::primitives::CashflowError::CmsWithoutSwaptionVols { currency }) if currency == eur()),
        "{refused:?}"
    );
    let bare = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), curve(0.024))
        .with_projection("EUR-EURIBOR-6M", curve(0.027));
    assert!(matches!(
        npv_of(&legs, &bare),
        Err(helixrs::PricingError::MissingSwaptionVols { .. })
    ));
}

// --- a third projection ----------------------------------------------------------

/// A CMS swap on the 6M swap index against a 3M leg whose
/// front stub interpolates 1M and 3M reads three projection curves; it books,
/// risks each curve, and a market lacking one is refused naming it.
#[test]
fn a_cms_swap_against_a_two_index_leg_reads_three_projections() {
    use helixrs::cashflows::legs::{LegTerms, PaymentRule, StubRule, ibor_leg_with_stubs};
    use helixrs::market::cms::CmsSwap;
    use helixrs::statics::indices::registry as index_registry;
    use helixrs::{AnyIndex, CurveId, MarketInputId, Period, PeriodUnit, Schedule};
    let term = |code: &str| {
        let Some(AnyIndex::Ibor(index)) = index_registry::lookup(code) else {
            panic!("{code} is a registered term index")
        };
        index
    };
    let (one, three, six) = ("EUR-EURIBOR-1M", "EUR-EURIBOR-3M", "EUR-EURIBOR-6M");
    // Quarterly back from March, so the front stub runs two months.
    let schedule = Schedule::builder(
        d(2026, 1, 6),
        d(2031, 3, 6),
        Period::new(3, PeriodUnit::Month),
        term(three).fixing_calendar.as_ref(),
    )
    .build()
    .expect("a schedule");
    let other = ibor_leg_with_stubs(
        &schedule,
        &LegTerms {
            notional: 1e7,
            day_count: DayCountFraction::Act360,
            currency: eur(),
            direction: helixrs::Direction::Pay,
            payment: PaymentRule::none(),
        },
        &term(three),
        1.0,
        0.0,
        &StubRule::Interpolated {
            shorter: term(one),
            longer: term(three),
        },
    )
    .expect("a stub bracketed by 1M and 3M");
    let cms_dates = Schedule {
        dates: (0..=5).map(|y| d(2027 + y, 1, 5)).collect(),
    };
    let swap = CmsSwap::new(helixrs::CmsSwapTerms {
        index: index(),
        schedule: &cms_dates,
        day_count: DayCountFraction::Act360,
        notional: 1e7,
        gearing: 1.0,
        spread: 0.0,
        mean_reversion: 0.01,
        direction: helixrs::Direction::Receive,
        other,
    })
    .expect("three indices book");
    let product = helixrs::AnyInstrument::CmsSwap(Box::new(swap));
    let full = market(0.0080, VolConvention::Normal)
        .with_projection(three, curve(0.025))
        .with_projection(one, curve(0.022));
    let (_, risk) = helixrs::Book::new()
        .with(helixrs::Trade::new("S", product.clone(), 1.0))
        .risk_on(&full)
        .expect("values and risks");
    for code in [one, three, six] {
        let id = CurveId::Projection(code.to_owned());
        assert!(
            risk.entries().iter().any(|e| matches!(
                &e.id, MarketInputId::CurveNode { curve, .. } if *curve == id
            ) && e.value != 0.0),
            "no rate rows on {code}"
        );
    }
    let without_one = market(0.0080, VolConvention::Normal).with_projection(three, curve(0.025));
    let refused = npv_of(&product, &without_one).expect_err("the 1M curve is missing");
    assert!(refused.to_string().contains(one), "{refused}");
}

// --- CMS spreads ------------------------------------------------------------------

fn two_year() -> SwapIndex {
    SwapIndex::new("EUR-EURIBOR-6M-IRS", "2Y".parse().expect("a tenor")).expect("an index")
}

fn spread_option(m: &MarketContext, rho: f64, strike: f64, kind: OptionKind) -> f64 {
    let index = index();
    let projection = index.projection();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&index.risk_factors(&projection))
        .expect("resolves");
    helixrs::cms_spread_option(
        &index,
        &two_year(),
        d(2028, 1, 3),
        d(2029, 1, 5),
        0.01,
        rho,
        strike,
        kind,
        &resolved,
    )
    .expect("a spread option")
}

/// A plain spread coupon is the difference of the two adjusted
/// rates, geared and spread; a caplet less a floorlet is the spread less the
/// strike; perfectly correlated equal normal vols leave only the mean.
#[test]
fn a_cms_spread_is_the_difference_of_its_adjusted_rates() {
    let m = market(0.0080, VolConvention::Normal);
    let index = index();
    let projection = index.projection();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&index.risk_factors(&projection))
        .expect("resolves");
    let rate = |i: &SwapIndex| {
        cms_rate(i, d(2028, 1, 3), d(2029, 1, 5), 0.01, &resolved)
            .expect("a rate")
            .rate
    };
    let mean = rate(&index) - rate(&two_year());
    let plain = helixrs::cms_spread_coupon_rate(
        &index,
        &two_year(),
        d(2028, 1, 3),
        d(2029, 1, 5),
        0.01,
        0.6,
        2.0,
        0.001,
        None,
        &resolved,
    )
    .expect("a spread rate");
    assert!(
        (plain - (2.0 * mean + 0.001)).abs() < 1e-15,
        "{plain} {mean}"
    );
    for m in [
        market(0.0080, VolConvention::Normal),
        market(0.25, VolConvention::Lognormal),
    ] {
        // Each market's own mean: a call and a put at the mean differ by nothing.
        let at_mean = |strike| {
            spread_option(&m, 0.6, strike, OptionKind::Call)
                - spread_option(&m, 0.6, strike, OptionKind::Put)
        };
        let own = at_mean(0.0);
        for strike in [own - 0.005, own, own + 0.004] {
            let cap = spread_option(&m, 0.6, strike, OptionKind::Call);
            let floor = spread_option(&m, 0.6, strike, OptionKind::Put);
            assert!(cap > 0.0 && floor > 0.0, "{cap} {floor}");
            assert!((cap - floor - (own - strike)).abs() < 1e-15);
        }
    }
    // Equal normal vols perfectly correlated: the spread does not move.
    let atm = spread_option(
        &market(0.0080, VolConvention::Normal),
        1.0,
        mean - 0.001,
        OptionKind::Call,
    );
    assert!((atm - 0.001).abs() < 1e-15, "{atm}");
}

/// A leg of CMS spread coupons books against a fixed leg and lists its
/// coupons as `CmsSpread`.
#[test]
fn a_cms_spread_leg_books_from_legs() {
    use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg};
    use helixrs::statics::schedules::Schedule;
    let schedule = Schedule {
        dates: (0..=5).map(|y| d(2027 + y, 1, 5)).collect(),
    };
    let terms = |direction| LegTerms {
        notional: 1e7,
        day_count: DayCountFraction::Act360,
        currency: eur(),
        direction,
        payment: PaymentRule::none(),
    };
    let fixed = fixed_rate_leg(&schedule, &terms(helixrs::Direction::Pay), 0.004);
    let spread = helixrs::cms_spread_leg(
        &schedule,
        &terms(helixrs::Direction::Receive),
        &index(),
        &two_year(),
        0.6,
        1.0,
        0.0,
        0.01,
    );
    assert_eq!(spread.coupons()[0].kind(), "CmsSpread");
    let swap = helixrs::products::swap_from_legs(fixed, spread, CollateralSpec::Currency(eur()))
        .expect("a swap from legs");
    let value = npv_of(&swap, &market(0.0080, VolConvention::Normal)).expect("a value");
    assert!(value.is_finite());
}

// --- a CMS spread on the market's correlation ---------------------------------------

/// The spread option's bits on a contract correlation: normal and lognormal,
/// three correlations (one degenerate), two strikes. Helixio's own values,
/// pinned to detect regressions. The lognormal rows integrate over the
/// Gauss–Hermite rule, so they are tied to its nodes and weights in the last
/// place; the degenerate lognormal row is a difference of nearly equal terms
/// and holds to about 1e-13 relative across rule implementations.
const CONTRACT_BITS: [(VolConvention, f64, f64, u64); 12] = [
    (VolConvention::Normal, 0.6, 0.001, 4570848483984426085),
    (VolConvention::Normal, 0.6, 0.004, 4567940846530312128),
    (VolConvention::Normal, -0.3, 0.001, 4574737032089039691),
    (VolConvention::Normal, -0.3, 0.004, 4573161603972584900),
    (VolConvention::Normal, 1.0, 0.001, 0),
    (VolConvention::Normal, 1.0, 0.004, 0),
    (VolConvention::Lognormal, 0.6, 0.001, 4569431887991953097),
    (VolConvention::Lognormal, 0.6, 0.004, 4566724635728804047),
    (VolConvention::Lognormal, -0.3, 0.001, 4573431611435068505),
    (VolConvention::Lognormal, -0.3, 0.004, 4571908175585552168),
    (VolConvention::Lognormal, 1.0, 0.001, 4502639787718893478),
    (VolConvention::Lognormal, 1.0, 0.004, 0),
];

fn vol_of(convention: VolConvention) -> f64 {
    match convention {
        VolConvention::Normal => 0.0080,
        VolConvention::Lognormal => 0.25,
    }
}

/// A 10Y − 2Y spread caplet off a view resolved with the pair declared.
fn spread_call_on(
    m: &MarketContext,
    correlation: helixrs::CmsSpreadCorrelation,
    strike: f64,
) -> Result<f64, helixrs::PricingError> {
    let (index, minus) = (index(), two_year());
    let (a, b) = (index.code(), minus.code());
    let projection = index.projection();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted)?;
    let resolved = view.resolve(
        &index
            .risk_factors(&projection)
            .with_cms_spread_correlation(&a, &b),
    )?;
    helixrs::cms_spread_option(
        &index,
        &minus,
        d(2028, 1, 3),
        d(2029, 1, 5),
        0.01,
        correlation,
        strike,
        OptionKind::Call,
        &resolved,
    )
}

/// A contract correlation prices to its pinned bits; the market's mark for
/// the pair prices as the contract number, pinned in either order.
#[test]
fn a_market_spread_correlation_prices_as_the_contract_one() {
    use helixrs::CmsSpreadCorrelation;
    let (ten, two) = (index().code(), two_year().code());
    for (convention, rho, strike, bits) in CONTRACT_BITS {
        let base = market(vol_of(convention), convention);
        let contract = spread_option(&base, rho, strike, OptionKind::Call);
        crate::common::assert_pinned(
            contract,
            f64::from_bits(bits),
            &format!("{convention:?} {rho} {strike}"),
        );
        for (first, second) in [(&ten, &two), (&two, &ten)] {
            let m = base
                .clone()
                .with_cms_spread_correlation(first, second, rho)
                .expect("in range");
            let on_market =
                spread_call_on(&m, CmsSpreadCorrelation::Market, strike).expect("a value");
            assert!(
                (on_market - contract).abs() <= 1e-15 * contract.abs(),
                "{on_market} {contract}"
            );
        }
    }
}

/// A fixed leg against a leg of 10Y − 2Y spread coupons floored at zero.
fn spread_swap(correlation: helixrs::CmsSpreadCorrelation) -> helixrs::AnyInstrument {
    use helixrs::cashflows::coupons::{Collar, RatePayoff};
    use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg};
    use helixrs::statics::schedules::Schedule;
    let schedule = Schedule {
        dates: (0..=5).map(|y| d(2027 + y, 1, 5)).collect(),
    };
    let terms = |direction| LegTerms {
        notional: 1e7,
        day_count: DayCountFraction::Act360,
        currency: eur(),
        direction,
        payment: PaymentRule::none(),
    };
    let fixed = fixed_rate_leg(&schedule, &terms(helixrs::Direction::Pay), 0.004);
    let spread = helixrs::cms_spread_leg(
        &schedule,
        &terms(helixrs::Direction::Receive),
        &index(),
        &two_year(),
        correlation,
        1.0,
        0.0,
        0.01,
    )
    .with_payoff(RatePayoff::Collar(
        Collar::new(None, Some(0.0)).expect("a floor"),
    ));
    helixrs::products::swap_from_legs(fixed, spread, CollateralSpec::Currency(eur()))
        .expect("a swap from legs")
}

/// The swap's value lifted in `SecondOrderForward`, seeded on the market's CMS spread
/// correlation.
fn forward_value_on_correlation(
    m: &MarketContext,
    product: &helixrs::AnyInstrument,
) -> helixrs::qad::SecondOrderForward<f64> {
    use helixrs::MarketInputId;
    let index = {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        view.input_ids()
            .iter()
            .position(|id| matches!(id, MarketInputId::CmsSpreadCorrelation { .. }))
            .expect("the correlation is lifted")
    };
    let lifted = m
        .lift_seeded::<helixrs::qad::SecondOrderForward<f64>>(index)
        .expect("its own length");
    let view = m.view(&lifted).expect("layout");
    let helixrs::AnyInstrument::Vanilla(swap) = product else {
        panic!("a vanilla swap from legs");
    };
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves");
    swap.npv(&resolved).expect("prices")
}

/// A swap on the market's correlation carries one row on the
/// correlation axis, the central bump's first order, and SecondOrderForward seeded on it
/// is the second difference; a contract correlation carries no row; a market
/// without the mark is refused naming the pair.
#[test]
fn a_market_spread_correlation_carries_a_risk_row() {
    use helixrs::{Book, CmsSpreadCorrelation, MarketInputId, RiskAxis, Trade};
    let (ten, two) = (index().code(), two_year().code());
    let rho = 0.6;
    for convention in [VolConvention::Normal, VolConvention::Lognormal] {
        let base = market(vol_of(convention), convention);
        let at = |r: f64| {
            base.clone()
                .with_cms_spread_correlation(&ten, &two, r)
                .expect("in range")
        };
        let on_market = spread_swap(CmsSpreadCorrelation::Market);
        let contract = spread_swap(rho.into());
        let npv = npv_of(&on_market, &at(rho)).expect("a value");
        assert_eq!(npv, npv_of(&contract, &at(rho)).expect("a value"));

        let (_, risk) = Book::new()
            .with(Trade::new("S", on_market.clone(), 1.0))
            .risk_on(&at(rho))
            .expect("risks");
        let rows = risk.on_axis(RiskAxis::Correlation);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(
            rows[0].id,
            MarketInputId::CmsSpreadCorrelation {
                first: ten.clone(),
                second: two.clone(),
                expiry_bp: None,
                strike_bp: None,
            }
        );
        assert_eq!(
            rows[0].id.to_string(),
            format!("cms spread correlation {ten}/{two}")
        );
        let h = 1e-5;
        let (up, down) = (
            npv_of(&on_market, &at(rho + h)).expect("a value"),
            npv_of(&on_market, &at(rho - h)).expect("a value"),
        );
        let bumped = (up - down) / (2.0 * h);
        assert!(
            (rows[0].value - bumped).abs() <= 1e-6 * bumped.abs(),
            "{convention:?}: AD {} vs bump {bumped}",
            rows[0].value
        );
        assert!(bumped < 0.0, "a floored spread loses as correlation rises");

        let forward_value = forward_value_on_correlation(&at(rho), &on_market);
        assert_eq!(forward_value.value(), npv);
        assert!(
            (forward_value.first_derivative() - rows[0].value).abs() <= 1e-10 * bumped.abs(),
            "{convention:?}: SecondOrderForward {} vs AD {}",
            forward_value.first_derivative(),
            rows[0].value
        );
        let h2 = 1e-3;
        let (up2, down2) = (
            npv_of(&on_market, &at(rho + h2)).expect("a value"),
            npv_of(&on_market, &at(rho - h2)).expect("a value"),
        );
        let fd2 = (up2 - 2.0 * npv + down2) / (h2 * h2);
        assert!(
            (forward_value.second_derivative() - fd2).abs() <= 1e-4 * fd2.abs(),
            "{convention:?}: SecondOrderForward second {} vs bump {fd2}",
            forward_value.second_derivative()
        );

        let (_, contract_risk) = Book::new()
            .with(Trade::new("S", contract, 1.0))
            .risk_on(&at(rho))
            .expect("risks");
        assert!(contract_risk.on_axis(RiskAxis::Correlation).is_empty());

        let refused = npv_of(&on_market, &base).expect_err("no mark for the pair");
        assert!(
            matches!(&refused, helixrs::PricingError::MissingCmsSpreadCorrelation { first, second } if *first == ten && *second == two),
            "{refused}"
        );
    }
    let m = market(0.0080, VolConvention::Normal);
    assert!(
        m.clone()
            .with_cms_spread_correlation(&ten, &two, 1.01)
            .is_err()
    );
    assert!(
        m.clone()
            .with_cms_spread_correlation(&ten, &two, -1.0)
            .is_ok()
    );
    assert_eq!(
        m.with_cms_spread_correlation(&two, &ten, 0.4)
            .expect("in range")
            .cms_spread_correlation(&ten, &two)
            .map(helixrs::CmsSpreadCorrelationCurve::parameters),
        Some(vec![0.4])
    );
}

/// A scenario moves the pair's mark — absolutely,
/// or relatively when asked — as re-pinning it would; a slope is refused, and
/// the selector reads back from its spelling.
#[test]
fn a_scenario_shifts_the_spread_correlation() {
    use helixrs::{CmsSpreadCorrelation, Scenario, Selector, Shift, ShiftType};
    let (ten, two) = (index().code(), two_year().code());
    let base = market(0.0080, VolConvention::Normal)
        .with_cms_spread_correlation(&ten, &two, 0.6)
        .expect("in range");
    let swap = spread_swap(CmsSpreadCorrelation::Market);
    let at = |r: f64| {
        base.clone()
            .with_cms_spread_correlation(&ten, &two, r)
            .expect("in range")
    };
    let selector = Selector::cms_spread_correlation(&two, &ten);
    let spelled = format!("cms_spread_correlation({ten}/{two})");
    assert_eq!(selector.to_string(), spelled);
    assert_eq!(spelled.parse::<Selector>().expect("parses"), selector);

    let shifted = base
        .under(&Scenario::new("corr").with(selector.clone(), Shift::Parallel(-0.1)))
        .expect("shifts");
    assert_eq!(
        shifted
            .cms_spread_correlation(&ten, &two)
            .map(helixrs::CmsSpreadCorrelationCurve::parameters),
        Some(vec![0.6 - 0.1])
    );
    assert_eq!(
        npv_of(&swap, &shifted).expect("a value"),
        npv_of(&swap, &at(0.6 - 0.1)).expect("a value")
    );
    assert_eq!(shifted.parameter_count(), base.parameter_count());
    let relative = base
        .under(&Scenario::new("corr").with_shift_type(
            selector.clone(),
            Shift::Parallel(0.5),
            ShiftType::Relative,
        ))
        .expect("shifts");
    assert_eq!(
        relative
            .cms_spread_correlation(&ten, &two)
            .map(helixrs::CmsSpreadCorrelationCurve::parameters),
        Some(vec![0.6 * 1.5])
    );
    assert!(
        base.under(&Scenario::new("corr").with(selector.clone(), Shift::Parallel(0.5)))
            .is_err(),
        "a correlation above one"
    );
    assert!(
        base.under(&Scenario::new("corr").with(
            selector,
            Shift::Slope {
                level: 0.1,
                per_year: 0.01,
                pivot_years: 2.0
            }
        ))
        .is_err()
    );
}

/// `base` marking the 10Y/2Y pair with a term structure of `pillars`.
fn with_term(base: &MarketContext, pillars: &[(f64, f64)]) -> MarketContext {
    base.clone()
        .with_cms_spread_correlation(
            index().code(),
            two_year().code(),
            helixrs::CmsSpreadCorrelationCurve::new(pillars).expect("a term structure"),
        )
        .expect("in range")
}

/// A one-pillar term structure is the flat mark bit for bit,
/// wherever its pillar sits against the coupon's fixing.
#[test]
fn a_one_pillar_term_structure_is_the_flat_mark() {
    use helixrs::CmsSpreadCorrelation;
    let (ten, two) = (index().code(), two_year().code());
    for convention in [VolConvention::Normal, VolConvention::Lognormal] {
        let base = market(vol_of(convention), convention);
        for rho in [0.6, -0.3] {
            let flat = base
                .clone()
                .with_cms_spread_correlation(&ten, &two, rho)
                .expect("in range");
            let swap = spread_swap(CmsSpreadCorrelation::Market);
            let flat_npv = npv_of(&swap, &flat).expect("a value");
            for pillar in [0.5, 2.0, 30.0] {
                let term = with_term(&base, &[(pillar, rho)]);
                for strike in [0.001, 0.004] {
                    assert_eq!(
                        spread_call_on(&term, CmsSpreadCorrelation::Market, strike)
                            .expect("a value")
                            .to_bits(),
                        spread_call_on(&flat, CmsSpreadCorrelation::Market, strike)
                            .expect("a value")
                            .to_bits(),
                    );
                }
                assert_eq!(
                    npv_of(&swap, &term).expect("a value").to_bits(),
                    flat_npv.to_bits()
                );
            }
        }
    }
}

/// A coupon fixing between two pillars values as the contract
/// coupon at the linear interpolate at its FIXING's expiry — not its
/// payment's.
#[test]
fn a_coupon_between_pillars_reads_the_interpolate_at_its_fixing() {
    use helixrs::CmsSpreadCorrelation;
    let fixing_years = DayCountFraction::Act365Fixed.year_fraction(valuation(), d(2028, 1, 3));
    let payment_years = DayCountFraction::Act365Fixed.year_fraction(valuation(), d(2029, 1, 5));
    let pillars = [(1.0, 0.8), (4.0, 0.2)];
    let curve = helixrs::CmsSpreadCorrelationCurve::new(&pillars).expect("a term structure");
    let at_fixing = curve
        .correlation(fixing_years, None)
        .expect("a term structure");
    assert!((at_fixing - (0.8 - 0.6 * (fixing_years - 1.0) / 3.0)).abs() < 1e-15);
    for convention in [VolConvention::Normal, VolConvention::Lognormal] {
        let base = market(vol_of(convention), convention);
        let term = with_term(&base, &pillars);
        for strike in [0.001, 0.004] {
            let on_market =
                spread_call_on(&term, CmsSpreadCorrelation::Market, strike).expect("a value");
            let contract = spread_option(&base, at_fixing, strike, OptionKind::Call);
            assert!(
                (on_market - contract).abs() <= 1e-15 * contract.abs(),
                "{convention:?} {strike}: {on_market} vs {contract}"
            );
            let at_payment = spread_option(
                &base,
                curve
                    .correlation(payment_years, None)
                    .expect("a term structure"),
                strike,
                OptionKind::Call,
            );
            assert!(
                (on_market - at_payment).abs() > 1e-6 * contract.abs(),
                "the payment's interpolate would read another number"
            );
        }
    }
}

/// A term structure carries one row per pillar, each the bump of
/// its own pillar, summing to the parallel shift; SecondOrderForward seeded on a pillar is
/// that pillar's second difference.
#[test]
fn a_term_structure_carries_a_row_per_pillar() {
    use helixrs::{Book, CmsSpreadCorrelation, MarketInputId, RiskAxis, Trade};
    let (ten, two) = (index().code(), two_year().code());
    let pillars = [(1.5, 0.7), (3.5, 0.55), (8.0, 0.4)];
    let bumped = |i: Option<usize>, h: f64| -> Vec<(f64, f64)> {
        pillars
            .iter()
            .enumerate()
            .map(|(k, &(t, r))| (t, if i.is_none_or(|i| i == k) { r + h } else { r }))
            .collect()
    };
    let swap = spread_swap(CmsSpreadCorrelation::Market);
    for convention in [VolConvention::Normal, VolConvention::Lognormal] {
        let base = market(vol_of(convention), convention);
        let term = with_term(&base, &pillars);
        let npv = npv_of(&swap, &term).expect("a value");
        let (_, risk) = Book::new()
            .with(Trade::new("S", swap.clone(), 1.0))
            .risk_on(&term)
            .expect("risks");
        let rows = risk.on_axis(RiskAxis::Correlation);
        assert_eq!(rows.len(), 3, "{rows:?}");
        let ids: Vec<MarketInputId> = [15_000, 35_000, 80_000]
            .into_iter()
            .map(|bp| MarketInputId::CmsSpreadCorrelation {
                first: ten.clone(),
                second: two.clone(),
                expiry_bp: Some(bp),
                strike_bp: None,
            })
            .collect();
        assert_eq!(rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), ids);
        assert_eq!(
            rows[1].id.to_string(),
            format!("cms spread correlation {ten}/{two} 3.5y")
        );
        let central = |i: Option<usize>, h: f64| {
            (npv_of(&swap, &with_term(&base, &bumped(i, h))).expect("a value")
                - npv_of(&swap, &with_term(&base, &bumped(i, -h))).expect("a value"))
                / (2.0 * h)
        };
        let h = 1e-5;
        for (i, row) in rows.iter().enumerate() {
            let bump = central(Some(i), h);
            assert!(bump.abs() > 1.0, "pillar {i} carries weight: {bump}");
            assert!(
                (row.value - bump).abs() <= 1e-6 * bump.abs(),
                "{convention:?} pillar {i}: AD {} vs bump {bump}",
                row.value
            );
        }
        let parallel = central(None, h);
        let sum: f64 = rows.iter().map(|r| r.value).sum();
        assert!(
            (sum - parallel).abs() <= 1e-6 * parallel.abs(),
            "{convention:?}: rows sum {sum} vs parallel {parallel}"
        );

        let first = {
            let lifted = term.lift::<f64>();
            let view = term.view(&lifted).expect("layout");
            view.input_ids()
                .iter()
                .position(|id| matches!(id, MarketInputId::CmsSpreadCorrelation { .. }))
                .expect("the correlation is lifted")
        };
        let helixrs::AnyInstrument::Vanilla(vanilla) = &swap else {
            panic!("a vanilla swap from legs");
        };
        for (i, row) in rows.iter().enumerate() {
            let lifted = term
                .lift_seeded::<helixrs::qad::SecondOrderForward<f64>>(first + i)
                .expect("its own length");
            let view = term.view(&lifted).expect("layout");
            let resolved = view
                .resolve(&vanilla.risk_factors().expect("declares"))
                .expect("resolves");
            let forward_value = vanilla.npv(&resolved).expect("prices");
            assert_eq!(forward_value.value(), npv);
            assert!(
                (forward_value.first_derivative() - row.value).abs() <= 1e-10 * row.value.abs(),
                "{convention:?} pillar {i}: SecondOrderForward {} vs AD {}",
                forward_value.first_derivative(),
                row.value
            );
            let h2 = 1e-3;
            let fd2 = (npv_of(&swap, &with_term(&base, &bumped(Some(i), h2))).expect("a value")
                - 2.0 * npv
                + npv_of(&swap, &with_term(&base, &bumped(Some(i), -h2))).expect("a value"))
                / (h2 * h2);
            assert!(
                (forward_value.second_derivative() - fd2).abs() <= 1e-4 * fd2.abs(),
                "{convention:?} pillar {i}: SecondOrderForward second {} vs bump {fd2}",
                forward_value.second_derivative()
            );
        }
    }
}

/// A term structure moves pillar by pillar — a
/// bucket only the pillars in its window, a slope by each pillar's expiry,
/// relatively on request — as re-pinning the moved curve would.
#[test]
fn a_scenario_moves_a_term_structure_by_pillar() {
    use helixrs::{CmsSpreadCorrelation, Scenario, Selector, Shift, ShiftType};
    let (ten, two) = (index().code(), two_year().code());
    let pillars = [(1.5, 0.7), (3.5, 0.55), (8.0, 0.4)];
    let base = market(0.0080, VolConvention::Normal);
    let term = with_term(&base, &pillars);
    let swap = spread_swap(CmsSpreadCorrelation::Market);
    let selector = Selector::cms_spread_correlation(&ten, &two);
    let moved = |shift: Shift, shift_type: Option<ShiftType>| {
        let scenario = match shift_type {
            Some(t) => Scenario::new("corr").with_shift_type(selector.clone(), shift, t),
            None => Scenario::new("corr").with(selector.clone(), shift),
        };
        term.under(&scenario).expect("moves")
    };
    let params = |m: &MarketContext| {
        m.cms_spread_correlation(&ten, &two)
            .expect("a mark")
            .parameters()
    };

    let bucket = moved(
        Shift::Bucket {
            from: d(2029, 1, 2),
            to: d(2030, 1, 2),
            shift: 0.05,
        },
        None,
    );
    assert_eq!(params(&bucket), vec![0.7, 0.55 + 0.05, 0.4]);
    assert_eq!(
        npv_of(&swap, &bucket).expect("a value"),
        npv_of(
            &swap,
            &with_term(&base, &[(1.5, 0.7), (3.5, 0.55 + 0.05), (8.0, 0.4)])
        )
        .expect("a value")
    );
    assert_eq!(bucket.parameter_count(), term.parameter_count());

    let slope = moved(
        Shift::Slope {
            level: 0.0,
            per_year: -0.01,
            pivot_years: 3.5,
        },
        None,
    );
    let expected: Vec<f64> = pillars
        .iter()
        .map(|&(t, r)| r + (-0.01_f64).mul_add(t - 3.5, 0.0))
        .collect();
    assert_eq!(params(&slope), expected);

    let relative = moved(Shift::Parallel(-0.5), Some(ShiftType::Relative));
    assert_eq!(params(&relative), vec![0.7 * 0.5, 0.55 * 0.5, 0.4 * 0.5]);

    assert!(
        term.under(&Scenario::new("corr").with(selector, Shift::Parallel(0.35)))
            .is_err(),
        "the 1.5y pillar would pass one"
    );
}

/// A surface market: the pair's correlation by expiry and annualised strike.
fn with_surface(base: &MarketContext, nodes: &[((f64, f64), f64)]) -> MarketContext {
    base.clone()
        .with_cms_spread_correlation(
            index().code(),
            two_year().code(),
            helixrs::CmsSpreadCorrelationCurve::with_strikes(nodes).expect("a surface"),
        )
        .expect("in range")
}

/// A surface carries one row per
/// `(expiry, strike)` node, each the bump of its own node; a collared coupon
/// composing two strikes reads each strike's own correlation; a scenario moves
/// a surface by parallel, slope or bucket at each node's expiry and strike.
#[test]
#[allow(clippy::too_many_lines)]
fn a_surface_carries_a_row_per_node_and_a_collar_reads_each_strike() {
    use helixrs::{Book, MarketInputId, RiskAxis, Scenario, Selector, Shift, Trade};
    let (ten, two) = (index().code(), two_year().code());
    let nodes = [
        ((1.0, 0.02), 0.80),
        ((1.0, 0.04), 0.60),
        ((4.0, 0.02), 0.50),
        ((4.0, 0.04), 0.30),
    ];
    let base = market(0.0080, VolConvention::Normal);
    let surface = with_surface(&base, &nodes);

    // The coupon composes two strikes through a collar: each optionlet reads
    // the surface at its own strike, so both columns carry weight.
    let collared = trade_collared();
    let (_, risk) = Book::new()
        .with(Trade::new("S", collared.clone(), 1.0))
        .risk_on(&surface)
        .expect("risks");
    let rows = risk.on_axis(RiskAxis::Correlation);
    assert_eq!(rows.len(), 4, "{rows:?}");
    let mut labels: Vec<String> = rows.iter().map(|r| r.id.to_string()).collect();
    labels.sort();
    assert_eq!(
        labels,
        [
            format!("cms spread correlation {ten}/{two} 1y @ 2%"),
            format!("cms spread correlation {ten}/{two} 1y @ 4%"),
            format!("cms spread correlation {ten}/{two} 4y @ 2%"),
            format!("cms spread correlation {ten}/{two} 4y @ 4%"),
        ]
    );

    let bump = |i: usize, h: f64| {
        let moved: Vec<((f64, f64), f64)> = nodes
            .iter()
            .enumerate()
            .map(|(k, &(at, rho))| (at, if k == i { rho + h } else { rho }))
            .collect();
        npv_of(&collared, &with_surface(&base, &moved)).expect("a value")
    };
    let h = 1e-5;
    for (i, row) in rows.iter().enumerate() {
        let central = (bump(i, h) - bump(i, -h)) / (2.0 * h);
        assert!(central.abs() > 1.0, "node {i} carries weight: {central}");
        assert!(
            (row.value - central).abs() <= 1e-6 * central.abs(),
            "node {i}: AD {} vs bump {central}",
            row.value
        );
    }

    // SecondOrderForward seeded on a node is that node's second difference, and the value
    // stays the passive one.
    let npv = npv_of(&collared, &surface).expect("a value");
    let first_correlation = {
        let lifted = surface.lift::<f64>();
        let view = surface.view(&lifted).expect("layout");
        view.input_ids()
            .iter()
            .position(|id| {
                matches!(
                    id,
                    MarketInputId::CmsSpreadCorrelation {
                        strike_bp: Some(_),
                        ..
                    }
                )
            })
            .expect("the surface is lifted")
    };
    let h2 = 1e-4;
    for i in 0..rows.len() {
        let lifted = surface
            .lift_seeded::<helixrs::qad::SecondOrderForward<f64>>(first_correlation + i)
            .expect("its own length");
        let view = surface.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&collared.risk_factors().expect("declares"))
            .expect("resolves");
        let forward_value = helixrs::Priceable::npv(&collared, &resolved).expect("prices");
        assert_eq!(forward_value.value(), npv, "node {i} keeps the value");
        let second = (bump(i, h2) - 2.0 * npv + bump(i, -h2)) / (h2 * h2);
        assert!(
            (forward_value.second_derivative() - second).abs() <= 1e-3 * second.abs().max(1.0),
            "node {i}: SecondOrderForward {} vs second difference {second}",
            forward_value.second_derivative()
        );
    }

    // A scenario moves the surface node by node, and a parallel shift is the
    // re-pinned surface; the collared coupon reprices it.
    let selector = Selector::cms_spread_correlation(&ten, &two);
    let up = surface
        .under(&Scenario::new("corr").with(selector, Shift::Parallel(0.02)))
        .expect("moves");
    let moved: Vec<((f64, f64), f64)> = nodes.iter().map(|&(at, rho)| (at, rho + 0.02)).collect();
    assert_eq!(
        up.cms_spread_correlation(&ten, &two)
            .expect("a mark")
            .parameters(),
        with_surface(&base, &moved)
            .cms_spread_correlation(&ten, &two)
            .expect("a mark")
            .parameters()
    );
    assert!(
        (npv_of(&collared, &up).expect("a value")
            - npv_of(&collared, &with_surface(&base, &moved)).expect("a value"))
        .abs()
            <= 1e-12
    );
}

/// A CMS swap trading a collared spread coupon, from the fixtures' swap.
fn trade_collared() -> helixrs::AnyInstrument {
    use helixrs::cashflows::coupons::{Collar, RatePayoff};
    use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg};
    use helixrs::statics::schedules::Schedule;
    let schedule = Schedule {
        dates: (0..=5).map(|y| d(2027 + y, 1, 5)).collect(),
    };
    let terms = |direction| LegTerms {
        notional: 1e7,
        day_count: DayCountFraction::Act360,
        currency: eur(),
        direction,
        payment: PaymentRule::none(),
    };
    let fixed = fixed_rate_leg(&schedule, &terms(helixrs::Direction::Pay), 0.004);
    let spread = helixrs::cms_spread_leg(
        &schedule,
        &terms(helixrs::Direction::Receive),
        &index(),
        &two_year(),
        helixrs::CmsSpreadCorrelation::Market,
        1.0,
        0.0,
        0.01,
    )
    .with_payoff(RatePayoff::Collar(
        Collar::new(Some(0.03), Some(0.015)).expect("a collar"),
    ));
    helixrs::products::swap_from_legs(fixed, spread, CollateralSpec::Currency(eur()))
        .expect("a swap from legs")
}
