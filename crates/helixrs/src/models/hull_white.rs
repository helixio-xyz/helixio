//! The Hull-White parameters the short-rate engines take, in the pricing
//! mode: a mean reversion and a volatility, flat or piecewise constant.

use crate::core::scalar::Scalar;
use crate::curves::discount::CurveError;

/// A Hull-White volatility: one flat value, or a **piecewise-constant term**.
///
/// Piece `k` covers `(ends[k−1], ends[k]]` in years from the valuation date
/// (Act/365F, the metric the affine bond and the lattice share), with
/// `ends[−1] = 0`; the last value extends flat beyond the last end. A flat
/// volatility is kept as its own arm so the constant model's formulas run
/// unchanged — bit for bit — and resolving it allocates nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum SigmaTerm<R: Scalar> {
    /// One volatility for all time.
    Flat(R),
    /// Strictly increasing positive interval ends, one value per interval.
    Pieces {
        /// Interval ends in years, strictly increasing and positive.
        ends: Vec<f64>,
        /// The volatility on each interval, non-negative.
        values: Vec<R>,
    },
}

impl<R: Scalar> SigmaTerm<R> {
    /// A piecewise term over `ends` (years) with one value each.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for no pieces, mismatched lengths, ends that
    /// are not finite, positive and strictly increasing, or a value that is
    /// not finite and non-negative.
    pub fn pieces(ends: Vec<f64>, values: Vec<R>) -> Result<Self, CurveError> {
        if ends.is_empty() {
            return Err(CurveError::Malformed(
                "a Hull-White volatility term needs at least one piece",
            ));
        }
        if ends.len() != values.len() {
            return Err(CurveError::Malformed(
                "a Hull-White volatility term needs one value per interval end",
            ));
        }
        // Every end finite first: a NaN passes any ordering test.
        if ends.iter().any(|e| !e.is_finite())
            || ends[0] <= 0.0
            || ends.windows(2).any(|w| w[1] <= w[0])
        {
            return Err(CurveError::Malformed(
                "a Hull-White volatility term's interval ends must be positive and strictly increasing",
            ));
        }
        if values
            .iter()
            .any(|v| !v.value().is_finite() || v.value() < 0.0)
        {
            return Err(CurveError::Malformed(
                "Hull-White volatility must be finite and non-negative",
            ));
        }
        Ok(SigmaTerm::Pieces { ends, values })
    }

    /// The volatility in force at time `t` (years): the piece whose interval
    /// holds `t`, the last beyond the last end.
    #[must_use]
    pub fn value_at(&self, t: f64) -> R {
        match self {
            SigmaTerm::Flat(sigma) => *sigma,
            SigmaTerm::Pieces { ends, values } => {
                let k = ends.partition_point(|e| *e < t).min(values.len() - 1);
                values[k]
            }
        }
    }

    /// The pieces overlapping `[s, t]`, as `(from, to, σ)` with
    /// `s ≤ from < to ≤ t` — a flat term one piece spanning it all. Walked
    /// in place: the simulation asks this per step and per path, and a list
    /// per question was most of what it allocated.
    pub(crate) fn overlapping(&self, s: f64, t: f64) -> Overlapping<'_, R> {
        match self {
            SigmaTerm::Flat(sigma) => Overlapping::Flat((t > s).then_some((s, t, *sigma))),
            SigmaTerm::Pieces { ends, values } => Overlapping::Pieces {
                ends,
                values,
                k: 0,
                start: 0.0,
                s,
                t,
            },
        }
    }

    /// The derivative-free projection of the term.
    #[must_use]
    pub fn passive(&self) -> SigmaTerm<f64> {
        match self {
            SigmaTerm::Flat(sigma) => SigmaTerm::Flat(sigma.value()),
            SigmaTerm::Pieces { ends, values } => SigmaTerm::Pieces {
                ends: ends.clone(),
                values: values.iter().map(crate::qad::Real::value).collect(),
            },
        }
    }
}

impl SigmaTerm<f64> {
    /// The term in mode `R` — a passive lift, carrying no derivatives.
    #[must_use]
    pub fn lift<R: Scalar>(&self) -> SigmaTerm<R> {
        match self {
            SigmaTerm::Flat(sigma) => SigmaTerm::Flat(R::from(*sigma)),
            SigmaTerm::Pieces { ends, values } => SigmaTerm::Pieces {
                ends: ends.clone(),
                values: values.iter().map(|v| R::from(*v)).collect(),
            },
        }
    }
}

