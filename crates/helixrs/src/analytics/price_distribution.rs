//! The probabilities a listed volatility surface gives an underlying's price at
//! an expiry.
//!
//! [`ListedVolSurface::distribution`] reads one expiry as a
//! [`PriceDistribution`]. Every density and probability is a closed form in the
//! smile's total variance and its first two derivatives, so no strike grid is
//! built and no price is differenced: an answer costs about what a volatility
//! does, and holds in the tails.
//!
//! These are probabilities under the forward measure, which option prices
//! imply. They carry a risk premium and are not a forecast.
//!
//! A smile with butterfly arbitrage has a negative density somewhere.
//! [`negative_probability`](PriceDistribution::negative_probability) says how
//! much, and [`ListedVolSpec::butterfly_free`] fits a smile with none.
//!
//! [`ListedVolSpec::butterfly_free`]:
//!     crate::calibration::listed_vol::ListedVolSpec::butterfly_free

use std::fmt;

use jiff::Timestamp;

use crate::analytics::listed_vol::times;
use crate::core::convert::count_to_f64;
use crate::market::frame::{Column, Records};
use crate::marketdata::listed_vol::{ListedVolError, ListedVolSurface, SviParameters, butterfly};
use crate::qad::Real;

/// Log of the relative size below which a tail is dropped.
const NEGLIGIBLE: f64 = -46.0;

/// Steps in the scan for falling probability.
const SCAN_STEPS: u32 = 2_000;

/// One expiry's distribution of the underlying's price, from
/// [`ListedVolSurface::distribution`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PriceDistribution {
    expiry: Timestamp,
    forward: f64,
    /// The smiles total variance is the weighted sum of. An expiry between two
    /// listed ones reads both.
    smiles: [(SviParameters, f64); 2],
}

/// The mean and the standardised moments of a price, from
/// [`PriceDistribution::moments`].
///
/// A steep call wing makes the higher moments infinite. They read as infinity
/// then, and a ratio with an infinite variance reads as NaN.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PriceMoments {
    /// The expected price: the forward, over the whole distribution.
    pub mean: f64,
    /// The variance, in squared price units.
    pub variance: f64,
    /// The third central moment over the standard deviation cubed.
    pub skewness: f64,
    /// The fourth central moment over the variance squared, less three.
    pub excess_kurtosis: f64,
}

/// A question a [`PriceDistribution`] refuses.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum PriceDistributionError {
    /// A probability outside `(0, 1)`.
    InvalidProbability {
        /// The value given.
        value: f64,
    },
    /// The smile never reaches the probability, because a wing passes its
    /// arbitrage bound.
    UnreachableProbability {
        /// The value given.
        value: f64,
    },
    /// A table of fewer than two points.
    TooFewPoints {
        /// The number given.
        points: usize,
    },
}

impl fmt::Display for PriceDistributionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidProbability { value } => {
                write!(f, "a probability must be between 0 and 1, got {value}")
            }
            Self::UnreachableProbability { value } => {
                write!(f, "no price has probability {value} below it on this smile")
            }
            Self::TooFewPoints { points } => {
                write!(f, "a table needs at least 2 points, got {points}")
            }
        }
    }
}

impl std::error::Error for PriceDistributionError {}

/// The smile at one log-moneyness, as the closed forms read it.
struct Point {
    /// Total variance and its first two derivatives.
    variance: [f64; 3],
    /// The square root of total variance.
    deviation: f64,
    /// `d₂`, the standardised distance the price ends above the strike.
    above: f64,
}

impl PriceDistribution {
    /// The instant the price is observed.
    #[must_use]
    pub fn expiry(&self) -> Timestamp {
        self.expiry
    }

    /// The forward price, which is also the mean.
    #[must_use]
    pub fn forward(&self) -> f64 {
        self.forward
    }

    fn variance(&self, k: f64) -> [f64; 3] {
        let [(near, x), (far, y)] = &self.smiles;
        let near = near.variance_jet(k).map(|v| v * x);
        if *y == 0.0 {
            return near;
        }
        let far = far.variance_jet(k);
        std::array::from_fn(|i| near[i] + far[i] * y)
    }

    fn point(&self, k: f64) -> Point {
        let variance = self.variance(k);
        let deviation = variance[0].sqrt();
        Point {
            variance,
            deviation,
            above: -k / deviation - 0.5 * deviation,
        }
    }

    /// The probability of ending below `k`, or above it, each accurate where
    /// it is small.
    fn tail(&self, k: f64, upper: bool) -> f64 {
        let p = self.point(k);
        let tilt = p.above.normal_density() * p.variance[1] / (2.0 * p.deviation);
        if upper {
            p.above.normal_cdf() - tilt
        } else {
            (-p.above).normal_cdf() + tilt
        }
    }

