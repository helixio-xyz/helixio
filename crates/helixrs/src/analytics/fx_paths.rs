//! Constant-parameter FX path simulation under the settlement measure.
use crate::{
    market::frame::{Column, Records},
    models::repack_sim::Stream,
};

#[derive(Clone, Copy, PartialEq)]
enum Payoff {
    Arithmetic,
    Geometric,
    Lookback,
    Digital,
    Vanilla,
    Quanto,
    Barrier,
    TwoAsset,
}

struct Terms<'a> {
    payoff: Payoff,
    sign: f64,
    strike: f64,
    times: &'a [f64],
    history: &'a [f64],
    carry: f64,
    barrier: Option<(f64, bool, bool)>,
    second: Option<(f64, f64, f64)>,
    rho: f64,
    cross_vol: f64,
    multiplier: f64,
}

impl Terms<'_> {
    // Lanes are base, lower spot, higher spot and bumped volatility.
    // Only the last needs different growth factors. Evolve each spot
    // directly so that a barrier touch uses the same rounding as repricing.
    fn sample(&self, spots: [f64; 4], vol: f64, draws: &[(f64, f64)], direction: f64) -> [f64; 4] {
        let mut s = spots;
        let (mut y, carry2, v2) = self.second.unwrap_or_default();
        let crossed = |s, y| {
            self.barrier.is_some_and(|(level, upper, _)| {
                let observed = if self.second.is_some() { y } else { s };
                if upper {
                    observed >= level
                } else {
                    observed <= level
                }
            })
        };
        let mut hit = s.map(|x| crossed(x, y));
        let mut extreme = spots.map(|x| self.sign * x);
        let mut sum = [0.; 4];
        let mut count = 0.;
        let mut observe = |levels: [f64; 4]| {
            count += 1.;
            match self.payoff {
                Payoff::Arithmetic => {
                    for i in 0..4 {
                        sum[i] += levels[i];
                    }
                }
                Payoff::Geometric => {
                    for i in 0..4 {
                        sum[i] += levels[i].ln();
                    }
                }
                Payoff::Lookback => {
                    for i in 0..4 {
                        extreme[i] = extreme[i].max(self.sign * levels[i]);
                    }
                }
                _ => {}
            }
        };
        for &past in self.history {
            observe([past; 4]);
        }
        let drift = |v: f64| self.carry - self.rho * v * self.cross_vol - 0.5 * v * v;
        let mut previous = 0.;
        for (&time, &(z, w)) in self.times.iter().zip(draws) {
            let dt = time - previous;
            previous = time;
            let scale = direction * dt.sqrt();
            let growth = |v: f64| (drift(v) * dt + v * scale * z).exp();
            let factor = growth(vol);
            for x in &mut s[..3] {
                *x *= factor;
            }
            s[3] *= growth(vol + 0.01);
            if self.second.is_some() {
                let z2 = self.rho * z + (1. - self.rho * self.rho).sqrt() * w;
                y *= ((carry2 - 0.5 * v2 * v2) * dt + v2 * scale * z2).exp();
            }
            if !y.is_finite() || !s.iter().all(|x| x.is_finite()) {
                return [f64::NAN; 4];
            }
            if self.barrier.is_some() {
                for i in 0..4 {
                    hit[i] |= crossed(s[i], y);
                }
            }
            observe(s);
        }
        std::array::from_fn(|i| {
            if self
                .barrier
                .is_some_and(|(_, _, knock_in)| knock_in != hit[i])
            {
                return 0.;
            }
            let level = match self.payoff {
                Payoff::Arithmetic => sum[i] / count,
                Payoff::Geometric => (sum[i] / count).exp(),
                Payoff::Lookback => extreme[i] * self.sign,
                _ => s[i],
            };
            let intrinsic = self.sign * (level - self.strike);
            let cash = if self.payoff == Payoff::Digital {
                f64::from(intrinsic > 0.)
            } else {
                intrinsic.max(0.)
            };
            self.multiplier * cash
        })
    }
}

