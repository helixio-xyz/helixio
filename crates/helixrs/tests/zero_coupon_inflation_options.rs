//! Zero-coupon inflation options: a CPI vol as a market input, the
//! zero-coupon cap/floor on the index ratio, and the collar on a CPI notional.
//!
//! A cap less a floor at one strike is the
//! zero-coupon inflation swap paying that strike; the zero-vol limit and a
//! published terminal print are the discounted intrinsic value; a missing
//! vol is refused naming the index; a collared CPI notional is the plain
//! notional plus or minus the zero-coupon options on it, and an unanchored
//! strike or a digital is refused; the vol's nodes are rows on the
//! `inflation_vol` axis equal to bumps, first and second order, as are the
//! inflation curve's and the discount curve's; a scenario shocks the surface
//! by its selector.

use crate::common::{d, usd, valuation};
use std::sync::Arc;

use helixrs::{
    AnyCoupon, AnyInstrument, Book, CapFloorKind, Collar, CollateralSpec, CpiRedemption,
    CpiVolSurface, Curve, DayCountFraction, Digital, DigitalStrike, Direction, FixingStore,
    Inflation, Leg, LevelInterpolation, MarketContext, MarketInputId, PiecewiseDiscount,
    PiecewiseInflation, Priceable, PricingError, PricingRiskFactors, RatePayoff, RiskAxis,
    Scenario, Selector, Shift, Trade, VolConvention, ZeroCouponInflationCapFloor,
    ZeroCouponInflationSwap,
};
use jiff::civil::Date;

const INDEX: &str = "US-CPI-U";
const NOTIONAL: f64 = 10_000_000.0;
const LAG: u32 = 3;

fn base() -> Date {
    d(2026, 1, 1)
}
fn maturity() -> Date {
    d(2031, 1, 1)
}

/// Discounting at a flat 3%; the index at 322/323.2/324 for Sep–Nov 2025,
/// then growing 2.5% a year on ACT/365F with a monthly node.
fn market(surface: Option<CpiVolSurface>) -> MarketContext {
    let dc = DayCountFraction::Act365Fixed;
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 4), d(2032, 1, 5)]
        .into_iter()
        .map(|date| (date, (-0.03 * dc.year_fraction(valuation(), date)).exp()))
        .collect();
    let discount = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("a curve"),
    );
    let first = d(2025, 11, 1);
    let mut nodes = vec![(first, 324.0)];
    let mut month = first;
    for _ in 0..72 {
        month = month
            .checked_add(jiff::Span::new().months(1))
            .expect("a month");
        nodes.push((
            month,
            324.0 * 1.025_f64.powf(dc.year_fraction(first, month)),
        ));
    }
    let curve = Inflation::Piecewise(
        PiecewiseInflation::new(valuation(), &nodes, LevelInterpolation::Linear, dc)
            .expect("a level curve"),
    );
    let prints = [
        (INDEX, d(2025, 9, 1), 322.0),
        (INDEX, d(2025, 10, 1), 323.2),
        (INDEX, first, 324.0),
        (INDEX, d(2025, 12, 1), 324.6),
    ];
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount))
        .with_inflation_curve(INDEX, Arc::new(curve))
        .with_fixings(FixingStore::from_observations(&prints).expect("prints"));
    match surface {
        Some(s) => m.with_cpi_vols(INDEX, s),
        None => m,
    }
}

fn flat(convention: VolConvention) -> CpiVolSurface {
    match convention {
        VolConvention::Normal => CpiVolSurface::flat(0.03, convention).expect("a vol"),
        VolConvention::Lognormal => CpiVolSurface::flat(0.025, convention).expect("a vol"),
    }
}

fn surfaces() -> [CpiVolSurface; 2] {
    [flat(VolConvention::Normal), flat(VolConvention::Lognormal)]
}

/// A lognormal smile over two expiries and three annualised strikes.
fn smile() -> CpiVolSurface {
    CpiVolSurface::new(
        vec![3.0, 6.0],
        vec![0.01, 0.02, 0.03],
        &[vec![0.030, 0.024, 0.027], vec![0.032, 0.026, 0.029]],
        VolConvention::Lognormal,
    )
    .expect("a smile")
}

fn option(strike: f64, kind: CapFloorKind) -> ZeroCouponInflationCapFloor {
    ZeroCouponInflationCapFloor::new(helixrs::ZeroCouponInflationCapFloorTerms {
        currency: usd(),
        index: INDEX.into(),
        base_date: base(),
        maturity: maturity(),
        notional: NOTIONAL,
        strike,
        kind,
        lag_months: LAG,
    })
    .expect("an option")
}

