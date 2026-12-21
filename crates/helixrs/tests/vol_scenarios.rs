//! Volatility scenarios, verified.
//!
//! A vol leg moves every node vol of the surfaces it selects — by `1 + Δ`, or
//! by `Δ` vol points under `ShiftType::Absolute`, the two shift types — with
//! the leg's shape read at each node's expiry: parallel, a slope about a pivot
//! expiry, or a bucket of expiries. A smile moves every delta alike and a
//! normal surface stays normal. The
//! fx_vol axis reaches every FX surface, the rate_vol axis every swaption,
//! cap and bond-yield surface, and a surface selector one of them; curves
//! and spots are held, and the lifted layout is the base's.

use crate::common::d;
use std::sync::Arc;

use helixrs::models::analytic::OptionKind;
use helixrs::{
    AnyInstrument, Book, CollateralSpec, CurrencyPair, Curve, DayCountFraction, DeltaConvention,
    FxOption, FxRates, FxVolSmile, FxVolSurface, MarketContext, PiecewiseDiscount, RateVolSurface,
    RiskAxis, Scenario, ScenarioError, Selector, Shift, ShiftType, Strike, Trade, VolConvention,
    VolSurfaceId,
};
use jiff::civil::Date;

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}
fn eurusd() -> CurrencyPair {
    CurrencyPair::new(ccy("EUR"), ccy("USD"))
}

fn valuation() -> Date {
    d(2026, 1, 1)
}

fn flat(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2033, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"))
}

fn fx_surface() -> FxVolSurface {
    FxVolSurface::new(
        eurusd(),
        DeltaConvention::Fwd,
        valuation(),
        vec![
            (
                d(2026, 7, 1),
                FxVolSmile::from_quotes(0.10, 0.01, 0.003).expect("smile"),
            ),
            (
                d(2027, 1, 1),
                FxVolSmile::from_quotes(0.11, 0.01, 0.003).expect("smile"),
            ),
        ],
    )
    .expect("surface")
}

fn rate_surface(level: f64) -> RateVolSurface {
    RateVolSurface::new(
        vec![1.0, 5.0],
        vec![2.0, 10.0],
        &[
            vec![level, level + 0.001],
            vec![level + 0.002, level + 0.003],
        ],
        VolConvention::Normal,
    )
    .expect("surface")
}

fn market() -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("USD")), Arc::new(flat(0.045)))
        .with_discount(CollateralSpec::Currency(ccy("EUR")), Arc::new(flat(0.025)))
        .with_fx_rates(FxRates::from_quotes(&[(eurusd(), 1.10)]).expect("fx"))
        .with_fx_vols(fx_surface())
        .with_swaption_vols(ccy("USD"), rate_surface(0.0090))
        .with_cap_vols(ccy("USD"), rate_surface(0.0080))
}

fn under(
    selector: Selector,
    shift: Shift,
    base: &MarketContext,
) -> Result<MarketContext, ScenarioError> {
    base.under(&Scenario::new("vol").with(selector, shift))
}

fn scaled_by(after: &[f64], before: &[f64]) -> Vec<f64> {
    after.iter().zip(before).map(|(a, b)| a / b).collect()
}

#[test]
fn fx_vols_up_ten_percent_scale_every_node_and_lift_an_option() {
    let base = market();
    let up = under(
        Selector::VolSurface(VolSurfaceId::Fx(eurusd())),
        Shift::Parallel(0.10),
        &base,
    )
    .expect("applies");
    let (b, u) = (
        base.fx_vols(eurusd()).expect("pinned"),
        up.fx_vols(eurusd()).expect("pinned"),
    );
    for ratio in scaled_by(u.parameters(), b.parameters()) {
        assert!((ratio - 1.10).abs() < 1e-14, "{ratio}");
    }

    let option = FxOption::new(
        ccy("EUR"),
        ccy("USD"),
        1_000_000.0,
        OptionKind::Call,
        d(2026, 7, 1),
        d(2026, 7, 6),
        Strike::Absolute(1.11),
    );
    let book = Book::new().with(Trade::new("OPT", AnyInstrument::FxOption(option), 1.0));
    let value = |m: &MarketContext| {
        let lifted = m.lift::<f64>();
        book.npv_with(&m.view(&lifted).expect("layout"))
            .expect("values")
    };
    assert!(value(&up) > value(&base), "a long option gains vega");

    // Rate vols, spots and curves are where they were.
    assert_eq!(up.swaption_vols(ccy("USD")), base.swaption_vols(ccy("USD")));
    assert_eq!(up.fx().parameters(), base.fx().parameters());
    let (lb, lu) = (base.lift::<f64>(), up.lift::<f64>());
    assert_eq!(
        base.view(&lb).expect("layout").input_ids(),
        up.view(&lu).expect("layout").input_ids()
    );
}

