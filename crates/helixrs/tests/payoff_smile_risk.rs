//! A coupon payoff's vol risk lands on the smile nodes it reads.
//!
//! A collar, a digital and a CMS option each read the
//! vol at their own strikes — a digital at the two ends of its call spread,
//! a CMS option across the whole smile it replicates off, a year-on-year
//! inflation collar or digital at its index strikes on the YoY smile, a collared
//! CPI notional at its annualised strikes on the zero-coupon CPI smile — so each vega row
//! is the derivative with respect to one smile node. Here every node of the
//! surface is bumped on its own and the value re-priced: a node that moves
//! the value carries a row equal to the bump's slope, and a node that does
//! not carries none.

use crate::common::{d, eur, usd, valuation};
use std::sync::Arc;

use helixrs::cashflows::coupons::{Collar, Digital, DigitalStrike, RatePayoff};
use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg};
use helixrs::market::cms::{CmsSwap, SwapIndex};
use helixrs::market::store::MarketContext;
use helixrs::statics::schedules::Schedule;
use helixrs::{
    AnyInstrument, Book, CollateralSpec, Curve, DayCountFraction, MarketInputId, PiecewiseDiscount,
    RateVolSurface, RiskAxis, Trade, VolConvention, swap_builder_on_index,
};
use jiff::civil::Date;

const IDX: &str = "EUR-EURIBOR-6M";
/// Each surface's bump: small against its vols, so the central difference's
/// truncation (the value is strongly curved in a normal vol of 80bp) sits
/// below the tolerance, and large enough that rounding does too.
const CAP_BUMP: f64 = 1e-7;
const CUBE_BUMP: f64 = 1e-5;

fn curve(zero: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 4), d(2045, 1, 6)]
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

// --- the cap smile ---------------------------------------------------------------

// The axes in basis points, as the node keys carry them.
const CAP_EXPIRIES: [u32; 4] = [2_500, 10_000, 20_000, 50_000];
const CAP_STRIKES: [i32; 5] = [100, 200, 300, 400, 500];

fn years(bp: u32) -> f64 {
    f64::from(bp) / 10_000.0
}
fn rate(bp: i32) -> f64 {
    f64::from(bp) / 10_000.0
}

/// A normal cap smile, skewed, with node `bumped` moved by `by`.
fn cap_market(bumped: Option<(usize, usize)>, by: f64) -> MarketContext {
    let rows: Vec<Vec<f64>> = CAP_EXPIRIES
        .iter()
        .enumerate()
        .map(|(i, e)| {
            CAP_STRIKES
                .iter()
                .enumerate()
                .map(|(j, k)| {
                    let v = 0.0080 + 0.0002 * years(*e) - 0.05 * (rate(*k) - 0.03);
                    if bumped == Some((i, j)) { v + by } else { v }
                })
                .collect()
        })
        .collect();
    let surface = RateVolSurface::smile(
        CAP_EXPIRIES.map(years).to_vec(),
        0.5,
        CAP_STRIKES.map(rate).to_vec(),
        &rows,
        VolConvention::Normal,
    )
    .expect("a smile");
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), curve(0.024))
        .with_projection(IDX, curve(0.029))
        .with_cap_vols(eur(), surface)
}

/// A 3Y EURIBOR-6M swap's floating leg under `payoff`.
fn ibor_swap(payoff: RatePayoff) -> AnyInstrument {
    let built = swap_builder_on_index(d(2026, 1, 6), d(2029, 1, 8), IDX)
        .expect("a registered index")
        .with_notional(1_000_000.0)
        .with_fixed_rate(0.03)
        .build()
        .expect("a swap");
    let AnyInstrument::Vanilla(mut swap) = built else {
        panic!("a vanilla swap");
    };
    swap.floating = swap.floating.clone().with_payoff(payoff);
    AnyInstrument::Vanilla(swap)
}