fn price<P>(product: &P, m: &MarketContext) -> Result<f64, PricingError>
where
    P: PricingRiskFactors + Priceable<f64>,
{
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(&product.risk_factors()?)?;
    product.npv(&resolved)
}

/// The zero-coupon inflation swap on the option's dates paying `k`.
fn swap(k: f64) -> ZeroCouponInflationSwap {
    ZeroCouponInflationSwap::new(usd(), INDEX, base(), maturity(), NOTIONAL, k, LAG)
}

#[test]
fn a_cap_less_a_floor_is_the_swap_paying_the_strike() {
    for surface in surfaces() {
        let m = market(Some(surface));
        for k in [0.015, 0.025, 0.035] {
            let cap = price(&option(k, CapFloorKind::Cap), &m).expect("a cap");
            let floor = price(&option(k, CapFloorKind::Floor), &m).expect("a floor");
            let zc = price(&swap(k), &m).expect("a swap");
            assert!(cap > 0.0 && floor > 0.0);
            assert!(
                (cap - floor - zc).abs() < 1e-12 * NOTIONAL,
                "k {k}: {cap} - {floor} vs {zc}"
            );
        }
    }
}

/// The discounted intrinsic value on the swap's forward ratio.
fn intrinsic(k: f64, kind: CapFloorKind, m: &MarketContext) -> f64 {
    let o = option(k, kind);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&o.risk_factors().expect("declares"))
        .expect("resolves");
    let forward = o.index_ratio(&resolved).expect("a ratio");
    let omega = if kind == CapFloorKind::Cap { 1.0 } else { -1.0 };
    let df = helixrs::YieldCurve::discount(&resolved.disc, maturity()).expect("a DF");
    NOTIONAL * df * (omega * (forward - o.ratio_strike())).max(0.0)
}

#[test]
fn the_zero_vol_limit_is_the_discounted_intrinsic() {
    for convention in [VolConvention::Normal, VolConvention::Lognormal] {
        let m = market(Some(CpiVolSurface::flat(1e-12, convention).expect("a vol")));
        for (k, kind) in [
            (0.02, CapFloorKind::Cap),
            (0.03, CapFloorKind::Floor),
            (0.03, CapFloorKind::Cap),
        ] {
            let value = price(&option(k, kind), &m).expect("a value");
            let want = intrinsic(k, kind, &m);
            assert!(
                (value - want).abs() < 1e-6,
                "{k} {kind:?}: {value} vs {want}"
            );
        }
        // In the money one way, out the other.
        assert!(intrinsic(0.02, CapFloorKind::Cap, &m) > 0.0);
        assert_eq!(intrinsic(0.03, CapFloorKind::Cap, &m), 0.0);
    }
}

#[test]
fn a_published_terminal_print_is_the_intrinsic_value() {
    // Maturity 2026-02-01 observes November 2025 (and December, weighted
    // zero), both printed; the base 2025-12-01 observes September.
    let m = market(Some(flat(VolConvention::Lognormal)));
    let short = ZeroCouponInflationCapFloor::new(helixrs::ZeroCouponInflationCapFloorTerms {
        currency: usd(),
        index: INDEX.into(),
        base_date: d(2025, 12, 1),
        maturity: d(2026, 2, 1),
        notional: NOTIONAL,
        strike: 0.0,
        kind: CapFloorKind::Cap,
        lag_months: LAG,
    })
    .expect("an option");
    let on = |s: CpiVolSurface| price(&short, &market(Some(s))).expect("a value");
    let v = on(flat(VolConvention::Lognormal));
    assert_eq!(v, on(flat(VolConvention::Lognormal).scaled(3.0)));
    // 324 / 322 over (1 + 0)^τ = 1, discounted.
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&short.risk_factors().expect("declares"))
        .expect("resolves");
    let df = helixrs::YieldCurve::discount(&resolved.disc, d(2026, 2, 1)).expect("a DF");
    assert!((v - NOTIONAL * df * (324.0 / 322.0 - 1.0)).abs() < 1e-6);
}

#[test]
fn without_a_cpi_vol_the_option_is_refused_by_name() {
    let err = price(&option(0.02, CapFloorKind::Cap), &market(None)).expect_err("no vol");
    assert_eq!(
        err,
        PricingError::MissingCpiInflationVols {
            index: INDEX.to_owned()
        }
    );
    assert!(err.to_string().contains(INDEX));
}

