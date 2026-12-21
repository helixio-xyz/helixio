use super::*;

use helixrs::{
    CapFloorKind, CpiVolSurface, CurvePin, CurveReading, Fee, VolConvention, YoyInflationCapFloor,
    YoyVolSurface, ZeroCouponInflationCapFloor,
};

use crate::products::{curve_pin, fee, yoy_inflation_cap_floor, zero_coupon_inflation_cap_floor};
use crate::stores::{PyCpiVolSurface, PyYoyVolSurface};

/// The inflation options and the two cash readings, valued through the
/// binding and through the core on the same market — bit-identical, because
/// nothing here recomputes.
///
/// The index nodes are the inflation swaps' fixture; the YoY and CPI vol
/// surfaces are built from one set of numbers each and pinned on both
/// markets. A curve pin is the discount curve's own reading, and a fee is
/// discounted on its currency's cash collateral or, under a CSA, on the
/// `USD-CSA-EUR` key.
#[test]
pub(super) fn inflation_options_and_cash_match_the_core() {
    let val = d(2026, 7, 1);
    let base = d(2026, 7, 1);
    let maturity = d(2031, 7, 1);
    let nodes: Vec<(Date, f64)> = (0..12)
        .map(|i| (d(2026 + i, 1, 1), 250.0 * 1.02_f64.powf(f64::from(i) - 0.5)))
        .collect();

    let yoy_expiries = vec![1.0, 3.0, 5.0];
    let yoy_strikes = vec![0.01, 0.02, 0.03];
    let yoy_vols = vec![
        vec![0.0090, 0.0080, 0.0085],
        vec![0.0100, 0.0092, 0.0096],
        vec![0.0110, 0.0101, 0.0105],
    ];
    let cpi_expiries = vec![1.0, 5.0];
    let cpi_strikes = vec![0.015, 0.025, 0.035];
    let cpi_vols = vec![vec![0.031, 0.028, 0.030], vec![0.036, 0.033, 0.035]];

    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.04, &[maturity]), None)
        .expect("a currency")
        .with_discount("USD", &py_flat(val, 0.035, &[maturity]), Some("EUR"))
        .expect("a currency")
        .inflating(
            "USCPI",
            &PyInflationCurve::new(val, nodes.clone(), li("linear"), dc(ACT365), None, 1)
                .expect("well formed"),
        )
        .expect("the curve is as of the market")
        .with_yoy_vols(
            "USCPI",
            &PyYoyVolSurface::new(
                yoy_expiries.clone(),
                yoy_strikes.clone(),
                yoy_vols.clone(),
                vc("normal"),
                0.0,
            )
            .expect("well formed"),
        )
        .with_cpi_vols(
            "USCPI",
            &PyCpiVolSurface::new(
                cpi_expiries.clone(),
                cpi_strikes.clone(),
                cpi_vols.clone(),
                vc("lognormal"),
            )
            .expect("well formed"),
        );
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.04, &[maturity])),
        )
        .with_discount(
            CollateralSpec::under_csa(usd(), eur()),
            Arc::new(core_flat(val, 0.035, &[maturity])),
        )
        .with_inflation_curve(
            "USCPI",
            Arc::new(Inflation::Piecewise(
                PiecewiseInflation::new(
                    val,
                    &nodes,
                    LevelInterpolation::Linear,
                    DayCountFraction::Act365Fixed,
                )
                .expect("well formed"),
            )),
        )
        .with_yoy_vols(
            "USCPI",
            YoyVolSurface::new(yoy_expiries, yoy_strikes, &yoy_vols, VolConvention::Normal)
                .and_then(|s| s.with_displacement(0.0))
                .expect("well formed"),
        )
        .with_cpi_vols(
            "USCPI",
            CpiVolSurface::new(
                cpi_expiries,
                cpi_strikes,
                &cpi_vols,
                VolConvention::Lognormal,
            )
            .expect("well formed"),
        );

    // Year-on-year: a cap on the default day count, a floor on a stated one.
    let yoy_cap = yoy_inflation_cap_floor(
        "USD",
        "USCPI",
        base,
        maturity,
        NOTIONAL,
        0.0215,
        crate::vocab::Named::parsed("cap"),
        3,
        None,
        None,
        bdc("following"),
    )
    .expect("well specified");
    let core_yoy_cap = YoyInflationCapFloor::new(helixrs::YoyInflationCapFloorTerms {
        currency: usd(),
        index: "USCPI".into(),
        base_date: base,
        maturity,
        notional: NOTIONAL,
        strike: 0.0215,
        kind: CapFloorKind::Cap,
        lag_months: 3,
    })
    .expect("well specified");
    assert_eq!(py_npv(&yoy_cap, &m), core_npv(&core_yoy_cap, &c));

    let yoy_floor = yoy_inflation_cap_floor(
        "USD",
        "USCPI",
        base,
        maturity,
        NOTIONAL,
        0.0185,
        crate::vocab::Named::parsed("floor"),
        2,
        Some(dc("ACT/360")),
        None,
        bdc("following"),
    )
    .expect("well specified");
    let core_yoy_floor = YoyInflationCapFloor::new(helixrs::YoyInflationCapFloorTerms {
        currency: usd(),
        index: "USCPI".into(),
        base_date: base,
        maturity,
        notional: NOTIONAL,
        strike: 0.0185,
        kind: CapFloorKind::Floor,
        lag_months: 2,
    })
    .expect("well specified")
    .accruing(DayCountFraction::Act360);
    assert_eq!(py_npv(&yoy_floor, &m), core_npv(&core_yoy_floor, &c));

    // Zero-coupon: the same pair on the CPI surface.
    let zc_cap = zero_coupon_inflation_cap_floor(
        "USD",
        "USCPI",
        base,
        maturity,
        NOTIONAL,
        0.0240,
        crate::vocab::Named::parsed("cap"),
        3,
        None,
        None,
        bdc("following"),
    )
    .expect("well specified");
    let core_zc_cap = ZeroCouponInflationCapFloor::new(helixrs::ZeroCouponInflationCapFloorTerms {
        currency: usd(),
        index: "USCPI".into(),
        base_date: base,
        maturity,
        notional: NOTIONAL,
        strike: 0.0240,
        kind: CapFloorKind::Cap,
        lag_months: 3,
    })
    .expect("well specified");
    assert_eq!(py_npv(&zc_cap, &m), core_npv(&core_zc_cap, &c));

    let zc_floor = zero_coupon_inflation_cap_floor(
        "USD",
        "USCPI",
        base,
        maturity,
        NOTIONAL,
        0.0180,
        crate::vocab::Named::parsed("floor"),
        2,
        Some(dc("ACT/360")),
        None,
        bdc("following"),
    )
    .expect("well specified");
    let core_zc_floor =
        ZeroCouponInflationCapFloor::new(helixrs::ZeroCouponInflationCapFloorTerms {
            currency: usd(),
            index: "USCPI".into(),
            base_date: base,
            maturity,
            notional: NOTIONAL,
            strike: 0.0180,
            kind: CapFloorKind::Floor,
            lag_months: 2,
        })
        .expect("well specified")
        .accruing(DayCountFraction::Act360);
    assert_eq!(py_npv(&zc_floor, &m), core_npv(&core_zc_floor, &c));

    // The curve's own readings: a discount factor and a zero rate.
    let at = d(2029, 3, 15);
    let df = curve_pin("USD", at, crate::vocab::Named::parsed("discount_factor"))
        .expect("well specified");
    let core_df = CurvePin::new(usd(), at, CurveReading::DiscountFactor);
    assert_eq!(py_npv(&df, &m), core_npv(&core_df, &c));
    let zero =
        curve_pin("USD", at, crate::vocab::Named::parsed("zero_rate")).expect("well specified");
    let core_zero = CurvePin::new(usd(), at, CurveReading::ZeroRate);
    assert_eq!(py_npv(&zero, &m), core_npv(&core_zero, &c));

    // A fee received on cash collateral, and one paid under a EUR CSA — stated
    // by its currency and by its overnight index, both landing on one key.
    let received = fee("USD", at, 125_000.0, None, None).expect("well specified");
    let core_received = Fee::new(usd(), at, 125_000.0);
    assert_eq!(py_npv(&received, &m), core_npv(&core_received, &c));
    let core_paid = Fee::new(usd(), at, -80_000.0).with_csa(eur());
    for csa in ["EUR", "EUR-ESTR"] {
        let paid = fee("USD", at, -80_000.0, Some(csa), None).expect("well specified");
        assert_eq!(py_npv(&paid, &m), core_npv(&core_paid, &c), "csa {csa}");
    }
}
