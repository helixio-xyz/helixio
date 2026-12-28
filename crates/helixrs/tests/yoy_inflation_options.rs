//! Year-on-year inflation options: a YoY optionlet vol as a market input, the
//! YoY coupon's payoff through the composition layer, and the YoY cap/floor.
//!
//! A cap less a floor at one strike is the forward
//! strip; a cap is the plain YoY leg less the leg capped at the strike; a
//! digital is its call spread; a missing vol is refused naming the index; a
//! published closing print settles the payoff; the vol's nodes are rows on
//! the `inflation_vol` axis equal to bumps, first and second order, as are
//! the inflation curve's and the discount curve's; a scenario shocks the
//! surface by its selector.

use crate::common::{d, usd, valuation};
use std::sync::Arc;

use helixrs::statics::schedules::Schedule;
use helixrs::{
    AnyInstrument, Book, CapFloorKind, Collar, CollateralSpec, Curve, DayCountFraction, Digital,
    DigitalStrike, Direction, FixingStore, Inflation, Leg, LegTerms, LevelInterpolation,
    MarketContext, MarketInputId, PaymentRule, PiecewiseDiscount, PiecewiseInflation, Priceable,
    PricingError, PricingRiskFactors, RatePayoff, RiskAxis, Scenario, Selector, Shift,
    StructuredNote, Trade, VolConvention, YoyInflationCapFloor, YoyVolSurface, yoy_inflation_leg,
};
use jiff::civil::Date;

const INDEX: &str = "US-CPI-U";
const NOTIONAL: f64 = 10_000_000.0;
const LAG: u32 = 3;

/// Discounting at a flat 3%; the index at 322/323.2/324 for Sep–Nov 2025,
/// then growing 2.5% a year on ACT/365F with a monthly node — the
/// conformance fixture's market, extended to every month.
fn market(surface: Option<YoyVolSurface>) -> MarketContext {
    market_on(valuation(), surface)
}

/// The fixture market as of `valuation`.
fn market_on(valuation: Date, surface: Option<YoyVolSurface>) -> MarketContext {
    let dc = DayCountFraction::Act365Fixed;
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 4), d(2032, 1, 5)]
        .into_iter()
        .map(|date| (date, (-0.03 * dc.year_fraction(valuation, date)).exp()))
        .collect();
    let discount = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation, &pillars).expect("a curve"),
    );
    let base = d(2025, 11, 1);
    let mut nodes = vec![(base, 324.0)];
    let mut month = base;
    for _ in 0..60 {
        month = month
            .checked_add(jiff::Span::new().months(1))
            .expect("a month");
        nodes.push((month, 324.0 * 1.025_f64.powf(dc.year_fraction(base, month))));
    }
    let curve = Inflation::Piecewise(
        PiecewiseInflation::new(valuation, &nodes, LevelInterpolation::Linear, dc)
            .expect("a level curve"),
    );
    let prints = [
        (INDEX, d(2025, 9, 1), 322.0),
        (INDEX, d(2025, 10, 1), 323.2),
        (INDEX, base, 324.0),
    ];
    let m = MarketContext::new(valuation)
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount))
        .with_inflation_curve(INDEX, Arc::new(curve))
        .with_fixings(FixingStore::from_observations(&prints).expect("prints"));
    match surface {
        Some(s) => m.with_yoy_vols(INDEX, s),
        None => m,
    }
}

fn flat(convention: VolConvention) -> YoyVolSurface {
    match convention {
        VolConvention::Normal => YoyVolSurface::flat(0.01, convention).expect("a vol"),
        VolConvention::Lognormal => YoyVolSurface::flat(0.2, convention).expect("a vol"),
    }
}

/// A normal smile over two expiries and three strikes.
fn smile() -> YoyVolSurface {
    YoyVolSurface::new(
        vec![1.0, 3.0],
        vec![0.02, 0.025, 0.03],
        &[vec![0.012, 0.010, 0.011], vec![0.013, 0.011, 0.012]],
        VolConvention::Normal,
    )
    .expect("a smile")
}