/// The CPI notional paid at the option's maturity on the level observed for
/// the option's base date, optionally only its growth.
fn notional(growth_only: bool, m: &MarketContext) -> CpiRedemption {
    let o = option(0.0, CapFloorKind::Cap);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&o.risk_factors().expect("declares"))
        .expect("resolves");
    let base_index = resolved
        .observed_index_level(INDEX, LAG, base(), "test")
        .expect("a level");
    CpiRedemption {
        payment_date: maturity(),
        payment_ordinal: helixrs::dates::ordinal(maturity()),
        notional: NOTIONAL,
        currency: usd(),
        index: INDEX.to_owned(),
        lag_months: LAG,
        base_index,
        observation: maturity(),
        growth_only,
        base_date: None,
        payoff: None,
    }
}

fn leg_of(redemption: CpiRedemption) -> Leg {
    Leg::new(
        vec![AnyCoupon::CpiRedemption(redemption)],
        Direction::Receive,
    )
}

fn leg_value(leg: &Leg, m: &MarketContext) -> Result<f64, PricingError> {
    let collateral = CollateralSpec::Currency(usd());
    let mut factors = helixrs::RiskFactors::discounted_by(&collateral).indexed_on(INDEX);
    if let Some(index) = leg.cpi_vol_index() {
        factors = factors.with_cpi_vols(index);
    }
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted)?;
    let resolved = view.resolve(&factors)?;
    Ok(leg.npv::<f64, _>(&resolved.disc, &resolved, &resolved.fixings)?)
}

fn collar(cap: Option<f64>, floor: Option<f64>) -> RatePayoff {
    RatePayoff::Collar(Collar::new(cap, floor).expect("a collar"))
}

#[test]
fn a_deflation_floor_is_the_notional_plus_a_zero_coupon_floor() {
    for surface in surfaces() {
        let m = market(Some(surface));
        let plain = leg_value(&leg_of(notional(false, &m)), &m).expect("plain");
        let floored = leg_of(notional(false, &m).with_payoff(collar(None, Some(0.0)), base()));
        assert_eq!(floored.cpi_vol_index(), Some(INDEX));
        let value = leg_value(&floored, &m).expect("floored");
        let floor = price(&option(0.0, CapFloorKind::Floor), &m).expect("a floor");
        assert!(floor > 0.0);
        assert!(
            (value - plain - floor).abs() < 1e-12 * NOTIONAL,
            "{value} vs {plain} + {floor}"
        );
        // Growth only, collared: the growth less a cap plus a floor.
        let growth = leg_value(&leg_of(notional(true, &m)), &m).expect("growth");
        let collared = leg_of(notional(true, &m)).with_payoff(collar(Some(0.03), Some(0.01)));
        let collared = match collared.coupons()[0].clone() {
            AnyCoupon::CpiRedemption(mut c) => {
                c.base_date = Some(base());
                leg_of(c)
            }
            _ => unreachable!(),
        };
        let value = leg_value(&collared, &m).expect("collared");
        let cap = price(&option(0.03, CapFloorKind::Cap), &m).expect("a cap");
        let floor = price(&option(0.01, CapFloorKind::Floor), &m).expect("a floor");
        assert!(
            (value - (growth - cap + floor)).abs() < 1e-12 * NOTIONAL,
            "{value} vs {growth} - {cap} + {floor}"
        );
    }
}

#[test]
fn a_notional_without_a_base_date_or_with_a_digital_is_refused() {
    let m = market(Some(flat(VolConvention::Lognormal)));
    let unanchored = leg_of(notional(false, &m)).with_payoff(collar(None, Some(0.0)));
    let err = leg_value(&unanchored, &m).expect_err("no base date");
    assert!(err.to_string().contains("base date"), "{err}");
    let digital = RatePayoff::Digital(
        Digital::new(
            Some(DigitalStrike {
                strike: 0.02,
                payoff: Some(0.01),
                long: true,
            }),
            None,
            false,
            Digital::DEFAULT_GAP,
        )
        .expect("a digital"),
    );
    let digital = leg_of(notional(false, &m).with_payoff(digital, base()));
    let err = leg_value(&digital, &m).expect_err("a digital");
    assert!(err.to_string().contains("collar"), "{err}");
    // Without a vol, the option still to fix is refused naming the index.
    let floored = leg_of(notional(false, &m).with_payoff(collar(None, Some(0.0)), base()));
    let m = market(None);
    let err = leg_value(&floored, &m).expect_err("no vol");
    assert_eq!(
        err,
        PricingError::MissingCpiInflationVols {
            index: INDEX.to_owned()
        }
    );
}

