//! Garman-Kohlhagen conventions: the delta-neutral ATM strike and
//! strike-from-delta under the four market delta conventions.
//!
//! These describe a trade — a desk quotes "25-delta call" and books the strike
//! that resolves to — and are passive `f64` arithmetic, as contract terms
//! are. The *pricing* of the
//! option is [`black76`](crate::models::analytic::black76) on the pair forward
//! with the vol in the mode; the signed delta lives one layer down with the
//! vol surface that needs it to place its nodes, and is re-exported here.

use std::fmt;

pub use crate::marketdata::fx_vol::{DeltaConvention, delta};
use crate::qad::Real;

/// A delta↔strike conversion that cannot be made.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum DeltaError {
    /// A delta the convention cannot reach.
    InvalidDelta {
        /// Why it was rejected.
        reason: String,
    },
    /// The premium-adjusted strike solve did not converge.
    SolveFailed {
        /// The target delta.
        delta: f64,
    },
}

impl fmt::Display for DeltaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeltaError::InvalidDelta { reason } => write!(f, "invalid delta: {reason}"),
            DeltaError::SolveFailed { delta } => {
                write!(f, "strike-from-delta solve failed for delta {delta}")
            }
        }
    }
}

impl std::error::Error for DeltaError {}

/// The delta-neutral ATM strike: `F·e^{+σ²τ/2}` for the unadjusted
/// conventions, `F·e^{−σ²τ/2}` premium-adjusted — the strike at which a
/// straddle's delta is zero.
#[must_use]
pub fn atm_delta_neutral_strike(
    forward: f64,
    vol: f64,
    expiry: f64,
    convention: DeltaConvention,
) -> f64 {
    let half_var = 0.5 * vol * vol * expiry;
    if convention.is_premium_adjusted() {
        forward * (-half_var).exp()
    } else {
        forward * half_var.exp()
    }
}

/// The strike whose signed delta is `target` under `convention`.
///
/// Unadjusted conventions invert in closed form,
/// `K = F·exp(−ω·Φ⁻¹(ω·Δ/scale)·σ√τ + σ²τ/2)`. Premium-adjusted deltas are
/// solved by safeguarded Newton — a put over the full bracket (its PA delta is monotone
/// in strike), a call on the **market branch** at and above the delta peak
/// (the PA call delta is hump-shaped; quotes refer to the high-strike side).
///
/// # Errors
/// [`DeltaError::InvalidDelta`] for zero, or a magnitude the convention
/// cannot reach; [`DeltaError::SolveFailed`] if the solver cannot bracket.
pub fn strike_from_delta(
    target: f64,
    forward: f64,
    vol: f64,
    expiry: f64,
    df_base: f64,
    convention: DeltaConvention,
) -> Result<f64, DeltaError> {
    if target == 0.0 {
        return Err(DeltaError::InvalidDelta {
            reason: "delta 0 has no strike".to_owned(),
        });
    }
    let kind = if target > 0.0 {
        crate::models::analytic::OptionKind::Call
    } else {
        crate::models::analytic::OptionKind::Put
    };
    let omega = kind.sign();
    let scale = if convention.is_spot() { df_base } else { 1.0 };
    let scaled = target / scale;
    if scaled.abs() >= 1.0 {
        return Err(DeltaError::InvalidDelta {
            reason: format!(
                "delta {target} exceeds the convention's reachable range (scale {scale})"
            ),
        });
    }
    let sqrt_t = expiry.sqrt();
    if !convention.is_premium_adjusted() {
        let quantile = f64::normal_quantile(&(omega * scaled)) * omega;
        return Ok(forward * (-quantile * vol * sqrt_t + 0.5 * vol * vol * expiry).exp());
    }

    premium_strike(target, scaled.abs(), forward, omega * vol * sqrt_t)
}

// Write z = omega*d2, a = omega*sigma*sqrt(t). Then K/F = exp(-a*z-a²/2)
// and absolute forward delta is (K/F)*Phi(z). The high-strike call root
// lies on the increasing branch in z, as does the unique put root.
fn premium_strike(target: f64, goal: f64, forward: f64, a: f64) -> Result<f64, DeltaError> {
    let failed = DeltaError::SolveFailed { delta: target };
    if !a.is_finite()
        || a == 0.
        || !goal.is_finite()
        || goal <= 0.
        || !forward.is_finite()
        || forward <= 0.
    {
        return Err(failed);
    }
    let ratio = |z: f64| (-a * (z + 0.5 * a)).exp();
    let mut lo = -10. - a * 0.5;
    let mut hi = 10. - a * 0.5;
    if a > 0. {
        // If the target is met at z=0, the first crossing is already
        // bracketed. Only high call deltas require locating the maximum.
        if ratio(0.) * 0.5 >= goal {
            hi = 0.;
        } else {
            let mut left = lo;
            for _ in 0..56 {
                let mid = f64::midpoint(left, hi);
                if mid.normal_density() > a * mid.normal_cdf() {
                    left = mid;
                } else {
                    hi = mid;
                }
            }
            let peak = ratio(hi) * hi.normal_cdf();
            if goal > peak {
                return Err(DeltaError::InvalidDelta {
                    reason: format!(
                        "premium-adjusted call delta {target} exceeds the attainable forward maximum {peak:.6}"
                    ),
                });
            }
        }
    }
    if ratio(lo) * lo.normal_cdf() > goal || (a < 0. && ratio(hi) * hi.normal_cdf() < goal) {
        return Err(failed);
    }
    let mut z = f64::normal_quantile(&goal).clamp(lo, hi);
    for _ in 0..64 {
        let k = ratio(z);
        let cdf = z.normal_cdf();
        let residual = k * cdf - goal;
        if residual.abs() <= 2e-15 * goal || hi - lo <= 2e-15 * z.abs().max(1.) {
            let strike = forward * k;
            return if strike.is_finite() && strike > 0. {
                Ok(strike)
            } else {
                Err(failed)
            };
        }
        if residual > 0. {
            hi = z;
        } else {
            lo = z;
        }
        let slope = k * (z.normal_density() - a * cdf);
        let next = z - residual / slope;
        z = if slope > 0. && next > lo && next < hi {
            next
        } else {
            f64::midpoint(lo, hi)
        };
    }
    Err(failed)
}