#[test]
fn the_rate_vol_axis_scales_swaption_and_cap_surfaces_and_holds_fx() {
    let base = market();
    let up = under(
        Selector::Axis(RiskAxis::RateVol),
        Shift::Parallel(0.10),
        &base,
    )
    .expect("applies");
    for (b, u) in [
        (base.swaption_vols(ccy("USD")), up.swaption_vols(ccy("USD"))),
        (base.cap_vols(ccy("USD")), up.cap_vols(ccy("USD"))),
    ] {
        let (b, u) = (b.expect("pinned"), u.expect("pinned"));
        for ratio in scaled_by(u.parameters(), b.parameters()) {
            assert!((ratio - 1.10).abs() < 1e-14);
        }
        assert_eq!(
            u.convention(),
            b.convention(),
            "a normal surface stays normal"
        );
    }
    assert_eq!(up.fx_vols(eurusd()), base.fx_vols(eurusd()));
}

#[test]
fn a_surface_selector_reaches_only_its_surface() {
    let base = market();
    let up = under(
        Selector::VolSurface(VolSurfaceId::Cap(ccy("USD"))),
        Shift::Parallel(0.05),
        &base,
    )
    .expect("applies");
    assert_ne!(up.cap_vols(ccy("USD")), base.cap_vols(ccy("USD")));
    assert_eq!(up.swaption_vols(ccy("USD")), base.swaption_vols(ccy("USD")));
}

#[test]
fn what_a_vol_leg_cannot_carry_it_refuses() {
    let base = market();
    assert!(matches!(
        under(
            Selector::Axis(RiskAxis::FxVol),
            Shift::Parallel(-1.0),
            &base
        ),
        Err(ScenarioError::NonPositiveVol { .. })
    ));
    // Twenty vol points down takes a 90bp normal vol below zero.
    let absolute = Scenario::new("down").with_shift_type(
        Selector::Axis(RiskAxis::RateVol),
        Shift::Parallel(-0.02),
        ShiftType::Absolute,
    );
    assert!(matches!(
        base.under(&absolute),
        Err(ScenarioError::NonPositiveVol { .. })
    ));
    // A curve moves absolutely in its quote and a spot relatively; the
    // other type is refused by name.
    let relative_rates = Scenario::new("x").with_shift_type(
        Selector::Axis(RiskAxis::Rate),
        Shift::Parallel(0.01),
        ShiftType::Relative,
    );
    let err = base.under(&relative_rates).expect_err("refuses");
    assert!(
        matches!(err, ScenarioError::UnsupportedShiftType { .. }),
        "{err}"
    );
    assert!(err.to_string().contains("relative"), "{err}");
    let absolute_spot = Scenario::new("x").with_shift_type(
        Selector::FxPair(eurusd()),
        Shift::Parallel(0.01),
        ShiftType::Absolute,
    );
    assert!(matches!(
        base.under(&absolute_spot),
        Err(ScenarioError::UnsupportedShiftType { .. })
    ));
}

/// Vol points and a relative move agree where the surface is flat: `a`
/// points on a flat `σ` is a relative `a/σ`.
#[test]
fn an_absolute_vol_move_is_the_relative_one_on_a_flat_surface() {
    let level = 0.0090;
    let flat_surface = RateVolSurface::new(
        vec![1.0, 5.0],
        vec![2.0, 10.0],
        &[vec![level, level], vec![level, level]],
        VolConvention::Normal,
    )
    .expect("surface");
    let base = market().with_swaption_vols(ccy("USD"), flat_surface);
    let selector = Selector::VolSurface(VolSurfaceId::Swaption(ccy("USD")));
    let points = base
        .under(&Scenario::new("pts").with_shift_type(
            selector.clone(),
            Shift::Parallel(0.0005),
            ShiftType::Absolute,
        ))
        .expect("applies");
    let relative = under(selector, Shift::Parallel(0.0005 / level), &base).expect("applies");
    let (p, r) = (
        points.swaption_vols(ccy("USD")).expect("pinned"),
        relative.swaption_vols(ccy("USD")).expect("pinned"),
    );
    for (a, b) in p.parameters().iter().zip(r.parameters()) {
        assert!(
            (a - 0.0095).abs() < 1e-16 && (a - b).abs() < 1e-16,
            "{a} vs {b}"
        );
    }
}