    /// The density per unit of log-moneyness, and the log of its Gaussian part.
    fn log_density(&self, k: f64) -> (f64, f64) {
        let p = self.point(k);
        let scale = butterfly(k, p.variance) / (p.deviation * std::f64::consts::TAU.sqrt());
        (scale, -0.5 * p.above * p.above)
    }

    /// The probability density at `price`, per unit of price. Zero at a price
    /// that is not positive, and negative where the smile has butterfly
    /// arbitrage.
    #[must_use]
    pub fn density(&self, price: f64) -> f64 {
        if price.is_nan() {
            return f64::NAN;
        }
        if price <= 0.0 || price.is_infinite() {
            return 0.0;
        }
        let (scale, log) = self.log_density((price / self.forward).ln());
        scale * log.exp() / price
    }

    /// The probability that the price ends below `price`.
    #[must_use]
    pub fn probability_below(&self, price: f64) -> f64 {
        self.probability(price, false)
    }

    /// The probability that the price ends above `price`. Accurate where it is
    /// too small to be one less [`probability_below`](Self::probability_below).
    #[must_use]
    pub fn probability_above(&self, price: f64) -> f64 {
        self.probability(price, true)
    }

    fn probability(&self, price: f64, upper: bool) -> f64 {
        if price.is_nan() {
            f64::NAN
        } else if price <= 0.0 {
            f64::from(u8::from(upper))
        } else if price.is_infinite() {
            f64::from(u8::from(!upper))
        } else {
            self.tail((price / self.forward).ln(), upper)
        }
    }

    /// The probability that the price ends between `low` and `high`. Negative
    /// when `low` is the higher.
    #[must_use]
    pub fn probability_between(&self, low: f64, high: f64) -> f64 {
        // From whichever side keeps the digits.
        if low.min(high) > self.forward {
            self.probability_above(low) - self.probability_above(high)
        } else {
            self.probability_below(high) - self.probability_below(low)
        }
    }

    /// The price with probability `probability` of ending below it. Where
    /// butterfly arbitrage gives several, the one nearest the forward.
    ///
    /// # Errors
    ///
    /// [`PriceDistributionError`] for a probability outside `(0, 1)`, or one
    /// that a wing past its arbitrage bound never reaches.
    pub fn quantile(&self, probability: f64) -> Result<f64, PriceDistributionError> {
        let value = probability;
        if !(value > 0.0 && value < 1.0) {
            return Err(PriceDistributionError::InvalidProbability { value });
        }
        let upper = self.tail(0.0, false) < value;
        let wanted = if upper { 1.0 - value } else { value };
        let side = if upper { 1.0 } else { -1.0 };
        // `x` runs away from the forward and the tail beyond it falls. The gap
        // is in logs, where a tail is close to a parabola.
        let gap = |x: f64| {
            let tail = self.tail(side * x, upper);
            let density = {
                let (scale, log) = self.log_density(side * x);
                scale * log.exp()
            };
            ((tail / wanted).ln(), -density / tail, tail <= wanted)
        };
        let step = 0.5 * self.variance(0.0)[0].sqrt();
        let (mut near, mut far) = (0.0, step);
        while !gap(far).2 {
            near = far;
            far += step.max(0.25 * far);
            if far > 700.0 {
                return Err(PriceDistributionError::UnreachableProbability { value });
            }
        }
        // Newton inside the bracket, halving it where a step leaves it.
        let mut x = f64::midpoint(near, far);
        for _ in 0..100 {
            let (miss, slope, past) = gap(x);
            if past {
                far = x;
            } else {
                near = x;
            }
            let newton = x - miss / slope;
            let next = if newton > near && newton < far {
                newton
            } else {
                f64::midpoint(near, far)
            };
            let moved = (next - x).abs();
            x = next;
            if moved <= 1e-15 * (1.0 + x) {
                break;
            }
        }
        Ok(self.forward * (side * x).exp())
    }

    /// The mean, variance, skewness and excess kurtosis of the price, over the
    /// whole distribution.
    #[must_use]
    pub fn moments(&self) -> PriceMoments {
        let [(near, x), (far, y)] = &self.smiles;
        let wing = x * near.b * (1.0 + near.rho) + y * far.b * (1.0 + far.rho);
        // The density falls as the price to minus this power, less one, so a
        // moment of that order or higher is infinite.
        let order = 0.5 / wing + 0.5 + 0.125 * wing;
        let central = |n: i32| {
            if f64::from(n) < order {
                self.central_moment(n)
            } else {
                f64::INFINITY
            }
        };
        let (second, third, fourth) = (central(2), central(3), central(4));
        PriceMoments {
            mean: self.forward,
            variance: self.forward * self.forward * second,
            skewness: third / (second * second.sqrt()),
            excess_kurtosis: fourth / (second * second) - 3.0,
        }
    }