fn strip(strike: f64, kind: CapFloorKind) -> YoyInflationCapFloor {
    YoyInflationCapFloor::new(helixrs::YoyInflationCapFloorTerms {
        currency: usd(),
        index: INDEX.into(),
        base_date: d(2026, 1, 1),
        maturity: d(2030, 1, 1),
        notional: NOTIONAL,
        strike,
        kind,
        lag_months: LAG,
    })
    .expect("a strip")
}

/// The strip's periods as a YoY leg, geared and spread, with `payoff`.
fn leg(gearing: f64, spread: f64, payoff: Option<RatePayoff>) -> Leg {
    let dates: Vec<Date> = (0..=4).map(|y| d(2026 + y, 1, 1)).collect();
    let leg = yoy_inflation_leg(
        &Schedule { dates },
        &LegTerms {
            notional: NOTIONAL,
            day_count: DayCountFraction::Act365Fixed,
            currency: usd(),
            direction: Direction::Receive,
            payment: PaymentRule::none(),
        },
        INDEX,
        LAG,
        gearing,
        spread,
    );
    match payoff {
        Some(p) => leg.with_payoff(p),
        None => leg,
    }
}

fn price(
    product: &impl PricingRiskFactorsAndPrice,
    m: &MarketContext,
) -> Result<f64, PricingError> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(&product.factors()?)?;
    product.value(&resolved)
}

/// The two products these tests price, behind one reader.
trait PricingRiskFactorsAndPrice {
    fn factors(&self) -> Result<helixrs::RiskFactors<'_>, PricingError>;
    fn value(&self, view: &helixrs::PricingView<'_, f64>) -> Result<f64, PricingError>;
}

impl PricingRiskFactorsAndPrice for YoyInflationCapFloor {
    fn factors(&self) -> Result<helixrs::RiskFactors<'_>, PricingError> {
        self.risk_factors()
    }
    fn value(&self, view: &helixrs::PricingView<'_, f64>) -> Result<f64, PricingError> {
        self.npv(view)
    }
}

impl PricingRiskFactorsAndPrice for StructuredNote {
    fn factors(&self) -> Result<helixrs::RiskFactors<'_>, PricingError> {
        self.risk_factors()
    }
    fn value(&self, view: &helixrs::PricingView<'_, f64>) -> Result<f64, PricingError> {
        self.npv(view)
    }
}

/// A note paying the leg's coupons and redeeming nothing to speak of: the
/// leg's value, plus a face of one discounted.
fn note(leg: &Leg) -> StructuredNote {
    StructuredNote::new(leg, 1.0, CollateralSpec::Currency(usd())).expect("a note")
}

fn leg_value(l: &Leg, m: &MarketContext) -> f64 {
    let n = note(l);
    let face = {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&n.risk_factors().expect("declares"))
            .expect("resolves");
        helixrs::YieldCurve::discount(&resolved.disc, d(2030, 1, 1)).expect("a DF")
    };
    price(&n, m).expect("a value") - face
}

fn surfaces() -> [YoyVolSurface; 3] {
    [
        flat(VolConvention::Normal),
        flat(VolConvention::Lognormal),
        flat(VolConvention::Lognormal)
            .with_displacement(1.0)
            .expect("displaced"),
    ]
}

#[test]
fn a_cap_less_a_floor_is_the_forward_strip() {
    for surface in surfaces() {
        let m = market(Some(surface));
        let k = 0.025;
        let cap = price(&strip(k, CapFloorKind::Cap), &m).expect("a cap");
        let floor = price(&strip(k, CapFloorKind::Floor), &m).expect("a floor");
        let plain = leg_value(&leg(1.0, 0.0, None), &m);
        let fixed = leg_value(&leg(0.0, k, None), &m);
        assert!(cap > 0.0 && floor > 0.0);
        assert!(
            (cap - floor - (plain - fixed)).abs() < 1e-8 * NOTIONAL,
            "{} vs {}",
            cap - floor,
            plain - fixed
        );
    }
}