/// A bucket moves the expiries inside its window and leaves the rest exactly
/// where they were; buckets covering every expiry are the parallel move.
#[test]
fn a_bucket_moves_only_its_expiries() {
    let base = market();
    let selector = Selector::VolSurface(VolSurfaceId::Swaption(ccy("USD")));
    let bucket = |from, to| Shift::Bucket {
        from,
        to,
        shift: 0.10,
    };
    // Expiries sit at 1 and 5 years; the first window holds only the 1-year.
    let near = under(
        selector.clone(),
        bucket(d(2026, 6, 1), d(2028, 1, 1)),
        &base,
    )
    .expect("applies");
    let (b, n) = (
        base.swaption_vols(ccy("USD")).expect("pinned"),
        near.swaption_vols(ccy("USD")).expect("pinned"),
    );
    let (bp, np) = (b.parameters(), n.parameters());
    for k in 0..2 {
        assert!((np[k] / bp[k] - 1.10).abs() < 1e-14, "1y node {k}");
    }
    assert_eq!(&np[2..], &bp[2..], "the 5y nodes are untouched");

    let both = base
        .under(
            &Scenario::new("buckets")
                .with(selector.clone(), bucket(d(2026, 6, 1), d(2028, 1, 1)))
                .with(selector.clone(), bucket(d(2029, 1, 1), d(2032, 1, 1))),
        )
        .expect("applies");
    let parallel = under(selector, Shift::Parallel(0.10), &base).expect("applies");
    assert_eq!(
        both.swaption_vols(ccy("USD")),
        parallel.swaption_vols(ccy("USD"))
    );
}

/// A slope pivots on its expiry: the pivot's nodes move by `level`, the rest
/// by `per_year` for each year from it — here a term-structure steepener.
#[test]
fn a_slope_tilts_the_vol_term_structure() {
    let base = market();
    let steepener = Shift::Slope {
        level: 0.0,
        per_year: 0.01,
        pivot_years: 1.0,
    };
    let tilted = under(Selector::Axis(RiskAxis::RateVol), steepener, &base).expect("applies");
    let (b, t) = (
        base.swaption_vols(ccy("USD")).expect("pinned"),
        tilted.swaption_vols(ccy("USD")).expect("pinned"),
    );
    let (bp, tp) = (b.parameters(), t.parameters());
    assert_eq!(&tp[..2], &bp[..2], "the pivot expiry is held");
    for k in 2..4 {
        assert!((tp[k] / bp[k] - 1.04).abs() < 1e-14, "5y node {k}");
    }
    // The FX smile's expiries tilt too, every delta of a smile alike.
    let fx = under(Selector::Axis(RiskAxis::FxVol), steepener, &base).expect("applies");
    let (fb, ft) = (
        base.fx_vols(eurusd()).expect("pinned"),
        fx.fx_vols(eurusd()).expect("pinned"),
    );
    let half = fb.parameters().len() / 2;
    let first = DayCountFraction::Act365Fixed.year_fraction(valuation(), d(2026, 7, 1));
    for (a, b) in ft.parameters()[..half].iter().zip(&fb.parameters()[..half]) {
        assert!((a / b - (1.0 + 0.01 * (first - 1.0))).abs() < 1e-14);
    }
}

/// An absolute vol-point move's P&L is the vega rows' first order: a small
/// move of every node of the FX surface, over its size, is the sum of the
/// book's rows on that surface.
#[test]
fn a_vol_point_shock_is_the_vega_rows_first_order() {
    let base = market();
    let option = FxOption::new(
        ccy("EUR"),
        ccy("USD"),
        1_000_000.0,
        OptionKind::Call,
        d(2026, 7, 1),
        d(2026, 7, 6),
        Strike::Absolute(1.11),
    );
    let book = Book::new().with(Trade::new("OPT", AnyInstrument::FxOption(option), 1.0));
    let value = |m: &MarketContext| {
        let lifted = m.lift::<f64>();
        book.npv_with(&m.view(&lifted).expect("layout"))
            .expect("values")
    };
    let h = 1e-5;
    let up = base
        .under(&Scenario::new("up").with_shift_type(
            Selector::Axis(RiskAxis::FxVol),
            Shift::Parallel(h),
            ShiftType::Absolute,
        ))
        .expect("applies");
    let down = base
        .under(&Scenario::new("down").with_shift_type(
            Selector::Axis(RiskAxis::FxVol),
            Shift::Parallel(-h),
            ShiftType::Absolute,
        ))
        .expect("applies");
    let bumped = (value(&up) - value(&down)) / (2.0 * h);
    let (_, risk) = book.risk_on(&base).expect("risks");
    let vega: f64 = risk.on_axis(RiskAxis::FxVol).iter().map(|e| e.value).sum();
    assert!(vega > 0.0, "a long call has vega");
    assert!(
        (bumped - vega).abs() < 1e-6 * vega,
        "bumped {bumped} vs rows {vega}"
    );
}