/// Antithetic common-random-number valuation and spot delta, gamma and
/// +1 volatility point vega. Standard errors use independent pair means.
/// Times are increasing year fractions through expiry. Barrier tuples are
/// (level, upper, knock-in), second asset tuples (spot, carry, volatility).
/// A quanto tuple is (fixed conversion, FX volatility, settlement rate).
///
/// # Errors
/// Rejects invalid, extraneous or missing terms and nonfinite estimates.
#[allow(clippy::too_many_arguments)]
pub fn fx_path_risk(
    kind: &str,
    spot: f64,
    strike: f64,
    times: &[f64],
    domestic: f64,
    foreign: f64,
    volatility: f64,
    put: bool,
    history: &[f64],
    barrier: Option<(f64, bool, bool)>,
    second: Option<(f64, f64, f64)>,
    quanto: Option<(f64, f64, f64)>,
    correlation: f64,
    paths: u32,
    seed: u64,
    bump: f64,
) -> Result<Records, FxPathError> {
    use Payoff::{Arithmetic, Barrier, Digital, Geometric, Lookback, Quanto, TwoAsset, Vanilla};
    let payoff = match kind {
        "arithmetic" => Arithmetic,
        "geometric" => Geometric,
        "lookback" => Lookback,
        "digital" => Digital,
        "vanilla" => Vanilla,
        "quanto" => Quanto,
        "barrier" | "quanto_barrier" => Barrier,
        "two_asset_barrier" => TwoAsset,
        _ => return Err(FxPathError::UnsupportedOption),
    };
    let positive = |x: f64| x > 0. && x.is_finite();
    let (conversion, cross_vol, rate) = quanto.unwrap_or((1., 0., domestic));
    if !positive(spot)
        || !positive(strike)
        || !positive(bump)
        || bump >= 1.
        || volatility < 0.
        || ![domestic, foreign, volatility, rate, cross_vol]
            .iter()
            .all(|x| x.is_finite())
        || !positive(conversion)
        || cross_vol < 0.
        || !(-1.0..=1.).contains(&correlation)
        || times.is_empty()
        || times.iter().chain(history).any(|&x| !positive(x))
        || times.windows(2).any(|p| p[0] >= p[1])
        || paths < 4
        || !paths.is_multiple_of(2)
        || !history.is_empty() && !matches!(payoff, Arithmetic | Geometric | Lookback)
        || barrier.is_some() != matches!(payoff, Barrier | TwoAsset)
        || barrier.is_some_and(|b| !positive(b.0))
        || second.is_some() != (payoff == TwoAsset)
        || second
            .is_some_and(|(x, c, v)| !positive(x) || !c.is_finite() || !v.is_finite() || v < 0.)
        || quanto.is_some() != matches!(kind, "quanto" | "quanto_barrier")
        || correlation != 0. && second.is_none() && quanto.is_none()
    {
        return Err(FxPathError::Terms);
    }
    let terms = Terms {
        payoff,
        sign: if put { -1. } else { 1. },
        strike,
        times,
        history,
        carry: domestic - foreign,
        barrier,
        second,
        rho: correlation,
        cross_vol,
        multiplier: conversion * (-rate * times[times.len() - 1]).exp(),
    };
    simulate(&terms, spot, volatility, paths, seed, bump)
}

fn simulate(
    terms: &Terms<'_>,
    spot: f64,
    volatility: f64,
    paths: u32,
    seed: u64,
    bump: f64,
) -> Result<Records, FxPathError> {
    let mut rng = Stream::new(seed, 0, false);
    let mut draws = vec![(0., 0.); terms.times.len()];
    let h = spot * bump;
    let mut mean = [0.; 4];
    let mut m2 = [0.; 4];
    for pair in 1..=paths / 2 {
        for d in &mut draws {
            *d = (rng.normal(), rng.normal());
        }
        let spots = [spot, spot - h, spot + h, spot];
        let positive = terms.sample(spots, volatility, &draws, 1.);
        let negative = terms.sample(spots, volatility, &draws, -1.);
        let [base, lo, hi, bumped] =
            std::array::from_fn(|i| f64::midpoint(positive[i], negative[i]));
        let row = [
            base,
            (hi - lo) / (2. * h),
            ((hi - base) + (lo - base)) / (h * h),
            bumped - base,
        ];
        for i in 0..4 {
            let diff = row[i] - mean[i];
            mean[i] += diff / f64::from(pair);
            m2[i] += diff * (row[i] - mean[i]);
        }
    }
    let n = f64::from(paths / 2);
    if !mean.iter().chain(&m2).all(|x| x.is_finite()) {
        return Err(FxPathError::NonFinite);
    }
    Ok(Records::new(vec![
        (
            "measure",
            Column::Text(
                ["price", "delta", "gamma", "vega"]
                    .map(str::to_owned)
                    .to_vec(),
            ),
        ),
        ("estimate", Column::Number(mean.to_vec())),
        (
            "stderr",
            Column::Number(m2.map(|x| (x.max(0.) / (n * (n - 1.))).sqrt()).to_vec()),
        ),
    ]))
}

crate::error::refusals! {
    /// Why a simulated FX path valuation was refused.
    pub enum FxPathError {
        Terms => "invalid FX market, history, path count or payoff terms",
        NonFinite => "nonfinite FX simulation result",
        UnsupportedOption => "unsupported path option",
    }
}