#[test]
fn the_vol_nodes_are_inflation_vol_rows_equal_to_bumps() {
    let m = market(Some(smile()));
    let floor = option(0.015, CapFloorKind::Floor);
    let product = AnyInstrument::ZeroCouponInflationCapFloor(Box::new(floor.clone()));
    assert!(
        product
            .axes()
            .expect("axes")
            .contains(RiskAxis::InflationVol)
    );
    let (_, risk) = Book::new()
        .with(Trade::new("Z", product, 1.0))
        .risk_on(&m)
        .expect("risks");
    let rows: Vec<(MarketInputId, f64)> = risk
        .on_axis(RiskAxis::InflationVol)
        .into_iter()
        .map(|e| (e.id.clone(), e.value))
        .collect();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let ids = view.input_ids();
    let h = 1e-7;
    let mut moved = 0;
    for (i, id) in ids.iter().enumerate() {
        let MarketInputId::CpiVolNode { index, .. } = id else {
            continue;
        };
        assert_eq!(index, INDEX);
        assert!(
            id.to_string().starts_with("cpi inflation vol US-CPI-U "),
            "{id}"
        );
        let at = |x: f64| {
            let mut lifted = m.lift::<f64>();
            lifted.parameters_mut()[i] += x;
            let view = m.view(&lifted).expect("layout");
            let resolved = view
                .resolve(&floor.risk_factors().expect("declares"))
                .expect("resolves");
            floor.npv(&resolved).expect("a value")
        };
        let slope = (at(h) - at(-h)) / (2.0 * h);
        let row = rows.iter().find(|(r, _)| r == id).map_or(0.0, |(_, v)| *v);
        assert!(
            (row - slope).abs() < 1e-6 * slope.abs() + 1e-3,
            "{id}: AD {row} vs bump {slope}"
        );
        if slope.abs() > 1.0 {
            moved += 1;
        }
    }
    // 1.5% between the 1% and 2% columns, ~4.7y between the 3y and 6y rows.
    assert_eq!(moved, 4);
}

/// A product's name, its value in `SecondOrderForward`, and its value with the seeded
/// input bumped.
type Check<'a> = (
    &'a str,
    helixrs::qad::SecondOrderForward<f64>,
    &'a dyn Fn(f64) -> f64,
);

#[test]
fn first_and_second_order_match_bumps() {
    for surface in surfaces() {
        let m = market(Some(surface));
        let cap = option(0.022, CapFloorKind::Cap);
        let floored =
            leg_of(notional(false, &m).with_payoff(collar(Some(0.04), Some(0.0)), base()));
        let collateral = CollateralSpec::Currency(usd());
        let leg_factors = helixrs::RiskFactors::discounted_by(&collateral)
            .indexed_on(INDEX)
            .with_cpi_vols(INDEX);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let ids: Vec<String> = view.input_ids().iter().map(ToString::to_string).collect();
        for (label, h) in [
            ("cpi inflation vol", 1e-5),
            ("inflation(US-CPI-U) pillar 2030-10-01", 1e-3),
            ("discount", 1e-5),
        ] {
            let index = ids
                .iter()
                .rposition(|id| id.contains(label))
                .unwrap_or_else(|| panic!("{label} in {ids:?}"));
            let cap_forward_value = {
                let lifted = m
                    .lift_seeded::<helixrs::qad::SecondOrderForward<f64>>(index)
                    .expect("its own length");
                let view = m.view(&lifted).expect("layout");
                let resolved = view
                    .resolve(&cap.risk_factors().expect("declares"))
                    .expect("resolves");
                cap.npv(&resolved).expect("a value")
            };
            let leg_forward_value = {
                let lifted = m
                    .lift_seeded::<helixrs::qad::SecondOrderForward<f64>>(index)
                    .expect("its own length");
                let view = m.view(&lifted).expect("layout");
                let resolved = view.resolve(&leg_factors).expect("resolves");
                floored
                    .npv::<helixrs::qad::SecondOrderForward<f64>, _>(
                        &resolved.disc,
                        &resolved,
                        &resolved.fixings,
                    )
                    .expect("a value")
            };
            let cap_at = |x: f64| {
                let mut lifted = m.lift::<f64>();
                lifted.parameters_mut()[index] += x;
                let view = m.view(&lifted).expect("layout");
                let resolved = view
                    .resolve(&cap.risk_factors().expect("declares"))
                    .expect("resolves");
                cap.npv(&resolved).expect("a value")
            };
            let leg_at = |x: f64| {
                let mut lifted = m.lift::<f64>();
                lifted.parameters_mut()[index] += x;
                let view = m.view(&lifted).expect("layout");
                let resolved = view.resolve(&leg_factors).expect("resolves");
                floored
                    .npv::<f64, _>(&resolved.disc, &resolved, &resolved.fixings)
                    .expect("a value")
            };
            let checks: [Check<'_>; 2] = [
                ("cap", cap_forward_value, &cap_at),
                ("notional", leg_forward_value, &leg_at),
            ];
            for (name, forward_value, at) in checks {
                let value = at(0.0);
                assert!((forward_value.value() - value).abs() < 1e-9 * NOTIONAL);
                let (up, down) = (at(h), at(-h));
                let first = (up - down) / (2.0 * h);
                let second = (up - 2.0 * value + down) / (h * h);
                assert!(
                    (forward_value.first_derivative() - first).abs() < 1e-6 * first.abs().max(1.0),
                    "{name} {label}: {} vs {first}",
                    forward_value.first_derivative()
                );
                assert!(
                    (forward_value.second_derivative() - second).abs()
                        < 1e-3 * second.abs().max(1.0),
                    "{name} {label}: {} vs {second}",
                    forward_value.second_derivative()
                );
                assert!(first.abs() > 0.0, "{name}: {label} moves it");
            }
        }
    }
}

