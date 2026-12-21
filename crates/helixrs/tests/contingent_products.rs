//! Synthetic limiting cases with tractable cash flows and no fixture dependencies.
use crate::common::d;
use helixrs::{
    AnyInstrument, CollateralSpec, Curve, DayCountFraction, FutureOptionVolSurface, MarketContext,
    VolConvention, template,
};

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

#[test]
fn normal_time_value_scales_with_the_square_root_of_days() -> Result {
    // Keep the delivered swap unchanged while moving the option clock.
    let today = d(2032, 2, 1);
    let curve = Curve::flat(today, 0.0, DayCountFraction::Act365Fixed)?;
    let discount = MarketContext::new(today)
        .with_discount(CollateralSpec::Currency("EUR".parse()?), curve.clone());
    let single = discount
        .clone()
        .with_projection("EUR-EURIBOR-3M", curve.clone());
    let market = single.clone().with_projection("EUR-EURIBOR-6M", curve);
    let terms = template("EUR-EURIBOR-6M-3M-SWAPTION")?;
    let notional = 425_800.0;
    let vol = 0.00213;
    // Both projection curves are zero. The spread leg spans 365 ACT/360 days.
    for (expiry, days) in [(d(2032, 2, 17), 16.0), (d(2032, 4, 5), 64.0)] {
        let option = AnyInstrument::FloatFloatSwaption(Box::new(terms.float_float_swaption(
            expiry,
            d(2032, 5, 11),
            d(2033, 5, 11),
            notional,
            0.0,
            vol,
            false,
        )?));
        assert!(option.npv(&discount).is_err());
        assert!(option.npv(&single).is_err());
        let expected =
            notional * 365.0 / 360.0 * vol * (days / (365.0 * std::f64::consts::TAU)).sqrt();
        let observed = option.npv(&market)?;
        assert!(
            (observed - expected).abs() < 1e-8,
            "{observed} vs {expected}"
        );
    }
    Ok(())
}

#[test]
fn a_full_write_down_turns_intensity_into_extra_discounting() -> Result {
    let today = d(2033, 5, 9);
    let maturity = d(2034, 5, 9);
    let face = 13_775.0;
    let rate = 0.023;
    let market = MarketContext::new(today).with_discount(
        CollateralSpec::Currency("USD".parse()?),
        Curve::flat(today, rate, DayCountFraction::Act365Fixed)?,
    );
    let t = template("USD-CATASTROPHE")?;
    assert!(
        t.catastrophe_bond(today, maturity, 0.0, -face, 0.03, 1.0)
            .is_err()
    );
    for intensity in [0.0, 0.015, 0.36] {
        let note = AnyInstrument::CatastropheBond(Box::new(
            t.catastrophe_bond(today, maturity, 0.0, face, intensity, 1.0)?,
        ));
        let expected = face * (-rate - intensity).exp();
        assert!((note.npv(&market)? - expected).abs() < 1e-10);
    }
    Ok(())
}

#[test]
fn conversion_at_the_money_preserves_the_coupon_and_scales_with_face() -> Result {
    let start = d(2034, 6, 19);
    let end = d(2035, 6, 19);
    let cash = MarketContext::new(start).with_discount(
        CollateralSpec::Currency("USD".parse()?),
        Curve::flat(start, 0.0, DayCountFraction::Act365Fixed)?,
    );
    let spot = cash.clone().with_equity_spot("SYN-ORCHARD", 64.0)?;
    let vols = FutureOptionVolSurface::new(
        start,
        vec![end],
        vec![64.0],
        &[vec![0.31]],
        VolConvention::Lognormal,
    )?;
    let market = spot.clone().with_equity_vols("SYN-ORCHARD", vols);
    let terms = template("USD-CONVERTIBLE")?;
    // At zero rates the extra redemption per unit face is erf(vol / sqrt(8)).
    // Integrate the standard normal density on the symmetric interval by Simpson's rule.
    let density = |z: f64| (-0.5 * z * z).exp() / std::f64::consts::TAU.sqrt();
    let step = 0.31 / 256.0;
    let premium = (0..128)
        .map(|i| {
            let x = f64::from(i) * step * 2.0 - 0.155;
            step * (density(x) + 4.0 * density(x + step) + density(x + 2.0 * step)) / 3.0
        })
        .sum::<f64>();
    for face in [375.0, 4_125.0] {
        let note = AnyInstrument::ConvertibleBond(Box::new(terms.convertible_bond(
            start,
            end,
            0.026,
            face,
            "SYN-ORCHARD",
            100.0 / 64.0,
        )?));
        assert!(note.npv(&cash).is_err());
        assert!(note.npv(&spot).is_err());
        let observed = note.npv(&market)?;
        let expected = face * (1.026 + premium);
        assert!(
            (observed - expected).abs() < 1e-8,
            "{observed} vs {expected}"
        );
    }
    Ok(())
}