// --- the swaption cube -----------------------------------------------------------

const CUBE_EXPIRIES: [u32; 2] = [10_000, 50_000];
const CUBE_TENORS: [u32; 2] = [50_000, 200_000];
const CUBE_SPREADS: [i32; 5] = [-100, -50, 0, 50, 100];

/// A lognormal swaption smile at spreads to the forward, with node `bumped`
/// (expiry, tenor, spread) moved by `by`.
fn cube_market(bumped: Option<(usize, usize, usize)>, by: f64) -> MarketContext {
    let cells: Vec<Vec<Vec<f64>>> = CUBE_EXPIRIES
        .iter()
        .enumerate()
        .map(|(i, e)| {
            (0..CUBE_TENORS.len())
                .map(|t| {
                    CUBE_SPREADS
                        .iter()
                        .enumerate()
                        .map(|(s, u)| {
                            let u = rate(*u);
                            let v = 0.25 + 0.002 * years(*e) - 2.0 * u + 30.0 * u * u;
                            if bumped == Some((i, t, s)) { v + by } else { v }
                        })
                        .collect()
                })
                .collect()
        })
        .collect();
    let surface = RateVolSurface::cube(
        CUBE_EXPIRIES.map(years).to_vec(),
        CUBE_TENORS.map(years).to_vec(),
        CUBE_SPREADS.map(rate).to_vec(),
        &cells,
        VolConvention::Lognormal,
    )
    .expect("a cube")
    .over_the_forward();
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), curve(0.024))
        .with_projection(IDX, curve(0.029))
        .with_swaption_vols(eur(), surface)
}

/// A 3Y CMS 10Y swap received against 3% fixed, its coupons under `payoff`.
fn cms_swap(payoff: RatePayoff) -> AnyInstrument {
    let dates: Vec<Date> = (0..=3).map(|y| d(2027 + y, 1, 5)).collect();
    let schedule = Schedule { dates };
    let fixed = fixed_rate_leg(
        &schedule,
        &LegTerms {
            notional: 1_000_000.0,
            day_count: DayCountFraction::Thirty360,
            currency: eur(),
            direction: helixrs::Direction::Pay,
            payment: PaymentRule::none(),
        },
        0.03,
    );
    let swap = CmsSwap::new(helixrs::CmsSwapTerms {
        index: SwapIndex::new("EUR-EURIBOR-6M-IRS", "10Y".parse().expect("a tenor"))
            .expect("an index"),
        schedule: &schedule,
        day_count: DayCountFraction::Act360,
        notional: 1_000_000.0,
        gearing: 1.0,
        spread: 0.0,
        mean_reversion: 0.01,
        direction: helixrs::Direction::Receive,
        other: fixed,
    })
    .expect("a CMS swap")
    .with_payoff(payoff)
    .expect("a payoff");
    AnyInstrument::CmsSwap(Box::new(swap))
}

// --- the check -------------------------------------------------------------------

fn value(product: &AnyInstrument, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    Book::new()
        .with(Trade::new("S", product.clone(), 1.0))
        .npv_with(&view)
        .expect("a value")
}

fn vega_rows(product: &AnyInstrument, m: &MarketContext) -> Vec<(MarketInputId, f64)> {
    let (_, risk) = Book::new()
        .with(Trade::new("S", product.clone(), 1.0))
        .risk_on(m)
        .expect("values and risks");
    risk.on_axis(RiskAxis::RateVol)
        .into_iter()
        .map(|e| (e.id.clone(), e.value))
        .collect()
}