    /// The moments of the price given that it ends between `low` and `high`.
    /// They are finite where [`moments`](Self::moments) are not, and say
    /// nothing of the tails left out. All NaN when the range holds no
    /// probability.
    #[must_use]
    pub fn moments_between(&self, low: f64, high: f64) -> PriceMoments {
        let scale = self.variance(0.0)[0].sqrt();
        // Past sixty deviations either way there is nothing left to add.
        let end = |price: f64| {
            let k = (price.max(0.0) / self.forward).ln();
            (k / scale).clamp(-60.0, 60.0).asinh()
        };
        let (from, to) = (end(low), end(high));
        let value = |u: f64| -> [f64; 5] {
            let k = scale * u.sinh();
            let (density, log) = self.log_density(k);
            let gain = k.exp_m1();
            let size = density * log.exp() * scale * u.cosh();
            std::array::from_fn(|n| size * (0..n).fold(1.0, |x, _| x * gain))
        };
        // Simpson's rule, from trapezoids whose step halves.
        let add = |x: [f64; 5], y: [f64; 5]| std::array::from_fn(|n| x[n] + y[n]);
        let at = |i: u32, count: u32| value(from + (to - from) * f64::from(i) / f64::from(count));
        let mut count = 64_u32;
        let mut sum = add(value(from), value(to)).map(|x| 0.5 * x);
        sum = (1..count).map(|i| at(i, count)).fold(sum, add);
        let trapezoid = |sum: [f64; 5], count: u32| sum.map(|x| x * (to - from) / f64::from(count));
        let (mut coarse, mut answer) = (trapezoid(sum, count), [f64::NAN; 5]);
        while count < 1 << 16 {
            count *= 2;
            sum = (1..count).step_by(2).map(|i| at(i, count)).fold(sum, add);
            let fine = trapezoid(sum, count);
            let better: [f64; 5] = std::array::from_fn(|n| (4.0 * fine[n] - coarse[n]) / 3.0);
            let settled = [0, 2, 4]
                .iter()
                .all(|&n| (better[n] - answer[n]).abs() <= 1e-10 * better[n].abs());
            (coarse, answer) = (fine, better);
            if settled {
                break;
            }
        }
        let [_, m, x2, x3, x4] = answer.map(|x| x / answer[0]);
        let second = x2 - m * m;
        let third = x3 - 3.0 * m * x2 + 2.0 * m * m * m;
        let fourth = x4 - 4.0 * m * x3 + 6.0 * m * m * x2 - 3.0 * m * m * m * m;
        PriceMoments {
            mean: self.forward * (1.0 + m),
            variance: self.forward * self.forward * second,
            skewness: third / (second * second.sqrt()),
            excess_kurtosis: fourth / (second * second) - 3.0,
        }
    }

    /// The mean of `(price / forward − 1)ⁿ`.
    ///
    /// With `k = s·sinh(u)` the integrand falls double-exponentially in `u`, so
    /// the trapezoid rule converges faster than any power of its step.
    fn central_moment(&self, n: i32) -> f64 {
        let scale = self.variance(0.0)[0].sqrt();
        let term = |k: f64| {
            let (density, log) = self.log_density(k);
            let gain = k.exp_m1();
            // `eᵏ − 1` leaves the range of a double long before the tail ends.
            let size = if k > 40.0 { k } else { gain.abs().ln() };
            (density, log + f64::from(n) * size, gain)
        };
        let end = |side: f64| {
            let mut k = side * scale;
            while term(k).1 > NEGLIGIBLE + f64::from(n) * scale.ln() {
                k *= 1.25;
            }
            (k / scale).asinh()
        };
        let (low, high) = (end(-1.0), end(1.0));
        let value = |u: f64| {
            let k = scale * u.sinh();
            let (density, log, gain) = term(k);
            if gain == 0.0 {
                return (0.0, 0.0);
            }
            let size = density * log.exp() * scale * u.cosh();
            let sign = if n % 2 == 1 { gain.signum() } else { 1.0 };
            (sign * size, size.abs())
        };
        let add = |x: (f64, f64), y: (f64, f64)| (x.0 + y.0, x.1 + y.1);
        // Each pass halves the step and adds only the new points.
        let mut count = 32_u32;
        let width = high - low;
        let mut sum = (1..count)
            .map(|i| value(low + width * f64::from(i) / f64::from(count)))
            .fold((0.0, 0.0), add);
        let mut answer = sum.0 * width / f64::from(count);
        while count < 1 << 16 {
            count *= 2;
            sum = (1..count)
                .step_by(2)
                .map(|i| value(low + width * f64::from(i) / f64::from(count)))
                .fold(sum, add);
            let finer = sum.0 * width / f64::from(count);
            let moved = (finer - answer).abs();
            answer = finer;
            // The error left is near the square of the last move.
            if moved <= 1e-10 * sum.1 * width / f64::from(count) {
                break;
            }
        }
        answer
    }