#[cfg(test)]
mod tests {
    use super::{DeltaConvention, DeltaError, atm_delta_neutral_strike, delta, strike_from_delta};
    use crate::models::analytic::OptionKind;

    const F: f64 = 1.10;
    const VOL: f64 = 0.10;
    const T: f64 = 1.0;
    const DF_BASE: f64 = 0.97;

    const ALL: [DeltaConvention; 4] = [
        DeltaConvention::Spot,
        DeltaConvention::Fwd,
        DeltaConvention::PaSpot,
        DeltaConvention::PaFwd,
    ];

    /// The strike solved from a 25-delta put and call reproduces its delta
    /// under every convention.
    #[test]
    fn strike_from_delta_round_trips_under_every_convention() {
        for c in ALL {
            for (target, kind) in [(-0.25, OptionKind::Put), (0.25, OptionKind::Call)] {
                let scaled = if c.is_spot() {
                    target * DF_BASE
                } else {
                    target
                };
                let k = strike_from_delta(scaled, F, VOL, T, DF_BASE, c).expect("reachable");
                let back = delta(F, k, VOL, T, DF_BASE, c, kind);
                assert!(
                    (back - scaled).abs() < 1e-9,
                    "{c:?} {kind:?}: {back} vs {scaled}"
                );
            }
        }
    }

    #[test]
    fn premium_adjusted_market_branch_and_near_peak() {
        for vol in [0.01, 0.1, 0.4, 0.9, 1.5] {
            for target in [-0.9, -0.25, -0.01, 0.01, 0.1, 0.2] {
                let c = DeltaConvention::PaFwd;
                let k = strike_from_delta(target, F, vol, T, 1., c).unwrap();
                let kind = if target > 0. {
                    OptionKind::Call
                } else {
                    OptionKind::Put
                };
                let read = |x| delta(F, x, vol, T, 1., c, kind);
                assert!((read(k) - target).abs() < 2e-13);
                assert!(read(k * 1.000001) < read(k));
            }
        }
        let c = DeltaConvention::PaSpot;
        // The maximum is attained at phi(z) = vol * Phi(z). Choose
        // z=0 so the maximum and a just-reachable delta are known.
        let vol = (2. / std::f64::consts::PI).sqrt();
        let peak = DF_BASE * 0.5 * (-vol * vol / 2.).exp();
        let high = strike_from_delta(peak * (1. - 1e-9), F, vol, T, DF_BASE, c).unwrap();
        assert!(high > F * (-vol * vol / 2.).exp());
        assert!(strike_from_delta(peak * (1. + 1e-9), F, vol, T, DF_BASE, c).is_err());
        let k = strike_from_delta(0.75, F, VOL, T, DF_BASE, c).unwrap();
        assert!((delta(F, k, VOL, T, DF_BASE, c, OptionKind::Call) - 0.75).abs() < 1e-13);
    }

    #[test]
    fn an_unreachable_delta_is_typed() {
        assert!(matches!(
            strike_from_delta(0.0, F, VOL, T, DF_BASE, DeltaConvention::Fwd),
            Err(DeltaError::InvalidDelta { .. })
        ));
        assert!(matches!(
            strike_from_delta(1.5, F, VOL, T, DF_BASE, DeltaConvention::Fwd),
            Err(DeltaError::InvalidDelta { .. })
        ));
        // Above the premium-adjusted call's hump.
        assert!(matches!(
            strike_from_delta(0.9, F, VOL, T, DF_BASE, DeltaConvention::PaFwd),
            Err(DeltaError::InvalidDelta { .. })
        ));
    }

    /// At the delta-neutral strike a straddle has zero delta.
    #[test]
    fn the_atm_delta_neutral_strike_zeroes_the_straddle() {
        for c in ALL {
            let k = atm_delta_neutral_strike(F, VOL, T, c);
            let straddle = delta(F, k, VOL, T, DF_BASE, c, OptionKind::Call)
                + delta(F, k, VOL, T, DF_BASE, c, OptionKind::Put);
            assert!(straddle.abs() < 1e-12, "{c:?}: straddle delta {straddle}");
        }
    }
}