/// Every node bumped on its own: each that moves the value carries a row
/// equal to the bump's slope; each that does not carries none (or zero).
fn assert_attributed(
    product: &AnyInstrument,
    rows: &[(MarketInputId, f64)],
    nodes: &[(MarketInputId, MarketContext, MarketContext)],
    bump: f64,
) -> usize {
    let mut moved = 0;
    for (id, up, down) in nodes {
        let slope = (value(product, up) - value(product, down)) / (2.0 * bump);
        let row = rows.iter().find(|(r, _)| r == id).map_or(0.0, |(_, v)| *v);
        assert!(
            (row - slope).abs() < 2e-6 * slope.abs() + 1e-3,
            "{id:?}: AD {row} against a bump's {slope}"
        );
        if slope.abs() > 1e-2 {
            moved += 1;
        }
    }
    // No row names a node the grid does not have.
    for (id, _) in rows {
        assert!(nodes.iter().any(|(n, _, _)| n == id), "{id:?} is no node");
    }
    moved
}

fn cap_nodes() -> Vec<(MarketInputId, MarketContext, MarketContext)> {
    let mut out = Vec::new();
    for (i, e) in CAP_EXPIRIES.iter().enumerate() {
        for (j, k) in CAP_STRIKES.iter().enumerate() {
            let id = MarketInputId::CapVolNode {
                currency: eur(),
                expiry_bp: *e,
                tenor_bp: 5_000,
                strike_bp: Some(*k),
            };
            out.push((
                id,
                cap_market(Some((i, j)), CAP_BUMP),
                cap_market(Some((i, j)), -CAP_BUMP),
            ));
        }
    }
    out
}

fn cube_nodes() -> Vec<(MarketInputId, MarketContext, MarketContext)> {
    let mut out = Vec::new();
    for (i, e) in CUBE_EXPIRIES.iter().enumerate() {
        for (t, tenor) in CUBE_TENORS.iter().enumerate() {
            for (s, u) in CUBE_SPREADS.iter().enumerate() {
                let id = MarketInputId::RateVolNode {
                    currency: eur(),
                    expiry_bp: *e,
                    tenor_bp: *tenor,
                    spread_bp: Some(*u),
                };
                out.push((
                    id,
                    cube_market(Some((i, t, s)), CUBE_BUMP),
                    cube_market(Some((i, t, s)), -CUBE_BUMP),
                ));
            }
        }
    }
    out
}

fn cash(strike: f64) -> DigitalStrike {
    DigitalStrike {
        strike,
        payoff: Some(0.01),
        long: true,
    }
}

#[test]
fn a_collared_ibor_leg_attributes_to_the_strikes_it_reads() {
    let collar = RatePayoff::Collar(Collar::new(Some(0.035), Some(0.022)).expect("a collar"));
    let product = ibor_swap(collar);
    let rows = vega_rows(&product, &cap_market(None, 0.0));
    let moved = assert_attributed(&product, &rows, &cap_nodes(), CAP_BUMP);
    assert!(moved >= 4, "{moved} nodes moved");
    // The 1% and 5% columns bracket neither strike.
    for (id, v) in &rows {
        if let MarketInputId::CapVolNode {
            strike_bp: Some(k), ..
        } = id
        {
            assert!(![100, 500].contains(k) || v.abs() < 1e-9, "{id:?} {v}");
        }
    }
}

#[test]
fn a_digital_ibor_leg_attributes_to_both_ends_of_its_call_spread() {
    let digital = RatePayoff::Digital(
        Digital::new(
            Some(cash(0.031)),
            Some(cash(0.024)),
            true,
            Digital::DEFAULT_GAP,
        )
        .expect("a digital"),
    );
    let product = ibor_swap(digital);
    let rows = vega_rows(&product, &cap_market(None, 0.0));
    assert!(assert_attributed(&product, &rows, &cap_nodes(), CAP_BUMP) >= 4);
}

#[test]
fn a_collared_cms_leg_attributes_across_the_smile_it_replicates() {
    let collar = RatePayoff::Collar(Collar::new(Some(0.036), Some(0.028)).expect("a collar"));
    let product = cms_swap(collar);
    let rows = vega_rows(&product, &cube_market(None, 0.0));
    let moved = assert_attributed(&product, &rows, &cube_nodes(), CUBE_BUMP);
    // The replication reads every spread column at the expiries and tenors
    // bracketing each fixing.
    assert!(moved >= CUBE_SPREADS.len(), "{moved} nodes moved");
}

