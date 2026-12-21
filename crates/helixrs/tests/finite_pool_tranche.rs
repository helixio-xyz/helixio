//! A tranche on a finite homogeneous pool: a basket of identical names.
//!
//! The capital structure loses the pool's expected loss whatever the count,
//! and a tranche's loss nears the large pool's as names are added, one over
//! the count, so the limit the large pool states is the one the finite pools
//! approach.

use helixrs::models::credit::{Copula, expected_tranche_loss, finite_pool_tranche_loss};

#[test]
fn the_capital_structure_is_pool_size_free() {
    let (pd, lgd, rho) = (0.06_f64, 0.6_f64, 0.3_f64);
    let whole = pd * lgd;
    for names in [1, 10, 125, 500] {
        let loss = finite_pool_tranche_loss(pd, lgd, 0.0, 1.0, rho, names);
        assert!(
            (loss - whole).abs() < 1e-12,
            "{names} names: {loss} against {whole}"
        );
    }
    assert!(
        (expected_tranche_loss(pd, lgd, 0.0, 1.0, rho, Copula::Gaussian) - whole).abs() < 1e-12
    );
}

#[test]
fn a_finite_pool_nears_the_large_one_as_one_over_the_count() {
    let (pd, lgd, rho) = (0.06_f64, 0.6_f64, 0.3_f64);
    let large = expected_tranche_loss(pd, lgd, 0.03, 0.07, rho, Copula::Gaussian);
    let gap = |names| finite_pool_tranche_loss(pd, lgd, 0.03, 0.07, rho, names) - large;
    let (at_125, at_500) = (gap(125), gap(500));
    assert!(at_500.abs() < at_125.abs());
    // One over N: four times the names, a quarter of the gap, to the next order.
    assert!((at_125 / at_500 - 4.0).abs() < 0.5, "{at_125} / {at_500}");
    // And a single name is the binomial on one draw: the tranche pays its
    // width whenever that name defaults.
    let one = finite_pool_tranche_loss(pd, lgd, 0.03, 0.07, rho, 1);
    assert!((one - pd * 0.04).abs() < 1e-12, "{one}");
}