#[test]
fn a_cap_is_the_plain_leg_less_the_capped_leg() {
    for surface in surfaces() {
        let m = market(Some(surface));
        let k = 0.026;
        let cap = price(&strip(k, CapFloorKind::Cap), &m).expect("a cap");
        let floor = price(&strip(k, CapFloorKind::Floor), &m).expect("a floor");
        let collar = |c: Option<f64>, f: Option<f64>| {
            Some(RatePayoff::Collar(Collar::new(c, f).expect("a collar")))
        };
        let plain = leg_value(&leg(1.0, 0.0, None), &m);
        let capped = leg_value(&leg(1.0, 0.0, collar(Some(k), None)), &m);
        let floored = leg_value(&leg(1.0, 0.0, collar(None, Some(k))), &m);
        assert!((plain - capped - cap).abs() < 1e-8 * NOTIONAL);
        assert!((floored - plain - floor).abs() < 1e-8 * NOTIONAL);
    }
}

#[test]
fn a_cash_digital_is_its_call_spread() {
    let m = market(Some(flat(VolConvention::Normal)));
    let (k, cash, gap) = (0.025, 0.01, Digital::DEFAULT_GAP);
    let digital = Digital::new(
        Some(DigitalStrike {
            strike: k,
            payoff: Some(cash),
            long: true,
        }),
        None,
        true,
        gap,
    )
    .expect("a digital");
    let naked = leg_value(&leg(1.0, 0.0, Some(RatePayoff::Digital(digital))), &m);
    let cap = |strike: f64| price(&strip(strike, CapFloorKind::Cap), &m).expect("a cap");
    let spread = (cap(k - gap / 2.0) - cap(k + gap / 2.0)) / gap * cash;
    assert!((naked - spread).abs() < 1e-6, "{naked} vs {spread}");
    assert!(naked > 0.0);
}

#[test]
fn without_a_yoy_vol_the_option_is_refused_by_name() {
    let m = market(None);
    let refused = price(&strip(0.025, CapFloorKind::Cap), &m).expect_err("no vols");
    assert_eq!(
        refused,
        PricingError::MissingYoyInflationVols {
            index: INDEX.to_owned()
        }
    );
    assert!(refused.to_string().contains(INDEX));
    let collared = leg(
        1.0,
        0.0,
        Some(RatePayoff::Collar(
            Collar::new(Some(0.03), None).expect("a cap"),
        )),
    );
    let refused = price(&note(&collared), &m).expect_err("no vols");
    assert!(matches!(
        refused,
        PricingError::MissingYoyInflationVols { .. }
    ));
    // A plain YoY leg needs no vols.
    assert!(price(&note(&leg(1.0, 0.0, None)), &m).is_ok());
}

#[test]
fn a_published_closing_print_settles_the_payoff() {
    // Every month the first period reads is published: its closing
    // observation (October 2026) carries no time value. The market is as of a
    // date after that print, so the print is one it can have seen.
    let m = market_on(d(2026, 11, 15), Some(flat(VolConvention::Normal)));
    let prints: Vec<(&str, Date, f64)> = [
        (d(2025, 9, 1), 322.0),
        (d(2025, 10, 1), 323.2),
        (d(2025, 11, 1), 324.0),
        (d(2026, 10, 1), 333.0),
        (d(2026, 11, 1), 333.5),
    ]
    .into_iter()
    .map(|(date, v)| (INDEX, date, v))
    .collect();
    let m = m.with_fixings(FixingStore::from_observations(&prints).expect("prints"));
    let one: Vec<Date> = vec![d(2026, 1, 1), d(2027, 1, 1)];
    let strip = YoyInflationCapFloor::from_dates(
        helixrs::YoyInflationCapFloorTerms {
            currency: usd(),
            index: INDEX.into(),
            base_date: one[0],
            maturity: one[1],
            notional: NOTIONAL,
            strike: 0.02,
            kind: CapFloorKind::Cap,
            lag_months: LAG,
        },
        &one,
    )
    .expect("a strip");
    let value = price(&strip, &m).expect("a value");
    let forward = 333.0 / 323.2 - 1.0;
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&strip.risk_factors().expect("declares"))
        .expect("resolves");
    let df = helixrs::YieldCurve::discount(&resolved.disc, d(2027, 1, 1)).expect("a DF");
    let tau = DayCountFraction::Act365Fixed.year_fraction(d(2026, 1, 1), d(2027, 1, 1));
    let intrinsic = NOTIONAL * tau * df * (forward - 0.02);
    assert!((value - intrinsic).abs() < 1e-6, "{value} vs {intrinsic}");
}