    /// How much probability the smile makes negative, as a positive number:
    /// zero on a smile with no butterfly arbitrage. Read on a grid to ten
    /// standard deviations, so a narrower or further failure is not found.
    #[must_use]
    pub fn negative_probability(&self) -> f64 {
        let scale = self.variance(0.0)[0].sqrt();
        let step = 20.0 * scale / f64::from(SCAN_STEPS);
        let mut fallen = 0.0;
        // Each half from the tail it is accurate in.
        for (side, upper) in [(-1.0, false), (1.0, true)] {
            let mut inner = self.tail(0.0, upper);
            for i in 1..=SCAN_STEPS / 2 {
                let outer = self.tail(side * step * f64::from(i), upper);
                fallen += (outer - inner).max(0.0);
                inner = outer;
            }
        }
        // A sound smile leaves only rounding.
        if fallen > 1e-13 { fallen } else { 0.0 }
    }

    /// One row per price: `price`, `density`, `probability_below` and
    /// `probability_above`.
    #[must_use]
    pub fn records(&self, prices: &[f64]) -> Records {
        let read = |f: &dyn Fn(f64) -> f64| Column::Number(prices.iter().map(|&x| f(x)).collect());
        Records::new(vec![
            ("price", Column::Number(prices.to_vec())),
            ("density", read(&|x| self.density(x))),
            ("probability_below", read(&|x| self.probability_below(x))),
            ("probability_above", read(&|x| self.probability_above(x))),
        ])
    }

    /// `points` evenly spaced prices that leave `tail` probability out on each
    /// side.
    ///
    /// # Errors
    ///
    /// As [`quantile`](Self::quantile), and for fewer than two points.
    pub fn prices(&self, points: usize, tail: f64) -> Result<Vec<f64>, PriceDistributionError> {
        if points < 2 {
            return Err(PriceDistributionError::TooFewPoints { points });
        }
        let (low, high) = (self.quantile(tail)?, self.quantile(1.0 - tail)?);
        let step = (high - low) / count_to_f64(points - 1);
        Ok((0..points).map(|i| low + step * count_to_f64(i)).collect())
    }
}

impl ListedVolSurface {
    /// The distribution of the underlying's price at `expiry`, listed or not,
    /// as the surface's option prices imply it.
    ///
    /// # Errors
    ///
    /// [`ListedVolError::Expired`] unless `expiry` is after the surface's time.
    pub fn distribution(&self, expiry: Timestamp) -> Result<PriceDistribution, ListedVolError> {
        Ok(PriceDistribution {
            expiry,
            forward: self.forward(expiry)?,
            smiles: self.smiles_at(expiry)?,
        })
    }

    /// One row per expiry and probability, with the price that has the
    /// probability below it: the lines of a fan chart. `expiry` is RFC 3339
    /// text in UTC and `expiry_years` counts from the surface's time.
    ///
    /// # Errors
    ///
    /// [`PriceQuantilesError`] naming what an expiry or a probability breaks.
    pub fn quantile_records(
        &self,
        probabilities: &[f64],
        expiries: &[Timestamp],
    ) -> Result<Records, PriceQuantilesError> {
        let rows = probabilities.len() * expiries.len();
        let (mut when, mut years) = (Vec::with_capacity(rows), Vec::with_capacity(rows));
        let (mut levels, mut prices) = (Vec::with_capacity(rows), Vec::with_capacity(rows));
        for &expiry in expiries {
            let distribution = self.distribution(expiry)?;
            for &probability in probabilities {
                when.push(Some(expiry));
                years.push(self.years_to(expiry));
                levels.push(probability);
                prices.push(distribution.quantile(probability)?);
            }
        }
        Ok(Records::new(vec![
            ("expiry", times(when.into_iter())),
            ("expiry_years", Column::Number(years)),
            ("probability", Column::Number(levels)),
            ("price", Column::Number(prices)),
        ]))
    }
}

/// Why [`ListedVolSurface::quantile_records`] has no answer.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PriceQuantilesError {
    /// The surface cannot be read at an expiry.
    Surface(ListedVolError),
    /// An expiry's distribution refuses a probability.
    Distribution(PriceDistributionError),
}

impl fmt::Display for PriceQuantilesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Surface(e) => write!(f, "{e}"),
            Self::Distribution(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PriceQuantilesError {}

impl From<ListedVolError> for PriceQuantilesError {
    fn from(e: ListedVolError) -> Self {
        Self::Surface(e)
    }
}

impl From<PriceDistributionError> for PriceQuantilesError {
    fn from(e: PriceDistributionError) -> Self {
        Self::Distribution(e)
    }
}
