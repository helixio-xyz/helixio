//! Measure how a haircut shock and a fall in bond prices change CVA.
//! Two equally weighted synthetic USD paths share a six-month grid.
//! cargo run -p helixio-examples --example collateral-basket_stress

use helixrs::{CollateralAsset, CollateralBasket, CollateralPath, MarginAgreement};
use std::collections::BTreeMap;

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    // --- 1. Define eligible assets and path order ---
    let times = [0.5, 1.];
    let values = [vec![100., 100.], vec![100., 100.]];
    let cash = CollateralAsset::new(
        "cash".into(),
        CollateralPath::new(vec![1.; 3], None, None)?,
        vec![0.02; 3],
        1.,
        None,
        None,
    )?;
    let mut baskets = Vec::new();
    for (price, haircut) in [(8., 0.25), (10., 0.20)] {
        let security =
            CollateralPath::new(vec![10., 10., price], Some(vec![0.2, 0.2, haircut]), None)?;
        let bond =
            CollateralAsset::new("bond".into(), security, vec![0.01; 3], 0.8, Some(10.), None)?
                .with_delivery_terms(0.001, Some(2.))?;
        baskets.push(
            CollateralBasket::new(vec![bond, cash.clone()], BTreeMap::new(), true)?
                .with_holding_years(0.5)?,
        );
    }

    // --- 2. Audit the stressed ledger ---
    // The top-up of 20 settles inside the freeze and cannot protect closeout.
    let agreement = MarginAgreement {
        margin_period: 1,
        ..Default::default()
    };
    let rows = agreement.basket_schedule(&times, &values[0], &baskets[0])?;
    let numbers = |key| {
        rows.column(key)
            .and_then(|c| c.numbers())
            .ok_or("missing numeric column")
    };
    assert_eq!(numbers("call_units")?, &[10., 20., 0., 20.]);
    assert_eq!(numbers("portfolio_net")?, &[100., 100., 20., 20.]);
    println!(
        "Opening transfer fee USD {:.2}",
        numbers("switching_cost")?[0]
    );
    println!(
        "Final stressed residual USD {:.2}",
        numbers("portfolio_net")?[3]
    );

    // --- 3. Compare conditional loss with the matched independent loss ---
    // The loss is 0.5 × 20 × 0.20 × 0.60 on the stressed path and zero otherwise.
    let profile = agreement.basket_profile(&times, &values, &baskets, None, 0.95)?;
    let risk = profile.wrong_way_adjustments(
        &[1., 1.],
        &[vec![1., 0.8], vec![1., 1.]],
        &[1., 1.],
        &[0., 0.],
        0.4,
        0.4,
    )?;
    assert!((risk.cva_change() - 0.6).abs() < 1e-12);
    println!("Conditional CVA USD {:.2}", risk.conditional.cva);
    println!("Independent CVA USD {:.2}", risk.independent.cva);
    println!("Additional CVA USD {:.2}", risk.cva_change());
    Ok(())
}