/// On the first of a month an interpolated index is observed as the lagged
/// month's print alone: the following month carries no weight. Once that one
/// print is out the payoff is settled, whether or not the following month has
/// printed. The oracle is the intrinsic value on the printed levels, and the
/// value with the weightless month's print added.
#[test]
fn a_weightless_month_is_not_needed_to_settle_the_payoff() {
    let closing_only = [
        (d(2025, 9, 1), 322.0),
        (d(2025, 10, 1), 323.2),
        (d(2025, 11, 1), 324.0),
        (d(2026, 10, 1), 333.0),
    ];
    let market_with = |prints: &[(Date, f64)]| {
        let prints: Vec<(&str, Date, f64)> =
            prints.iter().map(|(date, v)| (INDEX, *date, *v)).collect();
        market_on(d(2026, 11, 15), Some(flat(VolConvention::Normal)))
            .with_fixings(FixingStore::from_observations(&prints).expect("prints"))
    };
    let strip = YoyInflationCapFloor::from_dates(
        helixrs::YoyInflationCapFloorTerms {
            currency: usd(),
            index: INDEX.into(),
            base_date: d(2026, 1, 1),
            maturity: d(2027, 1, 1),
            notional: NOTIONAL,
            strike: 0.02,
            kind: CapFloorKind::Floor,
            lag_months: LAG,
        },
        &[d(2026, 1, 1), d(2027, 1, 1)],
    )
    .expect("a strip");
    // The year-on-year rate is 3.03%, above the 2% strike: the floor has no
    // intrinsic value, so anything it is worth is time value.
    let without = price(&strip, &market_with(&closing_only)).expect("a value");
    assert!(without.abs() < 1e-9, "{without}");
    let mut both = closing_only.to_vec();
    both.push((d(2026, 11, 1), 333.5));
    assert_eq!(
        without,
        price(&strip, &market_with(&both)).expect("a value")
    );
}

fn yoy_rows(product: AnyInstrument, m: &MarketContext) -> Vec<(MarketInputId, f64)> {
    let (_, risk) = Book::new()
        .with(Trade::new("Y", product, 1.0))
        .risk_on(m)
        .expect("risks");
    risk.on_axis(RiskAxis::InflationVol)
        .into_iter()
        .map(|e| (e.id.clone(), e.value))
        .collect()
}