#[test]
fn a_digital_cms_leg_attributes_across_the_smile() {
    let digital = RatePayoff::Digital(
        Digital::new(Some(cash(0.033)), None, true, Digital::DEFAULT_GAP).expect("a digital"),
    );
    let product = cms_swap(digital);
    let rows = vega_rows(&product, &cube_market(None, 0.0));
    assert!(assert_attributed(&product, &rows, &cube_nodes(), CUBE_BUMP) >= CUBE_SPREADS.len());
}

#[test]
fn a_range_accrual_attributes_to_the_strikes_of_its_daily_digitals() {
    use helixrs::statics::indices::{AnyIndex, registry as index_registry};
    use helixrs::{AnyCoupon, Leg, RangeAccrualCoupon};
    let Some(AnyIndex::Ibor(index)) = index_registry::lookup(IDX) else {
        panic!("{IDX} is a registered term index");
    };
    let range = RangeAccrualCoupon::on_index(
        &index,
        d(2026, 10, 1),
        d(2027, 1, 4),
        d(2027, 1, 4),
        1_000_000.0,
        0.05,
        DayCountFraction::Act360,
        eur(),
        Some(0.025),
        Some(0.035),
        Digital::DEFAULT_GAP,
    )
    .expect("a range accrual");
    let AnyInstrument::Vanilla(mut swap) = ibor_swap(RatePayoff::Collar(
        Collar::new(Some(1.0), None).expect("a collar"),
    )) else {
        unreachable!()
    };
    swap.floating = Leg::new(
        vec![AnyCoupon::RangeAccrual(range)],
        swap.floating.direction(),
    );
    let product = AnyInstrument::Vanilla(swap);
    let rows = vega_rows(&product, &cap_market(None, 0.0));
    assert!(assert_attributed(&product, &rows, &cap_nodes(), CAP_BUMP) >= 2);
}

// --- the year-on-year inflation smile ----------------------------------------------

const CPI: &str = "US-CPI-U";
const YOY_EXPIRIES: [u32; 3] = [10_000, 20_000, 40_000];
const YOY_STRIKES: [i32; 4] = [150, 250, 350, 450];

/// A normal YoY optionlet smile on `US-CPI-U`, skewed, with node `bumped`
/// moved by `by`, on a 2.5%-a-year level curve.
fn yoy_market(bumped: Option<(usize, usize)>, by: f64) -> MarketContext {
    use helixrs::{FixingStore, Inflation, LevelInterpolation, PiecewiseInflation, YoyVolSurface};
    let rows: Vec<Vec<f64>> = YOY_EXPIRIES
        .iter()
        .enumerate()
        .map(|(i, e)| {
            YOY_STRIKES
                .iter()
                .enumerate()
                .map(|(j, k)| {
                    let v = 0.0100 + 0.0003 * years(*e) + 0.04 * (rate(*k) - 0.03).abs();
                    if bumped == Some((i, j)) { v + by } else { v }
                })
                .collect()
        })
        .collect();
    let surface = YoyVolSurface::new(
        YOY_EXPIRIES.map(years).to_vec(),
        YOY_STRIKES.map(rate).to_vec(),
        &rows,
        VolConvention::Normal,
    )
    .expect("a smile");
    let dc = DayCountFraction::Act365Fixed;
    let base = d(2025, 11, 1);
    let nodes: Vec<(Date, f64)> = (0..60)
        .map(|m| {
            let month = base
                .checked_add(jiff::Span::new().months(m))
                .expect("a month");
            (month, 324.0 * 1.025_f64.powf(dc.year_fraction(base, month)))
        })
        .collect();
    let level = Inflation::Piecewise(
        PiecewiseInflation::new(valuation(), &nodes, LevelInterpolation::Linear, dc)
            .expect("a level curve"),
    );
    let prints = [(CPI, d(2025, 10, 1), 323.2), (CPI, base, 324.0)];
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), curve(0.03))
        .with_inflation_curve(CPI, Arc::new(level))
        .with_fixings(FixingStore::from_observations(&prints).expect("prints"))
        .with_yoy_vols(CPI, surface)
}