/// Hull-White model parameters resolved from the market, in the pricing mode.
///
/// These are **market inputs**, not contract terms: they arrive through the
/// exogenous-scalar seam under the canonical labels, are lifted with everything
/// else, and their sensitivities — lattice vega, mean-reversion risk, vega per
/// volatility piece — appear on the ordinary exogenous risk axes.
#[derive(Clone, Debug)]
pub struct HullWhiteParameters<R: Scalar> {
    /// The mean-reversion speed `a`.
    pub mean_reversion: R,
    /// The short-rate volatility: flat, or a piecewise-constant term.
    pub sigma: SigmaTerm<R>,
}

impl<R: Scalar> HullWhiteParameters<R> {
    /// Parameters with a flat volatility.
    #[must_use]
    pub fn flat(mean_reversion: R, sigma: R) -> Self {
        HullWhiteParameters {
            mean_reversion,
            sigma: SigmaTerm::Flat(sigma),
        }
    }

    /// The derivative-free projection of the parameters.
    #[must_use]
    pub fn passive(&self) -> HullWhiteParameters<f64> {
        HullWhiteParameters {
            mean_reversion: self.mean_reversion.value(),
            sigma: self.sigma.passive(),
        }
    }
}

/// [`SigmaTerm::overlapping`]'s pieces, in order.
#[derive(Clone, Debug)]
pub(crate) enum Overlapping<'a, R> {
    /// A flat term: one piece, or none for an empty span.
    Flat(Option<(f64, f64, R)>),
    /// A piecewise term: the pieces from `k` on, the next starting at
    /// `start`, each clipped to `[s, t]` and kept where anything is left.
    Pieces {
        ends: &'a [f64],
        values: &'a [R],
        k: usize,
        start: f64,
        s: f64,
        t: f64,
    },
}

impl<R: Copy> Iterator for Overlapping<'_, R> {
    type Item = (f64, f64, R);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Overlapping::Flat(piece) => piece.take(),
            Overlapping::Pieces {
                ends,
                values,
                k,
                start,
                s,
                t,
            } => {
                while *k < values.len() {
                    let end = if *k + 1 == values.len() {
                        f64::INFINITY
                    } else {
                        ends[*k]
                    };
                    let (lo, hi) = (start.max(*s), end.min(*t));
                    let value = values[*k];
                    *start = end;
                    *k += 1;
                    if hi > lo {
                        return Some((lo, hi, value));
                    }
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod overlapping_tests {
    use super::SigmaTerm;

    /// The list `overlapping` built before it walked in place.
    fn listed(term: &SigmaTerm<f64>, s: f64, t: f64) -> Vec<(f64, f64, f64)> {
        match term {
            SigmaTerm::Flat(sigma) => {
                if t > s {
                    vec![(s, t, *sigma)]
                } else {
                    Vec::new()
                }
            }
            SigmaTerm::Pieces { ends, values } => {
                let mut out = Vec::new();
                let mut start = 0.0_f64;
                for (k, value) in values.iter().enumerate() {
                    let end = if k + 1 == values.len() {
                        f64::INFINITY
                    } else {
                        ends[k]
                    };
                    let (lo, hi) = (start.max(s), end.min(t));
                    if hi > lo {
                        out.push((lo, hi, *value));
                    }
                    start = end;
                }
                out
            }
        }
    }

    #[test]
    fn the_walk_is_the_list_bit_for_bit() {
        let bits = |v: Vec<(f64, f64, f64)>| {
            v.into_iter()
                .map(|(a, b, c)| (a.to_bits(), b.to_bits(), c.to_bits()))
                .collect::<Vec<_>>()
        };
        let terms = [
            SigmaTerm::Flat(0.011),
            SigmaTerm::pieces(vec![1.0, 2.5, 7.0, 10.0], vec![0.01, 0.012, 0.009, 0.0105])
                .expect("pieces"),
            SigmaTerm::pieces(vec![5.0], vec![0.013]).expect("one piece"),
        ];
        let points = [-1.0, 0.0, 0.5, 1.0, 1.7, 2.5, 3.0, 7.0, 9.5, 40.0];
        let mut checked = 0;
        for term in &terms {
            for &s in &points {
                for &t in &points {
                    let walked: Vec<_> = term.overlapping(s, t).collect();
                    assert_eq!(bits(walked), bits(listed(term, s, t)), "[{s}, {t}]");
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 300);
    }
}