#[test]
fn vol_selectors_read_back_what_they_print() {
    for id in [
        VolSurfaceId::Fx(eurusd()),
        VolSurfaceId::Swaption(ccy("USD")),
        VolSurfaceId::Cap(ccy("EUR")),
        VolSurfaceId::BondYield("GBP".to_owned()),
    ] {
        let selector = Selector::VolSurface(id);
        let text = selector.to_string();
        assert_eq!(text.parse::<Selector>(), Ok(selector), "{text}");
    }
    assert_eq!(
        "the fx_vol axis".parse::<Selector>(),
        Ok(Selector::Axis(RiskAxis::FxVol))
    );
}

// --- the smile's shape ----------------------------------------------------------

/// The fixture surface with every smile's risk reversal and butterfly
/// quoted at `rr` and `bf`.
fn quoted_surface(rr: f64, bf: f64) -> FxVolSurface {
    FxVolSurface::new(
        eurusd(),
        DeltaConvention::Fwd,
        valuation(),
        vec![
            (
                d(2026, 7, 1),
                FxVolSmile::from_quotes(0.10, rr, bf).expect("smile"),
            ),
            (
                d(2027, 1, 1),
                FxVolSmile::from_quotes(0.11, rr, bf).expect("smile"),
            ),
        ],
    )
    .expect("surface")
}

/// A risk-reversal or butterfly leg is the quoted smile with that quote
/// moved: `fx_rr` of `s` on `(atm, rr, bf)` is `(atm, rr + s, bf)`, node for
/// node, and `fx_bf` likewise — the at-the-money node never moves.
#[test]
fn a_smile_shape_leg_is_the_quote_moved() {
    let base = market();
    for (selector, rr, bf) in [
        ("fx_rr(EUR/USD)", 0.012, 0.003),
        ("fx_bf(EUR/USD)", 0.01, 0.005),
    ] {
        let selector: Selector = selector.parse().expect("a selector");
        assert_eq!(
            selector.to_string().parse::<Selector>(),
            Ok(selector.clone())
        );
        let moved = under(selector, Shift::Parallel(0.002), &base).expect("applies");
        let (got, want) = (
            moved.fx_vols(eurusd()).expect("pinned"),
            quoted_surface(rr, bf),
        );
        for (a, b) in got.parameters().iter().zip(want.parameters()) {
            assert!((a - b).abs() < 1e-15, "{a} vs {b}");
        }
        // The ATM nodes (the middle of each three-node smile) are untouched.
        let base_surface = base.fx_vols(eurusd()).expect("pinned");
        assert_eq!(got.parameters()[1], base_surface.parameters()[1]);
        assert_eq!(got.parameters()[4], base_surface.parameters()[4]);
    }
}

/// Skew moves the wings apart: under a positive risk reversal an
/// out-of-the-money call gains and an out-of-the-money put loses.
#[test]
fn a_risk_reversal_shock_moves_the_wings_apart() {
    let base = market();
    let value = |m: &MarketContext, kind, strike| {
        let option = FxOption::new(
            ccy("EUR"),
            ccy("USD"),
            1_000_000.0,
            kind,
            d(2026, 7, 1),
            d(2026, 7, 6),
            Strike::Absolute(strike),
        );
        let book = Book::new().with(Trade::new("OPT", AnyInstrument::FxOption(option), 1.0));
        let lifted = m.lift::<f64>();
        book.npv_with(&m.view(&lifted).expect("layout"))
            .expect("values")
    };
    let skewed = under(
        "fx_rr(EUR/USD)".parse().expect("a selector"),
        Shift::Parallel(0.01),
        &base,
    )
    .expect("applies");
    assert!(value(&skewed, OptionKind::Call, 1.16) > value(&base, OptionKind::Call, 1.16));
    assert!(value(&skewed, OptionKind::Put, 1.04) < value(&base, OptionKind::Put, 1.04));
}

#[test]
fn a_smile_shape_leg_refuses_a_relative_move() {
    let relative = Scenario::new("x").with_shift_type(
        "fx_rr(EUR/USD)"
            .parse::<helixrs::Selector>()
            .expect("a selector"),
        Shift::Parallel(0.1),
        ShiftType::Relative,
    );
    assert!(matches!(
        market().under(&relative),
        Err(ScenarioError::UnsupportedShiftType { .. })
    ));
    // A butterfly deep enough to take a wing below zero is refused.
    assert!(matches!(
        under(
            "fx_bf(EUR/USD)".parse().expect("a selector"),
            Shift::Parallel(-0.5),
            &market()
        ),
        Err(ScenarioError::NonPositiveVol { .. })
    ));
}