/// A note of four annual YoY coupons on `US-CPI-U`, geared 1.5 and spread
/// 20bp, under `payoff`.
fn yoy_note(payoff: RatePayoff) -> AnyInstrument {
    let dates: Vec<Date> = (0..=4).map(|y| d(2026 + y, 1, 1)).collect();
    let leg = helixrs::yoy_inflation_leg(
        &Schedule { dates },
        &LegTerms {
            notional: 1_000_000.0,
            day_count: DayCountFraction::Act365Fixed,
            currency: usd(),
            direction: helixrs::Direction::Receive,
            payment: PaymentRule::none(),
        },
        CPI,
        3,
        1.5,
        0.002,
    )
    .with_payoff(payoff);
    AnyInstrument::StructuredNote(Box::new(
        helixrs::StructuredNote::new(&leg, 1.0, CollateralSpec::Currency(usd())).expect("a note"),
    ))
}

fn yoy_nodes() -> Vec<(MarketInputId, MarketContext, MarketContext)> {
    let mut out = Vec::new();
    for (i, e) in YOY_EXPIRIES.iter().enumerate() {
        for (j, k) in YOY_STRIKES.iter().enumerate() {
            let id = MarketInputId::YoyVolNode {
                index: CPI.to_owned(),
                expiry_bp: *e,
                strike_bp: Some(*k),
            };
            out.push((
                id,
                yoy_market(Some((i, j)), CAP_BUMP),
                yoy_market(Some((i, j)), -CAP_BUMP),
            ));
        }
    }
    out
}

fn yoy_vega_rows(product: &AnyInstrument) -> Vec<(MarketInputId, f64)> {
    let (_, risk) = Book::new()
        .with(Trade::new("S", product.clone(), 1.0))
        .risk_on(&yoy_market(None, 0.0))
        .expect("values and risks");
    risk.on_axis(RiskAxis::InflationVol)
        .into_iter()
        .map(|e| (e.id.clone(), e.value))
        .collect()
}

#[test]
fn a_collared_yoy_leg_attributes_to_the_strikes_it_reads() {
    // Index strikes (K − s)/g: the cap at 4.4% reads 2.8%, the floor at 3.2%
    // reads 2.0% — the 2.5% and 3.5% columns and the 1.5% and 2.5% ones.
    let collar = RatePayoff::Collar(Collar::new(Some(0.044), Some(0.032)).expect("a collar"));
    let product = yoy_note(collar);
    let rows = yoy_vega_rows(&product);
    let moved = assert_attributed(&product, &rows, &yoy_nodes(), CAP_BUMP);
    assert!(moved >= 4, "{moved} nodes moved");
    for (id, v) in &rows {
        if let MarketInputId::YoyVolNode {
            strike_bp: Some(k), ..
        } = id
        {
            assert!(*k != 450 || v.abs() < 1e-9, "{id:?} {v}");
        }
    }
}

#[test]
fn a_digital_yoy_leg_attributes_to_both_ends_of_its_call_spread() {
    let digital = RatePayoff::Digital(
        Digital::new(
            Some(cash(0.041)),
            Some(cash(0.035)),
            true,
            Digital::DEFAULT_GAP,
        )
        .expect("a digital"),
    );
    let product = yoy_note(digital);
    let rows = yoy_vega_rows(&product);
    assert!(assert_attributed(&product, &rows, &yoy_nodes(), CAP_BUMP) >= 4);
}