#[test]
fn the_vol_nodes_are_inflation_vol_rows_equal_to_bumps() {
    let m = market(Some(smile()));
    let cap = strip(0.026, CapFloorKind::Cap);
    assert!(
        AnyInstrument::YoyInflationCapFloor(Box::new(cap.clone()))
            .axes()
            .expect("axes")
            .contains(RiskAxis::InflationVol)
    );
    let rows = yoy_rows(
        AnyInstrument::YoyInflationCapFloor(Box::new(cap.clone())),
        &m,
    );
    assert!(rows.len() >= 2, "{rows:?}");
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let ids = view.input_ids();
    let base = price(&cap, &m).expect("a value");
    let h = 1e-7;
    let mut moved = 0;
    for (i, id) in ids.iter().enumerate() {
        let MarketInputId::YoyVolNode { index, .. } = id else {
            continue;
        };
        assert_eq!(index, INDEX);
        assert!(
            id.to_string().starts_with("yoy inflation vol US-CPI-U "),
            "{id}"
        );
        let at = |x: f64| {
            let mut lifted = m.lift::<f64>();
            lifted.parameters_mut()[i] += x;
            let view = m.view(&lifted).expect("layout");
            let resolved = view
                .resolve(&cap.risk_factors().expect("declares"))
                .expect("resolves");
            cap.npv(&resolved).expect("a value")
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
    assert!(moved >= 2);
    assert!(base > 0.0);
}

/// First and second order in `SecondOrderForward`, seeded on one input of each family, on
/// the cap and on a collared, geared YoY note, against central bumps.
#[test]
fn first_and_second_order_match_bumps() {
    for surface in surfaces() {
        let m = market(Some(surface));
        let collared = note(&leg(
            1.5,
            0.002,
            Some(RatePayoff::Collar(
                Collar::new(Some(0.04), Some(0.03)).expect("a collar"),
            )),
        ));
        let cap = strip(0.026, CapFloorKind::Cap);
        let products: [(&str, &dyn PricingRiskFactorsAndForwardPrice); 2] =
            [("cap", &cap), ("note", &collared)];
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let ids: Vec<String> = view.input_ids().iter().map(ToString::to_string).collect();
        for (name, product) in products {
            for (label, h) in [
                ("yoy inflation vol", 1e-5),
                ("inflation(US-CPI-U) pillar 2027-10-01", 1e-3),
                ("discount", 1e-5),
            ] {
                let index = ids
                    .iter()
                    .rposition(|id| id.contains(label))
                    .unwrap_or_else(|| panic!("{label} in {ids:?}"));
                let forward_value = product.forward_value(&m, index);
                let at = |x: f64| product.bumped(&m, index, x);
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

/// A product valued in `SecondOrderForward` seeded on one lifted input, and in `f64` with
/// that input bumped.
trait PricingRiskFactorsAndForwardPrice {
    fn forward_value(
        &self,
        m: &MarketContext,
        index: usize,
    ) -> helixrs::qad::SecondOrderForward<f64>;
    fn bumped(&self, m: &MarketContext, index: usize, by: f64) -> f64;
}

macro_rules! forward_value_and_bump {
    ($t:ty) => {
        impl PricingRiskFactorsAndForwardPrice for $t {
            fn forward_value(
                &self,
                m: &MarketContext,
                index: usize,
            ) -> helixrs::qad::SecondOrderForward<f64> {
                let lifted = m
                    .lift_seeded::<helixrs::qad::SecondOrderForward<f64>>(index)
                    .expect("its own length");
                let view = m.view(&lifted).expect("layout");
                let resolved = view
                    .resolve(&self.risk_factors().expect("declares"))
                    .expect("resolves");
                self.npv(&resolved).expect("a value")
            }
            fn bumped(&self, m: &MarketContext, index: usize, by: f64) -> f64 {
                let mut lifted = m.lift::<f64>();
                lifted.parameters_mut()[index] += by;
                let view = m.view(&lifted).expect("layout");
                let resolved = view
                    .resolve(&self.risk_factors().expect("declares"))
                    .expect("resolves");
                self.npv(&resolved).expect("a value")
            }
        }
    };
}
forward_value_and_bump!(YoyInflationCapFloor);
forward_value_and_bump!(StructuredNote);

#[test]
fn a_scenario_shocks_the_surface_by_its_selector() {
    let m = market(Some(flat(VolConvention::Normal)));
    let selector: Selector = "yoy_inflation_vol(US-CPI-U)".parse().expect("a selector");
    let up = m
        .under(&Scenario::new("yoy vol").with(selector, Shift::Parallel(0.10)))
        .expect("applies");
    let scaled = market(Some(flat(VolConvention::Normal).scaled(1.1)));
    let cap = strip(0.026, CapFloorKind::Cap);
    assert_eq!(
        price(&cap, &up).expect("a value"),
        price(&cap, &scaled).expect("a value")
    );
    assert!(price(&cap, &up).expect("a value") > price(&cap, &m).expect("a value"));
    // The axis reaches it too.
    let by_axis = m
        .under(&Scenario::new("axis").with(
            Selector::Axis(RiskAxis::InflationVol),
            Shift::Parallel(0.10),
        ))
        .expect("applies");
    assert_eq!(by_axis.yoy_vols(INDEX), scaled.yoy_vols(INDEX));
}

#[test]
fn the_inflation_vega_presets_read_the_vol_axis_and_the_ladder_sums_to_the_total() {
    use helixrs::presets::{INFLATION_VEGA, INFLATION_VEGA_LADDER};
    let m = market(Some(smile()));
    let book = Book::new().with(Trade::new(
        "Y",
        AnyInstrument::YoyInflationCapFloor(Box::new(strip(0.026, CapFloorKind::Cap))),
        1.0,
    ));
    let total = book.report_on(&m, &[INFLATION_VEGA]).expect("reports");
    assert_eq!(total.len(), 1, "{total:?}");
    assert_eq!(total[0].scale, helixrs::Scale::Bp);
    assert!(total[0].value.abs() > 0.0, "{total:?}");
    let ladder = book
        .report_on(&m, &[INFLATION_VEGA_LADDER])
        .expect("reports");
    assert!(ladder.len() >= 2, "{ladder:?}");
    let sum: f64 = ladder.iter().map(|r| r.value).sum();
    assert!(
        (sum - total[0].value).abs() <= 1e-10 * total[0].value.abs(),
        "{sum} vs {}",
        total[0].value
    );
}

#[test]
fn a_rolled_strip_pays_its_saturday_period_on_monday() {
    use helixrs::BusinessDayConvention;
    use helixrs::instruments::Product;
    use helixrs::statics::calendars::center;
    // Annual from 4 October 2026: 4 October 2031 is a Saturday.
    let dated = |kind| {
        YoyInflationCapFloor::new(helixrs::YoyInflationCapFloorTerms {
            currency: usd(),
            index: INDEX.into(),
            base_date: d(2026, 10, 4),
            maturity: d(2031, 10, 4),
            notional: NOTIONAL,
            strike: 0.025,
            kind,
            lag_months: LAG,
        })
        .expect("a strip")
    };
    let roll = |s: YoyInflationCapFloor| {
        s.with_payment_calendar(center("USNY"), BusinessDayConvention::Following)
    };
    let plain = dated(CapFloorKind::Cap);
    let rolled = roll(plain.clone());
    assert_eq!(plain.final_payment_date(), Some(d(2031, 10, 4)));
    assert_eq!(rolled.final_payment_date(), Some(d(2031, 10, 6)));
    // The optionlets observe as the plain strip's do: only the discounting moves, so the
    // rolled strip is worth less than the plain one by a hair.
    let m = market(Some(flat(VolConvention::Lognormal)));
    let (p, r) = (
        price(&plain, &m).expect("a cap"),
        price(&rolled, &m).expect("a rolled cap"),
    );
    assert!(r < p && p - r < 1e-3 * p, "{r} vs {p}");
    // A rolled cap less a rolled floor is the rolled swap's inflation leg less
    // its fixed leg at the strike: the swap paying the strike, received.
    let swap = helixrs::YoyInflationSwap::new(
        usd(),
        INDEX,
        d(2026, 10, 4),
        d(2031, 10, 4),
        NOTIONAL,
        0.025,
        LAG,
    )
    .with_payment_calendar(center("USNY"), BusinessDayConvention::Following);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("factors"))
        .expect("resolved");
    let zc = swap.npv(&resolved).expect("a swap");
    let parity = r - price(&roll(dated(CapFloorKind::Floor)), &m).expect("a floor");
    assert!((parity - zc).abs() < 1e-8 * NOTIONAL, "{parity} vs {zc}");
}

/// The opening observation of a YoY period starting 2025-02-01 at a 3-month lag
/// is November 2024, published more than a year before the valuation date. The
/// store holds only the Sep–Nov 2025 prints, and the curve's base is November
/// 2025, so the curve would return its base level for November 2024. That must
/// be refused by name, not priced off the curve.
#[test]
fn a_missing_published_print_is_refused_by_name() {
    let one: Vec<Date> = vec![d(2025, 2, 1), d(2026, 2, 1)];
    let terms = |kind| helixrs::YoyInflationCapFloorTerms {
        currency: usd(),
        index: INDEX.into(),
        base_date: one[0],
        maturity: one[1],
        notional: NOTIONAL,
        strike: 0.02,
        kind,
        lag_months: LAG,
    };
    let cap = YoyInflationCapFloor::from_dates(terms(CapFloorKind::Cap), &one).expect("a cap");
    let floor =
        YoyInflationCapFloor::from_dates(terms(CapFloorKind::Floor), &one).expect("a floor");
    let m = market(Some(flat(VolConvention::Normal)));
    for product in [&cap, &floor] {
        match price(product, &m) {
            Err(PricingError::MarketData(helixrs::MarketDataError::MissingFixing {
                index,
                date,
            })) => {
                assert_eq!(&*index, INDEX);
                assert_eq!(date, d(2024, 11, 1));
            }
            other => panic!("expected a refusal naming US-CPI-U 2024-11-01, got {other:?}"),
        }
    }
    // With the print held, the same trades price.
    let with_print = m.with_fixings(
        FixingStore::from_observations(&[
            (INDEX, d(2024, 11, 1), 316.0),
            (INDEX, d(2025, 9, 1), 322.0),
            (INDEX, d(2025, 10, 1), 323.2),
            (INDEX, d(2025, 11, 1), 324.0),
        ])
        .expect("prints"),
    );
    // Both prints are held, so the payoff is settled. With a November 2024
    // print of 316.0 and the 2025 prints above, the cap pays
    // 10,000,000 × (324/316 − 1 − 2%) = 53,164.56, discounted 30 days at 3%
    // to 53,033.63. The floor pays nothing.
    let cap_value = price(&cap, &with_print).expect("a cap");
    let floor_value = price(&floor, &with_print).expect("a floor");
    assert!(
        (cap_value - 53_033.63).abs() < 0.01,
        "cap {cap_value}, expected 53,033.63"
    );
    assert!(floor_value.abs() < 1e-9, "floor {floor_value}, expected 0");
}

/// A month after the curve's base, published before the store's latest print,
/// missing from the store: the curve holds a level there, but the print is
/// what the index published, so the read is refused rather than projected.
#[test]
fn a_missing_print_after_the_curve_base_is_refused_by_name() {
    let one: Vec<Date> = vec![d(2026, 2, 1), d(2027, 2, 1)];
    let cap = YoyInflationCapFloor::from_dates(
        helixrs::YoyInflationCapFloorTerms {
            currency: usd(),
            index: INDEX.into(),
            base_date: one[0],
            maturity: one[1],
            notional: NOTIONAL,
            strike: 0.02,
            kind: CapFloorKind::Cap,
            lag_months: LAG,
        },
        &one,
    )
    .expect("a cap");
    // November 2025 (the curve's base) is absent, December 2025 is printed.
    let m = market(Some(flat(VolConvention::Normal))).with_fixings(
        FixingStore::from_observations(&[
            (INDEX, d(2025, 9, 1), 322.0),
            (INDEX, d(2025, 10, 1), 323.2),
            (INDEX, d(2025, 12, 1), 324.5),
        ])
        .expect("prints"),
    );
    match price(&cap, &m) {
        Err(PricingError::MarketData(helixrs::MarketDataError::MissingFixing { index, date })) => {
            assert_eq!(&*index, INDEX);
            assert_eq!(date, d(2025, 11, 1));
        }
        other => panic!("expected a refusal naming US-CPI-U 2025-11-01, got {other:?}"),
    }
}