#[test]
fn a_scenario_shocks_the_surface_by_its_selector() {
    let m = market(Some(flat(VolConvention::Lognormal)));
    let selector: Selector = "cpi_inflation_vol(US-CPI-U)".parse().expect("a selector");
    assert_eq!(selector.to_string(), "cpi_inflation_vol(US-CPI-U)");
    let up = m
        .under(&Scenario::new("cpi vol").with(selector, Shift::Parallel(0.10)))
        .expect("applies");
    let scaled = market(Some(flat(VolConvention::Lognormal).scaled(1.1)));
    let cap = option(0.026, CapFloorKind::Cap);
    assert_eq!(
        price(&cap, &up).expect("a value"),
        price(&cap, &scaled).expect("a value")
    );
    assert!(price(&cap, &up).expect("a value") > price(&cap, &m).expect("a value"));
    let by_axis = m
        .under(&Scenario::new("axis").with(
            Selector::Axis(RiskAxis::InflationVol),
            Shift::Parallel(0.10),
        ))
        .expect("applies");
    assert_eq!(by_axis.cpi_vols(INDEX), scaled.cpi_vols(INDEX));
    assert_eq!(
        m.vol_surface_ids()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        vec!["cpi_inflation_vol(US-CPI-U)".to_owned()]
    );
}

#[test]
fn a_saturday_maturity_pays_monday_on_the_same_index_ratio() {
    use helixrs::instruments::Product;
    use helixrs::statics::calendars::center;
    use helixrs::{BusinessDayConvention, YieldCurve};
    let saturday = d(2031, 1, 4);
    let k = 0.025;
    let cap = |kind| {
        ZeroCouponInflationCapFloor::new(helixrs::ZeroCouponInflationCapFloorTerms {
            currency: usd(),
            index: INDEX.into(),
            base_date: base(),
            maturity: saturday,
            notional: NOTIONAL,
            strike: k,
            kind,
            lag_months: LAG,
        })
        .expect("an option")
    };
    let roll = |o: ZeroCouponInflationCapFloor| {
        o.with_payment_calendar(center("USNY"), BusinessDayConvention::Following)
    };
    let plain = cap(CapFloorKind::Cap);
    let rolled = roll(plain.clone());
    assert_eq!(plain.final_payment_date(), Some(saturday));
    assert_eq!(rolled.final_payment_date(), Some(d(2031, 1, 6)));
    let m = market(Some(flat(VolConvention::Lognormal)));
    // The same forward ratio, discounted two days further.
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&plain.risk_factors().expect("factors"))
        .expect("resolved");
    let df = |date| resolved.disc.discount(date).expect("df");
    let moved = df(d(2031, 1, 6)) / df(saturday);
    assert!(moved < 1.0);
    let plain_value = price(&plain, &m).expect("a cap");
    let rolled_value = price(&rolled, &m).expect("a rolled cap");
    assert!(
        (rolled_value - plain_value * moved).abs() < 1e-12 * NOTIONAL,
        "{rolled_value} vs {plain_value} × {moved}"
    );
    // A rolled cap less a rolled floor is the swap rolled the same way.
    let swap = ZeroCouponInflationSwap::new(usd(), INDEX, base(), saturday, NOTIONAL, k, LAG)
        .with_payment_calendar(center("USNY"), BusinessDayConvention::Following);
    let parity = rolled_value - price(&roll(cap(CapFloorKind::Floor)), &m).expect("a floor");
    let zc = price(&swap, &m).expect("a swap");
    assert!((parity - zc).abs() < 1e-12 * NOTIONAL, "{parity} vs {zc}");
}