// --- the zero-coupon CPI smile -----------------------------------------------------

const CPI_EXPIRIES: [u32; 3] = [20_000, 40_000, 60_000];
const CPI_STRIKES: [i32; 4] = [50, 150, 250, 350];

/// A lognormal zero-coupon CPI smile on `US-CPI-U`, skewed, with node
/// `bumped` moved by `by`, on the YoY market's level curve.
fn cpi_market(bumped: Option<(usize, usize)>, by: f64) -> MarketContext {
    let rows: Vec<Vec<f64>> = CPI_EXPIRIES
        .iter()
        .enumerate()
        .map(|(i, e)| {
            CPI_STRIKES
                .iter()
                .enumerate()
                .map(|(j, k)| {
                    let v = 0.0200 + 0.0005 * years(*e) + 0.3 * (rate(*k) - 0.02).abs();
                    if bumped == Some((i, j)) { v + by } else { v }
                })
                .collect()
        })
        .collect();
    let surface = helixrs::CpiVolSurface::new(
        CPI_EXPIRIES.map(years).to_vec(),
        CPI_STRIKES.map(rate).to_vec(),
        &rows,
        VolConvention::Lognormal,
    )
    .expect("a smile");
    yoy_market(None, 0.0).with_cpi_vols(CPI, surface)
}

/// A note redeeming the growth of a CPI notional over 2026–2030, collared in
/// annualised zero-coupon rates.
fn cpi_note(cap: f64, floor: f64) -> AnyInstrument {
    let pay = d(2030, 1, 1);
    let redemption = helixrs::CpiRedemption {
        payment_date: pay,
        payment_ordinal: helixrs::dates::ordinal(pay),
        notional: 1_000_000.0,
        currency: usd(),
        index: CPI.to_owned(),
        lag_months: 3,
        base_index: 323.2,
        observation: pay,
        growth_only: true,
        base_date: None,
        payoff: None,
    }
    .with_payoff(
        RatePayoff::Collar(Collar::new(Some(cap), Some(floor)).expect("a collar")),
        d(2026, 1, 1),
    );
    let leg = helixrs::Leg::new(
        vec![helixrs::AnyCoupon::CpiRedemption(redemption)],
        helixrs::Direction::Receive,
    );
    AnyInstrument::StructuredNote(Box::new(
        helixrs::StructuredNote::new(&leg, 1.0, CollateralSpec::Currency(usd())).expect("a note"),
    ))
}

#[test]
fn a_collared_cpi_notional_attributes_to_the_strikes_it_reads() {
    // The cap at 3.0% reads the 2.5% and 3.5% columns, the floor at 1.0% the
    // 0.5% and 1.5% ones, each between the 2y and 4y rows (and the 4y and 6y
    // rows past four years of variance).
    let product = cpi_note(0.030, 0.010);
    let (_, risk) = Book::new()
        .with(Trade::new("S", product.clone(), 1.0))
        .risk_on(&cpi_market(None, 0.0))
        .expect("values and risks");
    let rows: Vec<(MarketInputId, f64)> = risk
        .on_axis(RiskAxis::InflationVol)
        .into_iter()
        .map(|e| (e.id.clone(), e.value))
        .collect();
    let mut nodes = Vec::new();
    for (i, e) in CPI_EXPIRIES.iter().enumerate() {
        for (j, k) in CPI_STRIKES.iter().enumerate() {
            nodes.push((
                MarketInputId::CpiVolNode {
                    index: CPI.to_owned(),
                    expiry_bp: *e,
                    strike_bp: Some(*k),
                },
                cpi_market(Some((i, j)), CAP_BUMP),
                cpi_market(Some((i, j)), -CAP_BUMP),
            ));
        }
    }
    let moved = assert_attributed(&product, &rows, &nodes, CAP_BUMP);
    assert!(moved >= 4, "{moved} nodes moved");
}
